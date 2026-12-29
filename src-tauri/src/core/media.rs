use super::storage::{LibraryDb, safe_dir, safe_metadata, valid_id};
use std::{
    fs,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};
use tauri::http::{Method, Request, Response};
const CHUNK: u64 = 1024 * 1024;

fn parse(uri: &str) -> Option<(&str, &str, &str)> {
    let file = uri
        .strip_prefix("sance-media://localhost/")
        .or_else(|| uri.strip_prefix("http://sance-media.localhost/"))?;
    let (kind, file) = file.split_once('-')?;
    let (id, ext) = file.split_once('.')?;
    let dir = match kind {
        "thumb" if ext == "png" => "thumbs",
        "original" if matches!(ext, "png" | "mp4" | "gif") => "originals",
        _ => return None,
    };
    valid_id(id).then_some((dir, id, ext))
}
pub fn path(db: &LibraryDb, dir: &str, id: &str, ext: &str) -> Option<PathBuf> {
    let expected = db.media_extension(id).ok()??;
    if !valid_id(id)
        || !match dir {
            "thumbs" => ext == "png",
            "originals" => matches!(ext, "png" | "mp4" | "gif") && ext == expected,
            _ => false,
        }
    {
        return None;
    }
    let root = db.root()?;
    let folder = root.join(dir);
    let path = folder.join(format!("{id}.{ext}"));
    (safe_dir(root)
        && safe_dir(&folder)
        && safe_metadata(&path)?.is_file()
        && path.canonicalize().ok()?.parent() == Some(folder.canonicalize().ok()?.as_path()))
    .then_some(path)
}

