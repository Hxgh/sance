use super::capture::{Desktop, Surface};
use super::*;
use crate::core::recording::RecordingFormat;
use crate::core::snap::{detect_edge_rect, snap_drag};
use crate::platform::OcrBlock;
use ::windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Shell::ShellExecuteW;

thread_local! {
    static ACTIVE: RefCell<Option<Rc<RefCell<Overlay>>>> = const { RefCell::new(None) };
}

const BAR_COUNT: usize = 14;
const BAR_CELL: f32 = 30.0;
const BAR_PAD: f32 = 4.0;
const BAR_GAP: f32 = 7.0;
const BAR_H: f32 = 34.0;
const SUB_H: f32 = 34.0;
const BAR_W: f32 = BAR_PAD * 2.0 + BAR_CELL * BAR_COUNT as f32 + BAR_GAP * 4.0;
const ID_TEXT_EDIT: usize = 4001;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    None = 0,
    Rect = 1,
    Arrow = 2,
    Pen = 3,
    Mosaic = 4,
    Text = 5,
    Record = 6,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RedactStyle {
    Mosaic = 0,
    Frosted = 1,
    Solid = 2,
}

#[derive(Clone)]
struct Annotation {
    kind: Tool,
    redact_style: RedactStyle,
    redact_strength: f64,
    brush_radius: f32,
    mosaic_rect: bool,
    size_index: u8,
    color_index: u8,
    start: (f32, f32),
    end: (f32, f32),
    points: Vec<(f32, f32)>,
    text: String,
    font_size: f32,
}

#[derive(Clone)]
struct HoverTip {
    text: String,
    anchor: D2D_RECT_F,
}

struct TextEditor {
    hwnd: HWND,
    display_idx: usize,
    origin: (f32, f32), // global desktop coords
    font: HFONT,
    brush: HBRUSH,
    color_index: u8,
    size_index: u8,
    font_size: f32,
}

impl Drop for TextEditor {
    fn drop(&mut self) {
        unsafe {
            if !self.hwnd.is_null() {
                DestroyWindow(self.hwnd);
            }
            if !self.font.is_null() {
                DeleteObject(self.font as HGDIOBJ);
            }
            if !self.brush.is_null() {
                DeleteObject(self.brush as HGDIOBJ);
            }
        }
    }
}

struct Display {
    h: HWND,
    dim: Vec<u8>,
    previous: Option<RECT>,
    lens: Option<RECT>,
    canvas: Surface,
    bar: D2D_RECT_F,
    sub_bar: D2D_RECT_F,
    slider_rect: D2D_RECT_F,
    placed_below: bool,
}

struct Overlay {
    desktop: Desktop,
    sink: EventSink,
    displays: Vec<Display>,
    controls: bool,
    english: bool,
    pin_shortcut: String,
    accent: D2D1_COLOR_F,
    tools: CaptureTools,
    active_tool: Tool,
    active_size: u8,
    active_color: u8,
    mosaic_style: RedactStyle,
    mosaic_brush: bool,
    redact_strength: f64,
    point: POINT,
    selection: LogicalRect,
    candidate: Option<usize>,
    resolved: Option<(LogicalRect, Option<String>)>,
    locked: bool,
    drag: Option<POINT>,
    drag_start: Option<(POINT, LogicalRect)>,
    grip: Option<usize>,
    drawing: Option<Annotation>,
    dragging_slider: bool,
    annotations: Vec<Annotation>,
    redo_stack: Vec<Annotation>,
    editor: Option<TextEditor>,
    reader: Option<ui::ReaderState>,
    translations: Vec<OverlayBlock>,
    translated: bool,
    translating: bool,
    preview_token: u64,
    notice: Option<(String, Instant)>,
    hover_action: Option<usize>,
    hover_tip: Option<HoverTip>,
    latches: [Option<f64>; 2],
    choices: Vec<LogicalRect>,
    index: usize,
    reply: Option<mpsc::Receiver<Vec<LogicalRect>>>,
    changed: Instant,
    pending: bool,
    manual_region: Option<LogicalRect>,
}

fn area(r: LogicalRect) -> RECT {
    rect(
        r.x.round() as i32,
        r.y.round() as i32,
        r.width.round() as i32,
        r.height.round() as i32,
    )
}
fn point_rect(p: POINT) -> LogicalRect {
    LogicalRect {
        x: p.x.into(),
        y: p.y.into(),
        width: 1.,
        height: 1.,
    }
}
fn handles(r: RECT) -> [(i32, i32); 8] {
    let (a, b, c, d) = (r.left, r.top, r.right, r.bottom);
    let (x, y) = ((a + c) / 2, (b + d) / 2);
    [
        (a, b),
        (x, b),
        (c, b),
        (c, y),
        (c, d),
        (x, d),
        (a, d),
        (a, y),
    ]
}
fn is_empty_rect(r: D2D_RECT_F) -> bool {
    r.right <= r.left || r.bottom <= r.top
}
fn bar_btn_rect(bar: D2D_RECT_F, index: usize, scale: f32) -> D2D_RECT_F {
    let gap_count = (usize::from(index >= 5)
        + usize::from(index >= 7)
        + usize::from(index >= 9)
        + usize::from(index >= 13)) as f32;
    let x = bar.left + (BAR_PAD + index as f32 * BAR_CELL + BAR_GAP * gap_count) * scale;
    ui::rect_f(
        x,
        bar.top + 3.0 * scale,
        BAR_CELL * scale,
        (BAR_H - 6.0) * scale,
    )
}
fn stroke_width_for(size_index: u8, scale: f32) -> f32 {
    match size_index {
        0 => 1.8 * scale,
        2 => 5.0 * scale,
        _ => 3.0 * scale,
    }
}
fn font_size_for(size_index: u8, scale: f32) -> f32 {
    match size_index {
        0 => 13.0 * scale,
        2 => 24.0 * scale,
        _ => 18.0 * scale,
    }
}
fn brush_radius_for(strength: f64, scale: f32) -> f32 {
    (8.0 + strength.clamp(0.05, 1.0) as f32 * 26.0) * scale
}
fn palette_color(accent: D2D1_COLOR_F, idx: u8) -> D2D1_COLOR_F {
    match idx {
        0 => accent,
        1 => ui::rgba(220, 38, 38, 1.0),
        2 => ui::rgba(14, 165, 233, 1.0),
        3 => ui::rgba(16, 185, 129, 1.0),
        4 => ui::rgba(248, 250, 252, 1.0),
        _ => ui::rgba(29, 78, 216, 1.0),
    }
}
fn solid_shade(idx: u8) -> [u8; 3] {
    match idx {
        1 => [113, 113, 122],
        2 => [228, 228, 231],
        _ => [24, 24, 27],
    }
}
fn color_to_colorref(c: D2D1_COLOR_F) -> u32 {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    r | (g << 8) | (b << 16)
}
fn redact_style_from_u8(v: u8) -> RedactStyle {
    match v {
        0 => RedactStyle::Mosaic,
        2 => RedactStyle::Solid,
        _ => RedactStyle::Frosted,
    }
}
fn sub_bar_width(tool: Tool, style: RedactStyle, scale: f32) -> f32 {
    match tool {
        Tool::Record => (BAR_PAD * 2.0 + 58.0 * 2.0 + BAR_GAP) * scale,
        Tool::Mosaic => {
            let right_w = if style == RedactStyle::Solid {
                22.0 * 3.0
            } else {
                122.0
            };
            (BAR_PAD * 2.0 + BAR_CELL * 5.0 + BAR_GAP * 2.0 + right_w) * scale
        }
        _ => (BAR_PAD * 2.0 + 22.0 * 9.0 + BAR_GAP) * scale,
    }
}

fn bar_tooltip(
    index: usize,
    english: bool,
    pin_shortcut: &str,
    reader_on: bool,
    trans_on: bool,
    record_err: Option<&str>,
) -> &'static str {
    let _ = pin_shortcut;
    if index == 12 && record_err.is_some() {
        return if english {
            "Recording unavailable"
        } else {
            "当前不可录制"
        };
    }
    if english {
        match index {
            0 => "Rectangle (1)",
            1 => "Arrow (2)",
            2 => "Pen (3)",
            3 => "Redact (4)",
            4 => "Text (5)",
            5 => "Undo (Ctrl+Z)",
            6 => "Redo (Ctrl+Y)",
            7 => {
                if reader_on {
                    "Exit text select"
                } else {
                    "Select text"
                }
            }
            8 => {
                if trans_on {
                    "Show original"
                } else {
                    "Translate"
                }
            }
            9 => "Copy (Enter)",
            10 => "Pin (F3)",
            11 => "Save (Ctrl+S)",
            12 => "Record MP4 / GIF",
            13 => "Cancel (Esc)",
            _ => "",
        }
    } else {
        match index {
            0 => "矩形 1",
            1 => "箭头 2",
            2 => "画笔 3",
            3 => "打码 4",
            4 => "文字 5",
            5 => "撤销 Ctrl+Z",
            6 => "重做 Ctrl+Y",
            7 => {
                if reader_on {
                    "关闭划字"
                } else {
                    "划字复制"
                }
            }
            8 => {
                if trans_on {
                    "取消翻译"
                } else {
                    "翻译"
                }
            }
            9 => "复制 Enter",
            10 => "贴图 F3",
            11 => "保存 Ctrl+S",
            12 => "录屏 / GIF",
            13 => "取消 Esc",
            _ => "",
        }
    }
}

fn pin_tooltip_text(english: bool, pin_shortcut: &str) -> String {
    if pin_shortcut.is_empty() {
        if english {
            "Pin".into()
        } else {
            "贴图".into()
        }
    } else if english {
        format!("Pin {pin_shortcut}")
    } else {
        format!("贴图 {pin_shortcut}")
    }
}

// ---------------------------------------------------------------------------
// Fast pixel redaction (Mosaic / Frosted Blur / Solid) directly in BGRA
// ---------------------------------------------------------------------------

fn blur_box_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let denom = (r * 2 + 1) as u32;
    for y in 0..h {
        let row = y * w * 4;
        let mut sum = [0u32; 3];
        for i in -(r as isize)..=(r as isize) {
            let x = i.clamp(0, w as isize - 1) as usize;
            let p = row + x * 4;
            sum[0] += u32::from(src[p]);
            sum[1] += u32::from(src[p + 1]);
            sum[2] += u32::from(src[p + 2]);
        }
        for x in 0..w {
            let o = row + x * 4;
            dst[o] = (sum[0] / denom) as u8;
            dst[o + 1] = (sum[1] / denom) as u8;
            dst[o + 2] = (sum[2] / denom) as u8;
            dst[o + 3] = 255;
            let old_x = (x as isize - r as isize).max(0) as usize;
            let new_x = (x + r + 1).min(w - 1);
            let po = row + old_x * 4;
            let pn = row + new_x * 4;
            sum[0] = sum[0] + u32::from(src[pn]) - u32::from(src[po]);
            sum[1] = sum[1] + u32::from(src[pn + 1]) - u32::from(src[po + 1]);
            sum[2] = sum[2] + u32::from(src[pn + 2]) - u32::from(src[po + 2]);
        }
    }
}

