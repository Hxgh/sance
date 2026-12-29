use super::super::{
    RecordingBackend, RecordingCompleted, RecordingEvent, RecordingEventSink, RecordingRequest,
};
use super::*;
use crate::core::recording::RecordingFormat;
use ::windows::Win32::{
    Media::MediaFoundation::*,
    System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize},
};
use std::{
    ffi::c_void,
    fs::File,
    io::{BufWriter, Write},
    os::windows::ffi::OsStrExt,
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_core::{HRESULT, Interface};
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};

thread_local! { pub(super) static ENGLISH:Cell<bool> = const { Cell::new(false) }; }
enum Command {
    Pause,
    Resume,
    Stop,
    Cancel,
}
static ACTIVE: Mutex<Option<(u64, mpsc::Sender<Command>)>> = Mutex::new(None);

fn send(id: u64, cmd: Command) -> Result<(), String> {
    let state = ACTIVE.lock().unwrap();
    let (_, tx) = state
        .as_ref()
        .filter(|(s, _)| *s == id)
        .ok_or("recording_inactive")?;
    tx.send(cmd).map_err(|_| "recording_inactive".into())
}
impl RecordingBackend for WindowsPlatform {
    fn start_recording(
        &self,
        mut req: RecordingRequest,
        sink: RecordingEventSink,
    ) -> Result<(), String> {
        let mut state = ACTIVE.lock().unwrap();
        if state.is_some() {
            return Err("recording_busy".into());
        }
        req.prefs.normalize(false);
        let id = req.session;
        let (tx, rx) = mpsc::channel();
        thread::Builder::new()
            .name("sance-recording".into())
            .spawn(move || {
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(&req, &sink, rx)))
                        .unwrap_or_else(|_| Err("recording_failed".into()));
                ACTIVE.lock().unwrap().take();
                let event = result.unwrap_or_else(RecordingEvent::Failed);
                match &event {
                    RecordingEvent::Failed(_) => WindowsPlatform.show_record_notice("录制失败"),
                    RecordingEvent::Completed(_) => {
                        WindowsPlatform.show_record_notice("录制已完成")
                    }
                    _ => {}
                }
                sink(event);
            })
            .map_err(|e| e.to_string())?;
        *state = Some((id, tx));
        Ok(())
    }
    fn pause_recording(&self, id: u64) -> Result<(), String> {
        send(id, Command::Pause)
    }
    fn resume_recording(&self, id: u64) -> Result<(), String> {
        send(id, Command::Resume)
    }
    fn stop_recording(&self, id: u64) -> Result<(), String> {
        send(id, Command::Stop)
    }
    fn cancel_recording(&self, id: u64) -> Result<(), String> {
        send(id, Command::Cancel)
    }
    fn supports_60fps(&self) -> bool {
        false
    }
}

fn dimensions(w: u32, h: u32, format: RecordingFormat, limit: u32) -> (u32, u32) {
    let scale = |n: u32| {
        let n = (n as f64 * limit as f64 / w.max(h).max(limit) as f64).round() as u32;
        match format {
            RecordingFormat::Mp4 => n.max(2) & !1,
            RecordingFormat::Gif => n.max(1),
        }
    };
    (scale(w), scale(h))
}

fn adaptive_bitrate(width: u32, height: u32, fps: u64) -> u32 {
    (u64::from(width) * u64::from(height) * fps / 8).clamp(256_000, 12_000_000) as u32
}

