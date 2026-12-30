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
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;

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
                let en = record_english();
                match &event {
                    RecordingEvent::Failed(_) => WindowsPlatform.show_record_notice(if en {
                        "Recording failed"
                    } else {
                        "录制失败"
                    }),
                    RecordingEvent::Completed(_) => WindowsPlatform.show_record_notice(if en {
                        "Recording saved"
                    } else {
                        "录制已完成"
                    }),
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
    fn convert_mp4_to_gif(
        &self,
        mp4_path: &Path,
        gif_path: &Path,
        max_side: u32,
        fps: u16,
        max_secs: u64,
        max_bytes: u64,
    ) -> Result<RecordingCompleted, String> {
        convert_mp4_to_gif_impl(mp4_path, gif_path, max_side, fps, max_secs, max_bytes)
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

// 4x4 Bayer ordered dithering eliminates gradient banding without frame-to-frame shimmer.
const BAYER_4X4: [[i16; 4]; 4] = [
    [-15, 1, -11, 5],
    [9, -7, 13, -3],
    [-9, 7, -13, 3],
    [15, -1, 11, -5],
];

fn gif_palette() -> Vec<u8> {
    let mut palette = Vec::with_capacity(768);
    for i in 0..216 {
        palette.extend([i / 36 * 51, i / 6 % 6 * 51, i % 6 * 51]);
    }
    for i in 0..40 {
        palette.extend([(i * 255 / 39) as u8; 3]);
    }
    palette
}

fn quantize_bgra_dither(bgra: &[u8], w: usize, out: &mut Vec<u8>) {
    let level = |v: i16| ((v.clamp(0, 255) as u16 + 25) / 51).min(5) as u8;
    out.clear();
    let h = bgra.len() / (w * 4);
    out.reserve(w * h);
    for y in 0..h {
        let row = &bgra[y * w * 4..(y + 1) * w * 4];
        let bayer_row = &BAYER_4X4[y & 3];
        for (x, p) in row.chunks_exact(4).enumerate() {
            let b = p[0] as i16;
            let g = p[1] as i16;
            let r = p[2] as i16;
            if p[0] == p[1] && p[1] == p[2] {
                let d = bayer_row[x & 3] / 5;
                let v = (r + d).clamp(0, 255) as u16;
                out.push(216 + ((v * 39 + 127) / 255) as u8);
            } else {
                let d = bayer_row[x & 3];
                out.push(level(r + d) * 36 + level(g + d) * 6 + level(b + d));
            }
        }
    }
}

fn downscale_bgra(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize) -> Vec<u8> {
    if sw == dw && sh == dh {
        let mut copy = src[..sw * sh * 4].to_vec();
        for p in copy.chunks_exact_mut(4) {
            p[3] = 255;
        }
        return copy;
    }
    let mut dst = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        let y0 = y * sh / dh;
        let y1 = ((y + 1) * sh / dh).max(y0 + 1).min(sh);
        for x in 0..dw {
            let x0 = x * sw / dw;
            let x1 = ((x + 1) * sw / dw).max(x0 + 1).min(sw);
            let mut sums = [0u32; 3];
            let mut count = 0u32;
            for sy in y0..y1 {
                let row = sy * sw * 4;
                for sx in x0..x1 {
                    let i = row + sx * 4;
                    sums[0] += u32::from(src[i]);
                    sums[1] += u32::from(src[i + 1]);
                    sums[2] += u32::from(src[i + 2]);
                    count += 1;
                }
            }
            let o = (y * dw + x) * 4;
            let n = count.max(1);
            dst[o] = (sums[0] / n) as u8;
            dst[o + 1] = (sums[1] / n) as u8;
            dst[o + 2] = (sums[2] / n) as u8;
            dst[o + 3] = 255;
        }
    }
    dst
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
type Reader = unsafe extern "system" fn(*const u16, Raw, *mut Raw) -> HRESULT;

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
    source_reader: Reader,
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
            let source_reader = export!(rw, "MFCreateSourceReaderFromURL", Reader);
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
                source_reader,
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

fn convert_mp4_to_gif_impl(
    mp4_path: &Path,
    gif_path: &Path,
    max_side: u32,
    fps: u16,
    max_secs: u64,
    max_bytes: u64,
) -> Result<RecordingCompleted, String> {
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED)
            .ok()
            .map_err(message)?;
    }
    let _com = Com;
    let mf = Foundation::start()?;
    let result = (|| -> Result<RecordingCompleted, String> {
        let reader: IMFSourceReader = unsafe {
            let mut raw = null_mut();
            (mf.attributes)(&mut raw, 1).ok().map_err(message)?;
            let attrs = IMFAttributes::from_raw(raw);
            attrs
                .SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)
                .map_err(message)?;
            let url: Vec<u16> = mp4_path.as_os_str().encode_wide().chain([0]).collect();
            (mf.source_reader)(url.as_ptr(), attrs.as_raw(), &mut raw)
                .ok()
                .map_err(message)?;
            IMFSourceReader::from_raw(raw)
        };

        let first_stream = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
        unsafe {
            let mut raw = null_mut();
            (mf.media_type)(&mut raw).ok().map_err(message)?;
            let target = IMFMediaType::from_raw(raw);
            target
                .SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
                .map_err(message)?;
            target
                .SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
                .map_err(message)?;
            reader
                .SetCurrentMediaType(first_stream, None, &target)
                .map_err(message)?;
        }

        let current = unsafe { reader.GetCurrentMediaType(first_stream).map_err(message)? };
        let frame_size = unsafe { current.GetUINT64(&MF_MT_FRAME_SIZE).map_err(message)? };
        let src_w = (frame_size >> 32) as u32;
        let src_h = (frame_size & 0xFFFF_FFFF) as u32;
        if src_w == 0 || src_h == 0 {
            return Err("gif_source_invalid".into());
        }
        let stride_raw = unsafe {
            current
                .GetUINT32(&MF_MT_DEFAULT_STRIDE)
                .map(|v| v as i32)
                .unwrap_or((src_w as i32) * 4)
        };
        let bottom_up = stride_raw < 0;
        let abs_stride = stride_raw.unsigned_abs().max(src_w * 4) as usize;

        let (dst_w, dst_h) = dimensions(src_w, src_h, RecordingFormat::Gif, max_side.max(64));
        let fps = u64::from(fps.clamp(1, 30));
        let step_100ns = (10_000_000u64 / fps) as i64;
        let max_100ns = (max_secs.max(1) * 10_000_000) as i64;
        let delay_cs = ((100u64 + fps / 2) / fps).max(2) as u16;
        let reserve = u64::from(dst_w) * u64::from(dst_h) * 2 + 16_384;

        let palette = gif_palette();
        let file = BufWriter::new(File::create_new(gif_path).map_err(message)?);
        let mut encoder =
            gif::Encoder::new(file, dst_w as u16, dst_h as u16, &palette).map_err(message)?;
        encoder.set_repeat(gif::Repeat::Infinite).map_err(message)?;

        let mut next_ts: i64 = 0;
        let mut count: u64 = 0;
        let mut thumb_png: Option<Vec<u8>> = None;
        let mut indices = Vec::with_capacity(dst_w as usize * dst_h as usize);
        let mut unpack = vec![0u8; src_w as usize * src_h as usize * 4];

        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample_opt: Option<IMFSample> = None;
            unsafe {
                reader
                    .ReadSample(
                        first_stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut ts),
                        Some(&mut sample_opt),
                    )
                    .map_err(message)?;
            }
            if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
                break;
            }
            let Some(sample) = sample_opt else {
                continue;
            };
            if ts >= max_100ns {
                break;
            }
            if count > 0 && ts < next_ts {
                continue;
            }
            let buf = unsafe { sample.ConvertToContiguousBuffer().map_err(message)? };
            let mut ptr = null_mut();
            let mut len = 0u32;
            unsafe {
                buf.Lock(&mut ptr, None, Some(&mut len)).map_err(message)?;
            }
            let src_slice = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
            let row_bytes = src_w as usize * 4;
            let ok_len = abs_stride.saturating_mul(src_h.saturating_sub(1) as usize) + row_bytes
                <= src_slice.len();
            if ok_len {
                for y in 0..src_h as usize {
                    let sy = if bottom_up { src_h as usize - 1 - y } else { y };
                    let src_row = &src_slice[sy * abs_stride..sy * abs_stride + row_bytes];
                    let dst_row = &mut unpack[y * row_bytes..(y + 1) * row_bytes];
                    dst_row.copy_from_slice(src_row);
                }
            }
            unsafe {
                let _ = buf.Unlock();
            }
            if !ok_len {
                return Err("gif_source_invalid".into());
            }

            let scaled = downscale_bgra(
                &unpack,
                src_w as usize,
                src_h as usize,
                dst_w as usize,
                dst_h as usize,
            );
            if thumb_png.is_none() {
                thumb_png = Some(
                    Raster {
                        width: dst_w,
                        height: dst_h,
                        stride: dst_w as usize * 4,
                        bgra: Arc::from(scaled.as_slice()),
                    }
                    .make_thumbnail_png(320)?,
                );
            }
            quantize_bgra_dither(&scaled, dst_w as usize, &mut indices);
            let frame = gif::Frame {
                width: dst_w as u16,
                height: dst_h as u16,
                delay: delay_cs,
                buffer: indices.as_slice().into(),
                ..Default::default()
            };
            encoder.write_frame(&frame).map_err(message)?;
            count += 1;
            next_ts = ts + step_100ns;
            if let Ok(meta) = std::fs::metadata(gif_path)
                && meta.len() + reserve >= max_bytes
            {
                break;
            }
        }
        encoder
            .into_inner()
            .map_err(message)?
            .flush()
            .map_err(message)?;
        let Some(thumb_png) = thumb_png else {
            return Err("gif_source_invalid".into());
        };
        let duration_ms = ((count * 1000) / fps).max(1);
        Ok(RecordingCompleted {
            width: dst_w,
            height: dst_h,
            duration_ms,
            has_audio: false,
            thumb_png,
        })
    })();
    drop(mf);
    result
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
                let palette = gif_palette();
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
                quantize_bgra_dither(data, w as usize, indices);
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