fn blur_box_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let denom = (r * 2 + 1) as u32;
    for x in 0..w {
        let mut sum = [0u32; 3];
        for i in -(r as isize)..=(r as isize) {
            let y = i.clamp(0, h as isize - 1) as usize;
            let p = (y * w + x) * 4;
            sum[0] += u32::from(src[p]);
            sum[1] += u32::from(src[p + 1]);
            sum[2] += u32::from(src[p + 2]);
        }
        for y in 0..h {
            let o = (y * w + x) * 4;
            dst[o] = (sum[0] / denom) as u8;
            dst[o + 1] = (sum[1] / denom) as u8;
            dst[o + 2] = (sum[2] / denom) as u8;
            dst[o + 3] = 255;
            let old_y = (y as isize - r as isize).max(0) as usize;
            let new_y = (y + r + 1).min(h - 1);
            let po = (old_y * w + x) * 4;
            let pn = (new_y * w + x) * 4;
            sum[0] = sum[0] + u32::from(src[pn]) - u32::from(src[po]);
            sum[1] = sum[1] + u32::from(src[pn + 1]) - u32::from(src[po + 1]);
            sum[2] = sum[2] + u32::from(src[pn + 2]) - u32::from(src[po + 2]);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_redaction_to_buffer(
    buf: &mut [u8],
    src_bgra: &[u8],
    bw: usize,
    bh: usize,
    ox: f32,
    oy: f32,
    ann: &Annotation,
    scale: f32,
) {
    if bw == 0 || bh == 0 {
        return;
    }
    let mask_bounds = if ann.mosaic_rect {
        let x0 = (ann.start.0.min(ann.end.0) - ox)
            .floor()
            .clamp(0.0, bw as f32) as usize;
        let y0 = (ann.start.1.min(ann.end.1) - oy)
            .floor()
            .clamp(0.0, bh as f32) as usize;
        let x1 = (ann.start.0.max(ann.end.0) - ox)
            .ceil()
            .clamp(0.0, bw as f32) as usize;
        let y1 = (ann.start.1.max(ann.end.1) - oy)
            .ceil()
            .clamp(0.0, bh as f32) as usize;
        (x0, y0, x1, y1)
    } else if !ann.points.is_empty() {
        let rad = ann.brush_radius;
        let mut x0 = f32::INFINITY;
        let mut y0 = f32::INFINITY;
        let mut x1 = f32::NEG_INFINITY;
        let mut y1 = f32::NEG_INFINITY;
        for &(px, py) in &ann.points {
            x0 = x0.min(px - ox - rad);
            y0 = y0.min(py - oy - rad);
            x1 = x1.max(px - ox + rad);
            y1 = y1.max(py - oy + rad);
        }
        (
            x0.floor().clamp(0.0, bw as f32) as usize,
            y0.floor().clamp(0.0, bh as f32) as usize,
            x1.ceil().clamp(0.0, bw as f32) as usize,
            y1.ceil().clamp(0.0, bh as f32) as usize,
        )
    } else {
        return;
    };
    let (x0, y0, x1, y1) = mask_bounds;
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let hit = |x: usize, y: usize| -> bool {
        if ann.mosaic_rect {
            return true;
        }
        let fx = x as f32 + ox;
        let fy = y as f32 + oy;
        let r2 = ann.brush_radius * ann.brush_radius;
        if ann.points.len() == 1 {
            let (px, py) = ann.points[0];
            let dx = fx - px;
            let dy = fy - py;
            return dx * dx + dy * dy <= r2;
        }
        for pair in ann.points.windows(2) {
            let (ax, ay) = pair[0];
            let (bx, by) = pair[1];
            let abx = bx - ax;
            let aby = by - ay;
            let len2 = abx * abx + aby * aby;
            let t = if len2 > 0.001 {
                (((fx - ax) * abx + (fy - ay) * aby) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let dx = fx - (ax + abx * t);
            let dy = fy - (ay + aby * t);
            if dx * dx + dy * dy <= r2 {
                return true;
            }
        }
        false
    };

    match ann.redact_style {
        RedactStyle::Solid => {
            let [r, g, b] = solid_shade(ann.size_index);
            for y in y0..y1 {
                let row = y * bw * 4;
                for x in x0..x1 {
                    if hit(x, y) {
                        let p = row + x * 4;
                        buf[p] = b;
                        buf[p + 1] = g;
                        buf[p + 2] = r;
                        buf[p + 3] = 255;
                    }
                }
            }
        }
        RedactStyle::Mosaic => {
            let cell = ((4.0 + ann.redact_strength.clamp(0.05, 1.0) as f32 * 26.0) * scale)
                .round()
                .max(3.0) as usize;
            let mut by = (y0 / cell) * cell;
            while by < y1 {
                let ey = (by + cell).min(bh);
                let mut bx = (x0 / cell) * cell;
                while bx < x1 {
                    let ex = (bx + cell).min(bw);
                    let mut sum = [0u32; 3];
                    let mut cnt = 0u32;
                    for sy in by..ey {
                        let row = sy * bw * 4;
                        for sx in bx..ex {
                            let p = row + sx * 4;
                            sum[0] += u32::from(src_bgra[p]);
                            sum[1] += u32::from(src_bgra[p + 1]);
                            sum[2] += u32::from(src_bgra[p + 2]);
                            cnt += 1;
                        }
                    }
                    let n = cnt.max(1);
                    let avg = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
                    let py0 = by.max(y0);
                    let py1 = ey.min(y1);
                    let px0 = bx.max(x0);
                    let px1 = ex.min(x1);
                    for sy in py0..py1 {
                        let row = sy * bw * 4;
                        for sx in px0..px1 {
                            if hit(sx, sy) {
                                let p = row + sx * 4;
                                buf[p] = avg[0];
                                buf[p + 1] = avg[1];
                                buf[p + 2] = avg[2];
                                buf[p + 3] = 255;
                            }
                        }
                    }
                    bx += cell;
                }
                by += cell;
            }
        }
        RedactStyle::Frosted => {
            let rad = ((2.0 + ann.redact_strength.clamp(0.05, 1.0) as f32 * 14.0) * scale)
                .round()
                .max(2.0) as usize;
            let pad = (rad * 2).min(40);
            let px0 = x0.saturating_sub(pad);
            let py0 = y0.saturating_sub(pad);
            let px1 = (x1 + pad).min(bw);
            let py1 = (y1 + pad).min(bh);
            let sw = px1 - px0;
            let sh = py1 - py0;
            let mut a = vec![0u8; sw * sh * 4];
            let mut b = vec![0u8; sw * sh * 4];
            for sy in 0..sh {
                let srow = (py0 + sy) * bw * 4 + px0 * 4;
                let drow = sy * sw * 4;
                a[drow..drow + sw * 4].copy_from_slice(&src_bgra[srow..srow + sw * 4]);
            }
            for _ in 0..2 {
                blur_box_h(&a, &mut b, sw, sh, rad.min(sw.saturating_sub(1).max(1)));
                blur_box_v(&b, &mut a, sw, sh, rad.min(sh.saturating_sub(1).max(1)));
            }
            // Subtle frosted veil keeps light/dark regions readable and smooth.
            for sy in y0..y1 {
                let srow = (sy - py0) * sw * 4;
                let drow = sy * bw * 4;
                for sx in x0..x1 {
                    if hit(sx, sy) {
                        let sp = srow + (sx - px0) * 4;
                        let dp = drow + sx * 4;
                        buf[dp] = ((u16::from(a[sp]) * 238 + 250 * 17) / 255) as u8;
                        buf[dp + 1] = ((u16::from(a[sp + 1]) * 238 + 250 * 17) / 255) as u8;
                        buf[dp + 2] = ((u16::from(a[sp + 2]) * 238 + 250 * 17) / 255) as u8;
                        buf[dp + 3] = 255;
                    }
                }
            }
        }
    }
}

fn draw_vector_annotation(
    ctx: &mut ui::D2dCtx,
    ann: &Annotation,
    ox: f32,
    oy: f32,
    accent: D2D1_COLOR_F,
    scale: f32,
) {
    let color = palette_color(accent, ann.color_index);
    let sw = stroke_width_for(ann.size_index, scale);
    match ann.kind {
        Tool::Rect => {
            let x0 = ann.start.0.min(ann.end.0) - ox;
            let y0 = ann.start.1.min(ann.end.1) - oy;
            let x1 = ann.start.0.max(ann.end.0) - ox;
            let y1 = ann.start.1.max(ann.end.1) - oy;
            if x1 - x0 >= 1.0 && y1 - y0 >= 1.0 {
                ctx.stroke_round_rect(
                    D2D_RECT_F {
                        left: x0,
                        top: y0,
                        right: x1,
                        bottom: y1,
                    },
                    2.5 * scale,
                    color,
                    sw,
                );
            }
        }
        Tool::Arrow => {
            let (x0, y0) = (ann.start.0 - ox, ann.start.1 - oy);
            let (x1, y1) = (ann.end.0 - ox, ann.end.1 - oy);
            let dx = x1 - x0;
            let dy = y1 - y0;
            let len = (dx * dx + dy * dy).sqrt();
            if len < 2.0 {
                return;
            }
            let head = (10.0 * scale + sw * 2.2).min(len * 0.65);
            let wing = head * 0.52;
            let ux = dx / len;
            let uy = dy / len;
            let bx = x1 - ux * head;
            let by = y1 - uy * head;
            let px = -uy * wing;
            let py = ux * wing;
            ctx.draw_line(
                (x0, y0),
                (bx + ux * head * 0.25, by + uy * head * 0.25),
                color,
                sw,
            );
            ctx.fill_polygon(&[(x1, y1), (bx + px, by + py), (bx - px, by - py)], color);
        }
        Tool::Pen => {
            let pts: Vec<(f32, f32)> = ann.points.iter().map(|&(x, y)| (x - ox, y - oy)).collect();
            if pts.len() == 1 {
                ctx.fill_ellipse(pts[0].0, pts[0].1, sw * 0.5, sw * 0.5, color);
            } else {
                ctx.draw_polyline(&pts, color, sw, false);
            }
        }
        Tool::Text if !ann.text.is_empty() => {
            let x = ann.start.0 - ox;
            let y = ann.start.1 - oy;
            let max_w = 1200.0 * scale;
            let (tw, th) = ctx.measure_text(
                &ann.text,
                ann.font_size,
                ui::font_weight_semibold(),
                false,
                max_w,
                true,
            );
            ctx.draw_text(
                &ann.text,
                ui::rect_f(x, y, tw + 8.0 * scale, th + 6.0 * scale),
                ann.font_size,
                ui::font_weight_semibold(),
                color,
                false,
                false,
                true,
                false,
            );
        }
        _ => {}
    }
}

fn draw_mosaic_preview_stroke(
    ctx: &mut ui::D2dCtx,
    ann: &Annotation,
    ox: f32,
    oy: f32,
    accent: D2D1_COLOR_F,
    scale: f32,
) {
    if ann.mosaic_rect {
        let x0 = ann.start.0.min(ann.end.0) - ox;
        let y0 = ann.start.1.min(ann.end.1) - oy;
        let x1 = ann.start.0.max(ann.end.0) - ox;
        let y1 = ann.start.1.max(ann.end.1) - oy;
        ctx.stroke_rect(
            D2D_RECT_F {
                left: x0,
                top: y0,
                right: x1,
                bottom: y1,
            },
            D2D1_COLOR_F { a: 0.72, ..accent },
            (1.0 * scale).max(1.0),
        );
    }
}

impl Overlay {
    fn frame(&self, p: POINT) -> Option<usize> {
        self.desktop
            .frozen
            .frames
            .iter()
            .position(|f| contains(area(f.bounds), p))
    }
    fn hit(&self) -> Option<usize> {
        self.desktop
            .frozen
            .candidates
            .iter()
            .position(|c| contains(area(c.rect), self.point))
    }
    fn set_notice(&mut self, text: impl Into<String>, secs: f32) {
        self.notice = Some((text.into(), Instant::now() + Duration::from_secs_f32(secs)));
    }
    fn current_notice(&self) -> Option<&str> {
        self.notice
            .as_ref()
            .filter(|(_, until)| Instant::now() < *until)
            .map(|(s, _)| s.as_str())
    }
    fn record_display(&self) -> Option<String> {
        let r = area(self.selection);
        if self.selection.width < 16.0 || self.selection.height < 16.0 {
            return None;
        }
        self.desktop.frozen.frames.iter().find_map(|f| {
            let b = area(f.bounds);
            (r.left >= b.left && r.right <= b.right && r.top >= b.top && r.bottom <= b.bottom)
                .then(|| f.display_id.clone())
        })
    }
    fn record_restriction(&self) -> Option<&'static str> {
        if !self.annotations.is_empty() || self.translated || self.editor.is_some() {
            return Some(if self.english {
                "Clear annotations before recording"
            } else {
                "请先撤销标注或译文再录制"
            });
        }
        if self.selection.width < 16.0 || self.selection.height < 16.0 {
            return Some(if self.english {
                "Selection is too small to record"
            } else {
                "选区过小，无法录制"
            });
        }
        if self.record_display().is_none() {
            return Some(if self.english {
                "Cross-display recording is not supported"
            } else {
                "暂不支持跨屏录制"
            });
        }
        None
    }
    fn active_display(&self) -> Option<usize> {
        let r = area(self.selection);
        self.frame(POINT {
            x: r.right - 1,
            y: r.bottom - 1,
        })
        .or_else(|| {
            self.frame(POINT {
                x: r.left,
                y: r.top,
            })
        })
    }
    fn sync_toolbars(&mut self) {
        for d in &mut self.displays {
            d.bar = D2D_RECT_F::default();
            d.sub_bar = D2D_RECT_F::default();
            d.slider_rect = D2D_RECT_F::default();
        }
        if !self.locked || self.drag.is_some() {
            return;
        }
        let Some(i) = self.active_display() else {
            return;
        };
        let scale = self.desktop.scales[i] as f32;
        let b = area(self.desktop.frozen.frames[i].bounds);
        let bw = (b.right - b.left) as f32;
        let bh = (b.bottom - b.top) as f32;
        let r = area(self.selection);
        let rt = (r.top - b.top) as f32;
        let rr = (r.right - b.left) as f32;
        let rb = (r.bottom - b.top) as f32;
        let bar_w = (BAR_W * scale).min(bw - 8.0 * scale);
        let bar_h = BAR_H * scale;
        let sub_h = SUB_H * scale;
        let gap = 6.0 * scale;
        let extra = if self.active_tool != Tool::None {
            sub_h + gap
        } else {
            0.0
        };
        let (bar_y, placed_below) = if rb + gap + bar_h + extra <= bh - 4.0 * scale {
            (rb + gap, true)
        } else if rt - gap - bar_h - extra >= 4.0 * scale {
            (rt - gap - bar_h, false)
        } else {
            ((bh - gap - bar_h - extra).max(4.0 * scale), false)
        };
        let bar_x = (rr - bar_w).clamp(4.0 * scale, (bw - bar_w - 4.0 * scale).max(4.0 * scale));
        let bar = ui::rect_f(bar_x, bar_y, bar_w, bar_h);
        let mut sub_bar = D2D_RECT_F::default();
        let mut slider_rect = D2D_RECT_F::default();
        if self.active_tool != Tool::None {
            let sw =
                sub_bar_width(self.active_tool, self.mosaic_style, scale).min(bw - 8.0 * scale);
            let sy = if placed_below {
                bar.bottom + gap
            } else {
                bar.top - sub_h - gap
            };
            let sx = (bar.right - sw).clamp(4.0 * scale, (bw - sw - 4.0 * scale).max(4.0 * scale));
            sub_bar = ui::rect_f(sx, sy, sw, sub_h);
            if self.active_tool == Tool::Mosaic && self.mosaic_style != RedactStyle::Solid {
                let lx = sub_bar.left + (BAR_PAD + BAR_CELL * 5.0 + BAR_GAP * 2.0 + 6.0) * scale;
                let lw = 74.0 * scale;
                slider_rect = ui::rect_f(lx, sub_bar.top + 8.0 * scale, lw, sub_h - 16.0 * scale);
            }
        }
        let d = &mut self.displays[i];
        d.bar = bar;
        d.sub_bar = sub_bar;
        d.slider_rect = slider_rect;
        d.placed_below = placed_below;
    }

    fn redraw_all(&mut self) {
        self.sync_toolbars();
        for d in &mut self.displays {
            d.previous = None;
            d.lens = None;
            unsafe {
                InvalidateRect(d.h, null(), 0);
            }
        }
    }

    fn redraw_lens(&mut self) {
        let cursor_i = self.frame(self.point);
        for (i, d) in self.displays.iter_mut().enumerate() {
            let scale = self.desktop.scales[i] as f32;
            unsafe {
                if let Some(old) = d.lens.take() {
                    InvalidateRect(d.h, &old, 0);
                }
                if cursor_i == Some(i) && (!self.locked || self.drag.is_some()) {
                    let b = area(self.desktop.frozen.frames[i].bounds);
                    let w = (180.0 * scale).ceil() as i32;
                    let h = (210.0 * scale).ceil() as i32;
                    let px = self.point.x - b.left;
                    let py = self.point.y - b.top;
                    let left = (px - w).max(0);
                    let top = (py - h).max(0);
                    let lens = rect(left, top, w * 2, h * 2);
                    InvalidateRect(d.h, &lens, 0);
                    d.lens = Some(lens);
                }
            }
        }
    }

    fn redraw(&mut self) {
        if self.locked && self.drag.is_none() {
            self.redraw_all();
            return;
        }
        self.sync_toolbars();
        let selection = area(self.selection);
        self.redraw_lens();
        for (i, d) in self.displays.iter_mut().enumerate() {
            let scale = self.desktop.scales[i] as f32;
            let b = area(self.desktop.frozen.frames[i].bounds);
            let mut dirty = RECT::default();
            unsafe {
                if IntersectRect(&mut dirty, &selection, &b) != 0 {
                    dirty.left -= (8.0 * scale).ceil() as i32;
                    dirty.top -= (38.0 * scale).ceil() as i32;
                    dirty.right = (dirty.right + (8.0 * scale).ceil() as i32)
                        .max(selection.left + (280.0 * scale).ceil() as i32);
                    dirty.bottom = (dirty.bottom + (8.0 * scale).ceil() as i32)
                        .max(b.top + (34.0 * scale).ceil() as i32);
                }
                OffsetRect(&mut dirty, -b.left, -b.top);
                let next = (dirty.right > dirty.left && dirty.bottom > dirty.top).then_some(dirty);
                if let Some(old) = std::mem::replace(&mut d.previous, next) {
                    InvalidateRect(d.h, &old, 0);
                }
                if let Some(r) = next {
                    InvalidateRect(d.h, &r, 0);
                }
            }
        }
    }

    fn source(&self) -> Option<String> {
        if let Some((r, app)) = &self.resolved
            && *r == self.selection
        {
            return app.clone();
        }
        resolve_source_app(&self.desktop.frozen.candidates, self.selection)
    }

    fn hover(&mut self, p: POINT) {
        let previous = self.candidate;
        self.point = p;
        self.candidate = self.hit();
        if !down(VK_CONTROL)
            && previous == self.candidate
            && contains(area(self.selection), p)
            && (self.manual_region.is_some_and(|r| contains(area(r), p))
                || previous.is_some_and(|i| {
                    self.desktop.frozen.candidates[i].rect != self.selection
                        && !self.choices.is_empty()
                }))
        {
            return;
        }
        self.manual_region = None;
        self.changed = Instant::now();
        self.pending = false;
        self.reply = None;
        self.index = 0;
        self.choices.clear();
        self.selection = point_rect(p);
        if down(VK_CONTROL) {
            return;
        }
        if let Some(i) = self.candidate {
            self.choices.push(self.desktop.frozen.candidates[i].rect)
        }
        if self.choices.is_empty()
            && let Some(i) = self.frame(p)
        {
            self.choices.push(self.desktop.frozen.frames[i].bounds)
        }
        if let Some(&r) = self.choices.first() {
            self.selection = r
        }
        self.pending = true;
    }

    fn tick(&mut self) {
        if let Some((_, until)) = &self.notice
            && Instant::now() >= *until
        {
            self.notice = None;
            self.redraw_all();
        }
        if self.locked || self.drag.is_some() || down(VK_CONTROL) {
            return;
        }
        if self.pending && self.changed.elapsed() >= Duration::from_millis(85) {
            self.pending = false;
            let p = self.point;
            if self.controls
                && let Some(i) = self.candidate
            {
                let (tx, rx) = mpsc::channel();
                capture::query(capture::Query {
                    handle: self.desktop.handles[i],
                    point: p,
                    time: Instant::now(),
                    reply: tx,
                });
                self.reply = Some(rx);
            }
            if let Some(i) = self.frame(p) {
                let f = &self.desktop.frozen.frames[i];
                let b = area(f.bounds);
                let r = &f.raster;
                let limit = area(self.selection);
                if let Some((x, y, w, h)) = detect_edge_rect(
                    r,
                    ((p.x - b.left) as u32, (p.y - b.top) as u32),
                    (
                        (limit.left - b.left).max(0) as u32,
                        (limit.top - b.top).max(0) as u32,
                        (limit.right - limit.left.max(b.left)).max(0) as u32,
                        (limit.bottom - limit.top.max(b.top)).max(0) as u32,
                    ),
                ) {
                    let edge = LogicalRect {
                        x: f.bounds.x + x as f64,
                        y: f.bounds.y + y as f64,
                        width: w.into(),
                        height: h.into(),
                    };
                    if self.candidate.is_some() {
                        self.choices.push(edge);
                    } else if edge.area() < self.selection.area() {
                        self.choices.insert(0, edge);
                        self.selection = edge;
                        self.redraw();
                    }
                }
            }
        }
        if let Some(mut list) = self.reply.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.reply = None;
            if let Some(&window) = self.choices.first() {
                list.retain(|r| {
                    r.x >= window.x
                        && r.y >= window.y
                        && r.x + r.width <= window.x + window.width
                        && r.y + r.height <= window.y + window.height
                        && r.area() < 0.9 * window.area()
                });
                if !list.is_empty() {
                    list.push(window);
                    list.dedup();
                    self.choices = list;
                    self.index = 0;
                    self.selection = self.choices[0];
                    self.redraw();
                }
            }
        }
    }

    fn cycle(&mut self, forward: bool) {
        let n = self.choices.len();
        if self.locked || self.drag.is_some() || n < 2 {
            return;
        }
        self.manual_region = Some(self.selection);
        self.index = (self.index + if forward { 1 } else { n - 1 }) % n;
        self.selection = self.choices[self.index];
        self.pending = false;
        self.reply = None;
        self.redraw()
    }

    fn current_tools(&self) -> CaptureTools {
        let mut t = self.tools.clone();
        t.default_redact_style = self.mosaic_style as u8;
        t.default_redact_brush = self.mosaic_brush;
        t.default_redact_strength = self.redact_strength;
        t.default_annotation_size = self.active_size;
        t.default_annotation_color = 0;
        t.normalize();
        t
    }

    fn select_tool(&mut self, tool: Tool) {
        self.commit_text_editor();
        if tool == Tool::Record
            && let Some(msg) = self.record_restriction()
        {
            self.set_notice(msg, 2.2);
            self.active_tool = Tool::None;
            self.redraw_all();
            return;
        }
        if self.reader.is_some() && tool != Tool::None {
            self.reader = None;
        }
        self.active_tool = if self.active_tool == tool {
            Tool::None
        } else {
            tool
        };
        self.hover_tip = None;
        self.redraw_all();
    }

    fn undo(&mut self) {
        if self.editor.is_some() {
            self.cancel_text_editor();
            return;
        }
        if let Some(a) = self.annotations.pop() {
            self.redo_stack.push(a);
            self.redraw_all();
        }
    }

    fn redo(&mut self) {
        if let Some(a) = self.redo_stack.pop() {
            self.annotations.push(a);
            self.redraw_all();
        }
    }

    fn start_preview(&mut self, translate: bool) {
        self.commit_text_editor();
        if translate {
            if self.translated || self.translating {
                self.translated = false;
                self.translating = false;
                self.translations.clear();
                self.preview_token = self.preview_token.wrapping_add(1);
                self.notice = None;
                self.redraw_all();
                return;
            }
            self.reader = None;
            self.active_tool = Tool::None;
            self.translating = true;
            self.translated = false;
            self.translations.clear();
            self.preview_token = self.preview_token.wrapping_add(1);
            self.set_notice(
                if self.english {
                    "Translating…"
                } else {
                    "翻译中…"
                },
                15.0,
            );
            emit(
                &self.sink,
                NativeEvent::CapturePreview {
                    desktop: self.desktop.frozen.clone(),
                    rect: self.selection,
                    token: self.preview_token,
                    translate: true,
                },
            );
            self.redraw_all();
        } else {
            if self.reader.is_some() {
                self.reader = None;
                self.preview_token = self.preview_token.wrapping_add(1);
                self.notice = None;
                self.redraw_all();
                return;
            }
            self.translated = false;
            self.translating = false;
            self.translations.clear();
            self.active_tool = Tool::None;
            self.preview_token = self.preview_token.wrapping_add(1);
            self.set_notice(
                if self.english {
                    "Recognizing…"
                } else {
                    "识别中…"
                },
                12.0,
            );
            emit(
                &self.sink,
                NativeEvent::CapturePreview {
                    desktop: self.desktop.frozen.clone(),
                    rect: self.selection,
                    token: self.preview_token,
                    translate: false,
                },
            );
            self.redraw_all();
        }
    }

    fn apply_preview(&mut self, token: u64, result: serde_json::Value) {
        if token != self.preview_token {
            return;
        }
        self.notice = None;
        if let Some(arr) = result.get("translations") {
            self.translating = false;
            let blocks: Vec<OverlayBlock> = serde_json::from_value(arr.clone()).unwrap_or_default();
            if blocks.is_empty() {
                self.translated = false;
                self.set_notice(
                    if self.english {
                        "Translation unavailable"
                    } else {
                        "翻译暂不可用"
                    },
                    2.2,
                );
            } else {
                self.translations = blocks;
                self.translated = true;
            }
            self.redraw_all();
            return;
        }
        let lines: Vec<OcrBlock> = result
            .get("blocks")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        let codes: Vec<OcrBlock> = result
            .get("codes")
            .and_then(|v| serde_json::from_value(v.clone()).ok())
            .unwrap_or_default();
        if lines.is_empty() && codes.is_empty() {
            self.reader = None;
            self.set_notice(
                if self.english {
                    "No text found"
                } else {
                    "未识别到文字"
                },
                2.0,
            );
        } else {
            self.reader = Some(ui::ReaderState::new(lines, codes, self.english));
        }
        self.redraw_all();
    }

    fn start_text_editor(&mut self, display_idx: usize, p: POINT) {
        self.commit_text_editor();
        let scale = self.desktop.scales[display_idx] as f32;
        let f = &self.desktop.frozen.frames[display_idx];
        let b = area(f.bounds);
        let parent = self.displays[display_idx].h;
        let font_size = font_size_for(self.active_size, scale);
        let lx = (p.x - b.left).clamp(4, (b.right - b.left - 80).max(4));
        let ly = (p.y - b.top).clamp(4, (b.bottom - b.top - 36).max(4));
        let w = (220.0 * scale).round() as i32;
        let h = ((font_size + 14.0 * scale).round() as i32).max(28);
        let color = palette_color(self.accent, self.active_color);
        let bg = if ui::is_light(color) {
            0x202020
        } else {
            0xFFFFFF
        };
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_BORDER | (ES_AUTOHSCROLL | ES_WANTRETURN) as u32,
                lx,
                ly,
                w,
                h,
                parent,
                ID_TEXT_EDIT as HMENU,
                GetModuleHandleW(null()),
                null(),
            );
            if hwnd.is_null() {
                return;
            }
            let font = CreateFontW(
                -(font_size.round() as i32),
                0,
                0,
                0,
                600,
                0,
                0,
                0,
                DEFAULT_CHARSET.into(),
                OUT_DEFAULT_PRECIS.into(),
                CLIP_DEFAULT_PRECIS.into(),
                CLEARTYPE_QUALITY.into(),
                (DEFAULT_PITCH | FF_DONTCARE).into(),
                wide("Segoe UI").as_ptr(),
            );
            if !font.is_null() {
                SendMessageW(hwnd, WM_SETFONT, font as usize, 1);
            }
            let brush = CreateSolidBrush(bg);
            SetFocus(hwnd);
            self.editor = Some(TextEditor {
                hwnd,
                display_idx,
                origin: (p.x as f32, p.y as f32),
                font,
                brush,
                color_index: self.active_color,
                size_index: self.active_size,
                font_size,
            });
        }
        self.redraw_all();
    }

    fn commit_text_editor(&mut self) {
        let Some(ed) = self.editor.take() else {
            return;
        };
        let len = unsafe { GetWindowTextLengthW(ed.hwnd) };
        if len > 0 {
            let mut buf = vec![0u16; len as usize + 1];
            let copied = unsafe { GetWindowTextW(ed.hwnd, buf.as_mut_ptr(), buf.len() as i32) };
            let text = String::from_utf16_lossy(&buf[..copied as usize])
                .trim()
                .to_owned();
            if !text.is_empty() {
                self.annotations.push(Annotation {
                    kind: Tool::Text,
                    redact_style: RedactStyle::Mosaic,
                    redact_strength: 0.32,
                    brush_radius: 12.0,
                    mosaic_rect: false,
                    size_index: ed.size_index,
                    color_index: ed.color_index,
                    start: ed.origin,
                    end: ed.origin,
                    points: Vec::new(),
                    text,
                    font_size: ed.font_size,
                });
                self.redo_stack.clear();
            }
        }
        let parent = self.displays[ed.display_idx].h;
        drop(ed);
        unsafe {
            SetFocus(parent);
        }
    }

    fn cancel_text_editor(&mut self) {
        if let Some(ed) = self.editor.take() {
            let parent = self.displays[ed.display_idx].h;
            drop(ed);
            unsafe {
                SetFocus(parent);
            }
            self.redraw_all();
        }
    }

    fn copy_reader_text(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        if WindowsPlatform
            .write_clipboard(&ClipboardPayload::Text(text.clone()))
            .is_ok()
        {
            let count = text.chars().count();
            self.set_notice(
                if self.english {
                    format!("Copied {count} chars")
                } else {
                    format!("已复制 {count} 字")
                },
                1.8,
            );
            emit(
                &self.sink,
                NativeEvent::TextCopied {
                    session: self.desktop.frozen.session,
                    text,
                    source_app: self.source(),
                },
            );
            self.redraw_all();
        }
    }

    fn hit_action(&self, i: usize, lx: f32, ly: f32) -> Option<usize> {
        let d = &self.displays[i];
        if !self.locked || self.drag.is_some() || !ui::contains_f(d.bar, lx, ly) {
            return None;
        }
        let scale = self.desktop.scales[i] as f32;
        (0..BAR_COUNT).find(|&k| ui::contains_f(bar_btn_rect(d.bar, k, scale), lx, ly))
    }

    #[allow(clippy::type_complexity)]
    fn hit_sub_bar(
        &self,
        i: usize,
        lx: f32,
        ly: f32,
    ) -> Option<(
        Option<RedactStyle>,
        Option<bool>,
        Option<u8>,
        Option<u8>,
        Option<usize>,
        bool,
        HoverTip,
    )> {
        let d = &self.displays[i];
        if self.active_tool == Tool::None
            || is_empty_rect(d.sub_bar)
            || !ui::contains_f(d.sub_bar, lx, ly)
        {
            return None;
        }
        let scale = self.desktop.scales[i] as f32;
        let sx0 = d.sub_bar.left + BAR_PAD * scale;
        let sy0 = d.sub_bar.top;
        if self.active_tool == Tool::Record {
            for k in 0..2 {
                let cell = ui::rect_f(
                    sx0 + k as f32 * (58.0 + BAR_GAP) * scale,
                    sy0 + 3.0 * scale,
                    58.0 * scale,
                    (SUB_H - 6.0) * scale,
                );
                if ui::contains_f(cell, lx, ly) {
                    let tip = if k == 0 {
                        if self.english {
                            "Record MP4 (up to 3m)"
                        } else {
                            "录制 MP4 视频（最长 3 分钟）"
                        }
                    } else if self.english {
                        "Record GIF (15fps · up to 10s)"
                    } else {
                        "录制 GIF 动图（15fps · 最长 10 秒）"
                    };
                    return Some((
                        None,
                        None,
                        None,
                        None,
                        Some(k),
                        false,
                        HoverTip {
                            text: tip.into(),
                            anchor: cell,
                        },
                    ));
                }
            }
            return None;
        }
        if self.active_tool == Tool::Mosaic {
            for k in 0..3 {
                let cell = ui::rect_f(
                    sx0 + k as f32 * BAR_CELL * scale,
                    sy0 + 3.0 * scale,
                    BAR_CELL * scale,
                    (SUB_H - 6.0) * scale,
                );
                if ui::contains_f(cell, lx, ly) {
                    let (st, tip) = match k {
                        0 => (
                            RedactStyle::Mosaic,
                            if self.english { "Mosaic" } else { "马赛克" },
                        ),
                        1 => (
                            RedactStyle::Frosted,
                            if self.english {
                                "Frosted blur"
                            } else {
                                "毛玻璃模糊"
                            },
                        ),
                        _ => (
                            RedactStyle::Solid,
                            if self.english {
                                "Solid mask"
                            } else {
                                "纯色遮盖"
                            },
                        ),
                    };
                    return Some((
                        Some(st),
                        None,
                        None,
                        None,
                        None,
                        false,
                        HoverTip {
                            text: tip.into(),
                            anchor: cell,
                        },
                    ));
                }
            }
            let shape_x = sx0 + (3.0 * BAR_CELL + BAR_GAP) * scale;
            for k in 0..2 {
                let cell = ui::rect_f(
                    shape_x + k as f32 * BAR_CELL * scale,
                    sy0 + 3.0 * scale,
                    BAR_CELL * scale,
                    (SUB_H - 6.0) * scale,
                );
                if ui::contains_f(cell, lx, ly) {
                    let tip = if k == 0 {
                        if self.english {
                            "Box redact"
                        } else {
                            "框选打码"
                        }
                    } else if self.english {
                        "Brush redact"
                    } else {
                        "涂抹打码"
                    };
                    return Some((
                        None,
                        Some(k == 1),
                        None,
                        None,
                        None,
                        false,
                        HoverTip {
                            text: tip.into(),
                            anchor: cell,
                        },
                    ));
                }
            }
            let dx = shape_x + (2.0 * BAR_CELL + BAR_GAP) * scale;
            if self.mosaic_style == RedactStyle::Solid {
                for k in 0..3u8 {
                    let cell = ui::rect_f(
                        dx + k as f32 * 22.0 * scale,
                        sy0,
                        22.0 * scale,
                        SUB_H * scale,
                    );
                    if ui::contains_f(cell, lx, ly) {
                        let tip = match k {
                            0 => {
                                if self.english {
                                    "Dark mask"
                                } else {
                                    "深色遮盖"
                                }
                            }
                            1 => {
                                if self.english {
                                    "Gray mask"
                                } else {
                                    "中灰遮盖"
                                }
                            }
                            _ => {
                                if self.english {
                                    "Light mask"
                                } else {
                                    "浅色遮盖"
                                }
                            }
                        };
                        return Some((
                            None,
                            None,
                            Some(k),
                            None,
                            None,
                            false,
                            HoverTip {
                                text: tip.into(),
                                anchor: cell,
                            },
                        ));
                    }
                }
            } else if !is_empty_rect(d.slider_rect) {
                let hit_r = D2D_RECT_F {
                    left: d.slider_rect.left - 6.0 * scale,
                    top: sy0,
                    right: d.slider_rect.right + 6.0 * scale,
                    bottom: sy0 + SUB_H * scale,
                };
                if ui::contains_f(hit_r, lx, ly) {
                    let tip = if self.mosaic_style == RedactStyle::Frosted {
                        if self.english {
                            "Blur strength (scroll)"
                        } else {
                            "毛玻璃强度（滚轮可调）"
                        }
                    } else if self.english {
                        "Mosaic size (scroll)"
                    } else {
                        "马赛克粒度（滚轮可调）"
                    };
                    return Some((
                        None,
                        None,
                        None,
                        None,
                        None,
                        true,
                        HoverTip {
                            text: tip.into(),
                            anchor: d.slider_rect,
                        },
                    ));
                }
            }
            return None;
        }
        for k in 0..3u8 {
            let cell = ui::rect_f(
                sx0 + k as f32 * 22.0 * scale,
                sy0,
                22.0 * scale,
                SUB_H * scale,
            );
            if ui::contains_f(cell, lx, ly) {
                let tip = if self.active_tool == Tool::Text {
                    match k {
                        0 => {
                            if self.english {
                                "Small"
                            } else {
                                "小字"
                            }
                        }
                        1 => {
                            if self.english {
                                "Medium"
                            } else {
                                "中字"
                            }
                        }
                        _ => {
                            if self.english {
                                "Large"
                            } else {
                                "大字"
                            }
                        }
                    }
                } else {
                    match k {
                        0 => {
                            if self.english {
                                "Thin"
                            } else {
                                "细"
                            }
                        }
                        1 => {
                            if self.english {
                                "Medium"
                            } else {
                                "中"
                            }
                        }
                        _ => {
                            if self.english {
                                "Thick"
                            } else {
                                "粗"
                            }
                        }
                    }
                };
                return Some((
                    None,
                    None,
                    Some(k),
                    None,
                    None,
                    false,
                    HoverTip {
                        text: tip.into(),
                        anchor: cell,
                    },
                ));
            }
        }
        let cx = sx0 + (3.0 * 22.0 + BAR_GAP) * scale;
        for k in 0..6u8 {
            let cell = ui::rect_f(
                cx + k as f32 * 22.0 * scale,
                sy0,
                22.0 * scale,
                SUB_H * scale,
            );
            if ui::contains_f(cell, lx, ly) {
                let tip = if self.english {
                    [
                        "Accent",
                        "Cinnabar",
                        "Celadon",
                        "Malachite",
                        "White",
                        "Indigo",
                    ][k as usize]
                } else {
                    ["主题色", "朱砂红", "天青色", "石绿", "素白", "黛蓝"][k as usize]
                };
                return Some((
                    None,
                    None,
                    None,
                    Some(k),
                    None,
                    false,
                    HoverTip {
                        text: tip.into(),
                        anchor: cell,
                    },
                ));
            }
        }
        None
    }

    fn set_slider_at(&mut self, i: usize, lx: f32) {
        let sr = self.displays[i].slider_rect;
        if is_empty_rect(sr) {
            return;
        }
        let t = ((lx - sr.left) / (sr.right - sr.left)).clamp(0.0, 1.0) as f64;
        self.redact_strength = (0.05 + t * 0.95).clamp(0.05, 1.0);
        self.redraw_all();
    }

    fn update_hover(&mut self, i: usize, p: POINT) {
        let b = area(self.desktop.frozen.frames[i].bounds);
        let lx = (p.x - b.left) as f32;
        let ly = (p.y - b.top) as f32;
        let scale = self.desktop.scales[i] as f32;
        let prev_action = self.hover_action;
        let prev_tip_text = self.hover_tip.as_ref().map(|t| t.text.clone());

        let next_action = self.hit_action(i, lx, ly);
        let mut next_tip = None;
        if let Some(idx) = next_action {
            let text = if idx == 10 {
                pin_tooltip_text(self.english, &self.pin_shortcut)
            } else {
                bar_tooltip(
                    idx,
                    self.english,
                    &self.pin_shortcut,
                    self.reader.is_some(),
                    self.translated || self.translating,
                    self.record_restriction(),
                )
                .to_owned()
            };
            next_tip = Some(HoverTip {
                text,
                anchor: bar_btn_rect(self.displays[i].bar, idx, scale),
            });
        } else if let Some((_, _, _, _, _, _, tip)) = self.hit_sub_bar(i, lx, ly) {
            next_tip = Some(tip);
        }
        let mut reader_changed = false;
        let bar_opt = (!is_empty_rect(self.displays[i].bar)).then_some(self.displays[i].bar);
        if let Some(reader) = &mut self.reader {
            let r = area(self.selection);
            let sel_l = ui::rect_f(
                (r.left - b.left) as f32,
                (r.top - b.top) as f32,
                (r.right - r.left) as f32,
                (r.bottom - r.top) as f32,
            );
            let bounds_l = ui::rect_f(
                0.0,
                0.0,
                (b.right - b.left) as f32,
                (b.bottom - b.top) as f32,
            );
            reader_changed = reader.hover(lx, ly, sel_l, bounds_l, bar_opt, scale);
        }

        self.hover_action = next_action;
        self.hover_tip = next_tip;
        if prev_action != next_action
            || prev_tip_text != self.hover_tip.as_ref().map(|t| t.text.clone())
            || reader_changed
        {
            self.redraw_all();
        }
    }

    fn motion(&mut self, i: usize, p: POINT) {
        let b = area(self.desktop.frozen.frames[i].bounds);
        let lx = (p.x - b.left) as f32;
        let ly = (p.y - b.top) as f32;
        if self.dragging_slider {
            self.set_slider_at(i, lx);
            return;
        }
        if let Some(reader) = &mut self.reader
            && reader.selecting
        {
            let r = area(self.selection);
            let sel_l = ui::rect_f(
                (r.left - b.left) as f32,
                (r.top - b.top) as f32,
                (r.right - r.left) as f32,
                (r.bottom - r.top) as f32,
            );
            if reader.drag(lx, ly, sel_l) {
                self.redraw_all();
            }
            return;
        }
        if let Some(ann) = &mut self.drawing {
            let r = area(self.selection);
            let cx = p.x.clamp(r.left, r.right) as f32;
            let cy = p.y.clamp(r.top, r.bottom) as f32;
            ann.end = (cx, cy);
            if ann.kind == Tool::Pen || (ann.kind == Tool::Mosaic && !ann.mosaic_rect) {
                ann.points.push((cx, cy));
            }
            self.redraw_all();
            return;
        }
        let previous = (self.selection, self.candidate);
        if let Some(a) = self.drag {
            if self.locked
                && self.grip.is_none()
                && let Some((origin, selection)) = self.drag_start
            {
                let dx = p.x - origin.x;
                let dy = p.y - origin.y;
                self.selection = LogicalRect {
                    x: selection.x + dx as f64,
                    y: selection.y + dy as f64,
                    ..selection
                };
                self.clamp_selection();
                self.point = p;
                self.redraw_all();
                return;
            }
            self.point = p;
            let mut endpoint = point_rect(p);
            endpoint.width = 0.;
            endpoint.height = 0.;
            let (x, y) = if down(VK_CONTROL) {
                self.latches = [None, None];
                (endpoint.x, endpoint.y)
            } else {
                snap_drag(&self.desktop.frozen, endpoint, &mut self.latches)
            };
            let (ax, ay) = if self.grip.is_none() && !down(VK_CONTROL) {
                endpoint.x = a.x.into();
                endpoint.y = a.y.into();
                snap_drag(&self.desktop.frozen, endpoint, &mut [None, None])
            } else {
                (a.x as f64, a.y as f64)
            };
            let mut next = LogicalRect {
                x: x.min(ax),
                y: y.min(ay),
                width: (x - ax).abs().max(1.),
                height: (y - ay).abs().max(1.),
            };
            match self.grip {
                Some(1 | 5) => (next.x, next.width) = (self.selection.x, self.selection.width),
                Some(3 | 7) => (next.y, next.height) = (self.selection.y, self.selection.height),
                _ => {}
            }
            self.selection = next;
        } else if !self.locked {
            self.hover(p)
        } else {
            self.point = p;
            self.update_hover(i, p);
            return;
        }
        if previous == (self.selection, self.candidate) {
            self.redraw_lens();
        } else {
            self.redraw();
        }
    }

    fn color(&self) -> Option<[u8; 4]> {
        let f = &self.desktop.frozen.frames[self.frame(self.point)?];
        f.raster.sample_pixel(
            (self.point.x - f.bounds.x as i32) as u32,
            (self.point.y - f.bounds.y as i32) as u32,
        )
    }

    fn clamp_selection(&mut self) {
        let bounds = self
            .desktop
            .frozen
            .frames
            .iter()
            .fold(None::<RECT>, |acc, f| {
                let r = area(f.bounds);
                Some(match acc {
                    None => r,
                    Some(mut b) => {
                        b.left = b.left.min(r.left);
                        b.top = b.top.min(r.top);
                        b.right = b.right.max(r.right);
                        b.bottom = b.bottom.max(r.bottom);
                        b
                    }
                })
            });
        if let Some(b) = bounds {
            let mut r = area(self.selection);
            let w = r.right - r.left;
            let h = r.bottom - r.top;
            r.left = r.left.clamp(b.left, (b.right - w).max(b.left));
            r.top = r.top.clamp(b.top, (b.bottom - h).max(b.top));
            self.selection = LogicalRect {
                x: r.left.into(),
                y: r.top.into(),
                width: w.max(1).into(),
                height: h.max(1).into(),
            };
        }
    }

    fn has_overlay_artwork(&self) -> bool {
        !self.annotations.is_empty() || (self.translated && !self.translations.is_empty())
    }

    fn bake_committed_raster(&self) -> Option<Raster> {
        let mut raster = self.desktop.frozen.crop_logical_rect(self.selection)?;
        if !self.has_overlay_artwork() {
            return Some(raster);
        }
        let w = raster.width as usize;
        let h = raster.height as usize;
        let ox = self.selection.x.round() as f32;
        let oy = self.selection.y.round() as f32;
        let scale = self
            .active_display()
            .map(|i| self.desktop.scales[i] as f32)
            .unwrap_or(1.0);
        let orig = raster.bgra.to_vec();
        let mut buf = orig.clone();
        for ann in &self.annotations {
            if ann.kind == Tool::Mosaic {
                apply_redaction_to_buffer(&mut buf, &orig, w, h, ox, oy, ann, scale);
            }
        }
        let Ok(mut surface) = capture::Surface::new(w as i32, h as i32) else {
            return Some(raster);
        };
        surface.bytes().copy_from_slice(&buf);
        let accent = self.accent;
        let anns = &self.annotations;
        let translated = self.translated;
        let translations = &self.translations;
        ui::paint(surface.dc, w as i32, h as i32, |ctx| {
            if translated && !translations.is_empty() {
                ctx.draw_translations(translations, ui::rect_f(0.0, 0.0, w as f32, h as f32));
            }
            for ann in anns {
                if ann.kind != Tool::Mosaic {
                    draw_vector_annotation(ctx, ann, ox, oy, accent, scale);
                }
            }
        });
        let out = surface.bytes();
        for a in out.iter_mut().skip(3).step_by(4) {
            *a = 255;
        }
        raster.bgra = Arc::from(&*out);
        Some(raster)
    }

    fn paint(&mut self, i: usize, target: HDC, dirty: RECT) {
        if dirty.left >= dirty.right || dirty.top >= dirty.bottom {
            return;
        }
        let scale = self.desktop.scales[i] as f32;
        let d = &mut self.displays[i];
        let f = &self.desktop.frozen.frames[i];
        let b = area(f.bounds);
        let (w, h) = (b.right - b.left, b.bottom - b.top);
        let dirty = rect(
            dirty.left.max(0),
            dirty.top.max(0),
            dirty.right.min(w) - dirty.left.max(0),
            dirty.bottom.min(h) - dirty.top.max(0),
        );
        if dirty.right <= dirty.left || dirty.bottom <= dirty.top {
            return;
        }
        let dc = d.canvas.dc;
        let mut r = area(self.selection);
        unsafe {
            OffsetRect(&mut r, -b.left, -b.top);
            let pixels = d.canvas.bytes();
            for y in dirty.top..dirty.bottom {
                let offset = y as usize * w as usize * 4;
                let at = |x: i32| offset + x as usize * 4;
                let row = at(dirty.left)..at(dirty.right);
                if y < r.top || y >= r.bottom || r.right <= dirty.left || r.left >= dirty.right {
                    pixels[row.clone()].copy_from_slice(&d.dim[row]);
                } else {
                    let left = at(r.left.max(dirty.left));
                    let right = at(r.right.min(dirty.right));
                    pixels[row.start..left].copy_from_slice(&d.dim[row.start..left]);
                    pixels[left..right].copy_from_slice(&f.raster.bgra[left..right]);
                    pixels[right..row.end].copy_from_slice(&d.dim[right..row.end]);
                }
            }
            // Apply pixel redactions inside selection before D2D vectors/text.
            let has_mosaic = self.annotations.iter().any(|a| a.kind == Tool::Mosaic)
                || self
                    .drawing
                    .as_ref()
                    .is_some_and(|a| a.kind == Tool::Mosaic);
            if has_mosaic && r.left < w && r.top < h && r.right > 0 && r.bottom > 0 {
                let ox = b.left as f32;
                let oy = b.top as f32;
                for ann in self
                    .annotations
                    .iter()
                    .chain(self.drawing.iter())
                    .filter(|a| a.kind == Tool::Mosaic)
                {
                    apply_redaction_to_buffer(
                        pixels,
                        &f.raster.bgra,
                        w as usize,
                        h as usize,
                        ox,
                        oy,
                        ann,
                        scale,
                    );
                }
            }
        }

        let bar = d.bar;
        let sub_bar = d.sub_bar;
        let slider_rect = d.slider_rect;
        let placed_below = d.placed_below;
        let accent = self.accent;
        let active_tool = self.active_tool;
        let active_size = self.active_size;
        let active_color = self.active_color;
        let mosaic_style = self.mosaic_style;
        let mosaic_brush = self.mosaic_brush;
        let redact_strength = self.redact_strength;
        let hover_action = self.hover_action;
        let hover_tip = self.hover_tip.clone();
        let locked = self.locked;
        let dragging = self.drag.is_some();
        let can_undo = !self.annotations.is_empty() || self.editor.is_some();
        let can_redo = !self.redo_stack.is_empty();
        let reader_active = self.reader.is_some();
        let trans_active = self.translated || self.translating;
        let rec_restricted = self.record_restriction().is_some();
        let notice = self.current_notice().map(str::to_owned);
        let english = self.english;
        let sel_visible = r.left < w && r.top < h && r.right > 0 && r.bottom > 0;
        let sel_f = ui::rect_f(
            r.left as f32,
            r.top as f32,
            (r.right - r.left) as f32,
            (r.bottom - r.top) as f32,
        );
        let bounds_f = ui::rect_f(0.0, 0.0, w as f32, h as f32);
        let app_label = if locked && !dragging {
            self.resolved.as_ref().and_then(|(_, app)| app.as_deref())
        } else {
            self.candidate
                .and_then(|j| self.desktop.frozen.candidates[j].source_app.as_deref())
        }
        .unwrap_or("")
        .to_owned();
        let lens_visible = self.frame(self.point) == Some(i) && (!locked || dragging);
        let lens_color = if lens_visible { self.color() } else { None };
        let lens_pt = (self.point.x - b.left, self.point.y - b.top);
        let ox = b.left as f32;
        let oy = b.top as f32;
        let annotations = &self.annotations;
        let drawing = &self.drawing;
        let translated = self.translated;
        let translations = &self.translations;
        let reader = &self.reader;

        ui::paint(dc, w, h, |ctx| {
            // Clip annotations/translations inside selection rect.
            if sel_visible {
                if translated && !translations.is_empty() {
                    ctx.draw_translations(translations, sel_f);
                }
                if !annotations.is_empty() || drawing.is_some() {
                    unsafe {
                        ctx.rt.PushAxisAlignedClip(
                            &sel_f,
                            ::windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                        );
                    }
                    for ann in annotations.iter().chain(drawing.iter()) {
                        if ann.kind == Tool::Mosaic {
                            if drawing.is_some() {
                                draw_mosaic_preview_stroke(ctx, ann, ox, oy, accent, scale);
                            }
                        } else {
                            draw_vector_annotation(ctx, ann, ox, oy, accent, scale);
                        }
                    }
                    unsafe {
                        ctx.rt.PopAxisAlignedClip();
                    }
                }
                let border_w = (1.5 * scale).max(1.2);
                ctx.stroke_rect(sel_f, accent, border_w);
                if locked || (r.right - r.left >= 16 && r.bottom - r.top >= 16) {
                    let hr = (3.4 * scale).max(3.0);
                    let compact = r.right - r.left < (32.0 * scale) as i32
                        || r.bottom - r.top < (32.0 * scale) as i32;
                    for (hi, (hx, hy)) in handles(r).into_iter().enumerate() {
                        if compact && matches!(hi, 1 | 3 | 5 | 7) {
                            continue;
                        }
                        ctx.fill_ellipse(
                            hx as f32,
                            hy as f32,
                            hr,
                            hr,
                            ui::rgba(255, 255, 255, 1.0),
                        );
                        ctx.stroke_ellipse(
                            hx as f32,
                            hy as f32,
                            hr,
                            hr,
                            accent,
                            (1.2 * scale).max(1.0),
                        );
                    }
                }
                // Size + source app capsule
                let dim_text = if app_label.is_empty() {
                    format!("{} × {}", r.right - r.left, r.bottom - r.top)
                } else {
                    format!(
                        "{} × {}   {}",
                        r.right - r.left,
                        r.bottom - r.top,
                        app_label
                    )
                };
                let font_sz = 11.5 * scale;
                let (tw, _) = ctx.measure_text(
                    &dim_text,
                    font_sz,
                    ui::font_weight_medium(),
                    false,
                    (w as f32 - 16.0 * scale).max(80.0),
                    false,
                );
                let pw = tw + 16.0 * scale;
                let ph = 22.0 * scale;
                let px = sel_f
                    .left
                    .clamp(4.0 * scale, (w as f32 - pw - 4.0 * scale).max(4.0 * scale));
                let py = if sel_f.top - ph - 6.0 * scale >= 4.0 * scale {
                    sel_f.top - ph - 6.0 * scale
                } else {
                    (sel_f.top + 6.0 * scale).min(h as f32 - ph - 4.0 * scale)
                };
                let pill = ui::rect_f(px, py, pw, ph);
                ctx.fill_round_rect(pill, 5.0 * scale, ui::rgba(17, 19, 21, 0.88));
                ctx.stroke_round_rect(
                    pill,
                    5.0 * scale,
                    ui::rgba(255, 255, 255, 0.14),
                    (1.0 * scale).max(1.0),
                );
                ctx.draw_text(
                    &dim_text,
                    pill,
                    font_sz,
                    ui::font_weight_medium(),
                    ui::rgba(248, 250, 252, 0.96),
                    true,
                    true,
                    false,
                    false,
                );
            }

            // Inline OCR reader overlay
            if let Some(rd) = reader {
                let avoid = (!is_empty_rect(bar)).then_some(bar);
                rd.draw(ctx, sel_f, bounds_f, avoid, accent, scale);
            }

            // Magnifier loupe (DPI scaled with solid contrast plate)
            if lens_visible {
                let cell = (10.0 * scale).round().max(8.0);
                let grid_px = cell * 11.0;
                let footer_h = (38.0 * scale).round();
                let lx = if lens_pt.0 as f32 + grid_px + 24.0 * scale > w as f32 {
                    lens_pt.0 as f32 - grid_px - 16.0 * scale
                } else {
                    lens_pt.0 as f32 + 16.0 * scale
                };
                let ly = if lens_pt.1 as f32 + grid_px + footer_h + 24.0 * scale > h as f32 {
                    lens_pt.1 as f32 - grid_px - footer_h - 16.0 * scale
                } else {
                    lens_pt.1 as f32 + 16.0 * scale
                };
                let outer = ui::rect_f(
                    lx - 2.0 * scale,
                    ly - 2.0 * scale,
                    grid_px + 4.0 * scale,
                    grid_px + footer_h + 4.0 * scale,
                );
                ctx.fill_round_rect(outer, 7.0 * scale, ui::rgba(17, 19, 21, 0.94));
                ctx.stroke_round_rect(
                    outer,
                    7.0 * scale,
                    ui::rgba(255, 255, 255, 0.18),
                    (1.0 * scale).max(1.0),
                );
                for row in 0..11 {
                    for col in 0..11 {
                        let [red, green, blue, _] = f
                            .raster
                            .sample_pixel(
                                (lens_pt.0 + col - 5) as u32,
                                (lens_pt.1 + row - 5) as u32,
                            )
                            .unwrap_or([17, 19, 21, 255]);
                        ctx.fill_rect(
                            ui::rect_f(lx + col as f32 * cell, ly + row as f32 * cell, cell, cell),
                            ui::rgba(red, green, blue, 1.0),
                        );
                    }
                }
                // Crosshair center pixel
                ctx.stroke_rect(
                    ui::rect_f(lx + 5.0 * cell, ly + 5.0 * cell, cell, cell),
                    accent,
                    (1.5 * scale).max(1.2),
                );
                let col = lens_color.unwrap_or([0, 0, 0, 255]);
                let hex = format_hex(col);
                let line1 = format!("{}  ({}, {})", hex, self.point.x, self.point.y);
                let line2 = if english {
                    "C HEX · Shift+C RGB"
                } else {
                    "C 复制 HEX · Shift+C RGB"
                };
                ctx.draw_text(
                    &line1,
                    ui::rect_f(
                        lx + 4.0 * scale,
                        ly + grid_px + 3.0 * scale,
                        grid_px - 8.0 * scale,
                        17.0 * scale,
                    ),
                    10.5 * scale,
                    ui::font_weight_semibold(),
                    ui::rgba(248, 250, 252, 0.98),
                    true,
                    true,
                    false,
                    true,
                );
                ctx.draw_text(
                    line2,
                    ui::rect_f(
                        lx + 4.0 * scale,
                        ly + grid_px + 19.0 * scale,
                        grid_px - 8.0 * scale,
                        16.0 * scale,
                    ),
                    9.5 * scale,
                    ui::font_weight_normal(),
                    ui::rgba(203, 213, 225, 0.85),
                    true,
                    true,
                    false,
                    false,
                );
            }

            // Main 14-button capsule toolbar
            if !is_empty_rect(bar) {
                ctx.draw_plate(bar, 8.0 * scale, scale);
                for div_idx in [5usize, 7, 9, 13] {
                    let dx = bar_btn_rect(bar, div_idx, scale).left - BAR_GAP * 0.5 * scale;
                    ctx.fill_rect(
                        ui::rect_f(
                            dx.round(),
                            bar.top + 8.0 * scale,
                            (1.0 * scale).max(1.0),
                            (BAR_H - 16.0) * scale,
                        ),
                        ui::rgba(255, 255, 255, 0.16),
                    );
                }
                let icons = [
                    "rect",
                    "arrow",
                    "pen",
                    "mosaic",
                    "text",
                    "undo",
                    "redo",
                    "ocr",
                    "translate",
                    "copy",
                    "pin",
                    "save",
                    "record",
                    "close",
                ];
                let active_fg = if ui::is_light(accent) {
                    ui::rgba(17, 19, 21, 1.0)
                } else {
                    ui::rgba(255, 255, 255, 1.0)
                };
                for (idx, &icon) in icons.iter().enumerate() {
                    let btn = bar_btn_rect(bar, idx, scale);
                    let is_active = (idx <= 4 && active_tool as usize == idx + 1)
                        || (idx == 7 && reader_active)
                        || (idx == 8 && trans_active)
                        || (idx == 12 && active_tool == Tool::Record);
                    let is_disabled = (idx == 5 && !can_undo)
                        || (idx == 6 && !can_redo)
                        || (idx == 12 && rec_restricted);
                    if is_active {
                        ctx.fill_round_rect(btn, 5.0 * scale, accent);
                    } else if hover_action == Some(idx) && !is_disabled {
                        let hi = if idx == 13 {
                            ui::rgba(220, 66, 66, 0.34)
                        } else {
                            ui::rgba(255, 255, 255, 0.15)
                        };
                        ctx.fill_round_rect(btn, 5.0 * scale, hi);
                    }
                    let tint = if is_active {
                        active_fg
                    } else if is_disabled {
                        ui::rgba(255, 255, 255, 0.32)
                    } else if idx == 13 && hover_action == Some(idx) {
                        ui::rgba(255, 152, 152, 1.0)
                    } else {
                        ui::rgba(255, 255, 255, 0.96)
                    };
                    ctx.draw_icon(icon, btn, 14.0 * scale, tint);
                }

                // Secondary SubBar
                if !is_empty_rect(sub_bar) {
                    ctx.draw_plate(sub_bar, 8.0 * scale, scale);
                    let sx0 = sub_bar.left + BAR_PAD * scale;
                    let sy0 = sub_bar.top;
                    if active_tool == Tool::Record {
                        for (k, lbl) in ["MP4", "GIF"].iter().enumerate() {
                            let cell = ui::rect_f(
                                sx0 + k as f32 * (58.0 + BAR_GAP) * scale,
                                sy0 + 3.0 * scale,
                                58.0 * scale,
                                (SUB_H - 6.0) * scale,
                            );
                            let hover = hover_tip
                                .as_ref()
                                .is_some_and(|t| (t.anchor.left - cell.left).abs() < 1.0);
                            if hover {
                                ctx.fill_round_rect(
                                    cell,
                                    5.0 * scale,
                                    ui::rgba(255, 255, 255, 0.16),
                                );
                            }
                            let dot_c = if k == 0 {
                                ui::rgba(239, 68, 68, 1.0)
                            } else {
                                accent
                            };
                            ctx.fill_ellipse(
                                cell.left + 12.0 * scale,
                                (cell.top + cell.bottom) * 0.5,
                                3.5 * scale,
                                3.5 * scale,
                                dot_c,
                            );
                            ctx.draw_text(
                                lbl,
                                D2D_RECT_F {
                                    left: cell.left + 18.0 * scale,
                                    top: cell.top,
                                    right: cell.right - 4.0 * scale,
                                    bottom: cell.bottom,
                                },
                                11.5 * scale,
                                ui::font_weight_semibold(),
                                ui::rgba(248, 250, 252, 0.96),
                                true,
                                true,
                                false,
                                true,
                            );
                        }
                    } else if active_tool == Tool::Mosaic {
                        for (k, icon) in ["mosaic", "frost", "solid"].iter().enumerate() {
                            let cell = ui::rect_f(
                                sx0 + k as f32 * BAR_CELL * scale,
                                sy0 + 3.0 * scale,
                                BAR_CELL * scale,
                                (SUB_H - 6.0) * scale,
                            );
                            let sel = mosaic_style as usize == k;
                            if sel {
                                ctx.fill_round_rect(cell, 5.0 * scale, accent);
                            }
                            ctx.draw_icon(
                                icon,
                                cell,
                                13.5 * scale,
                                if sel {
                                    active_fg
                                } else {
                                    ui::rgba(255, 255, 255, 0.92)
                                },
                            );
                        }
                        let div1 = sx0 + (3.0 * BAR_CELL + BAR_GAP * 0.5) * scale;
                        ctx.fill_rect(
                            ui::rect_f(
                                div1,
                                sy0 + 8.0 * scale,
                                (1.0 * scale).max(1.0),
                                (SUB_H - 16.0) * scale,
                            ),
                            ui::rgba(255, 255, 255, 0.16),
                        );
                        let shape_x = sx0 + (3.0 * BAR_CELL + BAR_GAP) * scale;
                        for (k, icon) in ["box_shape", "brush_shape"].iter().enumerate() {
                            let cell = ui::rect_f(
                                shape_x + k as f32 * BAR_CELL * scale,
                                sy0 + 3.0 * scale,
                                BAR_CELL * scale,
                                (SUB_H - 6.0) * scale,
                            );
                            let sel = (k == 1) == mosaic_brush;
                            if sel {
                                ctx.fill_round_rect(cell, 5.0 * scale, accent);
                            }
                            ctx.draw_icon(
                                icon,
                                cell,
                                13.5 * scale,
                                if sel {
                                    active_fg
                                } else {
                                    ui::rgba(255, 255, 255, 0.92)
                                },
                            );
                        }
                        let div2 = shape_x + (2.0 * BAR_CELL + BAR_GAP * 0.5) * scale;
                        ctx.fill_rect(
                            ui::rect_f(
                                div2,
                                sy0 + 8.0 * scale,
                                (1.0 * scale).max(1.0),
                                (SUB_H - 16.0) * scale,
                            ),
                            ui::rgba(255, 255, 255, 0.16),
                        );
                        let dx = shape_x + (2.0 * BAR_CELL + BAR_GAP) * scale;
                        if mosaic_style == RedactStyle::Solid {
                            for k in 0..3u8 {
                                let cell_cx = dx + (k as f32 * 22.0 + 11.0) * scale;
                                let cell_cy = sy0 + SUB_H * 0.5 * scale;
                                let c = ui::rgb(solid_shade(k), 1.0);
                                ctx.fill_ellipse(cell_cx, cell_cy, 6.0 * scale, 6.0 * scale, c);
                                ctx.stroke_ellipse(
                                    cell_cx,
                                    cell_cy,
                                    6.0 * scale,
                                    6.0 * scale,
                                    ui::rgba(255, 255, 255, 0.4),
                                    (1.0 * scale).max(1.0),
                                );
                                if active_size == k {
                                    ctx.stroke_ellipse(
                                        cell_cx,
                                        cell_cy,
                                        8.5 * scale,
                                        8.5 * scale,
                                        accent,
                                        (1.5 * scale).max(1.2),
                                    );
                                }
                            }
                        } else if !is_empty_rect(slider_rect) {
                            let cy = (slider_rect.top + slider_rect.bottom) * 0.5;
                            let sw = slider_rect.right - slider_rect.left;
                            let t = ((redact_strength - 0.05) / 0.95).clamp(0.0, 1.0) as f32;
                            ctx.fill_round_rect(
                                ui::rect_f(slider_rect.left, cy - 2.0 * scale, sw, 4.0 * scale),
                                2.0 * scale,
                                ui::rgba(255, 255, 255, 0.22),
                            );
                            ctx.fill_round_rect(
                                ui::rect_f(slider_rect.left, cy - 2.0 * scale, sw * t, 4.0 * scale),
                                2.0 * scale,
                                accent,
                            );
                            let kx = slider_rect.left + sw * t;
                            ctx.fill_ellipse(
                                kx,
                                cy,
                                5.5 * scale,
                                5.5 * scale,
                                ui::rgba(255, 255, 255, 1.0),
                            );
                            ctx.stroke_ellipse(
                                kx,
                                cy,
                                5.5 * scale,
                                5.5 * scale,
                                accent,
                                (1.2 * scale).max(1.0),
                            );
                            let pct = format!("{}%", (redact_strength * 100.0).round() as i32);
                            ctx.draw_text(
                                &pct,
                                ui::rect_f(
                                    slider_rect.right + 5.0 * scale,
                                    sy0,
                                    34.0 * scale,
                                    SUB_H * scale,
                                ),
                                10.5 * scale,
                                ui::font_weight_medium(),
                                ui::rgba(248, 250, 252, 0.9),
                                false,
                                true,
                                false,
                                true,
                            );
                        }
                    } else {
                        for k in 0..3u8 {
                            let cell_cx = sx0 + (k as f32 * 22.0 + 11.0) * scale;
                            let cell_cy = sy0 + SUB_H * 0.5 * scale;
                            let rad = (2.6 + k as f32 * 1.6) * scale;
                            let c = if active_size == k {
                                accent
                            } else {
                                ui::rgba(255, 255, 255, 0.72)
                            };
                            ctx.fill_ellipse(cell_cx, cell_cy, rad, rad, c);
                        }
                        let div = sx0 + (3.0 * 22.0 + BAR_GAP * 0.5) * scale;
                        ctx.fill_rect(
                            ui::rect_f(
                                div,
                                sy0 + 8.0 * scale,
                                (1.0 * scale).max(1.0),
                                (SUB_H - 16.0) * scale,
                            ),
                            ui::rgba(255, 255, 255, 0.16),
                        );
                        let cx0 = sx0 + (3.0 * 22.0 + BAR_GAP) * scale;
                        for k in 0..6u8 {
                            let cell_cx = cx0 + (k as f32 * 22.0 + 11.0) * scale;
                            let cell_cy = sy0 + SUB_H * 0.5 * scale;
                            let c = palette_color(accent, k);
                            ctx.fill_ellipse(cell_cx, cell_cy, 5.8 * scale, 5.8 * scale, c);
                            if active_color == k {
                                ctx.stroke_ellipse(
                                    cell_cx,
                                    cell_cy,
                                    8.2 * scale,
                                    8.2 * scale,
                                    ui::rgba(255, 255, 255, 0.95),
                                    (1.5 * scale).max(1.2),
                                );
                            }
                        }
                    }
                }

                // Notice pill
                if let Some(msg) = &notice {
                    let extra = if active_tool != Tool::None {
                        (SUB_H + 6.0) * scale
                    } else {
                        0.0
                    };
                    let ny = if placed_below {
                        bar.bottom + 6.0 * scale + extra
                    } else {
                        bar.top - 30.0 * scale - extra
                    };
                    ctx.draw_notice(msg, (bar.left + bar.right) * 0.5, ny, bounds_f, scale);
                }

                // Tooltip pill
                if let Some(tip) = &hover_tip {
                    ctx.draw_tooltip(&tip.text, tip.anchor, bounds_f, scale);
                }
            }
        });

        unsafe {
            BitBlt(
                target,
                dirty.left,
                dirty.top,
                dirty.right - dirty.left,
                dirty.bottom - dirty.top,
                dc,
                dirty.left,
                dirty.top,
                SRCCOPY,
            );
        }
    }
}

