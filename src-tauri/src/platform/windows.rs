use super::{
    CaptureBackend, CaptureOptions, ClipboardPayload, ClipboardProvider, EventSink,
    InspectorPayload, OcrProvider, OcrResult, PermissionService, PermissionState, PinWindowBackend,
    SecretStore,
};
use crate::core::{frame::*, snap::LogicalRect};
use ::windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
use std::os::windows::process::CommandExt;
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    rc::Rc,
    sync::{Arc, OnceLock, mpsc},
    thread,
};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

mod capture;
mod drag;
mod inspector;
mod overlay;
mod pin;
mod recognition;
mod recording;
mod system;

#[derive(Default)]
pub struct WindowsPlatform;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn error() -> String {
    std::io::Error::last_os_error().to_string()
}
fn cursor() -> POINT {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p);
    }
    p
}
fn down(key: u16) -> bool {
    unsafe { GetKeyState(key as i32) < 0 }
}
fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
fn contains(r: RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}
fn label(dc: HDC, mut r: RECT, s: &str) {
    unsafe {
        FillRect(dc, &r, GetStockObject(BLACK_BRUSH));
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, 0xffffff);
        DrawTextW(
            dc,
            wide(s).as_ptr(),
            -1,
            &mut r,
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
    }
}

type Handler = Rc<dyn Fn(HWND, u32, WPARAM, LPARAM) -> Option<LRESULT>>;
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    std::panic::catch_unwind(|| unsafe {
        if msg == WM_NCCREATE {
            let slot = (*(l as *const CREATESTRUCTW))
                .lpCreateParams
                .cast::<Option<Box<Handler>>>();
            let handler = (*slot).take().unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(handler) as isize);
            return 1;
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Handler;
        if !ptr.is_null() {
            if msg == WM_NCDESTROY {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            } else {
                // A nested DestroyWindow may free the userdata during this call.
                let handler = (*ptr).clone();
                if let Some(v) = handler(hwnd, msg, w, l) {
                    return v;
                }
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    })
    .unwrap_or(0)
}
fn window(ex: u32, style: u32, r: RECT, parent: HWND, handler: Handler) -> Result<HWND, String> {
    let mut slot = Some(Box::new(handler));
    let hwnd = unsafe {
        CreateWindowExW(
            ex,
            wide("SanceNative").as_ptr(),
            wide("Sance").as_ptr(),
            style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            parent,
            null_mut(),
            GetModuleHandleW(null()),
            (&mut slot as *mut Option<Box<Handler>>).cast(),
        )
    };
    if hwnd.is_null() {
        Err(error())
    } else {
        Ok(hwnd)
    }
}

type Job = Box<dyn FnOnce(HWND) + Send>;
struct Dispatcher {
    owner: usize,
    tx: mpsc::Sender<Job>,
}
thread_local! {static OWNER:Cell<HWND>=const{Cell::new(null_mut())};}
fn pump(ready: mpsc::Sender<Result<Dispatcher, String>>) {
    unsafe {
        if let Err(e) = OleInitialize(None) {
            let _ = ready.send(Err(e.to_string()));
            return;
        }
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let name = wide("SanceNative");
        let class = WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(null()),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: GetSysColorBrush(COLOR_WINDOW),
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        let (tx, rx) = mpsc::channel::<Job>();
        let result = if RegisterClassW(&class) == 0 {
            Err(error())
        } else {
            window(
                0,
                0,
                RECT::default(),
                HWND_MESSAGE,
                Rc::new(move |h, m, _, _| {
                    if m == WM_APP {
                        while let Ok(job) = rx.try_recv() {
                            job(h)
                        }
                        return Some(0);
                    }
                    None
                }),
            )
        };
        let ok = result.is_ok();
        let _ = ready.send(result.map(|h| {
            OWNER.set(h);
            Dispatcher {
                owner: h as usize,
                tx,
            }
        }));
        if ok {
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        OleUninitialize();
    }
}
fn ui<T: Send + 'static>(
    f: impl FnOnce(HWND) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    if !OWNER.get().is_null() {
        return f(OWNER.get());
    }
    static UI: OnceLock<Result<Dispatcher, String>> = OnceLock::new();
    let d = UI
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            thread::Builder::new()
                .name("sance-native".into())
                .spawn(move || pump(tx))
                .map_err(|e| e.to_string())?;
            rx.recv().map_err(|e| e.to_string())?
        })
        .as_ref()
        .map_err(Clone::clone)?;
    let (tx, rx) = mpsc::channel();
    d.tx.send(Box::new(move |h| {
        let _ = tx.send(f(h));
    }))
    .map_err(|e| e.to_string())?;
    if unsafe { PostMessageW(d.owner as HWND, WM_APP, 0, 0) } == 0 {
        return Err(error());
    }
    rx.recv().map_err(|e| e.to_string())?
}
// Keep application callbacks out of Win32 reentrant message handling.
fn emit(sink: &EventSink, event: NativeEvent) {
    static EVENTS: OnceLock<mpsc::Sender<(EventSink, NativeEvent)>> = OnceLock::new();
    let tx = EVENTS.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<(EventSink, NativeEvent)>();
        thread::spawn(move || {
            for (sink, event) in rx {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sink(event)));
            }
        });
        tx
    });
    let _ = tx.send((sink.clone(), event));
}

