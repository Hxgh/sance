#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use crate::core::frame::{NativeEvent, PinPatch, PinSpec, Raster};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
pub type EventSink = Arc<dyn Fn(NativeEvent) + Send + Sync>;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OcrResult {
    pub text: String,
    pub qr_payloads: Vec<String>,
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

pub trait CaptureBackend: Send + Sync {
    fn start_capture(
        &self,
        session: u64,
        control_snap: bool,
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