fn bar_size(scale: f32) -> (i32, i32) {
    (
        (228.0 * scale).round() as i32,
        (36.0 * scale).round() as i32,
    )
}

fn placement_scaled(r: RECT, b: RECT, scale: f32) -> RECT {
    let (bw, bh) = bar_size(scale);
    let gap = (8.0 * scale).round() as i32;
    let x = (r.right - bw).clamp(b.left, (b.right - bw).max(b.left));
    let y = r.top.clamp(b.top, (b.bottom - bh).max(b.top));
    if r.bottom + gap + bh <= b.bottom {
        rect(x, r.bottom + gap, bw, bh)
    } else if r.top - gap - bh >= b.top {
        rect(x, r.top - gap - bh, bw, bh)
    } else if r.right + gap + bw <= b.right {
        rect(r.right + gap, y, bw, bh)
    } else if r.left - gap - bw >= b.left {
        rect(r.left - gap - bw, y, bw, bh)
    } else {
        rect(x, b.bottom - gap - bh, bw, bh)
    }
}

#[derive(Default)]
struct Status {
    seconds: u64,
    paused: bool,
    hover: Option<usize>, // 0: pause, 1: stop, 2: cancel
    confirm_discard: bool,
    blink_on: bool,
}

struct Controls {
    border: usize,
    bar: usize,
    bar_rect: RECT,
    scale: f32,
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

fn bar_btn_rect(
    idx: usize,
    scale: f32,
) -> ::windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
    let x = (86.0 + idx as f32 * 44.0) * scale;
    ui::rect_f(x, 4.0 * scale, 40.0 * scale, 28.0 * scale)
}

