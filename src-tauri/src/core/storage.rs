use super::{frame::new_entry_id, history::*, translate::translation_input_hash};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, String>;
fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
const SCHEMA: &str = "CREATE TABLE entries(
id TEXT PRIMARY KEY CHECK(length(id)=32 AND id NOT GLOB '*[^0-9a-f]*'),
created_at INTEGER NOT NULL,
closed_at INTEGER,
expires_at INTEGER,
is_saved INTEGER NOT NULL CHECK(is_saved IN (0,1)),
source TEXT NOT NULL,
source_app TEXT,
file_size INTEGER NOT NULL CHECK(file_size>=0),
width INTEGER NOT NULL,
height INTEGER NOT NULL,
ocr_text TEXT,
transform TEXT NOT NULL,
last_x REAL,
last_y REAL,
last_scale REAL,
thumb_path TEXT,
payload TEXT,
qr_payloads TEXT NOT NULL,
ocr_transform_key TEXT,
display_key TEXT,
base_width REAL,
base_height REAL,
opacity REAL NOT NULL DEFAULT 1,
click_through INTEGER NOT NULL DEFAULT 0,
media_kind TEXT NOT NULL DEFAULT 'image' CHECK(media_kind IN ('image','text','color','mp4','gif')),
duration_ms INTEGER CHECK(duration_ms IS NULL OR duration_ms >= 0),fps INTEGER,
has_audio INTEGER NOT NULL DEFAULT 0 CHECK(has_audio IN (0,1))
) STRICT;
CREATE INDEX newest ON entries(created_at DESC);
CREATE TABLE translations(
entry_id TEXT NOT NULL REFERENCES entries(id) ON DELETE CASCADE,
input_hash TEXT NOT NULL, target_lang TEXT NOT NULL, profile TEXT NOT NULL,
provider TEXT NOT NULL, translated_text TEXT NOT NULL, created_at INTEGER NOT NULL,
PRIMARY KEY(entry_id,input_hash,target_lang,profile,provider)
) STRICT;
CREATE INDEX latest ON translations(entry_id,created_at DESC);
";
const V2:&str="CREATE INDEX IF NOT EXISTS entries_retention ON entries(media_kind,is_saved,closed_at,created_at);
PRAGMA user_version=2;";
const SELECT: &str = "SELECT e.*,t.translated_text,t.provider AS translate_provider,t.target_lang AS translate_target_lang
FROM entries e LEFT JOIN translations t ON t.rowid=(
    SELECT rowid FROM translations WHERE entry_id=e.id ORDER BY created_at DESC,rowid DESC LIMIT 1)";

pub fn valid_id(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'a'..=b'f'))
}
#[derive(Debug)]
pub struct Translation {
    pub input_hash: String,
    pub target_lang: String,
    pub profile: String,
    pub provider: String,
    pub translated_text: String,
    pub created_at: u64,
}
pub struct LibraryDb {
    conn: Connection,
    root: Option<PathBuf>,
}
const DIRS: [&str; 2] = ["originals", "thumbs"];

