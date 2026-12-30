#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use crate::core::snap::LogicalRect;
#[cfg(target_os = "macos")]
pub use macos::MacosPlatform as NativePlatform;
#[cfg(windows)]
pub use windows::WindowsPlatform as NativePlatform;
#[cfg(windows)]
#[derive(Clone, Debug, Serialize)]
pub struct InspectorPayload {
    pub entry_id: String,
    pub anchor: LogicalRect,
    pub ocr_text: Option<String>,
    pub qr_payloads: Vec<String>,
    pub translated_text: Option<String>,
    pub translate_provider: Option<String>,
    pub translate_error: Option<String>,
    pub loading_ocr: bool,
    pub loading_translate: bool,
    pub language: String,
}

pub use crate::core::frame::NativeEvent as CaptureEvent;
use crate::core::frame::{PinPatch, PinSpec, Raster};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub type EventSink = Arc<dyn Fn(CaptureEvent) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OcrBlock {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stops: Vec<f64>,
    #[serde(default)]
    pub row: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OcrResult {
    #[cfg(target_os = "macos")]
    #[serde(default)]
    pub codes: Vec<OcrBlock>,
    pub text: String,
    pub qr_payloads: Vec<String>,
    #[serde(default)]
    pub blocks: Vec<OcrBlock>,
}
#[derive(Clone, Debug)]
pub enum ClipboardPayload {
    Image(Raster),
    Text(String),
    Color([u8; 4]),
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, Default)]
pub struct PermissionState {
    pub screen_capture: bool,
    pub accessibility: bool,
}

#[derive(Clone, Debug, Default)]
pub struct CaptureOptions {
    pub tools: crate::core::frame::CaptureTools,
    pub control_snap: bool,
    pub language: String,
    pub pin_shortcut: String,
    pub frame_color: String,
}

pub trait CaptureBackend: Send + Sync {
    fn start_capture(
        &self,
        session: u64,
        options: CaptureOptions,
        sink: EventSink,
    ) -> Result<(), String>;
    fn cancel_capture(&self, session: u64) -> Result<(), String>;
}
pub trait PinWindowBackend: Send + Sync {
    fn open_pin(&self, spec: PinSpec, sink: EventSink) -> Result<(), String>;
    fn patch_pin(&self, id: &str, generation: u64, patch: PinPatch) -> Result<(), String>;
    fn close_pin(&self, id: &str, generation: u64) -> Result<(), String>;
}
pub trait OcrProvider: Send + Sync {
    fn recognize(&self, raster: &Raster, languages: &[String]) -> Result<OcrResult, String>;
}
pub trait ClipboardProvider: Send + Sync {
    fn read_clipboard(&self) -> Result<Option<ClipboardPayload>, String>;
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<(), String>;
}
pub trait SecretStore: Send + Sync {
    fn read_secret(&self, service: &str) -> Result<Option<String>, String>;
    fn write_secret(&self, service: &str, value: Option<&str>) -> Result<(), String>;
}
pub trait PermissionService: Send + Sync {
    fn permissions(&self) -> PermissionState;
    fn request_screen_capture(&self) -> Result<(), String>;
    fn request_accessibility(&self) -> Result<(), String>;
}

pub fn platform_name() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(windows)]
    {
        "windows"
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        "linux"
    }
}

#[derive(Clone)]
#[allow(dead_code)]
pub struct RecordingRequest {
    pub session: u64,
    pub rect: LogicalRect,
    pub display_id: Option<String>,
    pub source_app: Option<String>,
    pub prefs: crate::core::recording::RecordingPrefs,
    pub staged_path: std::path::PathBuf,
    pub id: String,
}
pub struct RecordingCompleted {
    pub width: u32,
    pub height: u32,
    pub duration_ms: u64,
    pub has_audio: bool,
    pub thumb_png: Vec<u8>,
}
#[allow(dead_code)]
pub enum RecordingEvent {
    Started,
    Paused,
    Resumed,
    Completed(RecordingCompleted),
    Cancelled,
    Failed(String),
}
pub type RecordingEventSink = Arc<dyn Fn(RecordingEvent) + Send + Sync>;
#[allow(dead_code)]
pub trait RecordingBackend: Send + Sync {
    fn start_recording(
        &self,
        _request: RecordingRequest,
        _sink: RecordingEventSink,
    ) -> Result<(), String> {
        Err("recording_not_implemented".into())
    }
    fn pause_recording(&self, _session: u64) -> Result<(), String> {
        Err("recording_not_implemented".into())
    }
    fn resume_recording(&self, _session: u64) -> Result<(), String> {
        Err("recording_not_implemented".into())
    }
    fn stop_recording(&self, _session: u64) -> Result<(), String> {
        Err("recording_not_implemented".into())
    }
    fn cancel_recording(&self, _session: u64) -> Result<(), String> {
        Err("recording_not_implemented".into())
    }
    fn supports_60fps(&self) -> bool {
        false
    }
    fn convert_mp4_to_gif(
        &self,
        _mp4_path: &std::path::Path,
        _gif_path: &std::path::Path,
        _max_side: u32,
        _fps: u16,
        _max_secs: u64,
        _max_bytes: u64,
    ) -> Result<RecordingCompleted, String> {
        Err("gif_convert_unsupported".into())
    }
}