fn paint_bar(hwnd: HWND, bar_rect: RECT, scale: f32, st: &Status, en: bool) {
    let bw = bar_rect.right - bar_rect.left;
    let bh = bar_rect.bottom - bar_rect.top;
    let Ok(mut surface) = capture::Surface::new(bw, bh) else {
        return;
    };
    surface.bytes().fill(0);
    ui::paint(surface.dc, bw, bh, |ctx| {
        let plate = ui::rect_f(0.5, 0.5, bw as f32 - 1.0, bh as f32 - 1.0);
        ctx.fill_round_rect(plate, 9.0 * scale, ui::rgba(20, 22, 26, 0.94));
        ctx.stroke_round_rect(
            plate,
            9.0 * scale,
            ui::rgba(255, 255, 255, 0.16),
            (1.0 * scale).max(1.0),
        );

        let dot_color = if st.paused {
            ui::rgba(234, 179, 8, 0.95)
        } else if st.blink_on {
            ui::rgba(239, 68, 68, 1.0)
        } else {
            ui::rgba(239, 68, 68, 0.42)
        };
        ctx.fill_ellipse(
            16.0 * scale,
            bh as f32 * 0.5,
            4.2 * scale,
            4.2 * scale,
            dot_color,
        );

        let timer = format!("{:02}:{:02}", st.seconds / 60, st.seconds % 60);
        ctx.draw_text(
            &timer,
            ui::rect_f(26.0 * scale, 0.0, 54.0 * scale, bh as f32),
            12.5 * scale,
            ui::font_weight_semibold(),
            ui::rgba(248, 250, 252, 0.96),
            false,
            true,
            false,
            true,
        );

        ctx.fill_rect(
            ui::rect_f(
                80.0 * scale,
                8.0 * scale,
                (1.0 * scale).max(1.0),
                bh as f32 - 16.0 * scale,
            ),
            ui::rgba(255, 255, 255, 0.16),
        );

        let icons = [if st.paused { "play" } else { "pause" }, "stop", "close"];
        for (i, icon) in icons.iter().enumerate() {
            let r = bar_btn_rect(i, scale);
            let is_hover = st.hover == Some(i);
            let is_confirm = i == 2 && st.confirm_discard;
            if is_confirm {
                ctx.fill_round_rect(r, 6.0 * scale, ui::rgba(220, 38, 38, 0.88));
            } else if i == 1 {
                ctx.fill_round_rect(
                    r,
                    6.0 * scale,
                    if is_hover {
                        ui::rgba(239, 68, 68, 0.92)
                    } else {
                        ui::rgba(239, 68, 68, 0.72)
                    },
                );
            } else if is_hover {
                ctx.fill_round_rect(r, 6.0 * scale, ui::rgba(255, 255, 255, 0.16));
            }

            if is_confirm {
                ctx.draw_text(
                    if en { "Del?" } else { "丢弃" },
                    r,
                    11.0 * scale,
                    ui::font_weight_semibold(),
                    ui::rgba(255, 255, 255, 1.0),
                    true,
                    true,
                    false,
                    false,
                );
            } else {
                let tint = if i == 2 && is_hover {
                    ui::rgba(255, 150, 150, 1.0)
                } else {
                    ui::rgba(248, 250, 252, 0.96)
                };
                ctx.draw_icon(icon, r, 13.0 * scale, tint);
            }
        }
    });
    let blend = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe {
        UpdateLayeredWindow(
            hwnd,
            null_mut(),
            &POINT {
                x: bar_rect.left,
                y: bar_rect.top,
            },
            &SIZE { cx: bw, cy: bh },
            surface.dc,
            &POINT::default(),
            0,
            &blend,
            ULW_ALPHA,
        );
    }
}