// BT.601 limited range. Each interleaved UV pair covers a 2x2 luma block.
fn nv12(src: &[u8], width: usize, out: &mut [u8]) {
    let (y, uv) = out.split_at_mut(src.len() / 4);
    for ((rows, luma), chroma) in src
        .chunks_exact(width * 8)
        .zip(y.chunks_exact_mut(width * 2))
        .zip(uv.chunks_exact_mut(width))
    {
        let (top, bottom) = rows.split_at(width * 4);
        let (yt, yb) = luma.split_at_mut(width);
        for ((((a, b), c), d), pair) in top
            .as_chunks::<8>()
            .0
            .iter()
            .zip(bottom.as_chunks::<8>().0)
            .zip(yt.as_chunks_mut::<2>().0)
            .zip(yb.as_chunks_mut::<2>().0)
            .zip(chroma.as_chunks_mut::<2>().0)
        {
            let (mut r, mut g, mut bsum) = (0, 0, 0);
            for (line, dest) in [(a, c), (b, d)] {
                for (pixel, value) in line.as_chunks::<4>().0.iter().zip(dest) {
                    let [bb, gg, rr, _] = pixel.map(i32::from);
                    *value = (((66 * rr + 129 * gg + 25 * bb + 128) >> 8) + 16) as u8;
                    r += rr;
                    g += gg;
                    bsum += bb;
                }
            }
            pair[0] = (((-38 * r - 74 * g + 112 * bsum + 512) >> 10) + 128) as u8;
            pair[1] = (((112 * r - 94 * g - 18 * bsum + 512) >> 10) + 128) as u8;
        }
    }
}

fn sample_timing(tick: u64, fps: u64) -> (i64, i64) {
    const SECOND: u64 = 10_000_000;
    ((tick * SECOND / fps) as i64, (SECOND / fps) as i64)
}

