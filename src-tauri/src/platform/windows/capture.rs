use super::*;
use crate::core::snap::{SnapCandidate, SnapLevel};
use ::windows::Win32::{
    System::{Com::*, WinRT::*},
    UI::Accessibility::*,
};
use std::time::{Duration, Instant};
use windows_sys::Win32::{Graphics::Dwm::*, System::Threading::*};

pub(super) struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    len: usize,
}
impl Surface {
    pub fn new(w: i32, h: i32) -> Result<Self, String> {
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 64 * 1024 * 1024 {
            return Err("surface_size".into());
        }
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err(error());
            }
            let mut surface = Self {
                dc,
                bitmap: null_mut(),
                old: null_mut(),
                bits: null_mut(),
                len: w as usize * h as usize * 4,
            };
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            surface.bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if surface.bitmap.is_null() || bits.is_null() {
                return Err(error());
            }
            surface.bits = bits.cast();
            surface.old = SelectObject(dc, surface.bitmap);
            if surface.old.is_null() {
                return Err(error());
            }
            Ok(surface)
        }
    }
    pub fn bytes(&mut self) -> &mut [u8] {
        unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, self.len)
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            DeleteDC(self.dc);
        }
    }
}

pub(super) fn blit(dc: HDC, r: &Raster, w: i32, h: i32) {
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: r.width as i32,
            biHeight: -(r.height as i32),
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        SetStretchBltMode(dc, COLORONCOLOR);
        StretchDIBits(
            dc,
            0,
            0,
            w,
            h,
            0,
            0,
            r.width as i32,
            r.height as i32,
            r.bgra.as_ptr().cast(),
            &info,
            DIB_RGB_COLORS,
            SRCCOPY,
        );
    }
}
struct Screen(HDC);
impl Drop for Screen {
    fn drop(&mut self) {
        unsafe {
            ReleaseDC(null_mut(), self.0);
        }
    }
}
fn bounds(r: RECT) -> LogicalRect {
    LogicalRect {
        x: r.left.into(),
        y: r.top.into(),
        width: (r.right - r.left).into(),
        height: (r.bottom - r.top).into(),
    }
}
unsafe extern "system" fn monitor(m: HMONITOR, _: HDC, r: *mut RECT, l: LPARAM) -> i32 {
    std::panic::catch_unwind(|| unsafe {
        let (mut x, mut y) = (96, 96);
        GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
        (*(l as *mut Vec<(RECT, f64)>)).push((*r, x.max(96) as f64 / 96.));
        1
    })
    .unwrap_or(0)
}
fn app(pid: u32) -> Option<String> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, 0, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
        std::path::Path::new(&String::from_utf16_lossy(&buf[..len as usize]))
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
    }
}
#[derive(Default)]
struct Windows {
    items: Vec<SnapCandidate>,
    handles: Vec<usize>,
}
fn helper_window(class: &str, ex: u32, style: u32, own: bool) -> bool {
    matches!(
        class,
        "Progman"
            | "WorkerW"
            | "Shell_TrayWnd"
            | "Shell_SecondaryTrayWnd"
            | "tooltips_class32"
            | "#32768"
    ) || (!own && ex & WS_EX_TRANSPARENT != 0 && ex & (WS_EX_LAYERED | WS_EX_NOACTIVATE) != 0)
        || (own
            && class == "SanceNative"
            && ex & WS_EX_TOOLWINDOW != 0
            && ex & WS_EX_LAYERED == 0
            && style & WS_CAPTION == 0)
}

unsafe extern "system" fn candidate(h: HWND, l: LPARAM) -> i32 {
    std::panic::catch_unwind(|| unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(h, &mut pid);
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || h == GetShellWindow() {
            return 1;
        }
        let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
        let mut class = [0u16; 256];
        let len = GetClassNameW(h, class.as_mut_ptr(), class.len() as i32);
        if helper_window(
            &String::from_utf16_lossy(&class[..len as usize]),
            ex,
            GetWindowLongW(h, GWL_STYLE) as u32,
            pid == GetCurrentProcessId(),
        ) {
            return 1;
        }
        let (mut alpha, mut flags) = (255, 0);
        if ex & WS_EX_LAYERED != 0
            && GetLayeredWindowAttributes(h, null_mut(), &mut alpha, &mut flags) != 0
            && flags & LWA_ALPHA != 0
            && alpha <= 2
        {
            return 1;
        }
        let mut cloaked = 0u32;
        DwmGetWindowAttribute(
            h,
            DWMWA_CLOAKED as u32,
            (&mut cloaked as *mut u32).cast(),
            4,
        );
        if cloaked != 0 {
            return 1;
        }
        let mut r = RECT::default();
        if DwmGetWindowAttribute(
            h,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        ) < 0
        {
            GetWindowRect(h, &mut r);
        }
        if r.right - r.left >= 4 && r.bottom - r.top >= 4 {
            let list = &mut *(l as *mut Windows);
            list.items.push(SnapCandidate {
                level: SnapLevel::Window,
                rect: bounds(r),
                source_app: app(pid),
            });
            list.handles.push(h as usize);
        }
        1
    })
    .unwrap_or(0)
}

