use super::CaptureEvent as NativeEvent;
use super::*;
use crate::core::{
    frame::{
        CaptureAction, FrozenDesktop, FrozenFrame, PinContent, PinEvent, decode_qr_codes,
        format_hex, new_entry_id, parse_clipboard_color,
    },
    snap::{LogicalRect, detect_edge_rect, snap_drag},
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        LazyLock, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

#[derive(Default)]
pub struct MacosPlatform;

unsafe extern "C" {
    fn sn_call(json: *const c_char, bytes: *const u8, count: usize) -> *mut c_char;
    fn sn_free(response: *mut c_char);
    fn sn_screen_capture_access() -> bool;
    fn sn_accessibility_access() -> bool;
}

fn call(args: Value, bytes: &[u8]) -> Result<Value, String> {
    let input = CString::new(args.to_string()).map_err(|e| e.to_string())?;
    // The native side borrows both slices synchronously and returns a strdup copy.
    let response = unsafe { sn_call(input.as_ptr(), bytes.as_ptr(), bytes.len()) };
    if response.is_null() {
        return Err("native_response".into());
    }
    let result = unsafe {
        let r = serde_json::from_slice::<Value>(CStr::from_ptr(response).to_bytes());
        sn_free(response);
        r
    }
    .map_err(|e| e.to_string())?;
    if let Some(e) = result["error"].as_str() {
        return Err(e.into());
    }
    Ok(result)
}
fn image_call(mut args: Value, r: &Raster) -> Result<Value, String> {
    if r.width == 0
        || r.height == 0
        || r.stride < r.width as usize * 4
        || r.stride.checked_mul(r.height as usize) != Some(r.bgra.len())
    {
        return Err("invalid_raster".into());
    }
    args["w"] = json!(r.width);
    args["h"] = json!(r.height);
    args["stride"] = json!(r.stride);
    call(args, &r.bgra)
}

enum Target {
    Capture(Arc<FrozenDesktop>, Option<Raster>),
    Pin(String, u64),
}
struct Context {
    sink: EventSink,
    target: Target,
}
static CALLBACKS: LazyLock<Mutex<HashMap<u64, Context>>> = LazyLock::new(Default::default);
fn register(
    sink: EventSink,
    target: Target,
    mut args: Value,
    image: Option<&Raster>,
) -> Result<(), String> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let ctx = NEXT.fetch_add(1, Ordering::Relaxed);
    CALLBACKS
        .lock()
        .unwrap()
        .insert(ctx, Context { sink, target });
    args["ctx"] = json!(ctx);
    // Never hold the callback lock across a main-queue hop or user code.
    let result = if let Some(r) = image {
        image_call(args, r)
    } else {
        call(args, &[])
    };
    if result.is_err() {
        CALLBACKS.lock().unwrap().remove(&ctx);
    }
    result.map(drop)
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    origin: Point,
    width: f64,
    height: f64,
}
impl From<Rect> for LogicalRect {
    fn from(r: Rect) -> Self {
        Self {
            x: r.origin.x,
            y: r.origin.y,
            width: r.width,
            height: r.height,
        }
    }
}
#[unsafe(no_mangle)]
extern "C" fn sn_flip(height: f64, y: f64, h: f64) -> f64 {
    height - y - h
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sn_frame(
    ctx: u64,
    display: u32,
    bounds: Rect,
    data: *const u8,
    width: u32,
    height: u32,
) -> bool {
    catch_unwind(|| {
        if data.is_null()
            || width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > 134_217_728
            || bounds.width <= 0.
            || bounds.height <= 0.
        {
            return false;
        }
        let stride = width as usize * 4;
        // Capture.m provides one tight BGRA buffer valid only for this callback.
        let bgra = Arc::from(unsafe { std::slice::from_raw_parts(data, stride * height as usize) });
        let mut registry = CALLBACKS.lock().unwrap();
        let Some(Context {
            target: Target::Capture(d, _),
            ..
        }) = registry.get_mut(&ctx)
        else {
            return false;
        };
        let Some(d) = Arc::get_mut(d) else {
            return false;
        };
        d.frames.push(FrozenFrame {
            display_id: display.to_string(),
            bounds: bounds.into(),
            scale_x: width as f64 / bounds.width,
            scale_y: height as f64 / bounds.height,
            raster: Raster {
                width,
                height,
                stride,
                bgra,
            },
        });
        true
    })
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sn_annotated(ctx: u64, data: *const u8, width: u32, height: u32) -> bool {
    catch_unwind(|| {
        if data.is_null()
            || width == 0
            || height == 0
            || u64::from(width) * u64::from(height) > 134_217_728
        {
            return None;
        }
        let stride = width as usize * 4;
        let bgra = Arc::from(unsafe { std::slice::from_raw_parts(data, stride * height as usize) });
        let mut registry = CALLBACKS.lock().ok()?;
        let Context {
            target: Target::Capture(_, annotated),
            ..
        } = registry.get_mut(&ctx)?
        else {
            return None;
        };
        *annotated = Some(Raster {
            width,
            height,
            stride,
            bgra,
        });
        Some(true)
    })
    .ok()
    .flatten()
    .unwrap_or(false)
}

#[unsafe(no_mangle)]
extern "C" fn sn_edge(ctx: u64, p: Point, b: Rect) -> Rect {
    catch_unwind(|| {
        let desktop = {
            let registry = CALLBACKS.lock().ok()?;
            let Target::Capture(d, _) = &registry.get(&ctx)?.target else {
                return None;
            };
            d.clone()
        };
        for f in &desktop.frames {
            let a = f.bounds;
            let px = |x: f64| (x - a.x) * f.scale_x;
            let py = |y: f64| (y - a.y) * f.scale_y;
            let (cx, cy) = (px(p.x), py(p.y));
            if cx < 0. || cy < 0. || cx >= f.raster.width as f64 || cy >= f.raster.height as f64 {
                continue;
            }
            let (x, y) = (px(b.origin.x) as u32, py(b.origin.y) as u32);
            let (w, h) = (
                (px(b.origin.x + b.width).ceil() as u32).saturating_sub(x),
                (py(b.origin.y + b.height).ceil() as u32).saturating_sub(y),
            );
            let (x, y, w, h) = detect_edge_rect(&f.raster, (cx as u32, cy as u32), (x, y, w, h))?;
            return Some(Rect {
                origin: Point {
                    x: a.x + x as f64 / f.scale_x,
                    y: a.y + y as f64 / f.scale_y,
                },
                width: w as f64 / f.scale_x,
                height: h as f64 / f.scale_y,
            });
        }
        None
    })
    .ok()
    .flatten()
    .unwrap_or_default()
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sn_snap(ctx: u64, moving: Rect, latch: *mut Point) -> Point {
    catch_unwind(|| {
        let desktop = {
            let registry = CALLBACKS.lock().ok()?;
            let Target::Capture(d, _) = &registry.get(&ctx)?.target else {
                return None;
            };
            d.clone()
        };
        // The overlay lends its per-drag latch for this synchronous call.
        let latch = unsafe { latch.as_mut()? };
        let mut state = [latch.x, latch.y].map(|v| v.is_finite().then_some(v));
        let (x, y) = snap_drag(&desktop, moving.into(), &mut state);
        latch.x = state[0].unwrap_or(f64::NAN);
        latch.y = state[1].unwrap_or(f64::NAN);
        Some(Point { x, y })
    })
    .ok()
    .flatten()
    .unwrap_or(moving.origin)
}

fn pin_event(v: &Value) -> Option<PinEvent> {
    let n = &v["value"];
    Some(match v["kind"].as_str()? {
        "keep" => PinEvent::Keep(n.as_bool()?),
        "ocr" => PinEvent::Ocr,
        "translate" => PinEvent::Translate,
        "retry" => PinEvent::RetryTranslation,
        "copy" => PinEvent::Copy,
        "save" => PinEvent::SaveAs,
        "transform" => PinEvent::Transform(serde_json::from_value(n.clone()).ok()?),
        "through" => PinEvent::ClickThrough(n.as_bool()?),
        "move" => PinEvent::Move {
            x: v["x"].as_f64()?,
            y: v["y"].as_f64()?,
        },
        "resize" => PinEvent::Resize { scale: n.as_f64()? },
        "opacity" => PinEvent::Opacity(n.as_f64()?),
        "drag" => PinEvent::DragOut,
        "close" => PinEvent::Close,
        _ => return None,
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn sn_event(ctx: u64, json: *const c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SNEmit passes a borrowed, NUL-terminated UTF-8 JSON object.
        let v: Value = serde_json::from_slice(unsafe { CStr::from_ptr(json) }.to_bytes()).ok()?;
        let kind = v["kind"].as_str().unwrap_or("error");
        if let Some(state) = kind.strip_prefix("record.") {
            recording_event(ctx, state, &v);
            return Some(());
        }
        let mut registry = CALLBACKS.lock().ok()?;
        let context = registry.get_mut(&ctx)?;
        let sink = context.sink.clone();
        let event = match &mut context.target {
            Target::Capture(d, annotated) => {
                let session = d.session;
                if kind == "text_copied" {
                    NativeEvent::TextCopied {
                        session,
                        text: v["text"].as_str()?.into(),
                        source_app: v["source"].as_str().map(str::to_owned),
                    }
                } else if kind == "preview" {
                    NativeEvent::CapturePreview {
                        desktop: d.clone(),
                        rect: serde_json::from_value(v["rect"].clone()).ok()?,
                        token: v["token"].as_u64()?,
                        translate: v["translate"].as_bool()?,
                    }
                } else if kind == "frozen" {
                    let desktop = Arc::get_mut(d)?;
                    desktop.candidates = serde_json::from_value(v["candidates"].clone()).ok()?;
                    desktop
                        .frames
                        .sort_by(|a, b| a.display_id.cmp(&b.display_id));
                    NativeEvent::Frozen(d.clone())
                } else {
                    let d = d.clone();
                    let baked = annotated.take();
                    registry.remove(&ctx);
                    drop(registry);
                    if let Ok(tools) = serde_json::from_value(v["tools"].clone()) {
                        sink(NativeEvent::CaptureTools(tools));
                    }
                    let event = match kind {
                        "record" => {
                            drop(d);
                            drop(baked);
                            let format = match v["format"].as_str() {
                                Some("mp4") => Some(crate::core::recording::RecordingFormat::Mp4),
                                Some("gif") => Some(crate::core::recording::RecordingFormat::Gif),
                                _ => None,
                            };
                            NativeEvent::RecordingRequested {
                                session,
                                rect: serde_json::from_value(v["rect"].clone()).ok()?,
                                display_id: v["display_id"].as_str().map(str::to_owned),
                                source_app: v["source"].as_str().map(str::to_owned),
                                format,
                            }
                        }
                        "cancel" => NativeEvent::CaptureCancelled { session },
                        "color" => NativeEvent::CaptureColorCopied {
                            session,
                            hex: v["hex"].as_str()?.into(),
                            rgb: v["rgb"].as_str()?.into(),
                        },
                        "copy" | "pin" | "save" => {
                            let rect = serde_json::from_value(v["rect"].clone()).ok()?;
                            let source_app = v["source"].as_str().map(str::to_owned);
                            let action = match kind {
                                "pin" => CaptureAction::PinAndCopy,
                                "save" => CaptureAction::Save,
                                _ => CaptureAction::Copy,
                            };
                            std::thread::spawn(move || {
                                sink(match baked.or_else(|| d.crop_logical_rect(rect)) {
                                    Some(raster) => NativeEvent::CaptureCommitted {
                                        session,
                                        rect,
                                        action,
                                        source_app,
                                        raster,
                                    },
                                    None => NativeEvent::Failed {
                                        session: Some(session),
                                        code: "invalid_crop".into(),
                                        message: "invalid_crop".into(),
                                    },
                                });
                            });
                            return Some(());
                        }
                        _ => NativeEvent::Failed {
                            session: Some(session),
                            code: v["error"].as_str()?.into(),
                            message: v["error"].as_str()?.into(),
                        },
                    };
                    sink(event);
                    return Some(());
                }
            }
            Target::Pin(id, generation) => {
                let (id, generation) = (id.clone(), *generation);
                match kind {
                    "opened" => NativeEvent::PinOpened { id, generation },
                    "closed" => {
                        registry.remove(&ctx);
                        NativeEvent::PinClosed { id, generation }
                    }
                    _ => NativeEvent::Pin {
                        id,
                        generation,
                        event: pin_event(&v)?,
                    },
                }
            }
        };
        drop(registry);
        sink(event);
        Some(())
    }));
}

impl CaptureBackend for MacosPlatform {
    fn start_capture(
        &self,
        session: u64,
        options: CaptureOptions,
        sink: EventSink,
    ) -> Result<(), String> {
        register(
            sink,
            Target::Capture(
                Arc::new(FrozenDesktop {
                    session,
                    frames: vec![],
                    candidates: vec![],
                }),
                None,
            ),
            json!({
                "op": "capture",
                "session": session,
                "ax": options.control_snap,
                "language": options.language,
                "pin_shortcut": options.pin_shortcut,
                "frame_color": options.frame_color,
                "tools":options.tools,
            }),
            None,
        )
    }
    fn cancel_capture(&self, session: u64) -> Result<(), String> {
        call(json!({"op":"captureCancel","session":session}), &[]).map(drop)
    }
}

impl PinWindowBackend for MacosPlatform {
    fn open_pin(&self, spec: PinSpec, sink: EventSink) -> Result<(), String> {
        let record = spec.record;
        let mut args = json!({"op":"pinOpen","frame_color":spec.frame_color,"id":record.history_id,"generation":spec.generation,"base":spec.base_size,"saved":spec.saved,"language":spec.language,"record":record});
        let image = match spec.content {
            PinContent::Image(r) => Some(r.apply_transform(record.transform)),
            PinContent::Text(t) => {
                args["text"] = json!(t);
                None
            }
            PinContent::Color(c) => {
                args["color"] = json!(c);
                None
            }
        };
        register(
            sink,
            Target::Pin(record.history_id, spec.generation),
            args,
            image.as_ref(),
        )
    }
    fn patch_pin(&self, id: &str, generation: u64, p: PinPatch) -> Result<(), String> {
        call(json!({"op":"pinPatch","id":id,"generation":generation,"scale":p.scale,"position":p.position,"opacity":p.opacity,"through":p.click_through,"saved":p.saved,"transform":p.transform,"inspector":p.inspector_state}),&[]).map(drop)
    }
    fn close_pin(&self, id: &str, generation: u64) -> Result<(), String> {
        call(
            json!({"op":"pinClose","id":id,"generation":generation}),
            &[],
        )
        .map(drop)
    }
}

static RECORDINGS: LazyLock<Mutex<HashMap<u64, RecordingEventSink>>> =
    LazyLock::new(Default::default);

fn recording_event(session: u64, state: &str, v: &Value) {
    let event = match state {
        "started" => RecordingEvent::Started,
        "paused" => RecordingEvent::Paused,
        "resumed" => RecordingEvent::Resumed,
        "cancelled" => RecordingEvent::Cancelled,
        "completed" => {
            let completed = || {
                Some(RecordingCompleted {
                    width: v["width"].as_u64()?.try_into().ok()?,
                    height: v["height"].as_u64()?.try_into().ok()?,
                    duration_ms: v["duration_ms"].as_u64()?,
                    has_audio: false,
                    thumb_png: base64::engine::general_purpose::STANDARD
                        .decode(v["thumb"].as_str()?)
                        .ok()?,
                })
            };
            completed()
                .map(RecordingEvent::Completed)
                .unwrap_or_else(|| RecordingEvent::Failed("invalid_recording".into()))
        }
        _ => RecordingEvent::Failed(v["message"].as_str().unwrap_or("recording_failed").into()),
    };
    let sink = {
        let mut sinks = RECORDINGS.lock().unwrap();
        match event {
            RecordingEvent::Started | RecordingEvent::Paused | RecordingEvent::Resumed => {
                sinks.get(&session).cloned()
            }
            _ => sinks.remove(&session),
        }
    };
    if let Some(sink) = sink {
        sink(event);
    }
}

impl RecordingBackend for MacosPlatform {
    fn start_recording(
        &self,
        mut request: RecordingRequest,
        sink: RecordingEventSink,
    ) -> Result<(), String> {
        request.prefs.normalize(self.supports_60fps());
        let (seconds, bytes, side) = request.prefs.limits();
        let session = request.session;
        let args = json!({"op":"recordStart", "session":session, "rect":request.rect,
            "display_id":request.display_id, "prefs":request.prefs, "path":request.staged_path,
            "seconds":seconds, "bytes":bytes, "side":side});
        {
            let mut sinks = RECORDINGS.lock().unwrap();
            if !sinks.is_empty() {
                return Err("recording_busy".into());
            }
            sinks.insert(session, sink);
        }
        let result = call(args, &[]).map(drop);
        if result.is_err() {
            RECORDINGS.lock().unwrap().remove(&session);
        }
        result
    }
    fn pause_recording(&self, session: u64) -> Result<(), String> {
        call(json!({"op":"recordPause","session":session}), &[]).map(drop)
    }
    fn resume_recording(&self, session: u64) -> Result<(), String> {
        call(json!({"op":"recordResume","session":session}), &[]).map(drop)
    }
    fn stop_recording(&self, session: u64) -> Result<(), String> {
        call(json!({"op":"recordStop","session":session}), &[]).map(drop)
    }
    fn cancel_recording(&self, session: u64) -> Result<(), String> {
        call(json!({"op":"recordCancel","session":session}), &[]).map(drop)
    }
    fn supports_60fps(&self) -> bool {
        true
    }
    fn convert_mp4_to_gif(
        &self,
        mp4_path: &std::path::Path,
        gif_path: &std::path::Path,
        max_side: u32,
        fps: u16,
        max_secs: u64,
        max_bytes: u64,
    ) -> Result<RecordingCompleted, String> {
        let v = call(
            json!({
                "op": "recordConvertGif",
                "src": mp4_path,
                "dst": gif_path,
                "side": max_side,
                "fps": fps,
                "seconds": max_secs,
                "bytes": max_bytes
            }),
            &[],
        )?;
        let width: u32 = v["width"]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .ok_or("invalid_gif_result")?;
        let height: u32 = v["height"]
            .as_u64()
            .and_then(|n| n.try_into().ok())
            .ok_or("invalid_gif_result")?;
        let duration_ms = v["duration_ms"].as_u64().ok_or("invalid_gif_result")?;
        let thumb_png = base64::engine::general_purpose::STANDARD
            .decode(v["thumb"].as_str().ok_or("invalid_gif_result")?)
            .map_err(|_| "invalid_gif_thumb".to_owned())?;
        Ok(RecordingCompleted {
            width,
            height,
            duration_ms,
            has_audio: false,
            thumb_png,
        })
    }
}
impl MacosPlatform {
    pub fn copy_file_to_clipboard(&self, path: &std::path::Path) -> Result<(), String> {
        call(json!({"op":"write","file":path}), &[]).map(|_| ())
    }
    pub fn reveal_in_file_manager(&self, path: &std::path::Path) -> Result<(), String> {
        call(json!({"op":"reveal","file":path}), &[]).map(|_| ())
    }
    pub fn set_pin_theme(&self, frame_color: &str) {
        let _ = call(json!({"op":"pinTheme","frame_color":frame_color}), &[]);
    }
    pub fn capture_overlay(&self, session: u64, token: u64, result: Value) {
        let _ = call(
            json!({"op":"captureOverlay","session":session,"token":token,"result":result}),
            &[],
        );
    }
    pub fn commit_active_capture_as_pin(&self, session: u64) -> bool {
        call(json!({"op":"capturePin","session":session}), &[]).is_ok_and(|v| v == true)
    }
    pub fn bring_pin_to_front(&self, id: &str, generation: u64) -> Result<(), String> {
        call(
            json!({"op":"pinFront","id":id,"generation":generation}),
            &[],
        )
        .map(drop)
    }
    pub fn set_pin_overlay(
        &self,
        id: &str,
        generation: u64,
        active: bool,
        loading: bool,
        blocks: Option<&[crate::core::overlay_translate::OverlayBlock]>,
    ) -> Result<(), String> {
        call(
            json!({
                "op": "pinOverlay",
                "id": id,
                "generation": generation,
                "active": active,
                "loading": loading,
                "blocks": blocks,
            }),
            &[],
        )
        .map(drop)
    }
    /// Receives an already transformed raster from the host.
    pub fn update_pin_image(
        &self,
        id: &str,
        generation: u64,
        raster: &Raster,
        base_size: (f64, f64),
    ) -> Result<(), String> {
        image_call(
            json!({"op":"pinImage","id":id,"generation":generation,"base":base_size}),
            raster,
        )
        .map(drop)
    }
    pub fn open_system_settings(&self, pane: &str) -> Result<(), String> {
        call(json!({"op":"settings","pane":pane}), &[]).map(drop)
    }
    pub fn save_png_dialog(&self, default_name: &str, png_bytes: &[u8]) -> Result<bool, String> {
        Ok(call(json!({"op":"save","name":default_name}), png_bytes)? == true)
    }
    pub fn save_file_dialog(
        &self,
        default_name: &str,
        ext: &str,
        src_path: &std::path::Path,
    ) -> Result<bool, String> {
        Ok(call(
            json!({"op":"saveFile","name":default_name,"ext":ext,"src":src_path}),
            &[],
        )? == true)
    }
    pub fn show_record_notice(&self, text: &str) {
        let _ = call(json!({"op":"recordNotice","text":text}), &[]);
    }
    pub fn cleanup_temp_drag_files(&self) {
        cleanup_temp_drag_files()
    }
}

fn merge_qr(first: Vec<String>, second: Vec<String>) -> Vec<String> {
    let mut result = Vec::new();
    for item in first.into_iter().chain(second) {
        if !result.contains(&item) {
            result.push(item)
        }
    }
    result
}
impl OcrProvider for MacosPlatform {
    fn recognize(&self, raster: &Raster, languages: &[String]) -> Result<OcrResult, String> {
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let v = image_call(json!({"op":"recognize","languages":languages}), raster)?;
                    let mut result: OcrResult =
                        serde_json::from_value(v).map_err(|e| e.to_string())?;
                    result.qr_payloads = merge_qr(result.qr_payloads, decode_qr_codes(raster));
                    Ok(result)
                })
                .join()
                .map_err(|_| "recognition_failed".to_owned())?
        })
    }
}
impl ClipboardProvider for MacosPlatform {
    fn read_clipboard(&self) -> Result<Option<ClipboardPayload>, String> {
        let v = call(json!({"op":"read"}), &[])?;
        Ok(if let Some(s) = v["png"].as_str() {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(s)
                .map_err(|e| e.to_string())?;
            Some(ClipboardPayload::Image(Raster::from_png_bytes(&bytes)?))
        } else if v["color"].is_array() {
            Some(ClipboardPayload::Color(
                serde_json::from_value(v["color"].clone()).map_err(|e| e.to_string())?,
            ))
        } else {
            v.as_str().map(|s| {
                parse_clipboard_color(s)
                    .map(ClipboardPayload::Color)
                    .unwrap_or_else(|| ClipboardPayload::Text(s.into()))
            })
        })
    }
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<(), String> {
        match payload {
            ClipboardPayload::Image(r) => call(json!({"op":"write"}), &r.to_png_bytes()?),
            ClipboardPayload::Color([r, g, b, a]) => call(
                json!({"op":"write","color":[r,g,b,a],"text":format_hex([*r,*g,*b,255])}),
                &[],
            ),
            ClipboardPayload::Text(s) => call(json!({"op":"write","text":s}), &[]),
        }
        .map(drop)
    }
}
impl SecretStore for MacosPlatform {
    fn read_secret(&self, service: &str) -> Result<Option<String>, String> {
        Ok(call(json!({"op":"secret","account":service}), &[])?
            .as_str()
            .map(str::to_owned))
    }
    fn write_secret(&self, service: &str, value: Option<&str>) -> Result<(), String> {
        call(json!({"op":"secret","account":service,"value":value}), &[]).map(drop)
    }
}
impl PermissionService for MacosPlatform {
    fn permissions(&self) -> PermissionState {
        // Read C bools independently. Boxing AX Boolean or a C logical expression
        // as NSNumber produces JSON 0/1, not the booleans expected by serde.
        PermissionState {
            screen_capture: unsafe { sn_screen_capture_access() },
            accessibility: unsafe { sn_accessibility_access() },
        }
    }
    fn request_screen_capture(&self) -> Result<(), String> {
        call(json!({"op":"screen"}), &[]).map(drop)
    }
    fn request_accessibility(&self) -> Result<(), String> {
        call(json!({"op":"ax"}), &[]).map(drop)
    }
}
fn drag_dir() -> PathBuf {
    std::env::temp_dir().join("sance-drag")
}
fn write_drag(dir: &Path, png: &[u8]) -> std::io::Result<PathBuf> {
    use std::{io::Write, os::unix::fs::OpenOptionsExt};
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("sance-{}.png", new_entry_id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(png)?;
    Ok(path)
}
fn cleanup(dir: &Path) {
    if let Ok(files) = std::fs::read_dir(dir) {
        for f in files.flatten() {
            if f.file_name()
                .to_str()
                .and_then(|s| s.strip_prefix("sance-")?.strip_suffix(".png"))
                .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
}
pub fn cleanup_temp_drag_files() {
    cleanup(&drag_dir())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sn_drag_path(png: *const u8, length: usize) -> *mut c_char {
    catch_unwind(|| {
        // PinPanel holds the PNG's NSData until this function returns.
        let path = write_drag(&drag_dir(), unsafe {
            std::slice::from_raw_parts(png, length)
        })
        .ok()?;
        Some(CString::new(path.to_str()?).ok()?.into_raw())
    })
    .ok()
    .flatten()
    .unwrap_or(std::ptr::null_mut())
}
#[unsafe(no_mangle)]
unsafe extern "C" fn sn_drop_path(path: *mut c_char) {
    // Only the matching CString::into_raw allocation is returned here.
    drop(unsafe { CString::from_raw(path) })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permission_snapshot_matches_independent_system_checks() {
        unsafe extern "C" {
            fn CGPreflightScreenCaptureAccess() -> bool;
            fn AXIsProcessTrusted() -> u8;
        }
        let permissions = MacosPlatform.permissions();
        // These preflights do not request access or need an interactive session.
        let screen = unsafe { CGPreflightScreenCaptureAccess() };
        let ax = unsafe { AXIsProcessTrusted() } != 0;
        assert_eq!(
            json!(permissions),
            json!({"screen_capture": screen, "accessibility": ax})
        );
    }

    #[test]
    fn quartz_top_left() {
        assert_eq!(sn_flip(900., 800., 100.), 0.);
        assert_eq!(sn_flip(900., 900., 600.), -600.);
        assert_eq!(sn_flip(900., sn_flip(900., -50., 200.), 200.), -50.);
    }
    #[test]
    fn qr_preserves_vision_order() {
        assert_eq!(
            merge_qr(
                vec!["b".into(), "a".into(), "b".into()],
                vec!["a".into(), "c".into()]
            ),
            ["b", "a", "c"]
        );
    }
    #[test]
    fn recognition_boxes_round_trip() {
        let v = json!({"text":"相存","qr_payloads":["url"],"blocks":[],"codes":[{"text":"url","x":0.1,"y":0.2,"width":0.3,"height":0.3,"row":0}]});
        let ocr: OcrResult = serde_json::from_value(v.clone()).unwrap();
        assert_eq!(json!(ocr), v);
    }
    #[test]
    fn drag_cleanup_is_scoped() {
        let dir = std::env::temp_dir().join(new_entry_id());
        let png = Raster::from_rgba(1, 1, [1, 2, 3, 255])
            .unwrap()
            .to_png_bytes()
            .unwrap();
        let path = write_drag(&dir, &png).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), png);
        let other = dir.join("other.png");
        std::fs::write(&other, &png).unwrap();
        cleanup(&dir);
        assert!(!path.exists() && other.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn native_rejects_short_raster() {
        assert_eq!(
            call(json!({"op":"recognize","w":1,"h":2,"stride":4}), &[0; 4]).unwrap_err(),
            "invalid_raster"
        );
    }
    #[test]
    fn freeze_calibrates_axes_and_commits_only_once() {
        let ctx = u64::MAX - 1;
        let (tx, rx) = std::sync::mpsc::channel();
        CALLBACKS.lock().unwrap().insert(
            ctx,
            Context {
                sink: Arc::new(move |event| tx.send(event).unwrap()),
                target: Target::Capture(
                    Arc::new(FrozenDesktop {
                        session: 42,
                        frames: vec![],
                        candidates: vec![],
                    }),
                    None,
                ),
            },
        );
        let bounds = Rect {
            origin: Point { x: -1., y: 0. },
            width: 1.,
            height: 1.,
        };
        let bytes = [0, 0, 255, 255, 0, 0, 255, 255];
        assert!(unsafe { sn_frame(ctx, 9, bounds, bytes.as_ptr(), 2, 1) });
        let emit = |v: Value| {
            let s = CString::new(v.to_string()).unwrap();
            unsafe { sn_event(ctx, s.as_ptr()) };
        };
        emit(json!({"kind":"frozen","candidates":[{
            "level":"window","pid":19,"window_id":51,"source_app":"Editor",
            "rect":{"x":-200.,"y":-80.,"width":120.,"height":70.}
        }]}));
        let NativeEvent::Frozen(d) = rx.recv().unwrap() else {
            panic!()
        };
        assert_eq!((d.frames[0].scale_x, d.frames[0].scale_y), (2., 1.));
        let mut latch = Point {
            x: f64::NAN,
            y: f64::NAN,
        };
        let drag = Rect {
            origin: Point { x: -83., y: -14. },
            ..Default::default()
        };
        let snapped = unsafe { sn_snap(ctx, drag, &mut latch) };
        assert_eq!((snapped.x, snapped.y), (-80., -10.));
        assert_eq!((latch.x, latch.y), (-80., -10.));
        emit(json!({"kind":"preview","token":3,"translate":true,"rect":d.frames[0].bounds}));
        assert!(matches!(
            rx.recv().unwrap(),
            NativeEvent::CapturePreview {
                token: 3,
                translate: true,
                ..
            }
        ));
        for _ in 0..2 {
            emit(json!({"kind":"pin","rect":d.frames[0].bounds}));
        }
        let NativeEvent::CaptureCommitted {
            session: 42,
            action: CaptureAction::PinAndCopy,
            raster,
            ..
        } = rx.recv_timeout(std::time::Duration::from_secs(2)).unwrap()
        else {
            panic!()
        };
        assert_eq!(raster.sample_pixel(0, 0), Some([255, 0, 0, 255]));
        assert!(matches!(
            rx.recv_timeout(std::time::Duration::from_secs(2)),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected)
        ));
    }
    #[test]
    fn terminal_callback_removes_only_its_context() {
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = u64::MAX;
        CALLBACKS.lock().unwrap().insert(
            ctx,
            Context {
                sink: Arc::new(move |event| tx.send(event).unwrap()),
                target: Target::Pin("pin".into(), 71),
            },
        );
        for kind in ["retry", "closed", "close"] {
            let event = CString::new(json!({"kind":kind}).to_string()).unwrap();
            unsafe { sn_event(ctx, event.as_ptr()) };
        }
        assert!(matches!(
            rx.try_recv(),
            Ok(NativeEvent::Pin {
                generation: 71,
                event: PinEvent::RetryTranslation,
                ..
            })
        ));
        assert!(matches!(
            rx.try_recv(),
            Ok(NativeEvent::PinClosed { generation: 71, .. })
        ));
        assert!(rx.try_recv().is_err());
    }
}