struct Module(HMODULE);
impl Module {
    fn load(name: &str) -> Result<Self, String> {
        let h = unsafe {
            LoadLibraryExW(
                wide(name).as_ptr(),
                null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if h.is_null() {
            Err(UNAVAILABLE.into())
        } else {
            Ok(Self(h))
        }
    }
}
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}
const UNAVAILABLE: &str = "media_foundation_unavailable";
type Raw = *mut c_void;
type Create = unsafe extern "system" fn(*mut Raw) -> HRESULT;
type Allocator = unsafe extern "system" fn(*const windows_core::GUID, *mut Raw) -> HRESULT;
type Buffer = unsafe extern "system" fn(u32, *mut Raw) -> HRESULT;
type Shutdown = unsafe extern "system" fn() -> HRESULT;
type Startup = unsafe extern "system" fn(u32, u32) -> HRESULT;
type Attributes = unsafe extern "system" fn(*mut Raw, u32) -> HRESULT;
type Writer = unsafe extern "system" fn(*const u16, Raw, Raw, *mut Raw) -> HRESULT;

// Resolve all MF entry points lazily: importing even MFStartup would prevent
// the executable from loading on N/KN editions without the Media Feature Pack.
macro_rules! export {
    ($module:ident,$name:literal,$ty:ty) => {{
        let addr = GetProcAddress($module.0, concat!($name, "\0").as_ptr()).ok_or(UNAVAILABLE)?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(addr)
    }};
}
struct Foundation {
    shutdown: Shutdown,
    sample: Create,
    buffer: Buffer,
    allocator: Allocator,
    media_type: Create,
    attributes: Attributes,
    writer: Writer,
    _rw: Module,
    _plat: Module,
}
impl Drop for Foundation {
    fn drop(&mut self) {
        unsafe {
            let _ = (self.shutdown)();
        }
    }
}
impl Foundation {
    fn start() -> Result<Self, String> {
        let plat = Module::load("mfplat.dll")?;
        let rw = Module::load("mfreadwrite.dll")?;
        unsafe {
            let startup = export!(plat, "MFStartup", Startup);
            let shutdown = export!(plat, "MFShutdown", Shutdown);
            let sample = export!(plat, "MFCreateSample", Create);
            let buffer = export!(plat, "MFCreateMemoryBuffer", Buffer);
            let media_type = export!(plat, "MFCreateMediaType", Create);
            let attributes = export!(plat, "MFCreateAttributes", Attributes);
            let writer = export!(rw, "MFCreateSinkWriterFromURL", Writer);
            startup(MF_VERSION, MFSTARTUP_FULL)
                .ok()
                .map_err(|_| UNAVAILABLE)?;
            Ok(Self {
                shutdown,
                sample,
                buffer,
                allocator: export!(plat, "MFCreateVideoSampleAllocatorEx", Allocator),
                media_type,
                attributes,
                writer,
                _rw: rw,
                _plat: plat,
            })
        }
    }
}

struct Mp4 {
    // Drop the COM writer before shutdown and DLL release.
    writer: IMFSinkWriter,
    stream: u32,
    fps: u64,
    pool: Option<IMFVideoSampleAllocator>,
    mf: Foundation,
}
impl Mp4 {
    fn open(mf: Foundation, path: &Path, w: u32, h: u32, fps: u64) -> windows_core::Result<Self> {
        unsafe {
            let mut raw = null_mut();
            (mf.attributes)(&mut raw, 1).ok()?;
            let attrs = IMFAttributes::from_raw(raw);
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            let url: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
            (mf.writer)(url.as_ptr(), null_mut(), attrs.as_raw(), &mut raw).ok()?;
            let writer = IMFSinkWriter::from_raw(raw);
            let media = |subtype: &windows_core::GUID| -> windows_core::Result<IMFMediaType> {
                let mut raw = null_mut();
                (mf.media_type)(&mut raw).ok()?;
                let t = IMFMediaType::from_raw(raw);
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT64(&MF_MT_FRAME_SIZE, (u64::from(w) << 32) | u64::from(h))?;
                t.SetUINT64(&MF_MT_FRAME_RATE, (fps << 32) | 1)?;
                t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1 << 32) | 1)?;
                t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
                Ok(t)
            };
            let output = media(&MFVideoFormat_H264)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, adaptive_bitrate(w, h, fps))?;
            let stream = writer.AddStream(&output)?;
            let input = media(&MFVideoFormat_NV12)?;
            input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w)?;
            writer.SetInputMediaType(stream, &input, None)?;
            writer.BeginWriting()?;
            // The sink may retain samples asynchronously. Only reuse buffers it has released.
            let pool = (mf.allocator)(&IMFVideoSampleAllocator::IID, &mut raw)
                .ok()
                .ok()
                .and_then(|_| {
                    let pool = IMFVideoSampleAllocator::from_raw(raw);
                    pool.InitializeSampleAllocator(4, &input).ok().map(|_| pool)
                });
            Ok(Self {
                writer,
                stream,
                fps,
                pool,
                mf,
            })
        }
    }
    fn write(&self, data: &[u8], width: usize, tick: u64) -> windows_core::Result<()> {
        unsafe {
            let size = data.len() / 4 * 3 / 2;
            let mut raw = null_mut();
            let sample =
                if let Some(sample) = self.pool.as_ref().and_then(|p| p.AllocateSample().ok()) {
                    sample
                } else {
                    // Fallback for unsupported layouts or a backlog larger than the pool.
                    (self.mf.buffer)(size as u32, &mut raw).ok()?;
                    let buffer = IMFMediaBuffer::from_raw(raw);
                    (self.mf.sample)(&mut raw).ok()?;
                    let sample = IMFSample::from_raw(raw);
                    sample.AddBuffer(&buffer)?;
                    sample
                };
            let buffer = sample.GetBufferByIndex(0)?;
            let mut bytes = null_mut();
            let mut capacity = 0;
            buffer.Lock(&mut bytes, Some(&mut capacity), None)?;
            if (capacity as usize) < size {
                buffer.Unlock()?;
                return Err(windows_core::Error::from_hresult(windows_core::HRESULT(
                    0x8007007Au32 as i32,
                )));
            }
            nv12(data, width, std::slice::from_raw_parts_mut(bytes, size));
            buffer.Unlock()?;
            buffer.SetCurrentLength(size as u32)?;
            let (time, duration) = sample_timing(tick, self.fps);
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(duration)?;
            self.writer.WriteSample(self.stream, &sample)
        }
    }
}

fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}
enum Encoder {
    Mp4(Mp4),
    Gif(gif::Encoder<BufWriter<File>>, Vec<u8>),
}
impl Encoder {
    fn open(req: &RecordingRequest, w: u32, h: u32) -> Result<Self, String> {
        match req.prefs.format {
            RecordingFormat::Mp4 => Mp4::open(
                Foundation::start()?,
                &req.staged_path,
                w,
                h,
                u64::from(req.prefs.fps),
            )
            .map(Self::Mp4)
            .map_err(message),
            RecordingFormat::Gif => {
                // Stable 6x6x6 colour cube plus 40 greys avoids per-frame palette training.
                let mut palette = Vec::with_capacity(768);
                for i in 0..216 {
                    palette.extend([i / 36 * 51, i / 6 % 6 * 51, i % 6 * 51]);
                }
                for i in 0..40 {
                    palette.extend([(i * 255 / 39) as u8; 3]);
                }
                let file = BufWriter::new(File::create_new(&req.staged_path).map_err(message)?);
                let mut gif =
                    gif::Encoder::new(file, w as u16, h as u16, &palette).map_err(message)?;
                gif.set_repeat(gif::Repeat::Infinite).map_err(message)?;
                Ok(Self::Gif(gif, Vec::with_capacity(w as usize * h as usize)))
            }
        }
    }
    fn write(&mut self, data: &[u8], w: u32, tick: u64, delay_cs: u16) -> Result<(), String> {
        match self {
            Self::Mp4(mp4) => mp4.write(data, w as usize, tick).map_err(message),
            Self::Gif(gif, indices) => {
                let level = |v: u8| ((v as u16 + 25) / 51) as u8;
                indices.clear();
                indices.extend(data.chunks_exact(4).map(|p| {
                    if p[0] == p[1] && p[1] == p[2] {
                        216 + ((p[0] as u16 * 39 + 127) / 255) as u8
                    } else {
                        level(p[2]) * 36 + level(p[1]) * 6 + level(p[0])
                    }
                }));
                let frame = gif::Frame {
                    width: w as u16,
                    height: (indices.len() / w as usize) as u16,
                    delay: delay_cs,
                    buffer: indices.as_slice().into(),
                    ..Default::default()
                };
                gif.write_frame(&frame).map_err(message)
            }
        }
    }
    fn finish(self) -> Result<(), String> {
        match self {
            Self::Mp4(mp4) => unsafe { mp4.writer.Finalize().map_err(message) },
            Self::Gif(gif, _) => gif.into_inner().map_err(message)?.flush().map_err(message),
        }
    }
}

