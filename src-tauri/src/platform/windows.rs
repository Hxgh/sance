use super::{CaptureBackend, CapturedFrame, OcrProvider, OcrResult, PinWindowBackend};
use crate::core::history::TransformState;
use crate::core::snap::{LogicalRect, SnapCandidate};

/// Windows native adapter boundary:
/// - Capture: DXGI / GDI + DWMWA_EXTENDED_FRAME_BOUNDS (Per-Monitor DPI Awareness V2)
/// - Pin window: Win32 layered topmost tool window (WS_EX_LAYERED | WS_EX_TRANSPARENT)
/// - OCR: Windows.Media.Ocr
#[derive(Default)]
pub struct WindowsPlatform;

impl CaptureBackend for WindowsPlatform {
    fn list_window_candidates(&self) -> Result<Vec<SnapCandidate>, String> {
        Err("not_implemented".to_owned())
    }

    fn capture_region(&self, _rect: LogicalRect) -> Result<CapturedFrame, String> {
        Err("not_implemented".to_owned())
    }
}

impl PinWindowBackend for WindowsPlatform {
    fn open_pin(&self, _id: &str, _png_bytes: &[u8], _rect: LogicalRect) -> Result<(), String> {
        Err("not_implemented".to_owned())
    }

    fn apply_transform(&self, _id: &str, _transform: TransformState) -> Result<(), String> {
        Err("not_implemented".to_owned())
    }

    fn set_click_through(&self, _id: &str, _enabled: bool) -> Result<(), String> {
        Err("not_implemented".to_owned())
    }

    fn close_pin(&self, _id: &str) -> Result<(), String> {
        Err("not_implemented".to_owned())
    }
}

impl OcrProvider for WindowsPlatform {
    fn recognize(&self, _png_bytes: &[u8], _languages: &[String]) -> Result<OcrResult, String> {
        Err("not_implemented".to_owned())
    }
}
