use super::{CaptureBackend, CapturedFrame, OcrProvider, OcrResult, PinWindowBackend};
use crate::core::history::TransformState;
use crate::core::snap::{LogicalRect, SnapCandidate};

/// macOS native adapter boundary:
/// - Capture: ScreenCaptureKit / CGWindowListCopyWindowInfo
/// - Pin window: NSPanel (borderless, nonactivatingPanel, floating, canJoinAllSpaces)
/// - OCR & QR: Vision VNRecognizeTextRequest / VNDetectBarcodesRequest
#[derive(Default)]
pub struct MacosPlatform;

impl CaptureBackend for MacosPlatform {
    fn list_window_candidates(&self) -> Result<Vec<SnapCandidate>, String> {
        Err("not_implemented".to_owned())
    }

    fn capture_region(&self, _rect: LogicalRect) -> Result<CapturedFrame, String> {
        Err("not_implemented".to_owned())
    }
}

impl PinWindowBackend for MacosPlatform {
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

impl OcrProvider for MacosPlatform {
    fn recognize(&self, _png_bytes: &[u8], _languages: &[String]) -> Result<OcrResult, String> {
        Err("not_implemented".to_owned())
    }
}