impl Controls {
    fn open(id: u64, r: RECT, b: RECT, scale: f32) -> Result<Self, String> {
        let en = record_english();
        ui(move |_| unsafe {
            let ex = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
            let thick = (2.0 * scale).round().max(2.0) as i32;
            let (w, h) = (r.right - r.left + thick * 2, r.bottom - r.top + thick * 2);
            let border = window(
                ex | WS_EX_LAYERED | WS_EX_TRANSPARENT,
                WS_POPUP,
                rect(r.left - thick, r.top - thick, w, h),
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
                    SetDCBrushColor(dc, 0x4444ef);
                    FillRect(dc, &ps.rcPaint, GetStockObject(DC_BRUSH));
                    EndPaint(hwnd, &ps);
                    Some(0)
                }),
            )?;
            let mut controls = Self {
                border: border as usize,
                bar: 0,
                bar_rect: placement_scaled(r, b, scale),
                scale,
                status: Arc::new(Mutex::new(Status {
                    blink_on: true,
                    ..Default::default()
                })),
            };
            let outer = CreateRectRgn(0, 0, w, h);
            let inner = CreateRectRgn(thick, thick, w - thick, h - thick);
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
            if SetLayeredWindowAttributes(border, 0, 235, LWA_ALPHA) == 0 {
                return Err(error());
            }
            let status = controls.status.clone();
            let bar_rect = controls.bar_rect;
            let confirm = Cell::new(None::<Instant>);
            let tick = Cell::new(0u32);
            let bar = window(
                ex | WS_EX_LAYERED,
                WS_POPUP,
                bar_rect,
                null_mut(),
                Rc::new(move |hwnd, m, _, l| {
                    let armed = confirm
                        .get()
                        .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                    match m {
                        WM_CLOSE | WM_ERASEBKGND => return Some(1),
                        WM_TIMER => {
                            let next_tick = tick.get().wrapping_add(1);
                            tick.set(next_tick);
                            let mut st = status.lock().unwrap();
                            let prev_confirm = st.confirm_discard;
                            let prev_blink = st.blink_on;
                            if !armed && confirm.take().is_some() {
                                st.confirm_discard = false;
                            }
                            if next_tick.is_multiple_of(2) {
                                st.blink_on = !st.blink_on;
                            }
                            if prev_confirm != st.confirm_discard || prev_blink != st.blink_on {
                                let snap = Status {
                                    seconds: st.seconds,
                                    paused: st.paused,
                                    hover: st.hover,
                                    confirm_discard: st.confirm_discard,
                                    blink_on: st.blink_on,
                                };
                                drop(st);
                                paint_bar(hwnd, bar_rect, scale, &snap, en);
                            }
                        }
                        WM_MOUSEMOVE => {
                            let mx = (l as i16) as f32;
                            let my = ((l >> 16) as i16) as f32;
                            let hit =
                                (0..3).find(|&i| ui::contains_f(bar_btn_rect(i, scale), mx, my));
                            let mut st = status.lock().unwrap();
                            let was_none = st.hover.is_none();
                            if st.hover != hit {
                                st.hover = hit;
                                let snap = Status {
                                    seconds: st.seconds,
                                    paused: st.paused,
                                    hover: st.hover,
                                    confirm_discard: st.confirm_discard,
                                    blink_on: st.blink_on,
                                };
                                drop(st);
                                if was_none {
                                    TrackMouseEvent(&mut TRACKMOUSEEVENT {
                                        cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                        dwFlags: TME_LEAVE,
                                        hwndTrack: hwnd,
                                        dwHoverTime: 0,
                                    });
                                }
                                paint_bar(hwnd, bar_rect, scale, &snap, en);
                            }
                        }
                        WM_MOUSELEAVE => {
                            let mut st = status.lock().unwrap();
                            if st.hover.take().is_some() {
                                let snap = Status {
                                    seconds: st.seconds,
                                    paused: st.paused,
                                    hover: None,
                                    confirm_discard: st.confirm_discard,
                                    blink_on: st.blink_on,
                                };
                                drop(st);
                                paint_bar(hwnd, bar_rect, scale, &snap, en);
                            }
                        }
                        WM_LBUTTONDOWN => {
                            let mx = (l as i16) as f32;
                            let my = ((l >> 16) as i16) as f32;
                            let Some(idx) =
                                (0..3).find(|&i| ui::contains_f(bar_btn_rect(i, scale), mx, my))
                            else {
                                return Some(0);
                            };
                            let action = match idx {
                                0 => {
                                    if status.lock().unwrap().paused {
                                        Command::Resume
                                    } else {
                                        Command::Pause
                                    }
                                }
                                1 => Command::Stop,
                                2 if armed => Command::Cancel,
                                2 => {
                                    confirm.set(Some(Instant::now()));
                                    let mut st = status.lock().unwrap();
                                    st.confirm_discard = true;
                                    let snap = Status {
                                        seconds: st.seconds,
                                        paused: st.paused,
                                        hover: st.hover,
                                        confirm_discard: true,
                                        blink_on: st.blink_on,
                                    };
                                    drop(st);
                                    paint_bar(hwnd, bar_rect, scale, &snap, en);
                                    return Some(0);
                                }
                                _ => return Some(0),
                            };
                            confirm.set(None);
                            let mut st = status.lock().unwrap();
                            st.confirm_discard = false;
                            let snap = Status {
                                seconds: st.seconds,
                                paused: st.paused,
                                hover: st.hover,
                                confirm_discard: false,
                                blink_on: st.blink_on,
                            };
                            drop(st);
                            let _ = send(id, action);
                            paint_bar(hwnd, bar_rect, scale, &snap, en);
                        }
                        _ => return None,
                    }
                    Some(0)
                }),
            )?;
            controls.bar = bar as usize;
            let snap = Status {
                blink_on: true,
                ..Default::default()
            };
            paint_bar(bar, bar_rect, scale, &snap, en);
            SetTimer(bar, 1, 250, None);
            for hwnd in [border, bar] {
                SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
                ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            Ok(controls)
        })
    }

    fn update(&self, seconds: u64, paused: bool) {
        let mut st = self.status.lock().unwrap();
        if st.seconds != seconds || st.paused != paused {
            st.seconds = seconds;
            st.paused = paused;
            let snap = Status {
                seconds: st.seconds,
                paused: st.paused,
                hover: st.hover,
                confirm_discard: st.confirm_discard,
                blink_on: st.blink_on,
            };
            drop(st);
            let bar = self.bar;
            let bar_rect = self.bar_rect;
            let scale = self.scale;
            let en = record_english();
            let _ = ui(move |_| {
                if bar != 0 {
                    paint_bar(bar as HWND, bar_rect, scale, &snap, en);
                }
                Ok(())
            });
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
    let hmon = unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONULL) };
    unsafe {
        if GetMonitorInfoW(hmon, &mut info) == 0 {
            return Err("recording_display".into());
        }
    }
    let (mut dpi_x, mut dpi_y) = (96u32, 96u32);
    let scale = unsafe {
        if GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) == 0 && dpi_x > 0 {
            dpi_x.max(96) as f32 / 96.0
        } else {
            1.0
        }
    };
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
    let controls = Controls::open(req.session, r, work, scale)?;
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
        assert_eq!(placement_scaled(rect(-650, 0, 640, 480), b, 1.0).top, 488);
        assert_eq!(
            placement_scaled(rect(-650, 600, 640, 480), b, 1.0).bottom,
            592
        );
        assert_eq!(
            placement_scaled(rect(-1920, 0, 640, 1080), b, 1.0).left,
            -1272
        );
    }
    #[test]
    fn dither_preserves_dimensions_and_pure_white_black() {
        let mut out = Vec::new();
        let px = [
            0u8, 0, 0, 255, 255, 255, 255, 255, 128, 64, 200, 255, 100, 100, 100, 255,
        ];
        quantize_bgra_dither(&px, 2, &mut out);
        assert_eq!(out.len(), 4);
        assert_eq!(out[0], 216);
        assert_eq!(out[1], 255);
    }
    #[test]
    fn downscale_bgra_averages_and_sets_opaque_alpha() {
        let src = [0u8, 0, 100, 0, 0, 0, 200, 0, 0, 0, 100, 0, 0, 0, 200, 0];
        let out = downscale_bgra(&src, 2, 2, 1, 1);
        assert_eq!(out, vec![0, 0, 150, 255]);
    }
}
