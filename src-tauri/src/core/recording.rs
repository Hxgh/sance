use serde::{Deserialize, Serialize};
pub const MAX_MP4_SECS: u64 = 180;
pub const MAX_GIF_SECS: u64 = 10;
pub const MAX_MP4_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_GIF_BYTES: u64 = 24 * 1024 * 1024;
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
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingQuality {
    Compact,
    #[default]
    Standard,
    High,
}
impl RecordingQuality {
    pub fn max_side(self, format: RecordingFormat) -> u32 {
        match (format, self) {
            (RecordingFormat::Mp4, Self::Compact) => 1280,
            (RecordingFormat::Mp4, Self::Standard) => MP4_MAX_SIDE,
            (RecordingFormat::Mp4, Self::High) => 2560,
            (RecordingFormat::Gif, Self::Compact) => 640,
            (RecordingFormat::Gif, Self::Standard) => GIF_MAX_SIDE,
            (RecordingFormat::Gif, Self::High) => 1280,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingPostAction {
    LibraryOnly,
    CopyFile,
    OpenLibrary,
    CopyAndOpen,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecordingPrefs {
    pub format: RecordingFormat,
    pub fps: u16,
    pub quality: RecordingQuality,
    pub show_cursor: bool,
    pub post_action: RecordingPostAction,
}
impl Default for RecordingPrefs {
    fn default() -> Self {
        Self {
            format: RecordingFormat::Mp4,
            fps: 30,
            quality: RecordingQuality::Standard,
            show_cursor: true,
            post_action: RecordingPostAction::OpenLibrary,
        }
    }
}
impl RecordingPrefs {
    pub fn normalize(&mut self, supports_60: bool) {
        self.fps = match (self.format, self.fps) {
            (RecordingFormat::Gif, 10 | 15 | 20) => self.fps,
            (RecordingFormat::Gif, _) => GIF_FPS,
            (RecordingFormat::Mp4, 15 | 24 | 30) => self.fps,
            (RecordingFormat::Mp4, 60) if supports_60 => 60,
            (RecordingFormat::Mp4, _) => 30,
        };
    }
    pub fn max_side(self) -> u32 {
        self.quality.max_side(self.format)
    }
    pub fn gif_fps(self) -> u16 {
        match (self.format, self.fps) {
            (RecordingFormat::Gif, 10 | 15 | 20) => self.fps,
            _ => GIF_FPS,
        }
    }
    pub fn limits(self) -> (u64, u64, u32) {
        let (secs, bytes, _) = self.format.limits();
        (secs, bytes, self.max_side())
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
