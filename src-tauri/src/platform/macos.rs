use super::*;
/// macOS native adapter boundary:
/// - Capture: ScreenCaptureKit / CGWindowListCopyWindowInfo
/// - Pin window: NSPanel (borderless, nonactivatingPanel, floating, canJoinAllSpaces)
/// - OCR & QR: Vision VNRecognizeTextRequest / VNDetectBarcodesRequest
#[derive(Default)]
pub struct MacosPlatform;

impl CaptureBackend for MacosPlatform {
    fn start_capture(&self, _: u64, _: bool, _: EventSink) -> Result<(), String> {
        Err("not_implemented".into())
    }
    fn cancel_capture(&self, _: u64) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl PinWindowBackend for MacosPlatform {
    fn open_pin(&self, _: PinSpec, _: EventSink) -> Result<(), String> {
        Err("not_implemented".into())
    }
    fn patch_pin(&self, _: &str, _: u64, _: PinPatch) -> Result<(), String> {
        Err("not_implemented".into())
    }
    fn close_pin(&self, _: &str, _: u64) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl OcrProvider for MacosPlatform {
    fn recognize(&self, _: &Raster, _: &[String]) -> Result<OcrResult, String> {
        Err("not_implemented".into())
    }
}
impl ClipboardProvider for MacosPlatform {
    fn read_clipboard(&self) -> Result<Option<ClipboardPayload>, String> {
        Err("not_implemented".into())
    }
    fn write_clipboard(&self, _: &ClipboardPayload) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl SecretStore for MacosPlatform {
    fn read_secret(&self, _: &str) -> Result<Option<String>, String> {
        Err("not_implemented".into())
    }
    fn write_secret(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl PermissionService for MacosPlatform {
    fn permissions(&self) -> PermissionState {
        PermissionState::default()
    }
    fn request_screen_capture(&self) -> Result<(), String> {
        Err("not_implemented".into())
    }
    fn request_accessibility(&self) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