fn capture_frame(surface: &mut capture::Surface, r: RECT, show_cursor: bool) -> Result<(), String> {
    unsafe {
        let screen = GetDC(null_mut());
        if screen.is_null() {
            return Err(error());
        }
        let ok = BitBlt(
            surface.dc,
            0,
            0,
            r.right - r.left,
            r.bottom - r.top,
            screen,
            r.left,
            r.top,
            SRCCOPY | CAPTUREBLT,
        );
        ReleaseDC(null_mut(), screen);
        if ok == 0 {
            return Err("recording_capture_failed".into());
        }
        let mut cursor = CURSORINFO {
            cbSize: size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        let mut icon = ICONINFO::default();
        if show_cursor
            && GetCursorInfo(&mut cursor) != 0
            && cursor.flags == CURSOR_SHOWING
            && GetIconInfo(cursor.hCursor, &mut icon) != 0
        {
            DrawIconEx(
                surface.dc,
                cursor.ptScreenPos.x - r.left - icon.xHotspot as i32,
                cursor.ptScreenPos.y - r.top - icon.yHotspot as i32,
                cursor.hCursor,
                0,
                0,
                0,
                null_mut(),
                DI_NORMAL,
            );
            for bitmap in [icon.hbmMask, icon.hbmColor] {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
            }
        }
    }
    Ok(())
}

const BAR: i32 = 320;
fn placement(r: RECT, b: RECT) -> RECT {
    let x = (r.right - BAR).clamp(b.left, (b.right - BAR).max(b.left));
    let y = r.top.clamp(b.top, (b.bottom - 32).max(b.top));
    if r.bottom + 38 <= b.bottom {
        rect(x, r.bottom + 6, BAR, 32)
    } else if r.top - 38 >= b.top {
        rect(x, r.top - 38, BAR, 32)
    } else if r.right + 6 + BAR <= b.right {
        rect(r.right + 6, y, BAR, 32)
    } else if r.left - 6 - BAR >= b.left {
        rect(r.left - 6 - BAR, y, BAR, 32)
    } else {
        rect(x, b.bottom - 38, BAR, 32)
    }
}

#[derive(Default)]
struct Status {
    seconds: u64,
    paused: bool,
}
struct Controls {
    border: usize,
    bar: usize,
    status: Arc<Mutex<Status>>,
}
impl Drop for Controls {
    fn drop(&mut self) {
        let (border, bar) = (self.border, self.bar);
        let _ = ui(move |_| unsafe {
            if bar != 0 {
                DestroyWindow(bar as HWND);
            }
            DestroyWindow(border as HWND);
            Ok(())
        });
    }
}
impl Controls {
    fn open(id: u64, r: RECT, b: RECT) -> Result<Self, String> {
        ui(move |_| unsafe {
            let ex = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            let (w, h) = (r.right - r.left + 4, r.bottom - r.top + 4);
            let border = window(
                ex | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                WS_POPUP,
                rect(r.left - 2, r.top - 2, w, h),
                null_mut(),
                Rc::new(|hwnd, m, _, _| {
                    if m == WM_CLOSE {
                        return Some(0);
                    }
                    if m != WM_PAINT {
                        return None;
                    }
                    let mut ps = PAINTSTRUCT::default();
                    let dc = BeginPaint(hwnd, &mut ps);
                    SetDCBrushColor(dc, 0x3838ef);
                    FillRect(dc, &ps.rcPaint, GetStockObject(DC_BRUSH));
                    EndPaint(hwnd, &ps);
                    Some(0)
                }),
            )?;
            let mut controls = Self {
                border: border as usize,
                bar: 0,
                status: Arc::default(),
            };
            let outer = CreateRectRgn(0, 0, w, h);
            let inner = CreateRectRgn(2, 2, w - 2, h - 2);
            let ok = !outer.is_null()
                && !inner.is_null()
                && CombineRgn(outer, outer, inner, RGN_DIFF) != 0;
            if !inner.is_null() {
                DeleteObject(inner);
            }
            if !ok || SetWindowRgn(border, outer, 0) == 0 {
                if !outer.is_null() {
                    DeleteObject(outer);
                }
                return Err("recording_border".into());
            }
            if SetLayeredWindowAttributes(border, 0, 255, LWA_ALPHA) == 0 {
                return Err(error());
            }
            let status = controls.status.clone();
            let confirm = Cell::new(None::<Instant>);
            let en = ENGLISH.get();
            let bar = window(
                ex,
                WS_POPUP,
                placement(r, b),
                null_mut(),
                Rc::new(move |hwnd, m, _, l| {
                    let armed = confirm
                        .get()
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                    match m {
                        WM_CLOSE | WM_ERASEBKGND => return Some(1),
                        WM_TIMER => {
                            if !armed && confirm.take().is_some() {
                                InvalidateRect(hwnd, null(), 0);
                            }
                        }
                        WM_PAINT => {
                            let mut ps = PAINTSTRUCT::default();
                            let dc = BeginPaint(hwnd, &mut ps);
                            let state = status.lock().unwrap();
                            let secs = state.seconds;
                            let timer = format!("{:02}:{:02}", secs / 60, secs % 60);
                            let pause = match (en, state.paused) {
                                (true, true) => "Resume",
                                (true, false) => "Pause",
                                (false, true) => "继续",
                                (false, false) => "暂停",
                            };
                            let stop = if en { "Stop" } else { "停止" };
                            let cancel = match (en, armed) {
                                (true, true) => "Discard?",
                                (true, false) => "Cancel",
                                (false, true) => "确认取消",
                                (false, false) => "取消",
                            };
                            for (i, text) in [timer.as_str(), pause, stop, cancel]
                                .into_iter()
                                .enumerate()
                            {
                                label(dc, rect(i as i32 * 80, 0, 80, 32), text);
                            }
                            EndPaint(hwnd, &ps);
                        }
                        WM_LBUTTONDOWN => {
                            let action = match (l & 0xffff) / 80 {
                                1 if status.lock().unwrap().paused => Command::Resume,
                                1 => Command::Pause,
                                2 => Command::Stop,
                                3 if armed => Command::Cancel,
                                3 => {
                                    confirm.set(Some(Instant::now()));
                                    InvalidateRect(hwnd, null(), 0);
                                    return Some(0);
                                }
                                _ => return Some(0),
                            };
                            confirm.set(None);
                            let _ = send(id, action);
                            InvalidateRect(hwnd, null(), 0);
                        }
                        _ => return None,
                    }
                    Some(0)
                }),
            )?;
            controls.bar = bar as usize;
            SetTimer(bar, 1, 250, None);
            for hwnd in [border, bar] {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            Ok(controls)
        })
    }
    fn update(&self, seconds: u64, paused: bool) {
        let mut status = self.status.lock().unwrap();
        if status.seconds != seconds || status.paused != paused {
            *status = Status { seconds, paused };
            drop(status);
            unsafe {
                InvalidateRect(self.bar as HWND, null(), 0);
            }
        }
    }
}

struct Com;
impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}
fn run(
    req: &RecordingRequest,
    sink: &RecordingEventSink,
    rx: mpsc::Receiver<Command>,
) -> Result<RecordingEvent, String> {
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(message)?;
    }
    let _com = Com;
    let a = req.rect;
    let r = rect(a.x as i32, a.y as i32, a.width as i32, a.height as i32);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(MonitorFromRect(&r, MONITOR_DEFAULTTONULL), &mut info) == 0 {
            return Err("recording_display".into());
        }
    }
    let monitor = info.rcMonitor;
    let work = info.rcWork;
    let (sw, sh) = (r.right - r.left, r.bottom - r.top);
    if sw < 16
        || sh < 16
        || r.left < monitor.left
        || r.top < monitor.top
        || r.right > monitor.right
        || r.bottom > monitor.bottom
        || req
            .display_id
            .as_ref()
            .is_some_and(|id| *id != format!("{}:{}", monitor.left, monitor.top))
    {
        return Err("recording_region".into());
    }
    let (w, h) = dimensions(sw as u32, sh as u32, req.prefs.format, req.prefs.max_side());
    let mut surface = capture::Surface::new(sw, sh)?;
    let mut scaled = if (sw, sh) != (w as i32, h as i32) {
        Some(capture::Surface::new(w as i32, h as i32)?)
    } else {
        None
    };
    let mut encoder = Encoder::open(req, w, h)?;
    let controls = Controls::open(req.session, r, work)?;
    let (seconds, bytes, _) = req.prefs.format.limits();
    let fps = req.prefs.fps as u64;
    let limit = Duration::from_secs(seconds);
    let mut start = Instant::now();
    let mut paused = None;
    let mut next = Duration::ZERO;
    let mut thumb = None;
    let duration = loop {
        let now = Instant::now();
        let elapsed = paused.unwrap_or(now) - start;
        controls.update(elapsed.as_secs(), paused.is_some());
        if elapsed >= limit {
            break limit;
        }
        let command = if paused.is_some() {
            Some(rx.recv().map_err(message)?)
        } else {
            match rx.recv_timeout(next.saturating_sub(elapsed)) {
                Ok(cmd) => Some(cmd),
                Err(mpsc::RecvTimeoutError::Timeout) if elapsed < next => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => None,
                Err(_) => return Ok(RecordingEvent::Cancelled),
            }
        };
        if let Some(cmd) = command {
            match cmd {
                Command::Cancel => return Ok(RecordingEvent::Cancelled),
                Command::Stop if thumb.is_none() => return Ok(RecordingEvent::Cancelled),
                Command::Stop => break paused.unwrap_or_else(Instant::now) - start,
                Command::Pause if paused.is_none() && thumb.is_some() => {
                    paused = Some(Instant::now());
                    sink(RecordingEvent::Paused)
                }
                Command::Resume if paused.is_some() => {
                    start += paused.take().unwrap().elapsed();
                    sink(RecordingEvent::Resumed)
                }
                _ => {}
            }
            continue;
        }
        let tick = (elapsed.as_nanos() * fps as u128 / 1_000_000_000) as u64;
        // Use absolute centiseconds so missed ticks don't speed up GIF playback.
        let previous = next;
        next = Duration::from_nanos(((tick + 1) * 1_000_000_000).div_ceil(fps));
        let delay_cs = (next.as_millis() / 10 - previous.as_millis() / 10) as u16;
        capture_frame(&mut surface, r, req.prefs.show_cursor)?;
        let pixels = if let Some(s) = &mut scaled {
            unsafe {
                SetStretchBltMode(s.dc, HALFTONE);
                SetBrushOrgEx(s.dc, 0, 0, null_mut());
                if StretchBlt(
                    s.dc, 0, 0, w as i32, h as i32, surface.dc, 0, 0, sw, sh, SRCCOPY,
                ) == 0
                {
                    return Err(error());
                }
            }
            s.bytes()
        } else {
            surface.bytes()
        };
        if thumb.is_none() {
            for p in pixels.chunks_exact_mut(4) {
                p[3] = 255;
            }
            thumb = Some(
                Raster {
                    width: w,
                    height: h,
                    stride: w as usize * 4,
                    bgra: Arc::from(&*pixels),
                }
                .make_thumbnail_png(320)?,
            );
            sink(RecordingEvent::Started);
        }
        encoder.write(pixels, w, tick, delay_cs)?;
        // Reserve a worst-case GIF frame or space for queued H.264 samples and MP4 tables.
        let reserve = if req.prefs.format == RecordingFormat::Gif {
            u64::from(w) * u64::from(h) * 2 + 16384
        } else {
            4 * 1024 * 1024
        };
        if std::fs::metadata(&req.staged_path).map_err(message)?.len() + reserve >= bytes {
            break next;
        }
    };
    drop(controls);
    encoder.finish()?;
    Ok(RecordingEvent::Completed(RecordingCompleted {
        width: w,
        height: h,
        duration_ms: duration.min(limit).as_millis().max(1) as u64,
        has_audio: false,
        thumb_png: thumb.ok_or("recording_empty")?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requested_frame_rates_use_absolute_ticks() {
        for (fps, duration) in [(15, 666_666), (24, 416_666), (30, 333_333)] {
            assert_eq!(sample_timing(0, fps), (0, duration));
            assert_eq!(sample_timing(1, fps), (duration, duration));
            assert_eq!(sample_timing(fps * 60, fps), (600_000_000, duration));
        }
    }
    #[test]
    fn nv12_preserves_block_order() {
        let mut out = [0; 24];
        let row = [[0, 0, 255, 255].repeat(2), [255, 0, 0, 255].repeat(2)].concat();
        nv12(
            &[row.repeat(2), [0, 0, 0, 0].repeat(8)].concat(),
            4,
            &mut out,
        );
        assert_eq!(
            out,
            [
                82, 82, 41, 41, 82, 82, 41, 41, 16, 16, 16, 16, 16, 16, 16, 16, 90, 240, 240, 110,
                128, 128, 128, 128
            ]
        );
    }
    #[test]
    fn nv12_averages_chroma_and_ignores_alpha() {
        let mut out = [0; 6];
        nv12(&[0, 0, 255, 0].repeat(4), 2, &mut out);
        assert_eq!(out, [82, 82, 82, 82, 90, 240]);
        nv12(
            &[
                0, 0, 0, 255, 255, 255, 255, 0, 255, 255, 255, 255, 0, 0, 0, 0,
            ],
            2,
            &mut out,
        );
        assert_eq!(out, [16, 235, 235, 16, 128, 128]);
    }
    #[test]
    fn scales_without_upscaling() {
        assert_eq!(
            dimensions(3840, 2160, RecordingFormat::Mp4, 1920),
            (1920, 1080)
        );
        assert_eq!(
            dimensions(1080, 1920, RecordingFormat::Gif, 960),
            (540, 960)
        );
        assert_eq!(dimensions(101, 99, RecordingFormat::Mp4, 1920), (100, 98));
        assert_eq!(dimensions(101, 99, RecordingFormat::Gif, 960), (101, 99));
    }
    #[test]
    fn bitrate_scales_with_resolution_and_fps() {
        assert_eq!(adaptive_bitrate(640, 480, 30), 1_152_000);
        assert_eq!(adaptive_bitrate(16, 16, 1), 256_000);
        assert_eq!(adaptive_bitrate(3840, 2160, 120), 12_000_000);
    }
    #[test]
    fn bar_uses_free_space_on_negative_origin_monitor() {
        let b = rect(-1920, 0, 1920, 1080);
        assert_eq!(placement(rect(-650, 0, 640, 480), b).top, 486);
        assert_eq!(placement(rect(-650, 600, 640, 480), b).bottom, 594);
        assert_eq!(placement(rect(-1920, 0, 640, 1080), b).left, -1274);
    }
}
