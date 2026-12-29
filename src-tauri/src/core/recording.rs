use serde::{Deserialize, Serialize};
pub const MAX_MP4_SECS: u64 = 300;
pub const MAX_GIF_SECS: u64 = 15;
pub const MAX_MP4_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_GIF_BYTES: u64 = 32 * 1024 * 1024;
pub const GIF_FPS: u16 = 15;
pub const GIF_MAX_SIDE: u32 = 960;
pub const MP4_MAX_SIDE: u32 = 1920;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingFormat {
    Mp4,
    Gif,
}
impl RecordingFormat {
    pub fn limits(self) -> (u64, u64, u32) {
        match self {
            Self::Mp4 => (MAX_MP4_SECS, MAX_MP4_BYTES, MP4_MAX_SIDE),
            Self::Gif => (MAX_GIF_SECS, MAX_GIF_BYTES, GIF_MAX_SIDE),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingPostAction {
    LibraryOnly,
    CopyFile,
    OpenLibrary,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingPrefs {
    pub format: RecordingFormat,
    pub fps: u16,
    pub show_cursor: bool,
    pub post_action: RecordingPostAction,
}
impl Default for RecordingPrefs {
    fn default() -> Self {
        Self {
            format: RecordingFormat::Mp4,
            fps: 30,
            show_cursor: true,
            post_action: RecordingPostAction::LibraryOnly,
        }
    }
}
impl RecordingPrefs {
    pub fn normalize(&mut self, supports_60: bool) {
        self.fps = match (self.format, self.fps) {
            (RecordingFormat::Gif, _) => GIF_FPS,
            (_, 60) if supports_60 => 60,
            _ => 30,
        };
    }
}
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingState {
    #[default]
    Idle,
    Starting,
    Recording,
    Paused,
    Finalizing,
    Discarding,
}
#[derive(Default, Clone, Copy)]
pub struct RecordingManager {
    session: Option<u64>,
    state: RecordingState,
}
impl RecordingManager {
    pub fn session(&self) -> Option<u64> {
        self.session
    }
    pub fn state(&self) -> RecordingState {
        self.state
    }
    pub fn start(&mut self, id: u64) -> Result<(), String> {
        if self.session.is_some() {
            return Err("recording_busy".into());
        }
        self.session = Some(id);
        self.state = RecordingState::Starting;
        Ok(())
    }
    pub fn transition(&mut self, id: u64, next: RecordingState) -> bool {
        use RecordingState::*;
        if self.session != Some(id)
            || !matches!(
                (self.state, next),
                (Starting | Paused, Recording)
                    | (Recording, Paused)
                    | (Starting | Recording | Paused, Finalizing | Discarding)
                    | (_, Idle)
            )
        {
            return false;
        }
        self.state = next;
        if next == Idle {
            self.session = None
        }
        true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sessions_ignore_late_events_and_duplicate_terminal_requests() {
        use RecordingState::*;
        let mut m = RecordingManager::default();
        m.start(1).unwrap();
        assert!(m.start(2).is_err());
        assert!(m.transition(1, Recording));
        assert!(m.transition(1, Paused));
        assert!(m.transition(1, Recording));
        assert!(m.transition(1, Finalizing));
        assert!(!m.transition(1, Finalizing));
        assert!(!m.transition(1, Discarding));
        assert!(m.transition(1, Idle));
        m.start(2).unwrap();
        assert!(!m.transition(1, Idle));
        assert!(m.transition(2, Discarding));
        assert!(!m.transition(2, Discarding));
        assert!(!m.transition(2, Recording));
        assert!(m.transition(2, Idle));
    }
}