fn resolve_source_app(
    candidates: &[crate::core::snap::SnapCandidate],
    rect: LogicalRect,
) -> Option<String> {
    if rect.width < 2. || rect.height < 2. || candidates.is_empty() {
        return None;
    }
    const GRID: usize = 9;
    const TOTAL: f64 = (GRID * GRID) as f64;
    let mut counts: Vec<(String, usize)> = Vec::new();
    for iy in 0..GRID {
        let py = rect.y + rect.height * ((iy as f64 + 0.5) / GRID as f64);
        for ix in 0..GRID {
            let px = rect.x + rect.width * ((ix as f64 + 0.5) / GRID as f64);
            if let Some(app) = candidates
                .iter()
                .find(|c| c.rect.contains(px, py))
                .and_then(|c| c.source_app.as_deref())
                .filter(|s| !s.is_empty())
            {
                if let Some(entry) = counts.iter_mut().find(|(name, _)| name == app) {
                    entry.1 += 1;
                } else {
                    counts.push((app.to_owned(), 1));
                }
            }
        }
    }
    counts.sort_by(|a, b| b.1.cmp(&a.1));
    let (top_app, top_count) = counts.first()?;
    let top_share = *top_count as f64 / TOTAL;
    if top_share < 0.20 {
        return None;
    }
    if let Some((second_app, second_count)) = counts.get(1) {
        let second_share = *second_count as f64 / TOTAL;
        if top_share < 0.65 && second_share >= 0.25 && top_share < second_share * 2.0 {
            return Some(format!("{top_app} + {second_app}"));
        }
    }
    Some(top_app.clone())
}

