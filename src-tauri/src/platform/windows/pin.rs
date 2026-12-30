use super::capture::Surface;
use super::*;
use crate::core::overlay_translate::OverlayBlock;
use crate::platform::OcrResult;
use ::windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D1_COLOR_F};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::Shell::ShellExecuteW;

thread_local! {
    static PINS: RefCell<HashMap<String, Rc<Pin>>> = RefCell::new(HashMap::new());
    static ACCENT: Cell<Option<D2D1_COLOR_F>> = const { Cell::new(None) };
}

const WHEEL_TIMER: usize = 1;
const HIDE_TIMER: usize = 2;
const FLASH_TIMER: usize = 3;
const HUD_TIMER: usize = 4;

const BAR_BTN_COUNT: usize = 6;
const BAR_CELL: f32 = 30.0;
const BAR_PAD: f32 = 4.0;
const BAR_H: f32 = 34.0;
const BAR_W: f32 = BAR_PAD * 2.0 + BAR_CELL * BAR_BTN_COUNT as f32;

fn current_accent() -> D2D1_COLOR_F {
    if let Some(c) = ACCENT.get() {
        return c;
    }
    let c = ui::parse_hex_color(&theme_color());
    ACCENT.set(Some(c));
    c
}

pub(super) fn set_theme(hex: &str) {
    let color = ui::parse_hex_color(hex);
    ACCENT.set(Some(color));
    let pins: Vec<Rc<Pin>> = PINS.with_borrow(|map| map.values().cloned().collect());
    for pin in pins {
        let _ = pin.render();
        if pin.bar_visible.get() {
            pin.paint_bar();
        }
    }
}

struct BitmapBuf {
    width: u32,
    height: u32,
    premul: Vec<u8>,
}

pub(super) struct Pin {
    h: Cell<HWND>,
    bar_h: Cell<HWND>,
    hud_h: Cell<HWND>,
    hud_deadline: Cell<Option<Instant>>,
    source: RefCell<Option<BitmapBuf>>,
    reader: RefCell<Option<ui::ReaderState>>,
    overlay_blocks: RefCell<Vec<OverlayBlock>>,
    overlay_active: Cell<bool>,
    overlay_loading: Cell<bool>,
    bar_visible: Cell<bool>,
    bar_hover: Cell<Option<usize>>,
    bar_rect: Cell<RECT>,
    bar_scale: Cell<f32>,
    copied_flash: Cell<bool>,
    resized: Cell<bool>,
    faded: Cell<bool>,
    spec: RefCell<PinSpec>,
    sink: EventSink,
    hover: Cell<bool>,
    drag: Cell<Option<(i32, i32)>>,
}

pub(super) fn with(
    id: &str,
    generation: u64,
    f: impl FnOnce(&Pin) -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let id = id.to_owned();
    ui(move |_| {
        let p = PINS
            .with_borrow(|pins| pins.get(&id).cloned())
            .ok_or("pin_not_found")?;
        if p.spec.borrow().generation != generation {
            return Err("stale_pin".into());
        }
        f(&p)
    })
}

pub(super) fn retry(id: &str) {
    if let Some(p) = PINS.with_borrow(|pins| pins.get(id).cloned()) {
        p.event(PinEvent::RetryTranslation)
    }
}

fn bar_btn_rect(idx: usize, scale: f32) -> D2D_RECT_F {
    ui::rect_f(
        (BAR_PAD + idx as f32 * BAR_CELL) * scale,
        3.0 * scale,
        BAR_CELL * scale,
        (BAR_H - 6.0) * scale,
    )
}

fn size(spec: &PinSpec) -> (i32, i32) {
    let side = |v: f64| (v * spec.record.scale).round().max(1.) as i32;
    (side(spec.base_size.0), side(spec.base_size.1))
}

fn build_bitmap(image: &Raster) -> Result<BitmapBuf, String> {
    let sw = image.width as usize;
    let sh = image.height as usize;
    if sw == 0
        || sh == 0
        || image.stride < sw * 4
        || image
            .stride
            .checked_mul(sh - 1)
            .and_then(|v| v.checked_add(sw * 4))
            .is_none_or(|n| n > image.bgra.len())
    {
        return Err("invalid_raster".into());
    }
    let mut premul = Vec::with_capacity(sw * sh * 4);
    for row in image.bgra.chunks(image.stride).take(sh) {
        for &[b, g, r, a] in row[..sw * 4].as_chunks::<4>().0 {
            let mul = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
            premul.extend_from_slice(&[mul(b), mul(g), mul(r), a]);
        }
    }
    Ok(BitmapBuf {
        width: image.width,
        height: image.height,
        premul,
    })
}

fn bar_tooltip(
    idx: usize,
    english: bool,
    saved: bool,
    reader_on: bool,
    trans_on: bool,
) -> &'static str {
    if english {
        match idx {
            0 => "Drag out file",
            1 => {
                if saved {
                    "Unkeep"
                } else {
                    "Keep"
                }
            }
            2 => {
                if reader_on {
                    "Exit text select"
                } else {
                    "Select text"
                }
            }
            3 => {
                if trans_on {
                    "Show original"
                } else {
                    "Translate"
                }
            }
            4 => "Copy (Ctrl+C)",
            _ => "More",
        }
    } else {
        match idx {
            0 => "拖出文件",
            1 => {
                if saved {
                    "取消保留"
                } else {
                    "保留"
                }
            }
            2 => {
                if reader_on {
                    "关闭划字"
                } else {
                    "划字复制"
                }
            }
            3 => {
                if trans_on {
                    "取消翻译"
                } else {
                    "翻译"
                }
            }
            4 => "复制 Ctrl+C",
            _ => "更多操作",
        }
    }
}

