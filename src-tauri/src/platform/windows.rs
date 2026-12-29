use super::*;
/// Windows native adapter boundary:
/// - Capture: DXGI / GDI + DWMWA_EXTENDED_FRAME_BOUNDS (Per-Monitor DPI Awareness V2)
/// - Pin window: Win32 layered topmost tool window (WS_EX_LAYERED | WS_EX_TRANSPARENT)
/// - OCR: Windows.Media.Ocr
#[derive(Default)]
pub struct WindowsPlatform;

impl CaptureBackend for WindowsPlatform {
    fn start_capture(&self, _: u64, _: bool, _: EventSink) -> Result<(), String> {
        Err("not_implemented".into())
    }
    fn cancel_capture(&self, _: u64) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl PinWindowBackend for WindowsPlatform {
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
impl OcrProvider for WindowsPlatform {
    fn recognize(&self, _: &Raster, _: &[String]) -> Result<OcrResult, String> {
        Err("not_implemented".into())
    }
}
impl ClipboardProvider for WindowsPlatform {
    fn read_clipboard(&self) -> Result<Option<ClipboardPayload>, String> {
        Err("not_implemented".into())
    }
    fn write_clipboard(&self, _: &ClipboardPayload) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl SecretStore for WindowsPlatform {
    fn read_secret(&self, _: &str) -> Result<Option<String>, String> {
        Err("not_implemented".into())
    }
    fn write_secret(&self, _: &str, _: Option<&str>) -> Result<(), String> {
        Err("not_implemented".into())
    }
}
impl PermissionService for WindowsPlatform {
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