fn insert(conn: &Connection, e: &HistoryEntry) -> Result<()> {
    conn.execute(
        "INSERT INTO entries(id,created_at,closed_at,expires_at,is_saved,source,source_app,
             file_size,width,height,ocr_text,transform,last_x,last_y,last_scale,thumb_path,
             payload,qr_payloads,ocr_transform_key,display_key,base_width,base_height,opacity,
             click_through,media_kind,duration_ms,fps,has_audio) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            e.id,
            e.created_at,
            e.closed_at,
            e.expires_at,
            e.is_saved,
            serde_json::to_string(&e.source).map_err(err)?,
            e.source_app,
            e.file_size,
            e.width,
            e.height,
            e.ocr_text,
            serde_json::to_string(&e.transform).map_err(err)?,
            e.last_x,
            e.last_y,
            e.last_scale,
            e.thumb_path,
            e.payload,
            serde_json::to_string(&e.qr_payloads).map_err(err)?,
            e.ocr_transform_key,
            e.display_key,
            e.base_width,
            e.base_height,
            e.opacity,
            e.click_through,
            serde_json::to_value(e.media_kind).map_err(err)?.as_str(),
            e.duration_ms,
            e.fps,
            e.has_audio,
        ],
    )
    .map_err(err)?;
    if let Some(text) = &e.translated_text {
        save(
            conn,
            &e.id,
            &Translation {
                input_hash: translation_input_hash(e.ocr_text.as_deref().unwrap_or_default()),
                profile: "legacy".into(),
                target_lang: e.translate_target_lang.clone().unwrap_or_default(),
                provider: e
                    .translate_provider
                    .clone()
                    .unwrap_or_else(|| "legacy".into()),
                translated_text: text.clone(),
                created_at: e.created_at,
            },
        )?;
    }
    Ok(())
}
fn save(conn: &Connection, id: &str, t: &Translation) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO translations(entry_id,input_hash,target_lang,profile,provider,
             translated_text,created_at) VALUES(?,?,?,?,?,?,?)",
        params![
            id,
            t.input_hash,
            t.target_lang,
            t.profile,
            t.provider,
            t.translated_text,
            t.created_at
        ],
    )
    .map_err(err)?;
    Ok(())
}
fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<HistoryEntry> {
    fn json<T: serde::de::DeserializeOwned>(
        row: &rusqlite::Row<'_>,
        name: &str,
    ) -> rusqlite::Result<T> {
        serde_json::from_str(&row.get::<_, String>(name)?).map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                row.as_ref().column_index(name).unwrap_or_default(),
                rusqlite::types::Type::Text,
                Box::new(e),
            )
        })
    }
    Ok(HistoryEntry {
        media_kind: serde_json::from_value(serde_json::Value::String(row.get("media_kind")?))
            .map_err(|_| rusqlite::Error::InvalidQuery)?,
        duration_ms: row.get("duration_ms")?,
        fps: row.get("fps")?,
        has_audio: row.get("has_audio")?,
        id: row.get("id")?,
        created_at: row.get("created_at")?,
        closed_at: row.get("closed_at")?,
        expires_at: row.get("expires_at")?,
        is_saved: row.get("is_saved")?,
        source: json(row, "source")?,
        source_app: row.get("source_app")?,
        file_size: row.get("file_size")?,
        width: row.get("width")?,
        height: row.get("height")?,
        ocr_text: row.get("ocr_text")?,
        transform: json(row, "transform")?,
        last_x: row.get("last_x")?,
        last_y: row.get("last_y")?,
        last_scale: row.get("last_scale")?,
        thumb_path: row.get("thumb_path")?,
        payload: row.get("payload")?,
        qr_payloads: json(row, "qr_payloads")?,
        ocr_transform_key: row.get("ocr_transform_key")?,
        display_key: row.get("display_key")?,
        base_width: row.get("base_width")?,
        base_height: row.get("base_height")?,
        opacity: row.get("opacity")?,
        click_through: row.get("click_through")?,
        translated_text: row.get("translated_text")?,
        translate_provider: row.get("translate_provider")?,
        translate_target_lang: row.get("translate_target_lang")?,
    })
}
pub fn safe_metadata(path: &Path) -> Option<fs::Metadata> {
    let m = fs::symlink_metadata(path).ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return None;
        }
    }
    (!m.is_symlink()).then_some(m)
}
pub fn safe_dir(path: &Path) -> bool {
    safe_metadata(path).is_some_and(|m| m.is_dir())
}
fn write_media(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", new_entry_id()));
    let result = (|| {
        let mut file = fs::File::create_new(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result.map_err(err)
}

#[allow(dead_code)]
impl LibraryDb {
    pub fn open(data_dir: &Path, now: u64, policy: &RetentionPolicy) -> Result<Self> {
        Self::open_root(data_dir.join("library"), now, policy)
    }
    pub fn open_root(root: PathBuf, now: u64, policy: &RetentionPolicy) -> Result<Self> {
        for name in ["", "originals", "thumbs", "staging"] {
            let dir = root.join(name);
            fs::create_dir_all(&dir).map_err(err)?;
            if !safe_dir(&dir) {
                return Err("invalid_media_root".into());
            }
        }
        let conn = Connection::open(root.join("sance.db")).map_err(err)?;
        let db = Self {
            conn,
            root: Some(root),
        };
        db.initialize()?;
        db.reconcile(now, policy)?;
        Ok(db)
    }
    pub fn in_memory() -> Result<Self> {
        let db = Self {
            conn: Connection::open_in_memory().map_err(err)?,
            root: None,
        };
        db.initialize()?;
        Ok(db)
    }
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }
    fn initialize(&self) -> Result<()> {
        self.conn
            .execute_batch(
                "PRAGMA busy_timeout=5000;
             PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             PRAGMA temp_store=MEMORY;
             PRAGMA cache_size=-16000;
             PRAGMA foreign_keys=ON;",
            )
            .map_err(err)?;
        match self
            .conn
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .map_err(err)?
        {
            2 => return Ok(()),
            1 => {
                let tx = self.conn.unchecked_transaction().map_err(err)?;
                tx.execute_batch(r#"ALTER TABLE entries ADD COLUMN media_kind TEXT NOT NULL DEFAULT 'image' CHECK(media_kind IN ('image','text','color','mp4','gif'));
ALTER TABLE entries ADD COLUMN duration_ms INTEGER CHECK(duration_ms IS NULL OR duration_ms >= 0);
ALTER TABLE entries ADD COLUMN fps INTEGER;
ALTER TABLE entries ADD COLUMN has_audio INTEGER NOT NULL DEFAULT 0 CHECK(has_audio IN (0,1));
UPDATE entries SET media_kind=CASE source WHEN '"clipboard_text"' THEN 'text' WHEN '"clipboard_color"' THEN 'color' ELSE 'image' END;"#).map_err(err)?;
                tx.execute_batch(V2).map_err(err)?;
                return tx.commit().map_err(err);
            }
            0 => {}
            _ => return Err("unsupported_library_version".into()),
        }
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        tx.execute_batch(SCHEMA).map_err(err)?;
        tx.execute_batch(V2).map_err(err)?;
        let mut migrated = None;
        if let Some(root) = self.root() {
            let path = root.join("index.json");
            if path.try_exists().map_err(err)? {
                let entries: Vec<HistoryEntry> =
                    serde_json::from_slice(&fs::read(&path).map_err(err)?).map_err(err)?;
                for mut e in entries {
                    e.media_kind = MediaKind::from_source(e.source);
                    if !valid_id(&e.id) {
                        let old = std::mem::replace(&mut e.id, new_entry_id());
                        if !old.is_empty()
                            && old
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
                        {
                            for dir in DIRS {
                                let src = root.join(dir).join(format!("{old}.png"));
                                if src.try_exists().map_err(err)? {
                                    if !fs::symlink_metadata(&src).map_err(err)?.is_file() {
                                        return Err("invalid_legacy_media".into());
                                    }
                                    write_media(
                                        &src.with_file_name(format!("{}.png", e.id)),
                                        &fs::read(src).map_err(err)?,
                                    )?;
                                }
                            }
                        }
                    }
                    e.thumb_path = root
                        .join(format!("thumbs/{}.png", e.id))
                        .is_file()
                        .then(|| format!("thumb-{}.png", e.id));
                    insert(&tx, &e)?;
                }
                migrated = Some(path);
            }
        }
        tx.commit().map_err(err)?;
        if let Some(path) = migrated {
            fs::rename(&path, path.with_extension("json.migrated")).map_err(err)?;
        }
        Ok(())
    }
    fn reconcile(&self, now: u64, policy: &RetentionPolicy) -> Result<()> {
        self.conn
            .execute(
                "UPDATE entries SET closed_at=?1,expires_at=CASE WHEN is_saved=0 THEN CASE WHEN media_kind IN ('mp4','gif') THEN ?3 ELSE ?2 END END WHERE
             closed_at IS NULL",
                params![now, policy.images.expires_at_from(now),policy.recordings.expires_at_from(now)],
            )
            .map_err(err)?;
        let Some(root) = self.root() else {
            return Ok(());
        };
        for name in ["", "originals", "thumbs", "staging"] {
            for file in fs::read_dir(root.join(name)).map_err(err)? {
                let file = file.map_err(err)?;
                let path = file.path();
                if file.file_type().map_err(err)?.is_dir() {
                    continue;
                }
                let filename = file.file_name();
                let filename = filename.to_string_lossy();
                let stale = match name {
                    "staging" => filename.split_once(".part.").is_some_and(|(id, ext)| {
                        valid_id(id) && matches!(ext, "mp4" | "gif" | "gif.tmp.mp4")
                    }),
                    "" => filename == "index.json.tmp",
                    _ if filename.ends_with(".tmp") => true,
                    _ => match filename.rsplit_once('.') {
                        Some((id, ext))
                            if ext == "png"
                                || name == "originals" && matches!(ext, "mp4" | "gif") =>
                        {
                            self.media_extension(id)?
                                .is_none_or(|expected| name == "originals" && expected != ext)
                        }
                        _ => false,
                    },
                };
                if stale {
                    fs::remove_file(path).map_err(err)?
                }
            }
        }
        Ok(())
    }
    pub fn media_extension(&self, id: &str) -> Result<Option<String>> {
        self.conn.query_row(
"SELECT CASE media_kind WHEN 'image' THEN 'png' ELSE media_kind END FROM entries WHERE id=?",
[id],|r|r.get(0)).optional().map_err(err)
    }
    pub fn staging_path(&self, id: &str, ext: &str) -> Result<PathBuf> {
        let root = self.root().ok_or("missing_library")?;
        let dir = root.join("staging");
        if !valid_id(id) || !matches!(ext, "mp4" | "gif") || !safe_dir(root) || !safe_dir(&dir) {
            return Err("invalid_staging".into());
        }
        Ok(dir.join(format!("{id}.part.{ext}")))
    }
    pub fn commit_recording(
        &self,
        entry: &HistoryEntry,
        staged: &Path,
        thumb_png: &[u8],
    ) -> Result<()> {
        let id = &entry.id;
        let ext = staged
            .extension()
            .and_then(|s| s.to_str())
            .ok_or("invalid_staging")?;
        if staged != self.staging_path(id, ext)? {
            return Err("invalid_staging".into());
        }
        let root = self.root().ok_or("missing_library")?;
        let dest = root.join(format!("originals/{id}.{ext}"));
        let thumb = root.join(format!("thumbs/{id}.png"));
        let mut moved = false;
        let mut wrote = false;
        let result = (|| {
            if entry.media_kind.extension() != ext
                || !DIRS.iter().all(|d| safe_dir(&root.join(d)))
                || self.entry_exists(id)?
                || dest.try_exists().map_err(err)?
                || thumb.try_exists().map_err(err)?
            {
                return Err("invalid_recording".into());
            }
            let mut e = entry.clone();
            e.file_size = safe_metadata(staged)
                .filter(|m| m.is_file() && m.len() > 0)
                .ok_or("invalid_recording")?
                .len();
            e.thumb_path = Some(format!("thumb-{id}.png"));
            fs::rename(staged, &dest).map_err(err)?;
            moved = true;
            write_media(&thumb, thumb_png)?;
            wrote = true;
            let tx = self.conn.unchecked_transaction().map_err(err)?;
            insert(&tx, &e)?;
            tx.commit().map_err(err)
        })();
        if result.is_err() {
            let _ = fs::remove_file(if moved { &dest } else { staged });
            if wrote {
                let _ = fs::remove_file(thumb);
            }
        }
        result
    }
    pub fn insert_entry(
        &self,
        entry: &HistoryEntry,
        original_png: Option<&[u8]>,
        thumb_png: Option<&[u8]>,
    ) -> Result<()> {
        if entry.media_kind.recording() {
            return Err("use_recording_staging".into());
        }
        if !valid_id(&entry.id) {
            return Err("invalid_id".into());
        }
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        let mut e = entry.clone();
        if thumb_png.is_some() {
            e.thumb_path = Some(format!("thumb-{}.png", e.id))
        }
        insert(&tx, &e)?;
        if let Some(root) = self.root() {
            for (dir, bytes) in DIRS.into_iter().zip([original_png, thumb_png]) {
                if let Some(data) = bytes {
                    if !safe_dir(root) || !safe_dir(&root.join(dir)) {
                        return Err("invalid_media_root".into());
                    }
                    write_media(&root.join(dir).join(format!("{}.png", e.id)), data)?;
                }
            }
        }
        tx.commit().map_err(err)
    }
    pub fn entry_exists(&self, id: &str) -> Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE id=?)",
                [id],
                |r| r.get(0),
            )
            .map_err(err)
    }
    pub fn get_entry(&self, id: &str) -> Result<Option<HistoryEntry>> {
        self.conn
            .query_row(&format!("{SELECT} WHERE e.id=?"), [id], read)
            .optional()
            .map_err(err)
    }
    fn entries(&self, limit: i64) -> Result<Vec<HistoryEntry>> {
        let mut stmt = self
            .conn
            .prepare(&format!(
                "{SELECT} ORDER BY e.created_at DESC,e.rowid DESC LIMIT ?"
            ))
            .map_err(err)?;
        stmt.query_map([limit], read)
            .map_err(err)?
            .collect::<rusqlite::Result<_>>()
            .map_err(err)
    }
    pub fn recent_entries(&self, limit: usize) -> Result<Vec<HistoryEntry>> {
        self.entries(limit.min(8) as i64)
    }
    fn store(&self) -> Result<HistoryStore> {
        Ok(HistoryStore {
            entries: self.entries(-1)?,
            ..Default::default()
        })
    }
    pub fn query(
        &self,
        filter: LibraryFilter,
        search: &str,
        source_app: Option<&str>,
        active: &HashSet<String>,
        through: &HashSet<String>,
        policy: &RetentionPolicy,
    ) -> Result<LibrarySnapshot> {
        let mut snapshot = self
            .store()?
            .query(filter, search, source_app, active, through, policy);
        snapshot.library_dir = self.root.clone().unwrap_or_default();
        Ok(snapshot)
    }
    pub fn mark_open(&self, id: &str) -> Result<bool> {
        self.change(
            "UPDATE entries SET closed_at=NULL,expires_at=NULL,click_through=0 WHERE id=?",
            [id],
        )
    }
    pub fn mark_closed(&self, id: &str, now: u64, policy: &RetentionPolicy) -> Result<bool> {
        self.change(
            "UPDATE entries SET closed_at=?,expires_at=CASE WHEN is_saved=0 THEN CASE WHEN media_kind IN ('mp4','gif') THEN ? ELSE ? END END WHERE id=?",
            params![now,policy.recordings.expires_at_from(now),policy.images.expires_at_from(now),id],
        )
    }
    pub fn toggle_saved(
        &self,
        id: &str,
        now: u64,
        policy: &RetentionPolicy,
    ) -> Result<Option<bool>> {
        self.conn
            .query_row(
                "UPDATE entries SET is_saved=NOT is_saved,expires_at=CASE WHEN is_saved=1 AND
             closed_at IS NOT NULL THEN CASE WHEN media_kind IN ('mp4','gif') THEN ? ELSE ? END END WHERE id=? RETURNING is_saved",
                params![policy.recordings.expires_at_from(now),policy.images.expires_at_from(now), id],
                |r| r.get(0),
            )
            .optional()
            .map_err(err)
    }
    fn change(&self, sql: &str, args: impl rusqlite::Params) -> Result<bool> {
        self.conn.execute(sql, args).map(|n| n > 0).map_err(err)
    }
    pub fn update_ocr(&self, id: &str, text: &str, qr: &[String], key: &str) -> Result<bool> {
        self.change(
            "UPDATE entries SET ocr_text=?,qr_payloads=?,ocr_transform_key=? WHERE id=?",
            params![text, serde_json::to_string(qr).map_err(err)?, key, id],
        )
    }
    pub fn update_transform(&self, id: &str, t: TransformState) -> Result<bool> {
        self.change(
            "UPDATE entries SET transform=? WHERE id=?",
            params![serde_json::to_string(&t).map_err(err)?, id],
        )
    }
    pub fn update_pin_geometry(
        &self,
        id: &str,
        position: (f64, f64),
        scale: f64,
        opacity: f64,
        display: Option<&str>,
        base: (f64, f64),
    ) -> Result<bool> {
        self.change(
            "UPDATE entries SET last_x=?,last_y=?,last_scale=?,opacity=?,display_key=?,
             base_width=?,base_height=? WHERE id=?",
            params![
                position.0, position.1, scale, opacity, display, base.0, base.1, id
            ],
        )
    }
    pub fn update_click_through(&self, id: &str, enabled: bool) -> Result<bool> {
        self.change(
            "UPDATE entries SET click_through=? WHERE id=?",
            params![enabled, id],
        )
    }
    fn remove(&self, ids: Vec<String>) -> Result<Vec<String>> {
        let tx = self.conn.unchecked_transaction().map_err(err)?;
        let mut removed = Vec::new();
        for id in ids {
            if tx
                .execute("DELETE FROM entries WHERE id=?", [&id])
                .map_err(err)?
                > 0
            {
                removed.push(id)
            }
        }
        tx.commit().map_err(err)?;
        // Failed unlinks are retried during startup reconciliation.
        if let Some(root) = self.root() {
            for dir in DIRS {
                let folder = root.join(dir);
                if safe_dir(root) && safe_dir(&folder) {
                    for id in &removed {
                        for ext in ["png", "mp4", "gif"] {
                            if dir == "originals" || ext == "png" {
                                let _ = fs::remove_file(folder.join(format!("{id}.{ext}")));
                            }
                        }
                    }
                }
            }
        }
        Ok(removed)
    }
    pub fn delete_entry(&self, id: &str) -> Result<bool> {
        Ok(!self.remove(vec![id.into()])?.is_empty())
    }
    pub fn clear_unpinned_unsaved(&self, active: &HashSet<String>) -> Result<Vec<String>> {
        self.remove(
            self.entries(-1)?
                .into_iter()
                .filter(|e| !e.is_saved && !active.contains(&e.id))
                .map(|e| e.id)
                .collect(),
        )
    }
    pub fn cleanup(
        &self,
        now: u64,
        policy: &RetentionPolicy,
        active: &HashSet<String>,
    ) -> Result<Vec<String>> {
        let mut store = self.store()?;
        let mut ids: HashSet<_> = store.entries.iter().map(|e| e.id.clone()).collect();
        store.cleanup(now, policy, active);
        for e in store.entries {
            ids.remove(&e.id);
        }
        self.remove(ids.into_iter().collect())
    }
    pub fn save_translation(&self, id: &str, t: &Translation) -> Result<()> {
        save(&self.conn, id, t)
    }
    pub fn get_cached_translation(
        &self,
        id: &str,
        input: &str,
        target: &str,
        profile: &str,
    ) -> Result<Option<Translation>> {
        self.translation(id, Some(input), Some(target), Some(profile))
    }
    pub fn get_latest_translation(&self, id: &str) -> Result<Option<Translation>> {
        self.translation(id, None, None, None)
    }
    fn translation(
        &self,
        id: &str,
        input: Option<&str>,
        target: Option<&str>,
        profile: Option<&str>,
    ) -> Result<Option<Translation>> {
        self.conn
            .query_row(
                "SELECT input_hash,target_lang,profile,provider,translated_text,created_at FROM
             translations WHERE entry_id=?1 AND (?2 IS NULL OR input_hash=?2) AND (?3 IS NULL OR
             target_lang=?3) AND (?4 IS NULL OR profile=?4) ORDER BY created_at DESC,rowid DESC
             LIMIT 1",
                params![id, input, target, profile],
                |r| {
                    Ok(Translation {
                        input_hash: r.get(0)?,
                        target_lang: r.get(1)?,
                        profile: r.get(2)?,
                        provider: r.get(3)?,
                        translated_text: r.get(4)?,
                        created_at: r.get(5)?,
                    })
                },
            )
            .optional()
            .map_err(err)
    }
}
#[cfg(test)]
mod tests {
    use super::super::history::tests::sample;
    use super::*;
    #[test]
    fn migrate_v1_preserves_json_sources_and_translations() {
        let db = LibraryDb::in_memory().unwrap();
        let mut ids = Vec::new();
        for (source, kind) in [
            (ItemSource::Capture, MediaKind::Image),
            (ItemSource::ClipboardText, MediaKind::Text),
            (ItemSource::ClipboardColor, MediaKind::Color),
        ] {
            let id = new_entry_id();
            let mut e = sample(&id, 1, 10);
            e.source = source;
            e.translated_text = Some("legacy".into());
            db.insert_entry(&e, None, None).unwrap();
            ids.push((id, source, kind));
        }
        db.conn
            .execute_batch(
                "DROP INDEX entries_retention;
ALTER TABLE entries DROP COLUMN media_kind;
ALTER TABLE entries DROP COLUMN duration_ms;
ALTER TABLE entries DROP COLUMN fps;
ALTER TABLE entries DROP COLUMN has_audio;
PRAGMA user_version=1;",
            )
            .unwrap();
        db.initialize().unwrap();
        db.initialize().unwrap();
        assert_eq!(
            db.conn
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .unwrap(),
            2
        );
        for (id, source, kind) in ids {
            let e = db.get_entry(&id).unwrap().unwrap();
            assert_eq!(e.source, source);
            assert_eq!(e.media_kind, kind);
            assert_eq!(e.translated_text.as_deref(), Some("legacy"));
            assert!(!e.has_audio);
        }
    }