pub(super) fn open(spec: PinSpec, sink: EventSink) -> Result<(), String> {
    let id = spec.record.history_id.clone();
    let generation = spec.generation;
    if let Some(old) = PINS.with_borrow(|pins| pins.get(&id).cloned()) {
        if old.spec.borrow().generation >= generation {
            return Err("stale_pin".into());
        }
        old.close(false)?;
    }
    let (pw, ph) = size(&spec);
    let mut px = spec.record.x as i32;
    let mut py = spec.record.y as i32;
    let target = rect(px, py, pw, ph);
    let monitor = unsafe { MonitorFromRect(&target, MONITOR_DEFAULTTONULL) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let visible = !monitor.is_null() && unsafe { GetMonitorInfoW(monitor, &mut info) != 0 } && {
        let x = target
            .left
            .max(info.rcWork.left)
            .min(target.right.min(info.rcWork.right));
        let y = target
            .top
            .max(info.rcWork.top)
            .min(target.bottom.min(info.rcWork.bottom));
        (x - target.left.min(info.rcWork.left)).max(0) >= 32
            && (y - target.top.min(info.rcWork.top)).max(0) >= 32
    };
    if !visible {
        let main = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTONEAREST) };
        unsafe {
            GetMonitorInfoW(main, &mut info);
        }
        px = px.clamp(
            info.rcWork.left,
            (info.rcWork.right - pw).max(info.rcWork.left),
        );
        py = py.clamp(
            info.rcWork.top,
            (info.rcWork.bottom - ph).max(info.rcWork.top),
        );
    }
    let r = rect(px, py, pw, ph);
    let mut spec = spec;
    spec.record.x = px.into();
    spec.record.y = py.into();
    let pin = Rc::new(Pin {
        h: Cell::new(null_mut()),
        bar_h: Cell::new(null_mut()),
        hud_h: Cell::new(null_mut()),
        hud_deadline: Cell::new(None),
        source: RefCell::new(None),
        reader: RefCell::new(None),
        overlay_blocks: RefCell::new(Vec::new()),
        overlay_active: Cell::new(false),
        overlay_loading: Cell::new(false),
        bar_visible: Cell::new(false),
        bar_hover: Cell::new(None),
        bar_rect: Cell::new(RECT::default()),
        bar_scale: Cell::new(1.0),
        copied_flash: Cell::new(false),
        resized: Cell::new(false),
        faded: Cell::new(false),
        spec: RefCell::new(spec),
        sink,
        hover: Cell::new(false),
        drag: Cell::new(None),
    });
    let p_main = pin.clone();
    let h = window(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        r,
        null_mut(),
        Rc::new(move |_, m, w, l| p_main.message(m, w, l)),
    )?;
    pin.h.set(h);
    let p_bar = pin.clone();
    if let Ok(bar_hwnd) = window(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
        WS_POPUP,
        rect(px, py, 1, 1),
        null_mut(),
        Rc::new(move |_, m, w, l| p_bar.bar_message(m, w, l)),
    ) {
        pin.bar_h.set(bar_hwnd);
    }
    let p_hud = pin.clone();
    if let Ok(hud_hwnd) = window(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
        WS_POPUP,
        rect(px, py, 1, 1),
        null_mut(),
        Rc::new(move |_, m, w, _| p_hud.hud_message(m, w)),
    ) {
        pin.hud_h.set(hud_hwnd);
    }
    if let Err(e) = pin.patch(PinPatch::default()) {
        for hwnd in [
            pin.hud_h.replace(null_mut()),
            pin.bar_h.replace(null_mut()),
            pin.h.replace(null_mut()),
        ] {
            if !hwnd.is_null() {
                unsafe {
                    DestroyWindow(hwnd);
                }
            }
        }
        return Err(e);
    }
    PINS.with_borrow_mut(|pins| pins.insert(id.clone(), pin.clone()));
    unsafe {
        ShowWindow(h, SW_SHOWNOACTIVATE);
    }
    emit(&pin.sink, NativeEvent::PinOpened { id, generation });
    Ok(())
}