impl CaptureBackend for WindowsPlatform {
    fn start_capture(
        &self,
        session: u64,
        options: CaptureOptions,
        sink: EventSink,
    ) -> Result<(), String> {
        ui(move |_| overlay::start(session, options, sink))
    }
    fn cancel_capture(&self, session: u64) -> Result<(), String> {
        ui(move |_| {
            overlay::finish(session, None);
            Ok(())
        })
    }
}
impl PinWindowBackend for WindowsPlatform {
    fn open_pin(&self, spec: PinSpec, sink: EventSink) -> Result<(), String> {
        let mut spec = spec;
        if let PinContent::Image(r) = &mut spec.content {
            *r = r.apply_transform(spec.record.transform);
        }
        ui(move |_| pin::open(spec, sink))
    }
    fn patch_pin(&self, id: &str, generation: u64, patch: PinPatch) -> Result<(), String> {
        pin::with(id, generation, move |p| p.patch(patch))
    }
    fn close_pin(&self, id: &str, generation: u64) -> Result<(), String> {
        pin::with(id, generation, |p| p.close(false))
    }
}
impl PermissionService for WindowsPlatform {
    fn permissions(&self) -> PermissionState {
        PermissionState {
            screen_capture: true,
            accessibility: true,
        }
    }
    fn request_screen_capture(&self) -> Result<(), String> {
        Ok(())
    }
    fn request_accessibility(&self) -> Result<(), String> {
        Ok(())
    }
}
impl WindowsPlatform {
    pub fn new() -> Self {
        Self
    }
    pub fn commit_active_capture_as_pin(&self, session: u64) -> bool {
        ui(move |_| Ok(overlay::finish(session, Some(CaptureAction::PinAndCopy)))).unwrap_or(false)
    }
    pub fn bring_pin_to_front(&self, id: &str, generation: u64) -> Result<(), String> {
        pin::with(id, generation, |p| p.front())
    }
    pub fn set_pin_overlay(
        &self,
        _id: &str,
        _generation: u64,
        _active: bool,
        _loading: bool,
        _blocks: Option<&[crate::core::overlay_translate::OverlayBlock]>,
    ) -> Result<(), String> {
        Ok(())
    }
    pub fn update_pin_image(
        &self,
        id: &str,
        generation: u64,
        raster: &Raster,
        base_size: (f64, f64),
    ) -> Result<(), String> {
        let image = raster.clone();
        pin::with(id, generation, move |p| p.image(image, base_size))
    }
    pub fn show_inspector(&self, payload: InspectorPayload, sink: EventSink) -> Result<(), String> {
        ui(move |_| inspector::show(payload, sink))
    }
    pub fn close_inspector(&self) -> Result<(), String> {
        ui(|_| {
            inspector::close();
            Ok(())
        })
    }
    pub fn save_png_dialog(&self, default_name: &str, png_bytes: &[u8]) -> Result<bool, String> {
        let name = default_name.to_owned();
        let bytes = png_bytes.to_vec();
        ui(move |_| system::save(&name, &bytes))
    }
    pub fn save_file_dialog(
        &self,
        default_name: &str,
        ext: &str,
        src_path: &std::path::Path,
    ) -> Result<bool, String> {
        let name = default_name.to_owned();
        let ext = ext.to_owned();
        let src = src_path.to_path_buf();
        ui(move |_| system::save_file(&name, &ext, &src))
    }
    pub fn show_record_notice(&self, text: &str) {
        let text = text.to_owned();
        let _ = ui(move |_| {
            let monitor = unsafe { MonitorFromPoint(cursor(), MONITOR_DEFAULTTONEAREST) };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            unsafe {
                GetMonitorInfoW(monitor, &mut info);
            }
            let width = 360;
            let height = 34;
            let b = info.rcWork;
            let r = rect(
                (b.left + b.right - width) / 2,
                b.bottom - height - 24,
                width,
                height,
            );
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1800);
            let h = window(
                WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
                WS_POPUP,
                r,
                null_mut(),
                Rc::new(move |hwnd, msg, _, _| match msg {
                    WM_PAINT => unsafe {
                        let mut ps = PAINTSTRUCT::default();
                        let dc = BeginPaint(hwnd, &mut ps);
                        FillRect(dc, &ps.rcPaint, GetStockObject(BLACK_BRUSH));
                        SetBkMode(dc, TRANSPARENT as i32);
                        SetTextColor(dc, 0xffffff);
                        let mut area = rect(8, 0, width - 16, height);
                        DrawTextW(
                            dc,
                            wide(&text).as_ptr(),
                            -1,
                            &mut area,
                            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                        );
                        EndPaint(hwnd, &ps);
                        Some(0)
                    },
                    WM_TIMER if std::time::Instant::now() >= deadline => unsafe {
                        DestroyWindow(hwnd);
                        Some(0)
                    },
                    WM_ERASEBKGND => Some(1),
                    _ => None,
                }),
            )?;
            unsafe {
                SetTimer(h, 1, 100, None);
                ShowWindow(h, SW_SHOWNOACTIVATE);
            }
            Ok(())
        });
    }
    pub fn open_system_settings(&self, _pane: &str) -> Result<(), String> {
        Ok(())
    }
    pub fn cleanup_temp_drag_files(&self) {
        drag::cleanup()
    }
}