    #[test]
    fn recording_commit_recovery_and_unsave() {
        let dir = std::env::temp_dir().join(new_entry_id());
        let p = RetentionPolicy::default();
        let db = LibraryDb::open(&dir, 1, &p).unwrap();
        let root = dir.join("library");
        let foreign = root.join("staging/foreign.part.mp4");
        fs::write(&foreign, []).unwrap();
        let gif_tmp = root.join(format!("staging/{}.part.gif.tmp.mp4", new_entry_id()));
        fs::write(&gif_tmp, []).unwrap();
        let stale = db.staging_path(&new_entry_id(), "gif").unwrap();
        fs::write(&stale, []).unwrap();
        assert!(db.staging_path("../bad", "gif").is_err());
        for kind in [MediaKind::Mp4, MediaKind::Gif] {
            let id = new_entry_id();
            let mut e = sample(&id, 1, 1);
            e.media_kind = kind;
            e.closed_at = Some(5);
            e.fps = Some(15);
            e.duration_ms = Some(u64::MAX);
            let staged = db.staging_path(&id, kind.extension()).unwrap();
            let dest = root.join(format!("originals/{id}.{}", kind.extension()));
            let thumb = root.join(format!("thumbs/{id}.png"));
            fs::write(&staged, b"movie").unwrap();
            assert!(db.commit_recording(&e, &staged, b"thumb").is_err());
            assert!(
                !staged.exists()
                    && !dest.exists()
                    && !thumb.exists()
                    && !db.entry_exists(&id).unwrap()
            );
            e.duration_ms = Some(1234);
            fs::write(&staged, b"movie").unwrap();
            db.commit_recording(&e, &staged, b"thumb").unwrap();
            db.reconcile(2, &p).unwrap();
            assert!(foreign.exists() && !gif_tmp.exists() && !stale.exists() && !staged.exists());
            assert_eq!(fs::read(&dest).unwrap(), b"movie");
            assert_eq!(db.toggle_saved(&id, 10, &p).unwrap(), Some(true));
            assert_eq!(db.toggle_saved(&id, 100, &p).unwrap(), Some(false));
            let read = db.get_entry(&id).unwrap().unwrap();
            assert_eq!(read.expires_at, p.recordings.expires_at_from(100));
            assert_eq!(read.duration_ms, Some(1234));
            assert_eq!(read.fps, Some(15));
            assert_eq!(read.media_kind, kind);
            db.delete_entry(&id).unwrap();
            assert!(!dest.exists() && !thumb.exists());
        }
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn wal_media_and_recovery() {
        let dir = std::env::temp_dir().join(new_entry_id());
        let p = RetentionPolicy::default();
        let id = new_entry_id();
        let root = dir.join("library");
        let path = root.join(format!("originals/{id}.png"));
        {
            let db = LibraryDb::open(&dir, 1, &p).unwrap();
            assert_eq!(
                db.conn
                    .query_row("PRAGMA journal_mode", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "wal"
            );
            let e = sample(&id, 1, 10);
            db.insert_entry(&e, Some(b"original"), Some(b"thumb"))
                .unwrap();
            assert!(db.insert_entry(&e, Some(b"bad"), None).is_err());
            assert_eq!(fs::read(&path).unwrap(), b"original");
            db.update_ocr(&id, "Été", &["qr".into()], "90").unwrap();
            db.update_pin_geometry(&id, (-1., 2.), 2., 0.7, None, (30., 20.))
                .unwrap();
            db.update_click_through(&id, true).unwrap();
            let active = HashSet::from([id.clone()]);
            let snap = db
                .query(LibraryFilter::Saved, "missing", None, &active, &active, &p)
                .unwrap();
            assert_eq!(snap.click_through_count, 1);
            assert!(snap.entries.is_empty());
            assert_eq!(
                db.query(LibraryFilter::All, "ÉTÉ", None, &active, &active, &p)
                    .unwrap()
                    .entries
                    .len(),
                1
            );
            fs::write(root.join("thumbs/a.tmp"), []).unwrap();
            fs::write(root.join("originals/orphan.png"), []).unwrap();
        }
        let db = LibraryDb::open(&dir, 100, &p).unwrap();
        assert!(!root.join("thumbs/a.tmp").exists() && !root.join("originals/orphan.png").exists());
        let e = db.get_entry(&id).unwrap().unwrap();
        assert_eq!(e.closed_at, Some(100));
        assert_eq!(e.expires_at, p.images.expires_at_from(100));
        assert!(e.click_through);
        assert_eq!(e.last_x, Some(-1.));
        assert_eq!(e.qr_payloads, ["qr"]);
        assert_eq!(db.toggle_saved(&id, 101, &p).unwrap(), Some(true));
        assert!(
            db.clear_unpinned_unsaved(&HashSet::new())
                .unwrap()
                .is_empty()
        );
        assert!(db.delete_entry(&id).unwrap());
        assert!(!path.exists());
        assert!(!root.join(format!("thumbs/{id}.png")).exists());
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn migration_and_cache() {
        let dir = std::env::temp_dir().join(new_entry_id());
        let root = dir.join("library");
        fs::create_dir_all(&root).unwrap();
        let index = root.join("index.json");
        let p = RetentionPolicy::default();
        fs::write(&index, b"invalid").unwrap();
        assert!(LibraryDb::open(&dir, 1, &p).is_err());
        assert_eq!(fs::read(&index).unwrap(), b"invalid");
        fs::write(root.join("originals/legacy.png"), b"old").unwrap();
        let mut old = serde_json::to_value(sample("legacy", 1, 1)).unwrap();
        old.as_object_mut().unwrap().remove("opacity");
        old["translated_text"] = "previous".into();
        fs::write(&index, serde_json::to_vec(&[old]).unwrap()).unwrap();
        let db = LibraryDb::open(&dir, 2, &p).unwrap();
        assert!(root.join("index.json.migrated").exists());
        let e = db.recent_entries(1).unwrap().pop().unwrap();
        assert!(valid_id(&e.id));
        assert_eq!(
            fs::read(root.join(format!("originals/{}.png", e.id))).unwrap(),
            b"old"
        );
        assert_eq!(e.opacity, 1.);
        let mut t = db.get_latest_translation(&e.id).unwrap().unwrap();
        assert_eq!(t.profile, "legacy");
        t.profile = "new".into();
        t.created_at = 5;
        t.translated_text = "new".into();
        db.save_translation(&e.id, &t).unwrap();
        assert_eq!(
            db.get_cached_translation(&e.id, &t.input_hash, "", "new")
                .unwrap()
                .unwrap()
                .translated_text,
            "new"
        );
        assert_eq!(
            db.get_entry(&e.id)
                .unwrap()
                .unwrap()
                .translated_text
                .as_deref(),
            Some("new")
        );
        db.delete_entry(&e.id).unwrap();
        assert!(db.get_latest_translation(&e.id).unwrap().is_none());
        drop(db);
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn eviction_by_close_time() {
        let db = LibraryDb::in_memory().unwrap();
        let p = RetentionPolicy {
            images: PoolRetentionPolicy {
                max_items: Some(1),
                ..RetentionPolicy::default().images
            },
            ..Default::default()
        };
        let a = new_entry_id();
        let b = new_entry_id();
        for (id, created, closed) in [(&a, 1, 10), (&b, 2, 5)] {
            db.insert_entry(&sample(id, created, 1), None, None)
                .unwrap();
            db.mark_closed(id, closed, &p).unwrap();
        }
        assert_eq!(db.cleanup(11, &p, &HashSet::new()).unwrap(), [b]);
    }
}