pub(super) fn set_theme(hex: &str) {
    let color = ui::parse_hex_color(hex);
    ACTIVE.with_borrow(|slot| {
        if let Some(active) = slot
            && let Ok(mut o) = active.try_borrow_mut()
        {
            o.accent = color;
            o.redraw_all();
        }
    });
}

pub(super) fn apply_preview(session: u64, token: u64, result: serde_json::Value) {
    ACTIVE.with_borrow(|slot| {
        if let Some(active) = slot
            && let Ok(mut o) = active.try_borrow_mut()
            && o.desktop.frozen.session == session
        {
            o.apply_preview(token, result);
        }
    });
}

pub(super) fn finish(session: u64, action: Option<CaptureAction>) -> bool {
    let active = ACTIVE.with_borrow_mut(|v| {
        if v.as_ref()
            .is_some_and(|o| o.borrow().desktop.frozen.session == session)
        {
            v.take()
        } else {
            None
        }
    });
    let Some(active) = active else { return false };
    {
        let mut o = active.borrow_mut();
        o.commit_text_editor();
    }
    let o = active.borrow();
    if action.is_some() && o.tools.remember_capture_tools {
        emit(&o.sink, NativeEvent::CaptureTools(o.current_tools()));
    }
    let rect = o.selection;
    let event = if let Some(action) = action {
        if let Some(raster) = o.bake_committed_raster() {
            let source_app = o.source();
            NativeEvent::CaptureCommitted {
                session,
                rect,
                action,
                source_app,
                raster,
            }
        } else {
            NativeEvent::Failed {
                session: Some(session),
                code: "capture_failed".into(),
                message: "invalid_selection".into(),
            }
        }
    } else {
        NativeEvent::CaptureCancelled { session }
    };
    emit(&o.sink, event);
    true
}