impl Pin {
    fn english(&self) -> bool {
        self.spec.borrow().language.starts_with("en")
    }
    fn scale(&self) -> f32 {
        let h = self.h.get();
        if !h.is_null() {
            monitor_scale_for_hwnd(h) as f32
        } else {
            let s = self.spec.borrow();
            monitor_scale_at(POINT {
                x: s.record.x.round() as i32,
                y: s.record.y.round() as i32,
            }) as f32
        }
    }
    fn event(&self, event: PinEvent) {
        let spec = self.spec.borrow();
        emit(
            &self.sink,
            NativeEvent::Pin {
                id: spec.record.history_id.clone(),
                generation: spec.generation,
                event,
            },
        )
    }
    pub fn close(&self, notify: bool) -> Result<(), String> {
        let h = self.h.replace(null_mut());
        let bar = self.bar_h.replace(null_mut());
        let hud = self.hud_h.replace(null_mut());
        if h.is_null() {
            return Ok(());
        }
        self.flush_wheel(h);
        if notify {
            self.event(PinEvent::Close)
        }
        let (id, generation) = {
            let s = self.spec.borrow();
            (s.record.history_id.clone(), s.generation)
        };
        PINS.with_borrow_mut(|pins| pins.remove(&id));
        unsafe {
            if !hud.is_null() {
                DestroyWindow(hud);
            }
            if !bar.is_null() {
                DestroyWindow(bar);
            }
            DestroyWindow(h);
        }
        emit(&self.sink, NativeEvent::PinClosed { id, generation });
        Ok(())
    }
    pub fn front(&self) -> Result<(), String> {
        let ok = unsafe {
            SetWindowPos(
                self.h.get(),
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
        };
        let bar = self.bar_h.get();
        if !bar.is_null() && self.bar_visible.get() {
            unsafe {
                SetWindowPos(
                    bar,
                    HWND_TOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                );
            }
        }
        if ok == 0 { Err(error()) } else { Ok(()) }
    }
    pub fn image(&self, image: Raster, base: (f64, f64)) -> Result<(), String> {
        {
            let mut s = self.spec.borrow_mut();
            s.content = PinContent::Image(image);
            s.base_size = base;
        }
        self.source.borrow_mut().take();
        self.reader.borrow_mut().take();
        self.overlay_blocks.borrow_mut().clear();
        self.overlay_active.set(false);
        self.overlay_loading.set(false);
        self.render()
    }
    pub fn overlay(
        &self,
        active: bool,
        loading: bool,
        blocks: Option<Vec<OverlayBlock>>,
    ) -> Result<(), String> {
        if let Some(b) = blocks {
            *self.overlay_blocks.borrow_mut() = b;
        }
        self.overlay_active.set(active);
        self.overlay_loading.set(loading);
        if active {
            self.reader.borrow_mut().take();
        }
        if loading {
            let en = self.english();
            self.show_hud(
                if en { "Translating…" } else { "翻译中…" },
                Duration::from_secs(12),
            );
        } else {
            self.hide_hud();
        }
        self.render()?;
        if self.bar_visible.get() {
            self.paint_bar();
        }
        Ok(())
    }
    pub fn set_reader(&self, result: Option<OcrResult>) -> Result<(), String> {
        match result {
            Some(res) if !res.blocks.is_empty() || !res.codes.is_empty() => {
                self.overlay_active.set(false);
                *self.reader.borrow_mut() =
                    Some(ui::ReaderState::new(res.blocks, res.codes, self.english()));
                self.hide_hud();
            }
            Some(_) => {
                self.reader.borrow_mut().take();
                let en = self.english();
                self.show_hud(
                    if en {
                        "No text found"
                    } else {
                        "未识别到文字"
                    },
                    Duration::from_millis(1600),
                );
            }
            None => {
                self.reader.borrow_mut().take();
            }
        }
        self.render()?;
        if self.bar_visible.get() {
            self.paint_bar();
        }
        Ok(())
    }
    pub fn patch(&self, patch: PinPatch) -> Result<(), String> {
        let transparent = {
            let mut s = self.spec.borrow_mut();
            if let Some(v) = patch.saved {
                s.saved = v;
            }
            let r = &mut s.record;
            if let Some(v) = patch.transform {
                r.transform = v;
            }
            if let Some(v) = patch.position {
                (r.x, r.y) = v;
            }
            if let Some(v) = patch.scale {
                r.scale = v.clamp(0.05, 16.);
            }
            if let Some(v) = patch.opacity {
                r.opacity = v.clamp(0.15, 1.);
            }
            if let Some(v) = patch.click_through {
                r.click_through = v;
            }
            r.click_through
        };
        let h = self.h.get();
        unsafe {
            let style = GetWindowLongPtrW(h, GWL_EXSTYLE) as u32;
            let new = if transparent {
                style | WS_EX_TRANSPARENT
            } else {
                style & !WS_EX_TRANSPARENT
            };
            if new != style {
                SetWindowLongPtrW(h, GWL_EXSTYLE, new as isize);
                SetWindowPos(
                    h,
                    null_mut(),
                    0,
                    0,
                    0,
                    0,
                    SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        if transparent {
            self.hover.set(false);
            self.hide_bar();
        }
        self.render()?;
        if self.bar_visible.get() {
            self.paint_bar();
        }
        Ok(())
    }

    fn show_hud(&self, text: &str, dur: Duration) {
        let hud = self.hud_h.get();
        if hud.is_null() {
            return;
        }
        let scale = self.scale();
        self.hud_deadline.set(Some(Instant::now() + dur));
        let (px, py, pw, ph) = {
            let s = self.spec.borrow();
            let (pw, ph) = size(&s);
            (s.record.x.round() as i32, s.record.y.round() as i32, pw, ph)
        };
        let max_w = (420.0 * scale).round() as i32;
        let h_px = (26.0 * scale).round() as i32;
        let mut w_px = (120.0 * scale).round() as i32;
        if let Ok(tmp) = capture::Surface::new(max_w, h_px)
            && let Some(measured) = ui::paint(tmp.dc, max_w, h_px, |ctx| {
                let (tw, _) = ctx.measure_text(
                    text,
                    11.5 * scale,
                    ui::font_weight_medium(),
                    false,
                    max_w as f32 - 20.0 * scale,
                    false,
                );
                (tw + 20.0 * scale).clamp(56.0 * scale, max_w as f32)
            })
        {
            w_px = measured.ceil() as i32;
        }
        let Ok(mut surface) = capture::Surface::new(w_px, h_px) else {
            return;
        };
        surface.bytes().fill(0);
        ui::paint(surface.dc, w_px, h_px, |ctx| {
            let box_r = ui::rect_f(0.5, 0.5, w_px as f32 - 1.0, h_px as f32 - 1.0);
            ctx.fill_round_rect(box_r, 6.0 * scale, ui::rgba(17, 19, 21, 0.92));
            ctx.stroke_round_rect(
                box_r,
                6.0 * scale,
                ui::rgba(255, 255, 255, 0.16),
                (1.0 * scale).max(1.0),
            );
            ctx.draw_text(
                text,
                box_r,
                11.5 * scale,
                ui::font_weight_medium(),
                ui::rgba(248, 250, 252, 0.98),
                true,
                true,
                false,
                false,
            );
        });
        let monitor = unsafe { MonitorFromRect(&rect(px, py, pw, ph), MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetMonitorInfoW(monitor, &mut info);
        }
        let b = info.rcWork;
        let x = (px + (pw - w_px) / 2).clamp(b.left + 4, (b.right - w_px - 4).max(b.left + 4));
        let gap = (6.0 * scale).round() as i32;
        let bar_offset = if self.bar_visible.get() {
            (BAR_H * scale).round() as i32 + gap
        } else {
            0
        };
        let y = if py - gap - h_px - bar_offset >= b.top + 4 {
            py - gap - h_px - bar_offset
        } else if py + ph + gap + h_px <= b.bottom - 4 {
            py + ph + gap
        } else {
            (py + 8).clamp(b.top + 4, (b.bottom - h_px - 4).max(b.top + 4))
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hud,
                null_mut(),
                &POINT { x, y },
                &SIZE { cx: w_px, cy: h_px },
                surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            );
            SetWindowPos(
                hud,
                HWND_TOPMOST,
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            SetTimer(hud, HUD_TIMER, 120, None);
        }
    }

    fn hide_hud(&self) {
        self.hud_deadline.set(None);
        let hud = self.hud_h.get();
        if !hud.is_null() {
            unsafe {
                KillTimer(hud, HUD_TIMER);
                ShowWindow(hud, SW_HIDE);
            }
        }
    }

    fn hud_message(&self, m: u32, w: usize) -> Option<isize> {
        if m == WM_TIMER
            && w == HUD_TIMER
            && self.hud_deadline.get().is_some_and(|t| Instant::now() >= t)
        {
            self.hide_hud();
            return Some(0);
        }
        None
    }

    fn position_bar(&self) -> Option<(RECT, f32)> {
        let scale = self.scale();
        let (px, py, pw, ph) = {
            let s = self.spec.borrow();
            let (pw, ph) = size(&s);
            (s.record.x.round() as i32, s.record.y.round() as i32, pw, ph)
        };
        let bw = (BAR_W * scale).round() as i32;
        let bh = (BAR_H * scale).round() as i32;
        let gap = (6.0 * scale).round() as i32;
        let monitor = unsafe { MonitorFromRect(&rect(px, py, pw, ph), MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        unsafe {
            GetMonitorInfoW(monitor, &mut info);
        }
        let b = info.rcWork;
        let x = (px + pw - bw).clamp(b.left + 4, (b.right - bw - 4).max(b.left + 4));
        let y = if py - gap - bh >= b.top + 4 {
            py - gap - bh
        } else if py + ph + gap + bh <= b.bottom - 4 {
            py + ph + gap
        } else {
            (py + 4).clamp(b.top + 4, (b.bottom - bh - 4).max(b.top + 4))
        };
        Some((rect(x, y, bw, bh), scale))
    }

    fn paint_bar(&self) {
        let bar = self.bar_h.get();
        if bar.is_null() {
            return;
        }
        let Some((br, scale)) = self.position_bar() else {
            return;
        };
        self.bar_rect.set(br);
        self.bar_scale.set(scale);
        let bw = br.right - br.left;
        let bh = br.bottom - br.top;
        let Ok(mut surface) = capture::Surface::new(bw, bh) else {
            return;
        };
        surface.bytes().fill(0);
        let saved = self.spec.borrow().saved;
        let reader_on = self.reader.borrow().is_some();
        let trans_on = self.overlay_active.get() || self.overlay_loading.get();
        let flash = self.copied_flash.get();
        let hover = self.bar_hover.get();
        let accent = current_accent();
        let active_fg = if ui::is_light(accent) {
            ui::rgba(17, 19, 21, 1.0)
        } else {
            ui::rgba(255, 255, 255, 1.0)
        };
        ui::paint(surface.dc, bw, bh, |ctx| {
            let plate = ui::rect_f(0.5, 0.5, bw as f32 - 1.0, bh as f32 - 1.0);
            ctx.draw_plate(plate, 8.0 * scale, scale);
            let icons = [
                "drag",
                if saved { "keep_filled" } else { "keep" },
                "ocr",
                "translate",
                if flash { "check" } else { "copy" },
                "more",
            ];
            for (i, icon) in icons.iter().enumerate() {
                let btn = bar_btn_rect(i, scale);
                let active = (i == 1 && saved) || (i == 2 && reader_on) || (i == 3 && trans_on);
                if active {
                    ctx.fill_round_rect(btn, 5.0 * scale, accent);
                } else if hover == Some(i) {
                    ctx.fill_round_rect(btn, 5.0 * scale, ui::rgba(255, 255, 255, 0.16));
                }
                let tint = if active {
                    active_fg
                } else if i == 4 && flash {
                    ui::rgba(74, 222, 128, 1.0)
                } else {
                    ui::rgba(248, 250, 252, 0.96)
                };
                ctx.draw_icon(icon, btn, 13.5 * scale, tint);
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
                bar,
                null_mut(),
                &POINT {
                    x: br.left,
                    y: br.top,
                },
                &SIZE { cx: bw, cy: bh },
                surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            );
            SetWindowPos(
                bar,
                HWND_TOPMOST,
                br.left,
                br.top,
                bw,
                bh,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    fn show_bar(&self) {
        if self.spec.borrow().record.click_through || self.drag.get().is_some() {
            return;
        }
        let h = self.h.get();
        if !h.is_null() {
            unsafe {
                KillTimer(h, HIDE_TIMER);
            }
        }
        self.bar_visible.set(true);
        self.paint_bar();
    }

    fn hide_bar(&self) {
        self.bar_visible.set(false);
        self.bar_hover.set(None);
        let bar = self.bar_h.get();
        if !bar.is_null() {
            unsafe {
                ShowWindow(bar, SW_HIDE);
            }
        }
    }

    fn schedule_hide_bar(&self) {
        let h = self.h.get();
        if !h.is_null() {
            unsafe {
                SetTimer(h, HIDE_TIMER, 160, None);
            }
        }
    }

    fn flash_copied(&self) {
        self.copied_flash.set(true);
        if self.bar_visible.get() {
            self.paint_bar();
        }
        let h = self.h.get();
        if !h.is_null() {
            unsafe {
                SetTimer(h, FLASH_TIMER, 1100, None);
            }
        }
    }

    fn copy_reader_text(&self, text: String) {
        if text.is_empty() {
            return;
        }
        if WindowsPlatform
            .write_clipboard(&ClipboardPayload::Text(text.clone()))
            .is_ok()
        {
            self.flash_copied();
            let count = text.chars().count();
            let en = self.english();
            self.show_hud(
                &if en {
                    format!("Copied {count} chars")
                } else {
                    format!("已复制 {count} 字")
                },
                Duration::from_millis(1400),
            );
        }
    }

    fn render(&self) -> Result<(), String> {
        let h_hwnd = self.h.get();
        if h_hwnd.is_null() {
            return Ok(());
        }
        let scale = self.scale();
        let (w, h, px, py, opacity, content, saved) = {
            let s = self.spec.borrow();
            let (w, h) = size(&s);
            (
                w,
                h,
                s.record.x.round() as i32,
                s.record.y.round() as i32,
                s.record.opacity,
                s.content.clone(),
                s.saved,
            )
        };
        if let PinContent::Image(ref img) = content
            && self.source.borrow().is_none()
        {
            *self.source.borrow_mut() = Some(build_bitmap(img)?);
        }
        let mut surface = capture::Surface::new(w, h)?;
        surface.bytes().fill(0);
        let accent = current_accent();
        let frame_color = if saved {
            accent
        } else {
            ui::rgba(255, 255, 255, 0.22)
        };
        let src_guard = self.source.borrow();
        let reader_guard = self.reader.borrow();
        let overlay_active = self.overlay_active.get();
        let overlay_blocks = self.overlay_blocks.borrow();
        let dst_r = ui::rect_f(0.0, 0.0, w as f32, h as f32);
        ui::paint(surface.dc, w, h, |ctx| {
            match &content {
                PinContent::Image(_) => {
                    if let Some(bmp) = src_guard.as_ref() {
                        ctx.draw_bitmap(
                            &bmp.premul,
                            bmp.width,
                            bmp.height,
                            bmp.width * 4,
                            dst_r,
                            None,
                            1.0,
                            false,
                        );
                    }
                }
                PinContent::Text(s) => {
                    let radius = 8.0 * scale;
                    ctx.fill_round_rect(dst_r, radius, ui::rgba(250, 250, 252, 0.98));
                    let pad = 12.0 * scale;
                    ctx.draw_text(
                        s,
                        ui::rect_f(
                            pad,
                            pad,
                            (w as f32 - pad * 2.0).max(1.0),
                            (h as f32 - pad * 2.0).max(1.0),
                        ),
                        13.5 * scale,
                        ui::font_weight_normal(),
                        ui::rgba(17, 19, 21, 0.96),
                        false,
                        false,
                        true,
                        false,
                    );
                }
                PinContent::Color([r, g, b, a]) => {
                    let radius = 8.0 * scale;
                    let af = f32::from(*a) / 255.0;
                    ctx.fill_round_rect(dst_r, radius, ui::rgba(*r, *g, *b, af));
                    let lum = u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114;
                    let fg = if lum >= 128_000 {
                        ui::rgba(17, 19, 21, 0.95)
                    } else {
                        ui::rgba(248, 250, 252, 0.98)
                    };
                    let text = format!("#{r:02X}{g:02X}{b:02X}\nrgb({r}, {g}, {b})");
                    ctx.draw_text(
                        &text,
                        dst_r,
                        12.0 * scale,
                        ui::font_weight_semibold(),
                        fg,
                        true,
                        true,
                        true,
                        true,
                    );
                }
            }
            if overlay_active && !overlay_blocks.is_empty() {
                ctx.draw_translations(&overlay_blocks, dst_r);
            }
            if let Some(rd) = reader_guard.as_ref() {
                rd.draw(ctx, dst_r, dst_r, None, accent, scale);
            }
            let bw = (1.0 * scale).max(1.0);
            let inset = bw * 0.5;
            let frame_r = D2D_RECT_F {
                left: inset,
                top: inset,
                right: w as f32 - inset,
                bottom: h as f32 - inset,
            };
            if matches!(content, PinContent::Image(_)) {
                ctx.stroke_rect(frame_r, frame_color, bw);
            } else {
                ctx.stroke_round_rect(frame_r, 8.0 * scale, frame_color, bw);
            }
        });
        drop(overlay_blocks);
        drop(reader_guard);
        drop(src_guard);
        let dst = POINT { x: px, y: py };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (opacity * 255.).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let ok = unsafe {
            UpdateLayeredWindow(
                h_hwnd,
                null_mut(),
                &dst,
                &SIZE { cx: w, cy: h },
                surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        if ok == 0 {
            return Err(error());
        }
        Ok(())
    }

    fn queue_wheel(&self, flag: &Cell<bool>) {
        let pending = self.resized.get() || self.faded.get();
        flag.set(true);
        let h = self.h.get();
        if !pending && unsafe { SetTimer(h, WHEEL_TIMER, 80, None) } == 0 {
            self.flush_wheel(h);
        }
    }
    fn flush_wheel(&self, h: HWND) {
        if !self.resized.get() && !self.faded.get() {
            return;
        }
        unsafe {
            KillTimer(h, WHEEL_TIMER);
        }
        let r = self.spec.borrow().record.clone();
        if self.resized.take() {
            self.event(PinEvent::Resize { scale: r.scale });
            self.event(PinEvent::Move { x: r.x, y: r.y });
        }
        if self.faded.take() {
            self.event(PinEvent::Opacity(r.opacity));
        }
    }

    fn zoom(&self, scale: f64, p: POINT) {
        let old = {
            let mut s = self.spec.borrow_mut();
            let r = &mut s.record;
            let old = r.clone();
            let scale = scale.clamp(0.05, 16.);
            let ratio = scale / r.scale.max(0.05);
            let x = p.x as f64 + (r.x - p.x as f64) * ratio;
            let y = p.y as f64 + (r.y - p.y as f64) * ratio;
            (r.scale, r.x, r.y) = (scale, x, y);
            old
        };
        if self.render().is_ok() {
            self.queue_wheel(&self.resized);
            let pct = (self.spec.borrow().record.scale * 100.0).round() as i32;
            self.show_hud(&format!("{pct}%"), Duration::from_millis(900));
            if self.bar_visible.get() {
                self.paint_bar();
            }
        } else {
            self.spec.borrow_mut().record = old;
        }
    }

    fn menu(&self, p: POINT) {
        let en = self.english();
        let trans_on = self.overlay_active.get();
        let cmd = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let labels = if en {
                [
                    "Rotate 90°",
                    "Flip H",
                    "Flip V",
                    if trans_on {
                        "Show original"
                    } else {
                        "Translate image"
                    },
                    "Click-through",
                    "Save As",
                    "Reset Size",
                    "Close",
                ]
            } else {
                [
                    "旋转 90°",
                    "水平翻转",
                    "垂直翻转",
                    if trans_on {
                        "取消翻译"
                    } else {
                        "翻译图片"
                    },
                    "鼠标穿透",
                    "另存为",
                    "重置大小",
                    "关闭",
                ]
            };
            for (i, title) in labels.iter().enumerate() {
                AppendMenuW(menu, MF_STRING, i + 1, wide(title).as_ptr());
            }
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON,
                p.x,
                p.y,
                0,
                self.h.get(),
                null(),
            );
            DestroyMenu(menu);
            cmd
        };
        if self.h.get().is_null() {
            return;
        }
        let mut t = self.spec.borrow().record.transform;
        match cmd {
            1..=3 => {
                match cmd {
                    1 => t.rotate_cw(),
                    2 => t.toggle_flip_x(),
                    _ => t.toggle_flip_y(),
                }
                self.spec.borrow_mut().record.transform = t;
                self.event(PinEvent::Transform(t));
            }
            4 => self.event(PinEvent::Translate),
            5 => {
                let _ = self.patch(PinPatch {
                    click_through: Some(true),
                    ..Default::default()
                });
                self.event(PinEvent::ClickThrough(true));
            }
            6 => self.event(PinEvent::SaveAs),
            7 => self.zoom(1., p),
            8 => {
                let _ = self.close(true);
            }
            _ => {}
        }
    }

    fn export(&self) -> Result<(), String> {
        let image = {
            let s = self.spec.borrow();
            match &s.content {
                PinContent::Image(r) => r.clone(),
                _ => {
                    let (w, h) = size(&s);
                    let mut surface = Surface::new(w, h)?;
                    surface.bytes().fill(0);
                    let content = s.content.clone();
                    let scale = self.scale();
                    ui::paint(surface.dc, w, h, |ctx| {
                        let dst_r = ui::rect_f(0.0, 0.0, w as f32, h as f32);
                        match &content {
                            PinContent::Text(txt) => {
                                ctx.fill_round_rect(
                                    dst_r,
                                    8.0 * scale,
                                    ui::rgba(250, 250, 252, 1.0),
                                );
                                let pad = 12.0 * scale;
                                ctx.draw_text(
                                    txt,
                                    ui::rect_f(
                                        pad,
                                        pad,
                                        (w as f32 - pad * 2.0).max(1.0),
                                        (h as f32 - pad * 2.0).max(1.0),
                                    ),
                                    13.5 * scale,
                                    ui::font_weight_normal(),
                                    ui::rgba(17, 19, 21, 1.0),
                                    false,
                                    false,
                                    true,
                                    false,
                                );
                            }
                            PinContent::Color([r, g, b, a]) => {
                                ctx.fill_round_rect(
                                    dst_r,
                                    8.0 * scale,
                                    ui::rgba(*r, *g, *b, f32::from(*a) / 255.0),
                                );
                            }
                            PinContent::Image(_) => {}
                        }
                    });
                    let bytes = surface.bytes();
                    Raster {
                        width: w as u32,
                        height: h as u32,
                        stride: w as usize * 4,
                        bgra: Arc::from(&*bytes),
                    }
                }
            }
        };
        self.event(PinEvent::DragOut);
        drag::start(self.h.get(), &image)
    }

    fn bar_action(&self, idx: usize) {
        match idx {
            0 => {
                if let Err(message) = self.export() {
                    emit(
                        &self.sink,
                        NativeEvent::Failed {
                            session: None,
                            code: "drag_failed".into(),
                            message,
                        },
                    );
                }
            }
            1 => {
                let keep = !self.spec.borrow().saved;
                self.spec.borrow_mut().saved = keep;
                self.event(PinEvent::Keep(keep));
                let _ = self.render();
                self.paint_bar();
            }
            2 => {
                let has_reader = self.reader.borrow().is_some();
                if has_reader {
                    self.reader.borrow_mut().take();
                    let _ = self.render();
                    self.paint_bar();
                } else {
                    let en = self.english();
                    self.show_hud(
                        if en { "Recognizing…" } else { "识别中…" },
                        Duration::from_secs(10),
                    );
                    self.event(PinEvent::Ocr);
                }
            }
            3 => {
                if self.overlay_active.get() || self.overlay_loading.get() {
                    self.overlay_active.set(false);
                    self.overlay_loading.set(false);
                    self.hide_hud();
                    let _ = self.render();
                    self.paint_bar();
                } else {
                    self.event(PinEvent::Translate);
                }
            }
            4 => {
                let text = self
                    .reader
                    .borrow()
                    .as_ref()
                    .and_then(|rd| rd.selected_text().or_else(|| Some(rd.all_text())));
                if let Some(txt) = text {
                    self.copy_reader_text(txt);
                } else {
                    self.event(PinEvent::Copy);
                    self.flash_copied();
                }
            }
            _ => self.menu(cursor()),
        }
    }

    fn bar_message(&self, m: u32, w: usize, l: isize) -> Option<isize> {
        let bar = self.bar_h.get();
        if bar.is_null() {
            return None;
        }
        let scale = self.bar_scale.get().max(1.0);
        match m {
            WM_MOUSEMOVE => {
                let h = self.h.get();
                if !h.is_null() {
                    unsafe {
                        KillTimer(h, HIDE_TIMER);
                    }
                }
                let mx = (l as i16) as f32;
                let my = ((l >> 16) as i16) as f32;
                let hit =
                    (0..BAR_BTN_COUNT).find(|&i| ui::contains_f(bar_btn_rect(i, scale), mx, my));
                if self.bar_hover.replace(hit) != hit {
                    unsafe {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: bar,
                            dwHoverTime: 0,
                        });
                    }
                    self.paint_bar();
                    if let Some(idx) = hit {
                        let saved = self.spec.borrow().saved;
                        let reader_on = self.reader.borrow().is_some();
                        let trans_on = self.overlay_active.get() || self.overlay_loading.get();
                        let tip = bar_tooltip(idx, self.english(), saved, reader_on, trans_on);
                        self.show_hud(tip, Duration::from_secs(4));
                    } else {
                        self.hide_hud();
                    }
                }
                Some(0)
            }
            WM_MOUSELEAVE => {
                self.bar_hover.set(None);
                self.hide_hud();
                self.paint_bar();
                self.schedule_hide_bar();
                Some(0)
            }
            WM_LBUTTONDOWN => {
                let mx = (l as i16) as f32;
                let my = ((l >> 16) as i16) as f32;
                if let Some(idx) =
                    (0..BAR_BTN_COUNT).find(|&i| ui::contains_f(bar_btn_rect(i, scale), mx, my))
                {
                    self.bar_action(idx);
                }
                Some(0)
            }
            WM_ERASEBKGND | WM_CLOSE => Some(1),
            _ => {
                let _ = w;
                None
            }
        }
    }

    fn message(&self, m: u32, w: usize, l: isize) -> Option<isize> {
        let h = self.h.get();
        if h.is_null() {
            return None;
        }
        match m {
            WM_CLOSE => {
                let _ = self.close(true);
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = ((l as i16) as f32, ((l >> 16) as i16) as f32);
                let handled_by_reader = {
                    let mut guard = self.reader.borrow_mut();
                    if let Some(rd) = guard.as_mut() {
                        let (pw, ph) = size(&self.spec.borrow());
                        let dst = ui::rect_f(0.0, 0.0, pw as f32, ph as f32);
                        let _ = rd.press(x, y, dst, dst, None, self.scale(), true);
                        true
                    } else {
                        false
                    }
                };
                if handled_by_reader {
                    let _ = self.render();
                } else {
                    let _ = self.close(true);
                }
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((l as i16) as f32, ((l >> 16) as i16) as f32);
                if let Some((dx, dy)) = self.drag.get() {
                    let p = cursor();
                    let (nx, ny) = (p.x - dx, p.y - dy);
                    {
                        let mut s = self.spec.borrow_mut();
                        (s.record.x, s.record.y) = (nx.into(), ny.into());
                    }
                    unsafe {
                        SetWindowPos(
                            h,
                            null_mut(),
                            nx,
                            ny,
                            0,
                            0,
                            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                } else {
                    let mut reader_changed = false;
                    {
                        let mut guard = self.reader.borrow_mut();
                        if let Some(rd) = guard.as_mut() {
                            let (pw, ph) = size(&self.spec.borrow());
                            let dst = ui::rect_f(0.0, 0.0, pw as f32, ph as f32);
                            if rd.selecting {
                                reader_changed = rd.drag(x, y, dst);
                            } else {
                                reader_changed = rd.hover(x, y, dst, dst, None, self.scale());
                            }
                        }
                    }
                    if reader_changed {
                        let _ = self.render();
                    }
                    if !self.hover.replace(true) {
                        unsafe {
                            TrackMouseEvent(&mut TRACKMOUSEEVENT {
                                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: h,
                                dwHoverTime: 0,
                            });
                        }
                        self.show_bar();
                    }
                }
            }
            WM_TIMER if w == WHEEL_TIMER => self.flush_wheel(h),
            WM_TIMER if w == HIDE_TIMER => {
                unsafe {
                    KillTimer(h, HIDE_TIMER);
                }
                let p = cursor();
                let on_bar = self.bar_visible.get() && contains(self.bar_rect.get(), p);
                if !self.hover.get() && !on_bar {
                    self.hide_bar();
                }
            }
            WM_TIMER if w == FLASH_TIMER => {
                unsafe {
                    KillTimer(h, FLASH_TIMER);
                }
                self.copied_flash.set(false);
                if self.bar_visible.get() {
                    self.paint_bar();
                }
            }
            WM_MOUSELEAVE => {
                self.flush_wheel(h);
                self.hover.set(false);
                self.schedule_hide_bar();
            }
            WM_LBUTTONDOWN => {
                self.flush_wheel(h);
                let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
                let has_reader = self.reader.borrow().is_some();
                if has_reader {
                    let (pw, ph) = size(&self.spec.borrow());
                    let dst = ui::rect_f(0.0, 0.0, pw as f32, ph as f32);
                    let btn = self.reader.borrow_mut().as_mut().and_then(|rd| {
                        rd.press(x as f32, y as f32, dst, dst, None, self.scale(), false)
                    });
                    if let Some(btn) = btn {
                        match btn.action {
                            "copy_qr" => {
                                if let Some(code) = btn.code_text {
                                    self.copy_reader_text(code);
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
                                if let Some(text) = self
                                    .reader
                                    .borrow()
                                    .as_ref()
                                    .and_then(|rd| rd.selected_text())
                                {
                                    self.copy_reader_text(text);
                                }
                            }
                            "copy_all" => {
                                let text = self
                                    .reader
                                    .borrow()
                                    .as_ref()
                                    .map(|rd| rd.all_text())
                                    .unwrap_or_default();
                                self.copy_reader_text(text);
                            }
                            _ => {}
                        }
                        let _ = self.render();
                    } else if self.reader.borrow().as_ref().is_some_and(|rd| rd.selecting) {
                        unsafe {
                            SetCapture(h);
                        }
                        let _ = self.render();
                    } else {
                        self.drag.set(Some((x, y)));
                        self.hide_bar();
                        unsafe {
                            SetCapture(h);
                        }
                    }
                } else {
                    self.drag.set(Some((x, y)));
                    self.hide_bar();
                    unsafe {
                        SetCapture(h);
                    }
                }
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
                if let Some(rd) = self.reader.borrow_mut().as_mut()
                    && rd.selecting
                {
                    rd.release();
                    if m == WM_LBUTTONUP {
                        unsafe {
                            ReleaseCapture();
                        }
                    }
                    let _ = self.render();
                    return Some(0);
                }
                if self.drag.take().is_some() {
                    if m == WM_LBUTTONUP {
                        unsafe {
                            ReleaseCapture();
                        }
                    }
                    let s = self.spec.borrow();
                    self.event(PinEvent::Move {
                        x: s.record.x,
                        y: s.record.y,
                    });
                    drop(s);
                    if self.hover.get() {
                        self.show_bar();
                    }
                }
            }
            WM_RBUTTONUP => self.menu(cursor()),
            WM_MOUSEWHEEL => {
                let delta = (w >> 16) as i16 as f64 / 120.;
                let r = self.spec.borrow().record.clone();
                if down(VK_MENU) {
                    let opacity = (r.opacity + delta * 0.05).clamp(0.15, 1.);
                    self.spec.borrow_mut().record.opacity = opacity;
                    if self.render().is_ok() {
                        self.queue_wheel(&self.faded);
                        let pct = (opacity * 100.0).round() as i32;
                        self.show_hud(&format!("◐ {pct}%"), Duration::from_millis(900));
                    } else {
                        self.spec.borrow_mut().record.opacity = r.opacity;
                    }
                } else {
                    self.zoom(r.scale * 1.1f64.powf(delta), cursor())
                }
            }
            WM_KEYDOWN => {
                let vk = w as u16;
                match vk {
                    VK_ESCAPE => {
                        let clear_sel = self
                            .reader
                            .borrow()
                            .as_ref()
                            .is_some_and(|rd| rd.has_selection());
                        if clear_sel {
                            if let Some(rd) = self.reader.borrow_mut().as_mut() {
                                rd.clear_selection();
                            }
                            let _ = self.render();
                        } else if self.reader.borrow().is_some() {
                            self.reader.borrow_mut().take();
                            let _ = self.render();
                            if self.bar_visible.get() {
                                self.paint_bar();
                            }
                        } else {
                            let _ = self.close(true);
                        }
                    }
                    VK_A if down(VK_CONTROL) && self.reader.borrow().is_some() => {
                        if let Some(rd) = self.reader.borrow_mut().as_mut() {
                            rd.select_all();
                        }
                        let _ = self.render();
                    }
                    VK_C if down(VK_CONTROL) => {
                        let text = self
                            .reader
                            .borrow()
                            .as_ref()
                            .and_then(|rd| rd.selected_text().or_else(|| Some(rd.all_text())));
                        if let Some(txt) = text {
                            self.copy_reader_text(txt);
                        } else {
                            self.event(PinEvent::Copy);
                            self.flash_copied();
                        }
                    }
                    VK_S if down(VK_CONTROL) => self.event(PinEvent::SaveAs),
                    VK_0 | VK_1 => self.zoom(1., cursor()),
                    VK_R => {
                        let mut t = self.spec.borrow().record.transform;
                        t.rotate_cw();
                        self.spec.borrow_mut().record.transform = t;
                        self.event(PinEvent::Transform(t));
                    }
                    _ => return None,
                }
            }
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
                let (x, y) = {
                    let mut s = self.spec.borrow_mut();
                    let r = &mut s.record;
                    if m == WM_DPICHANGED && l != 0 {
                        let suggested = unsafe { *(l as *const RECT) };
                        (r.x, r.y) = (suggested.left.into(), suggested.top.into());
                    } else {
                        let p = POINT {
                            x: r.x as i32,
                            y: r.y as i32,
                        };
                        let mut info = MONITORINFO {
                            cbSize: size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        if unsafe {
                            GetMonitorInfoW(
                                MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST),
                                &mut info,
                            )
                        } != 0
                        {
                            let b = info.rcWork;
                            r.x = p.x.clamp(b.left, (b.right - 32).max(b.left)).into();
                            r.y = p.y.clamp(b.top, (b.bottom - 32).max(b.top)).into();
                        }
                    }
                    (r.x, r.y)
                };
                self.event(PinEvent::Move { x, y });
                let _ = self.render();
                if self.bar_visible.get() {
                    self.paint_bar();
                }
            }
            _ => return None,
        }
        Some(0)
    }
}