fn range(value: &str, total: u64) -> Option<(u64, u64)> {
    let (a, b) = value.strip_prefix("bytes=")?.split_once('-')?;
    let number = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let last = total.checked_sub(1)?;
    let (start, end) = if a.is_empty() {
        (total.saturating_sub(number(b)?), last)
    } else {
        (
            number(a)?,
            if b.is_empty() {
                last
            } else {
                number(b)?.min(last)
            },
        )
    };
    (start <= end).then(|| (start, end.min(start.saturating_add(CHUNK - 1))))
}
pub fn handle(
    req: &Request<Vec<u8>>,
    resolve: impl FnOnce(&str, &str, &str) -> Option<PathBuf>,
) -> Response<Vec<u8>> {
    let base = || {
        Response::builder()
            .header("X-Content-Type-Options", "nosniff")
            .header("Vary", "Origin")
    };
    let reject = |code: u16| {
        base()
            .header("Cache-Control", "no-store")
            .status(code)
            .body(vec![])
            .unwrap()
    };
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return reject(405);
    }
    let mut builder = base()
        .header("Cache-Control", "no-store")
        .header("Accept-Ranges", "bytes");
    let mut origins = req.headers().get_all("origin").iter();
    if let Some(origin) = origins.next() {
        if origins.next().is_some()
            || !(origin == "tauri://localhost"
                || origin == "http://tauri.localhost"
                || cfg!(debug_assertions) && origin == "http://localhost:5173")
        {
            return reject(403);
        }
        builder = builder.header("Access-Control-Allow-Origin", origin);
    }
    let uri = req.uri().to_string();

    let Some((dir, id, ext)) = parse(&uri) else {
        return reject(400);
    };
    let Some(path) = resolve(dir, id, ext) else {
        return reject(404);
    };
    if dir == "thumbs" {
        builder = base()
            .header("Cache-Control", "private, max-age=31536000, immutable")
            .header("Accept-Ranges", "bytes");
        if let Some(origin) = req.headers().get("origin") {
            builder = builder.header("Access-Control-Allow-Origin", origin);
        }
    }
    let Ok(mut file) = fs::File::open(path) else {
        return reject(404);
    };
    let Ok(meta) = file.metadata() else {
        return reject(404);
    };
    let total = meta.len();
    builder = builder.header(
        "Content-Type",
        match ext {
            "mp4" => "video/mp4",
            "gif" => "image/gif",
            _ => "image/png",
        },
    );
    if req.method() == Method::HEAD {
        return builder
            .header("Content-Length", total)
            .body(vec![])
            .unwrap();
    }
    let mut ranges = req.headers().get_all("range").iter();
    let (start, len) = if let Some(header) = ranges.next() {
        let Some((start, end)) = header
            .to_str()
            .ok()
            .and_then(|v| range(v, total))
            .filter(|_| ranges.next().is_none())
        else {
            return builder
                .status(416)
                .header("Content-Range", format!("bytes */{total}"))
                .body(vec![])
                .unwrap();
        };
        builder = builder
            .status(206)
            .header("Content-Range", format!("bytes {start}-{end}/{total}"));
        (start, end - start + 1)
    } else if total > 32 * CHUNK {
        return reject(413);
    } else {
        (0, total)
    };
    let mut bytes = vec![0; len as usize];
    if file
        .seek(SeekFrom::Start(start))
        .and_then(|_| file.read_exact(&mut bytes))
        .is_err()
    {
        return reject(500);
    }
    builder.header("Content-Length", len).body(bytes).unwrap()
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        frame::new_entry_id,
        history::{RetentionPolicy, tests::sample},
    };
    #[test]
    fn recording_ranges_use_recorded_type_and_limit_allocations() {
        let dir = std::env::temp_dir().join(new_entry_id());
        let db = LibraryDb::open(&dir, 1, &RetentionPolicy::default()).unwrap();
        for (kind, mime) in [
            (super::super::history::MediaKind::Mp4, "video/mp4"),
            (super::super::history::MediaKind::Gif, "image/gif"),
        ] {
            let id = new_entry_id();
            let mut e = sample(&id, 1, 0);
            e.media_kind = kind;
            let ext = kind.extension();
            let stage = db.staging_path(&id, ext).unwrap();
            fs::File::create(&stage)
                .unwrap()
                .set_len(CHUNK + 1)
                .unwrap();
            db.commit_recording(&e, &stage, b"thumb").unwrap();
            let uri = format!("sance-media://localhost/original-{id}.{ext}");
            let req = Request::builder()
                .uri(&uri)
                .header("range", "bytes=0-")
                .body(vec![])
                .unwrap();
            let res = handle(&req, |d, i, x| path(&db, d, i, x));
            assert_eq!(res.status(), 206);
            assert_eq!(res.headers()["content-type"], mime);
            assert_eq!(res.headers()["content-range"], "bytes 0-1048575/1048577");
            assert_eq!(res.headers()["accept-ranges"], "bytes");
            assert_eq!(res.body().len(), CHUNK as usize);
            let req = Request::builder()
                .uri(&uri)
                .header("range", "bytes=0-1")
                .header("range", "bytes=-1")
                .body(vec![])
                .unwrap();
            assert_eq!(handle(&req, |d, i, x| path(&db, d, i, x)).status(), 416);
        }
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn media_access() {
        let id = new_entry_id();
        let dir = std::env::temp_dir().join(new_entry_id());
        let db = LibraryDb::open(&dir, 1, &RetentionPolicy::default()).unwrap();
        let uri = format!("sance-media://localhost/thumb-{id}.png");
        let request = |method: &str, uri: &str, origin: &str| {
            handle(
                &Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("Origin", origin)
                    .body(vec![])
                    .unwrap(),
                |d, i, x| path(&db, d, i, x),
            )
        };
        let origin = "tauri://localhost";
        assert_eq!(request("GET", &uri, origin).status(), 404);
        db.insert_entry(&sample(&id, 1, 1), Some(b"original"), Some(b"thumbnail"))
            .unwrap();
        let res = request("GET", &uri, origin);
        assert_eq!(res.body(), b"thumbnail");
        assert_eq!(res.headers()["access-control-allow-origin"], origin);
        assert_eq!(
            res.headers()["cache-control"],
            "private, max-age=31536000, immutable"
        );
        assert_eq!(res.headers()["x-content-type-options"], "nosniff");
        let win = format!("http://sance-media.localhost/original-{id}.png");
        let head = request("HEAD", &win, "http://tauri.localhost");
        assert_eq!(head.status(), 200);
        assert!(head.body().is_empty());
        assert_eq!(head.headers()["content-length"], "8");
        assert_eq!(request("POST", &uri, origin).status(), 405);
        assert_eq!(request("GET", &uri, "tauri://localhost.evil").status(), 403);
        for bad in [
            format!("{uri}?foo"),
            uri.replace("localhost", "localhost:80"),
            uri.replace("thumb", "../thumb"),
            uri.replace("thumb", "%2e%2e/ thumb"),
            uri.replace("thumb", r"..\thumb"),
            uri.replace("thumb", "other"),
            uri.replace(&id, &"F".repeat(32)),
        ] {
            assert!(parse(&bad).is_none())
        }
        let slice = |v: &str| {
            handle(
                &Request::builder()
                    .uri(&win)
                    .header("Range", v)
                    .body(vec![])
                    .unwrap(),
                |d, i, x| path(&db, d, i, x),
            )
        };
        for (value, expected) in [
            ("bytes=0-1", "or"),
            ("bytes=2-", "iginal"),
            ("bytes=3-5", "gin"),
            ("bytes=-2", "al"),
        ] {
            let res = slice(value);
            assert_eq!(res.status(), 206);
            assert_eq!(res.body(), expected.as_bytes());
            assert_eq!(res.headers()["content-length"], expected.len().to_string());
        }
        for bad in [
            "bytes=8-",
            "bytes=2-1",
            "bytes=-0",
            "bytes=0-1,3-4",
            "bytes=-",
            "bytes=+1-",
        ] {
            let r = slice(bad);
            assert_eq!(r.status(), 416);
            assert_eq!(r.headers()["content-range"], "bytes */8");
        }
        assert_eq!(range("bytes=0-", CHUNK * 2), Some((0, CHUNK - 1)));
        fs::write(dir.join(format!("library/originals/{id}.mp4")), b"wrong").unwrap();
        assert_eq!(
            request("GET", &win.replace(".png", ".mp4"), origin).status(),
            404
        );
        let original = dir.join(format!("library/originals/{id}.png"));
        fs::OpenOptions::new()
            .write(true)
            .open(&original)
            .unwrap()
            .set_len(33 * CHUNK)
            .unwrap();
        assert_eq!(request("GET", &win, origin).status(), 413);
        #[cfg(unix)]
        {
            fs::remove_file(&original).unwrap();
            std::os::unix::fs::symlink(dir.join(format!("library/thumbs/{id}.png")), original)
                .unwrap();
            assert_eq!(request("GET", &win, origin).status(), 404);
        }
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
}
