#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

#[cfg(windows)]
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

use crate::core::frame::{NativeEvent, PinPatch, PinSpec, Raster};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub type EventSink = Arc<dyn Fn(NativeEvent) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OcrBlock {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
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