impl WindowsPlatform {
    pub fn copy_file_to_clipboard(&self, path: &std::path::Path) -> Result<(), String> {
        system::copy_file(path)
    }
    pub fn reveal_in_file_manager(&self, path: &std::path::Path) -> Result<(), String> {
        let mut explorer = std::process::Command::new("explorer.exe");
        if path.is_file() {
            explorer.raw_arg(format!("/select,\"{}\"", path.display()));
        } else {
            explorer.arg(path);
        }
        explorer.spawn().map(|_| ()).map_err(|e| e.to_string())
    }
}

pub fn resolve_library_root(
    data: &std::path::Path,
    local: &std::path::Path,
    persisted: Option<&std::path::Path>,
) -> Result<std::path::PathBuf, String> {
    use crate::core::storage::safe_dir;
    use std::{fs, io::Write};
    let legacy = data.join("library");
    let fallback = local.join("library");
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = exe.parent().ok_or("missing_exe_directory")?;
    let portable = dir.join("data").join("library");
    if let Some(path) = persisted.filter(|p| *p == legacy || *p == fallback || *p == portable)
        && path.exists()
        && path.ancestors().all(safe_dir)
    {
        return Ok(path.to_owned());
    }
    if legacy.try_exists().map_err(|e| e.to_string())? {
        return Ok(legacy);
    }
    let prohibited = dir.ancestors().any(|a| {
        !safe_dir(a)
            || a.file_name().is_some_and(|n| {
                matches!(
                    n.to_string_lossy().to_ascii_lowercase().as_str(),
                    "target" | "program files" | "program files (x86)"
                )
            })
    });
    if prohibited || fs::metadata(dir).map_or(true, |m| m.permissions().readonly()) {
        return Ok(fallback);
    }
    for folder in [dir.join("data"), portable.clone()] {
        if fs::create_dir_all(&folder).is_err()
            || !safe_dir(&folder)
            || fs::metadata(&folder).map_or(true, |m| m.permissions().readonly())
        {
            return Ok(fallback);
        }
    }
    let probe = portable.join(crate::core::frame::new_entry_id());
    let renamed = probe.with_extension("probe");
    let test = (|| -> std::io::Result<()> {
        let mut f = fs::File::create_new(&probe)?;
        f.write_all(b"sance")?;
        f.sync_all()?;
        drop(f);
        fs::rename(&probe, &renamed)?;
        fs::remove_file(&renamed)
    })();
    if test.is_err() {
        let _ = fs::remove_file(probe);
        let _ = fs::remove_file(renamed);
        return Ok(fallback);
    }
    Ok(portable)
}
