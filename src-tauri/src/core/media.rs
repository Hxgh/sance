use super::storage::{LibraryDb, valid_id};
use std::fs;
use tauri::http::{Method, Request, Response};

fn parse(uri: &str) -> Option<(&'static str, &str)> {
    let file = uri
        .strip_prefix("sance-media://localhost/")
        .or_else(|| uri.strip_prefix("http://sance-media.localhost/"))?;
    let (kind, id) = file.strip_suffix(".png")?.split_once('-')?;
    let dir = match kind {
        "thumb" => "thumbs",
        "original" => "originals",
        _ => return None,
    };
    valid_id(id).then_some((dir, id))
}

fn load(db: &LibraryDb, dir: &str, id: &str, head: bool) -> Option<(u64, Vec<u8>)> {
    if !db.entry_exists(id).ok()? {
        return None;
    }
    let root = db.root()?;
    if !fs::symlink_metadata(root).ok()?.is_dir() {
        return None;
    }
    let folder = root.join(dir);
    if !fs::symlink_metadata(&folder).ok()?.is_dir() {
        return None;
    }
    let canonical = folder.canonicalize().ok()?;
    if canonical.parent() != Some(root.canonicalize().ok()?.as_path()) {
        return None;
    }
    let path = canonical.join(format!("{id}.png"));
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || path.canonicalize().ok()?.parent() != Some(canonical.as_path()) {
        return None;
    }
    Some((
        meta.len(),
        if head {
            Vec::new()
        } else {
            fs::read(path).ok()?
        },
    ))
}
pub fn handle(db: &LibraryDb, req: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let reject = |code: u16| Response::builder().status(code).body(Vec::new()).unwrap();
    if !matches!(*req.method(), Method::GET | Method::HEAD) {
        return reject(405);
    }
    let mut builder = Response::builder()
        .header("Content-Type", "image/png")
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Vary", "Origin");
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
    let Some((dir, id)) = parse(&uri) else {
        return reject(400);
    };
    let Some((len, bytes)) = load(db, dir, id, req.method() == Method::HEAD) else {
        return reject(404);
    };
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
    fn media_access() {
        let id = new_entry_id();
        let dir = std::env::temp_dir().join(new_entry_id());
        let db = LibraryDb::open(&dir, 1, &RetentionPolicy::default()).unwrap();
        let uri = format!("sance-media://localhost/thumb-{id}.png");
        let request = |method: &str, uri: &str, origin: &str| {
            handle(
                &db,
                &Request::builder()
                    .method(method)
                    .uri(uri)
                    .header("Origin", origin)
                    .body(vec![])
                    .unwrap(),
            )
        };
        let origin = "tauri://localhost";
        assert_eq!(request("GET", &uri, origin).status(), 404);
        db.insert_entry(&sample(&id, 1, 1), Some(b"original"), Some(b"thumbnail"))
            .unwrap();
        let res = request("GET", &uri, origin);
        assert_eq!(res.body(), b"thumbnail");
        assert_eq!(res.headers()["access-control-allow-origin"], origin);
        assert_eq!(res.headers()["cache-control"], "no-store");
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
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
}
