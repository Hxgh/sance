#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
pub mod windows;

use crate::core::history::TransformState;
use crate::core::snap::{LogicalRect, SnapCandidate};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CapturedFrame {
    pub rect: LogicalRect,
    pub scale_factor: f64,
    pub png_bytes: Vec<u8>,
    pub source_app: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OcrResult {
    pub text: String,
    pub qr_payloads: Vec<String>,
}

pub trait CaptureBackend: Send + Sync {
    fn list_window_candidates(&self) -> Result<Vec<SnapCandidate>, String>;
    fn capture_region(&self, rect: LogicalRect) -> Result<CapturedFrame, String>;
}

pub trait PinWindowBackend: Send + Sync {
    fn open_pin(&self, id: &str, png_bytes: &[u8], rect: LogicalRect) -> Result<(), String>;
    fn apply_transform(&self, id: &str, transform: TransformState) -> Result<(), String>;
    fn set_click_through(&self, id: &str, enabled: bool) -> Result<(), String>;
    fn close_pin(&self, id: &str) -> Result<(), String>;
}

pub trait OcrProvider: Send + Sync {
    fn recognize(&self, png_bytes: &[u8], languages: &[String]) -> Result<OcrResult, String>;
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