fn message(h: HWND, m: u32, w: usize, l: isize, i: usize) -> Option<isize> {
    let active = ACTIVE.with_borrow(Clone::clone)?;
    let mut o = active.try_borrow_mut().ok()?;
    let session = o.desktop.frozen.session;
    let p = cursor();
    let b = area(o.desktop.frozen.frames[i].bounds);
    let lx = (p.x - b.left) as f32;
    let ly = (p.y - b.top) as f32;
    let scale = o.desktop.scales[i] as f32;
    let mut done = None;
    match m {
        WM_ERASEBKGND => return Some(1),
        WM_CTLCOLOREDIT => {
            if let Some(ed) = &o.editor
                && l as HWND == ed.hwnd
            {
                let dc = w as HDC;
                let color = palette_color(o.accent, ed.color_index);
                let bg = if ui::is_light(color) {
                    0x202020
                } else {
                    0xFFFFFF
                };
                unsafe {
                    SetTextColor(dc, color_to_colorref(color));
                    SetBkColor(dc, bg);
                }
                return Some(ed.brush as isize);
            }
            return None;
        }
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            o.paint(i, dc, ps.rcPaint);
            EndPaint(h, &ps);
        },
        WM_TIMER => o.tick(),
        WM_MOUSEMOVE => o.motion(i, p),
        WM_LBUTTONDOWN => {
            if let Some((st, br, sz, co, rec_idx, is_slider, _)) = o.hit_sub_bar(i, lx, ly) {
                if let Some(k) = rec_idx {
                    if let Some(msg) = o.record_restriction() {
                        o.set_notice(msg, 2.2);
                        o.redraw_all();
                        return Some(0);
                    }
                    let display_id = o.record_display();
                    let rect = o.selection;
                    let fmt = if k == 1 {
                        RecordingFormat::Gif
                    } else {
                        RecordingFormat::Mp4
                    };
                    let event = NativeEvent::RecordingRequested {
                        session,
                        rect,
                        display_id,
                        source_app: o.source(),
                        format: Some(fmt),
                    };
                    let sink = o.sink.clone();
                    drop(o);
                    ACTIVE.replace(None);
                    drop(active);
                    emit(&sink, event);
                    return Some(0);
                }
                if is_slider {
                    o.dragging_slider = true;
                    o.set_slider_at(i, lx);
                    unsafe {
                        SetCapture(h);
                    }
                    return Some(0);
                }
                if let Some(s) = st {
                    o.mosaic_style = s;
                }
                if let Some(b_flag) = br {
                    o.mosaic_brush = b_flag;
                }
                if let Some(s_idx) = sz {
                    o.active_size = s_idx;
                }
                if let Some(c_idx) = co {
                    o.active_color = c_idx;
                }
                o.redraw_all();
                return Some(0);
            }
            if let Some(action_idx) = o.hit_action(i, lx, ly) {
                match action_idx {
                    0 => o.select_tool(Tool::Rect),
                    1 => o.select_tool(Tool::Arrow),
                    2 => o.select_tool(Tool::Pen),
                    3 => o.select_tool(Tool::Mosaic),
                    4 => o.select_tool(Tool::Text),
                    5 => o.undo(),
                    6 => o.redo(),
                    7 => o.start_preview(false),
                    8 => o.start_preview(true),
                    9 => done = Some(Some(CaptureAction::Copy)),
                    10 => done = Some(Some(CaptureAction::PinAndCopy)),
                    11 => done = Some(Some(CaptureAction::Save)),
                    12 => o.select_tool(Tool::Record),
                    13 => done = Some(None),
                    _ => {}
                }
            } else if o.editor.is_some() {
                o.commit_text_editor();
                if o.active_tool == Tool::Text && contains(area(o.selection), p) {
                    o.start_text_editor(i, p);
                } else {
                    o.redraw_all();
                }
            } else if o.locked && o.reader.is_some() {
                let r = area(o.selection);
                let sel_l = ui::rect_f(
                    (r.left - b.left) as f32,
                    (r.top - b.top) as f32,
                    (r.right - r.left) as f32,
                    (r.bottom - r.top) as f32,
                );
                let bounds_l = ui::rect_f(
                    0.0,
                    0.0,
                    (b.right - b.left) as f32,
                    (b.bottom - b.top) as f32,
                );
                let bar_opt = (!is_empty_rect(o.displays[i].bar)).then_some(o.displays[i].bar);
                let btn = o
                    .reader
                    .as_mut()
                    .and_then(|rd| rd.press(lx, ly, sel_l, bounds_l, bar_opt, scale, false));
                if let Some(btn) = btn {
                    match btn.action {
                        "copy_qr" => {
                            if let Some(code) = btn.code_text {
                                o.copy_reader_text(code);
                            }
                        }
                        "open_qr" => {
                            if let Some(code) = btn.code_text
                                && ui::is_web_url(&code)
                            {
                                unsafe {
                                    ShellExecuteW(
                                        h,
                                        wide("open").as_ptr(),
                                        wide(&code).as_ptr(),
                                        null(),
                                        null(),
                                        SW_SHOWNORMAL,
                                    );
                                }
                            }
                        }
                        "copy_sel" => {
                            if let Some(text) = o.reader.as_ref().and_then(|rd| rd.selected_text())
                            {
                                o.copy_reader_text(text);
                            }
                        }
                        "copy_all" => {
                            let text = o
                                .reader
                                .as_ref()
                                .map(|rd| rd.all_text())
                                .unwrap_or_default();
                            o.copy_reader_text(text);
                        }
                        _ => {}
                    }
                    o.redraw_all();
                } else {
                    if o.reader.as_ref().is_some_and(|rd| rd.selecting) {
                        unsafe {
                            SetCapture(h);
                        }
                    }
                    o.redraw_all();
                }
            } else if o.locked
                && !matches!(o.active_tool, Tool::None | Tool::Record)
                && contains(area(o.selection), p)
                && handles(area(o.selection))
                    .iter()
                    .all(|&(hx, hy)| (p.x - hx).abs() > 7 || (p.y - hy).abs() > 7)
            {
                if o.active_tool == Tool::Text {
                    o.start_text_editor(i, p);
                } else {
                    let shift = down(VK_SHIFT);
                    let use_brush = if o.mosaic_brush { !shift } else { shift };
                    let pt = (p.x as f32, p.y as f32);
                    o.drawing = Some(Annotation {
                        kind: o.active_tool,
                        redact_style: o.mosaic_style,
                        redact_strength: o.redact_strength,
                        brush_radius: brush_radius_for(o.redact_strength, scale),
                        mosaic_rect: o.active_tool == Tool::Mosaic && !use_brush,
                        size_index: o.active_size,
                        color_index: o.active_color,
                        start: pt,
                        end: pt,
                        points: vec![pt],
                        text: String::new(),
                        font_size: font_size_for(o.active_size, scale),
                    });
                    unsafe {
                        SetCapture(h);
                    }
                    o.redraw_all();
                }
            } else {
                if !o.locked && (o.point.x != p.x || o.point.y != p.y) {
                    o.hover(p)
                }
                let r = area(o.selection);
                let grip = handles(r)
                    .iter()
                    .position(|&(x, y)| (p.x - x).abs() <= 7 && (p.y - y).abs() <= 7);
                o.grip = grip.filter(|_| o.locked);
                o.drag = Some(if let Some(k) = o.grip {
                    let (x, y) = handles(r)[(k + 4) % 8];
                    POINT { x, y }
                } else {
                    p
                });
                o.drag_start = (o.locked && o.grip.is_none()).then_some((p, o.selection));
                o.latches = [None, None];
                o.redraw();
                unsafe {
                    SetCapture(h);
                }
            }
        }
        WM_LBUTTONUP => {
            if o.dragging_slider {
                o.dragging_slider = false;
                unsafe {
                    ReleaseCapture();
                }
                return Some(0);
            }
            if let Some(reader) = &mut o.reader
                && reader.selecting
            {
                reader.release();
                unsafe {
                    ReleaseCapture();
                }
                o.redraw_all();
                return Some(0);
            }
            if let Some(ann) = o.drawing.take() {
                unsafe {
                    ReleaseCapture();
                }
                let meaningful = match ann.kind {
                    Tool::Pen => ann.points.len() >= 2,
                    Tool::Mosaic if !ann.mosaic_rect => !ann.points.is_empty(),
                    _ => {
                        (ann.end.0 - ann.start.0).abs() >= 2.0
                            || (ann.end.1 - ann.start.1).abs() >= 2.0
                    }
                };
                if meaningful {
                    o.annotations.push(ann);
                    o.redo_stack.clear();
                }
                o.redraw_all();
                return Some(0);
            }
            if o.drag.is_some() {
                o.drag = None;
                o.drag_start = None;
                o.locked = true;
                o.resolved = Some((o.selection, o.source()));
                unsafe {
                    ReleaseCapture();
                }
                o.redraw_all();
            }
        }
        WM_LBUTTONDBLCLK
            if contains(area(o.selection), p)
                && o.hit_action(i, lx, ly).is_none()
                && o.hit_sub_bar(i, lx, ly).is_none() =>
        {
            if o.reader.is_some() {
                let r = area(o.selection);
                let sel_l = ui::rect_f(
                    (r.left - b.left) as f32,
                    (r.top - b.top) as f32,
                    (r.right - r.left) as f32,
                    (r.bottom - r.top) as f32,
                );
                let bounds_l = ui::rect_f(
                    0.0,
                    0.0,
                    (b.right - b.left) as f32,
                    (b.bottom - b.top) as f32,
                );
                let bar_opt = (!is_empty_rect(o.displays[i].bar)).then_some(o.displays[i].bar);
                if let Some(rd) = &mut o.reader {
                    let _ = rd.press(lx, ly, sel_l, bounds_l, bar_opt, scale, true);
                }
                o.redraw_all();
            } else {
                done = Some(Some(CaptureAction::Copy))
            }
        }
        WM_RBUTTONDOWN | WM_CLOSE | WM_DISPLAYCHANGE => done = Some(None),
        WM_MOUSEWHEEL => {
            let delta = (w >> 16) as i16;
            if o.locked
                && o.active_tool == Tool::Mosaic
                && o.mosaic_style != RedactStyle::Solid
                && !is_empty_rect(o.displays[i].sub_bar)
                && ui::contains_f(o.displays[i].sub_bar, lx, ly)
            {
                let step = if delta > 0 { 0.05 } else { -0.05 };
                o.redact_strength = (o.redact_strength + step).clamp(0.05, 1.0);
                o.redraw_all();
            } else {
                o.cycle(delta > 0);
            }
        }
        WM_KEYUP if w as u16 == VK_CONTROL && !o.locked => o.motion(i, p),
        WM_KEYDOWN => {
            let vk = w as u16;
            if o.editor.is_some() {
                if vk == VK_ESCAPE {
                    o.cancel_text_editor();
                    return Some(0);
                }
                if vk == VK_RETURN && !down(VK_SHIFT) {
                    o.commit_text_editor();
                    o.redraw_all();
                    return Some(0);
                }
                return None;
            }
            match vk {
                VK_ESCAPE => {
                    if let Some(rd) = &mut o.reader {
                        if rd.has_selection() {
                            rd.clear_selection();
                        } else {
                            o.reader = None;
                        }
                        o.redraw_all();
                    } else if o.active_tool != Tool::None {
                        o.active_tool = Tool::None;
                        o.hover_tip = None;
                        o.redraw_all();
                    } else {
                        done = Some(None);
                    }
                }
                VK_A if o.reader.is_some() && down(VK_CONTROL) => {
                    if let Some(rd) = &mut o.reader {
                        rd.select_all();
                        o.redraw_all();
                    }
                }
                VK_C if o.reader.is_some() && down(VK_CONTROL) => {
                    let text = o
                        .reader
                        .as_ref()
                        .and_then(|rd| rd.selected_text().or_else(|| Some(rd.all_text())))
                        .unwrap_or_default();
                    o.copy_reader_text(text);
                }
                VK_Z if down(VK_CONTROL) && down(VK_SHIFT) => o.redo(),
                VK_Y if down(VK_CONTROL) => o.redo(),
                VK_Z if down(VK_CONTROL) => o.undo(),
                VK_1 if o.locked && !down(VK_CONTROL) => o.select_tool(Tool::Rect),
                VK_2 if o.locked && !down(VK_CONTROL) => o.select_tool(Tool::Arrow),
                VK_3 if o.locked && !down(VK_CONTROL) => o.select_tool(Tool::Pen),
                VK_4 if o.locked && !down(VK_CONTROL) => o.select_tool(Tool::Mosaic),
                VK_5 if o.locked && !down(VK_CONTROL) => o.select_tool(Tool::Text),
                VK_TAB => o.cycle(!down(VK_SHIFT)),
                VK_F3 => done = Some(Some(CaptureAction::PinAndCopy)),
                VK_RETURN => {
                    if let Some(rd) = &o.reader {
                        let text = rd.selected_text().unwrap_or_else(|| rd.all_text());
                        if !text.is_empty() {
                            o.copy_reader_text(text);
                        } else {
                            done = Some(Some(CaptureAction::Copy));
                        }
                    } else {
                        done = Some(Some(CaptureAction::Copy));
                    }
                }
                VK_S if down(VK_CONTROL) => done = Some(Some(CaptureAction::Save)),
                VK_CONTROL if !o.locked => o.motion(i, p),
                VK_C => {
                    let mut copied = false;
                    if let Some(color) = o.color() {
                        let hex = format_hex(color);
                        let rgb = format_rgb(color);
                        if WindowsPlatform
                            .write_clipboard(&ClipboardPayload::Text(if down(VK_SHIFT) {
                                rgb.clone()
                            } else {
                                hex.clone()
                            }))
                            .is_ok()
                        {
                            emit(
                                &o.sink,
                                NativeEvent::CaptureColorCopied { session, hex, rgb },
                            );
                            copied = true;
                        }
                    }
                    if copied {
                        drop(o);
                        ACTIVE.replace(None);
                        drop(active);
                        return Some(0);
                    }
                }
                key @ (VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT) => {
                    let dx = i32::from(key == VK_RIGHT) - i32::from(key == VK_LEFT);
                    let dy = i32::from(key == VK_DOWN) - i32::from(key == VK_UP);
                    if o.locked {
                        if down(VK_SHIFT) {
                            o.selection.width = (o.selection.width + dx as f64).max(1.);
                            o.selection.height = (o.selection.height + dy as f64).max(1.);
                        } else {
                            o.selection.x += dx as f64;
                            o.selection.y += dy as f64;
                        }
                        o.clamp_selection();
                        o.resolved = Some((o.selection, o.source()));
                        o.redraw_all()
                    } else {
                        unsafe {
                            SetCursorPos(p.x + dx, p.y + dy);
                        }
                    }
                }
                _ => return None,
            }
        }
        _ => return None,
    }
    drop(o);
    if let Some(action) = done {
        finish(session, action);
    }
    Some(0)
}