#[test]
fn shell_and_transparent_helpers_are_not_pins() {
    assert!(helper_window("WorkerW", 0, 0, false));
    assert!(helper_window("Shell_TrayWnd", WS_EX_TOPMOST, 0, false));
    let pin = WS_EX_TRANSPARENT | WS_EX_LAYERED | WS_EX_TOOLWINDOW;
    assert!(helper_window("helper", pin, WS_POPUP, false));
    assert!(!helper_window("SanceNative", pin, WS_POPUP, true));
    assert!(!helper_window("Tauri", 0, 0, true));
    assert!(helper_window(
        "SanceNative",
        WS_EX_TOOLWINDOW,
        WS_POPUP,
        true
    ));
    assert!(!helper_window(
        "SanceNative",
        WS_EX_TOOLWINDOW,
        WS_CAPTION,
        true
    ));
}
pub(super) struct Desktop {
    pub frozen: Arc<FrozenDesktop>,
    pub scales: Vec<f64>,
    pub handles: Vec<usize>,
}
pub(super) fn freeze(session: u64) -> Result<Desktop, String> {
    let mut monitors: Vec<(RECT, f64)> = Vec::new();
    let mut windows = Windows::default();
    let mut frames = vec![];
    let mut scales = vec![];
    unsafe {
        if EnumDisplayMonitors(
            null_mut(),
            null(),
            Some(monitor),
            &mut monitors as *mut _ as isize,
        ) == 0
            || monitors.is_empty()
        {
            return Err("no_displays".into());
        }
        EnumWindows(Some(candidate), &mut windows as *mut _ as isize);
        let screen = Screen(GetDC(null_mut()));
        if screen.0.is_null() {
            return Err(error());
        }
        // Per-monitor DIBs avoid allocating empty space in sparse desktops.
        // Geometry and sampling both stay in PMv2 physical desktop pixels.
        for (r, dpi) in monitors {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            let mut dib = Surface::new(w, h)?;
            if BitBlt(
                dib.dc,
                0,
                0,
                w,
                h,
                screen.0,
                r.left,
                r.top,
                SRCCOPY | CAPTUREBLT,
            ) == 0
            {
                return Err(error());
            }
            let bytes = dib.bytes();
            for a in bytes.iter_mut().skip(3).step_by(4) {
                *a = 255
            }
            let raster = Raster {
                width: w as u32,
                height: h as u32,
                stride: w as usize * 4,
                bgra: Arc::from(&*bytes),
            };
            frames.push(FrozenFrame {
                display_id: format!("{}:{}", r.left, r.top),
                bounds: bounds(r),
                raster,
                scale_x: 1.,
                scale_y: 1.,
            });
            scales.push(dpi);
        }
    }
    Ok(Desktop {
        frozen: Arc::new(FrozenDesktop {
            session,
            frames,
            candidates: windows.items,
        }),
        scales,
        handles: windows.handles,
    })
}

fn controls(
    handle: usize,
    p: POINT,
    deadline: Instant,
) -> ::windows::core::Result<Vec<LogicalRect>> {
    unsafe {
        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
        let walker = automation.ControlViewWalker()?;
        let mut node =
            automation.ElementFromHandle(::windows::Win32::Foundation::HWND(handle as HWND))?;
        let mut result = vec![];
        'depth: for _ in 0..10 {
            let mut child = walker.GetFirstChildElement(&node);
            for _ in 0..64 {
                if Instant::now() > deadline {
                    return Ok(vec![]);
                }
                let Ok(item) = child else { break 'depth };
                if let Ok(b) = item.CurrentBoundingRectangle() {
                    let r = RECT {
                        left: b.left,
                        top: b.top,
                        right: b.right,
                        bottom: b.bottom,
                    };
                    if contains(r, p) {
                        if let Ok(kind) = item.CurrentControlType()
                            && [
                                UIA_ButtonControlTypeId,
                                UIA_CheckBoxControlTypeId,
                                UIA_ComboBoxControlTypeId,
                                UIA_EditControlTypeId,
                                UIA_HyperlinkControlTypeId,
                                UIA_RadioButtonControlTypeId,
                                UIA_SliderControlTypeId,
                            ]
                            .contains(&kind)
                        {
                            result.push(bounds(r));
                        }
                        node = item;
                        continue 'depth;
                    }
                }
                child = walker.GetNextSiblingElement(&item);
            }
            break;
        }
        result.reverse();
        Ok(result)
    }
}
pub(super) struct Query {
    pub handle: usize,
    pub point: POINT,
    pub time: Instant,
    pub reply: mpsc::Sender<Vec<LogicalRect>>,
}
// A single bounded worker also limits outstanding calls to hung providers.
pub(super) fn query(q: Query) {
    static WORKER: OnceLock<mpsc::SyncSender<Query>> = OnceLock::new();
    let _ = WORKER
        .get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<Query>(1);
            thread::spawn(move || unsafe {
                if RoInitialize(RO_INIT_MULTITHREADED).is_err() {
                    return;
                }
                for q in rx {
                    let deadline = q.time + Duration::from_millis(180);
                    if Instant::now() < deadline {
                        let result = controls(q.handle, q.point, deadline).unwrap_or_default();
                        if Instant::now() < deadline {
                            let _ = q.reply.send(result);
                        }
                    }
                }
                RoUninitialize();
            });
            tx
        })
        .try_send(q);
}
