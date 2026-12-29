use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

fn opaque() -> f64 {
    1.0
}
pub const DEFAULT_RETENTION_DAYS: u32 = 7;
pub const DEFAULT_MAX_BYTES: u64 = 500 * 1024 * 1024;
pub const DEFAULT_MAX_ITEMS: usize = 500;
pub const SECONDS_PER_DAY: u64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemSource {
    Capture,
    ClipboardImage,
    ClipboardText,
    ClipboardColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct TransformState {
    pub rotation: u16,
    pub flip_x: bool,
    pub flip_y: bool,
}

#[allow(dead_code)]
impl TransformState {
    pub fn rotate_cw(&mut self) {
        self.rotation = (self.rotation + 90) % 360;
    }

    pub fn rotate_ccw(&mut self) {
        self.rotation = (self.rotation + 270) % 360;
    }

    pub fn toggle_flip_x(&mut self) {
        self.flip_x = !self.flip_x;
    }

    pub fn toggle_flip_y(&mut self) {
        self.flip_y = !self.flip_y;
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionPolicy {
    pub days: Option<u32>,
    pub max_bytes: u64,
    pub max_items: usize,
}

impl Default for RetentionPolicy {
    fn default() -> Self {
        Self {
            days: Some(DEFAULT_RETENTION_DAYS),
            max_bytes: DEFAULT_MAX_BYTES,
            max_items: DEFAULT_MAX_ITEMS,
        }
    }
}

impl RetentionPolicy {
    pub fn expires_at_from(&self, closed_at: u64) -> Option<u64> {
        self.days
            .filter(|d| *d > 0)
            .map(|d| closed_at.saturating_add(u64::from(d) * SECONDS_PER_DAY))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HistoryEntry {
    #[serde(default)]
    pub payload: Option<String>,
    #[serde(default)]
    pub qr_payloads: Vec<String>,
    #[serde(default)]
    pub ocr_transform_key: Option<String>,
    #[serde(default)]
    pub display_key: Option<String>,
    #[serde(default)]
    pub base_width: Option<f64>,
    #[serde(default)]
    pub base_height: Option<f64>,
    #[serde(default)]
    pub click_through: bool,
    #[serde(default)]
    pub translate_target_lang: Option<String>,
    #[serde(default = "opaque")]
    pub opacity: f64,
    pub id: String,
    pub created_at: u64,
    pub closed_at: Option<u64>,
    pub expires_at: Option<u64>,
    pub is_saved: bool,
    pub source: ItemSource,
    pub source_app: Option<String>,
    pub file_size: u64,
    pub width: u32,
    pub height: u32,
    pub ocr_text: Option<String>,
    pub translated_text: Option<String>,
    pub translate_provider: Option<String>,
    pub transform: TransformState,
    pub last_x: Option<f64>,
    pub last_y: Option<f64>,
    pub last_scale: Option<f64>,
    pub thumb_path: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryFilter {
    #[default]
    All,
    Pinned,
    Saved,
}

#[derive(Clone, Debug, Serialize)]
pub struct LibraryEntryView {
    #[serde(flatten)]
    pub entry: HistoryEntry,
    pub is_pinned: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct LibrarySnapshot {
    pub entries: Vec<LibraryEntryView>,
    pub total_bytes: u64,
    pub total_count: usize,
    pub click_through_count: usize,
    pub pinned_count: usize,
    pub saved_count: usize,
    pub retention_days: Option<u32>,
    pub max_bytes: u64,
}

#[derive(Default)]
pub struct HistoryStore {
    pub(super) index_path: Option<PathBuf>,
    pub(super) entries: Vec<HistoryEntry>,
}

#[allow(dead_code)]
impl HistoryStore {
    pub fn in_memory() -> Self {
        Self::default()
    }

    pub fn load(index_path: PathBuf) -> Self {
        let entries = std::fs::read(&index_path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<HistoryEntry>>(&bytes).ok())
            .unwrap_or_default();
        Self {
            index_path: Some(index_path),
            entries,
        }
    }

    pub fn persist(&self) -> Result<(), String> {
        let Some(path) = &self.index_path else {
            return Ok(());
        };
        write_json_atomic(path, &self.entries)
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.file_size).sum()
    }

    pub fn insert(&mut self, entry: HistoryEntry) {
        self.entries.push(entry);
        self.entries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    }

    pub fn mark_closed(&mut self, id: &str, now: u64, policy: &RetentionPolicy) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return false;
        };
        entry.closed_at = Some(now);
        if !entry.is_saved {
            entry.expires_at = policy.expires_at_from(now);
        }
        true
    }

    pub fn toggle_saved(&mut self, id: &str, now: u64, policy: &RetentionPolicy) -> Option<bool> {
        let entry = self.entries.iter_mut().find(|e| e.id == id)?;
        entry.is_saved = !entry.is_saved;
        if entry.is_saved {
            entry.expires_at = None;
        } else if entry.closed_at.is_some() {
            entry.expires_at = policy.expires_at_from(now);
        }
        Some(entry.is_saved)
    }

    pub fn delete(&mut self, id: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|e| e.id != id);
        self.entries.len() != before
    }

    pub fn clear_unpinned_unsaved(&mut self, active_ids: &HashSet<String>) -> usize {
        let before = self.entries.len();
        self.entries
            .retain(|e| e.is_saved || active_ids.contains(&e.id));
        before - self.entries.len()
    }

    pub fn cleanup(
        &mut self,
        now: u64,
        policy: &RetentionPolicy,
        active_ids: &HashSet<String>,
    ) -> usize {
        let before = self.entries.len();
        self.entries.retain(|e| {
            if e.is_saved || active_ids.contains(&e.id) {
                return true;
            }
            match e.expires_at {
                Some(exp) => exp > now,
                None => true,
            }
        });

        let mut total_bytes: u64 = self.entries.iter().map(|e| e.file_size).sum();
        if self.entries.len() > policy.max_items || total_bytes > policy.max_bytes {
            let mut order: Vec<_> = self
                .entries
                .iter()
                .filter(|e| !e.is_saved && !active_ids.contains(&e.id))
                .collect();
            order.sort_by_key(|e| {
                (
                    e.closed_at.or(e.expires_at).unwrap_or(e.created_at),
                    e.created_at,
                )
            });
            let mut evict = HashSet::new();
            for e in order {
                if self.entries.len() - evict.len() <= policy.max_items
                    && total_bytes <= policy.max_bytes
                {
                    break;
                }
                total_bytes = total_bytes.saturating_sub(e.file_size);
                evict.insert(e.id.clone());
            }
            self.entries.retain(|e| !evict.contains(&e.id));
        }

        before - self.entries.len()
    }

    pub fn query(
        &self,
        filter: LibraryFilter,
        search: &str,
        active_ids: &HashSet<String>,
        click_through_ids: &HashSet<String>,
        policy: &RetentionPolicy,
    ) -> LibrarySnapshot {
        let needle = search.trim().to_lowercase();
        let mut entries = Vec::new();
        let mut pinned_count = 0usize;
        let mut saved_count = 0usize;
        let mut total_bytes = 0u64;

        for e in &self.entries {
            let is_pinned = active_ids.contains(&e.id);
            if is_pinned {
                pinned_count += 1;
            }
            if e.is_saved {
                saved_count += 1;
            }
            total_bytes = total_bytes.saturating_add(e.file_size);

            match filter {
                LibraryFilter::All => {}
                LibraryFilter::Pinned if !is_pinned => continue,
                LibraryFilter::Saved if !e.is_saved => continue,
                _ => {}
            }

            if !needle.is_empty() {
                let in_ocr = e
                    .ocr_text
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&needle));
                let in_trans = e
                    .translated_text
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&needle));
                let in_app = e
                    .source_app
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&needle));
                if !in_ocr && !in_trans && !in_app {
                    continue;
                }
            }

            entries.push(LibraryEntryView {
                entry: HistoryEntry {
                    click_through: click_through_ids.contains(&e.id),
                    ..e.clone()
                },
                is_pinned,
            });
        }

        LibrarySnapshot {
            entries,
            total_bytes,
            total_count: self.entries.len(),
            click_through_count: click_through_ids.intersection(active_ids).count(),
            pinned_count,
            saved_count,
            retention_days: policy.days,
            max_bytes: policy.max_bytes,
        }
    }
}

fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn sample(id: &str, created_at: u64, size: u64) -> HistoryEntry {
        HistoryEntry {
            id: id.to_owned(),
            created_at,
            closed_at: None,
            expires_at: None,
            is_saved: false,
            source: ItemSource::Capture,
            source_app: Some("Safari".to_owned()),
            file_size: size,
            width: 800,
            height: 600,
            ocr_text: Some(format!("note-{id}")),
            translated_text: None,
            translate_provider: None,
            transform: TransformState::default(),
            last_x: None,
            last_y: None,
            last_scale: Some(1.0),
            thumb_path: None,
            payload: None,
            qr_payloads: vec![],
            ocr_transform_key: None,
            display_key: None,
            base_width: None,
            base_height: None,
            opacity: 1.,
            click_through: false,
            translate_target_lang: None,
        }
    }

    #[test]
    fn cleanup_protects_active_and_saved_entries() {
        let mut store = HistoryStore::in_memory();
        let policy = RetentionPolicy {
            days: Some(1),
            max_bytes: 1_000,
            max_items: 10,
        };
        store.insert(sample("old-expired", 10, 100));
        store.insert(sample("old-saved", 20, 100));
        store.insert(sample("old-active", 30, 100));
        store.insert(sample("fresh", 100_000, 100));

        assert!(store.mark_closed("old-expired", 10, &policy));
        assert!(store.mark_closed("old-saved", 20, &policy));
        assert_eq!(store.toggle_saved("old-saved", 20, &policy), Some(true));
        assert!(store.mark_closed("old-active", 30, &policy));
        assert!(store.mark_closed("fresh", 100_000, &policy));

        let mut active = HashSet::new();
        active.insert("old-active".to_owned());

        let removed = store.cleanup(100_000 + 3_600, &policy, &active);
        assert_eq!(removed, 1);
        let ids: Vec<&str> = store.entries().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["fresh", "old-active", "old-saved"]);
    }

    #[test]
    fn cleanup_evicts_oldest_over_byte_budget() {
        let mut store = HistoryStore::in_memory();
        let policy = RetentionPolicy {
            days: None,
            max_bytes: 250,
            max_items: 10,
        };
        store.insert(sample("a", 1, 100));
        store.insert(sample("b", 2, 100));
        store.insert(sample("c", 3, 100));

        let removed = store.cleanup(10, &policy, &HashSet::new());
        assert_eq!(removed, 1);
        let ids: Vec<&str> = store.entries().iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, vec!["c", "b"]);
    }

    #[test]
    fn search_matches_ocr_and_source_app() {
        let mut store = HistoryStore::in_memory();
        let mut entry = sample("x", 1, 100);
        entry.ocr_text = Some("Hello World".to_owned());
        entry.source_app = Some("Terminal".to_owned());
        store.insert(entry);

        let by_ocr = store.query(
            LibraryFilter::All,
            "world",
            &HashSet::new(),
            &HashSet::new(),
            &RetentionPolicy::default(),
        );
        assert_eq!(by_ocr.entries.len(), 1);

        let by_app = store.query(
            LibraryFilter::All,
            "term",
            &HashSet::new(),
            &HashSet::new(),
            &RetentionPolicy::default(),
        );
        assert_eq!(by_app.entries.len(), 1);
    }

    #[test]
    fn transform_rotations_wrap_cleanly() {
        let mut t = TransformState::default();
        t.rotate_ccw();
        assert_eq!(t.rotation, 270);
        t.rotate_cw();
        assert_eq!(t.rotation, 0);
        t.toggle_flip_x();
        assert!(t.flip_x);
    }
}