impl Drop for Display {
    fn drop(&mut self) {
        if !self.h.is_null() {
            unsafe {
                DestroyWindow(self.h);
            }
        }
    }
}

pub(super) fn start(
    session: u64,
    mut options: CaptureOptions,
    sink: EventSink,
) -> Result<(), String> {
    if ACTIVE.with_borrow(Option::is_some) {
        return Err("capture_busy".into());
    }
    options.tools.normalize();
    let desktop = capture::freeze(session)?;
    let mut displays = vec![];
    for (i, f) in desktop.frozen.frames.iter().enumerate() {
        let (w, h) = (f.raster.width as i32, f.raster.height as i32);
        let mut dim = vec![0; f.raster.bgra.len()];
        let canvas = Surface::new(w, h)?;
        for (out, byte) in dim.iter_mut().zip(f.raster.bgra.iter()) {
            *out = (u16::from(*byte) * 68 / 100) as u8
        }
        let h = window(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            WS_POPUP,
            area(f.bounds),
            null_mut(),
            Rc::new(move |h, m, w, l| message(h, m, w, l, i)),
        )?;
        displays.push(Display {
            h,
            dim,
            canvas,
            previous: None,
            lens: None,
            bar: D2D_RECT_F::default(),
            sub_bar: D2D_RECT_F::default(),
            slider_rect: D2D_RECT_F::default(),
            placed_below: true,
        });
    }
    let p = cursor();
    let tools = options.tools;
    let mut o = Overlay {
        desktop,
        sink,
        displays,
        controls: options.control_snap,
        english: options.language.starts_with("en"),
        pin_shortcut: options.pin_shortcut,
        accent: ui::parse_hex_color(&options.frame_color),
        active_tool: Tool::None,
        active_size: tools.default_annotation_size,
        active_color: 0,
        mosaic_style: redact_style_from_u8(tools.default_redact_style),
        mosaic_brush: tools.default_redact_brush,
        redact_strength: tools.default_redact_strength,
        tools,
        point: p,
        selection: point_rect(p),
        candidate: None,
        resolved: None,
        locked: false,
        drag: None,
        drag_start: None,
        grip: None,
        drawing: None,
        dragging_slider: false,
        annotations: Vec::new(),
        redo_stack: Vec::new(),
        editor: None,
        reader: None,
        translations: Vec::new(),
        translated: false,
        translating: false,
        preview_token: 0,
        notice: None,
        hover_action: None,
        hover_tip: None,
        latches: [None, None],
        choices: vec![],
        index: 0,
        reply: None,
        changed: Instant::now(),
        pending: false,
        manual_region: None,
    };
    o.hover(p);
    o.redraw();
    let handles: Vec<_> = o.displays.iter().map(|d| d.h).collect();
    let focus = handles[o.frame(p).unwrap_or(0)];
    emit(&o.sink, NativeEvent::Frozen(o.desktop.frozen.clone()));
    ACTIVE.set(Some(Rc::new(RefCell::new(o))));
    unsafe {
        for h in handles {
            ShowWindow(h, SW_SHOWNOACTIVATE);
        }
        SetForegroundWindow(focus);
        SetFocus(focus);
        SetTimer(focus, 1, 30, None);
    }
    Ok(())
}
