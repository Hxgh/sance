use super::capture::Surface;
use super::*;
use std::collections::HashMap;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
thread_local! {static PINS:RefCell<HashMap<String,Rc<Pin>>>=RefCell::new(HashMap::new());}
const WHEEL_TIMER: usize = 1;
struct Layer {
    surface: Surface,
    size: (i32, i32),
    painted: Option<(i32, i32, bool, bool)>,
}
pub(super) struct Pin {
    layer: RefCell<Option<Layer>>,
    source: RefCell<Vec<[u8; 4]>>,
    resized: Cell<bool>,
    faded: Cell<bool>,
    h: Cell<HWND>,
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
        layer: RefCell::new(None),
        source: RefCell::new(Vec::new()),
        resized: Cell::new(false),
        faded: Cell::new(false),
        spec: RefCell::new(spec),
        sink,
        hover: Cell::new(false),
        drag: Cell::new(None),
    });
    let p = pin.clone();
    let h = window(
        WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
        WS_POPUP,
        r,
        null_mut(),
        Rc::new(move |_, m, w, l| p.message(m, w, l)),
    )?;
    pin.h.set(h);
    if let Err(e) = pin.patch(PinPatch::default()) {
        unsafe {
            DestroyWindow(h);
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
fn size(spec: &PinSpec) -> (i32, i32) {
    let side = |v: f64| (v * spec.record.scale).round().max(1.) as i32;
    (side(spec.base_size.0), side(spec.base_size.1))
}
fn content(
    spec: &PinSpec,
    surface: &mut Surface,
    source: &mut Vec<[u8; 4]>,
    w: i32,
    h: i32,
    width: i32,
    height: i32,
) -> Result<(), String> {
    let bytes = surface.bytes();
    if w != width || h != height {
        bytes.fill(0);
    }
    match &spec.content {
        PinContent::Image(image) => {
            let sw = image.width as usize;
            let sh = image.height as usize;
            if source.is_empty() {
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
                source.reserve(sw * sh);
                for row in image.bgra.chunks(image.stride).take(sh) {
                    source.extend(
                        row[..sw * 4]
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|&[b, g, r, a]| {
                                let mul = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
                                [mul(b), mul(g), mul(r), a]
                            }),
                    );
                }
            }
            for (y, row) in bytes
                .chunks_exact_mut(width as usize * 4)
                .take(h as usize)
                .enumerate()
            {
                let offset = y * sh / h as usize * sw;
                let src = &source[offset..offset + sw];
                let dest = &mut row.as_chunks_mut::<4>().0[..w as usize];
                if sw == dest.len() {
                    dest.copy_from_slice(src);
                } else {
                    for (x, pixel) in dest.iter_mut().enumerate() {
                        *pixel = src[x * sw / w as usize];
                    }
                }
            }
        }
        PinContent::Text(s) => {
            unsafe {
                FillRect(surface.dc, &rect(0, 0, w, h), GetStockObject(WHITE_BRUSH));
                SetBkMode(surface.dc, TRANSPARENT as i32);
                DrawTextW(
                    surface.dc,
                    wide(s).as_ptr(),
                    -1,
                    &mut rect(8, 8, w - 16, h - 16),
                    DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL,
                );
            }
            for row in surface
                .bytes()
                .chunks_exact_mut(width as usize * 4)
                .take(h as usize)
            {
                for alpha in row[..w as usize * 4].iter_mut().skip(3).step_by(4) {
                    *alpha = 255
                }
            }
        }
        PinContent::Color([r, g, b, a]) => {
            let mul = |c: u8| (u16::from(c) * u16::from(*a) / 255) as u8;
            let color = [mul(*b), mul(*g), mul(*r), *a];
            for row in surface
                .bytes()
                .chunks_exact_mut(width as usize * 4)
                .take(h as usize)
            {
                for p in row[..w as usize * 4].chunks_exact_mut(4) {
                    p.copy_from_slice(&color)
                }
            }
            let text = format!("#{r:02X}{g:02X}{b:02X}");
            let luminance = u32::from(*r) * 299 + u32::from(*g) * 587 + u32::from(*b) * 114;
            unsafe {
                SetBkMode(surface.dc, TRANSPARENT as i32);
                SetTextColor(surface.dc, if luminance >= 128_000 { 0 } else { 0xffffff });
                let mut area = rect(0, 0, w, h);
                DrawTextW(
                    surface.dc,
                    wide(&text).as_ptr(),
                    -1,
                    &mut area,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let border =
                    CreateSolidBrush(u32::from(*r) | (u32::from(*g) << 8) | (u32::from(*b) << 16));
                if !border.is_null() {
                    FrameRect(surface.dc, &area, border);
                    DeleteObject(border);
                }
            }
        }
    }
    Ok(())
}
impl Pin {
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
        if h.is_null() {
            return Ok(());
        }
        self.flush_wheel(h);
        if notify {
            self.event(PinEvent::Close)
        }
        let s = self.spec.borrow();
        let id = s.record.history_id.clone();
        PINS.with_borrow_mut(|pins| pins.remove(&id));
        unsafe {
            DestroyWindow(h);
        }
        emit(
            &self.sink,
            NativeEvent::PinClosed {
                id,
                generation: s.generation,
            },
        );
        Ok(())
    }
    pub fn front(&self) -> Result<(), String> {
        if unsafe {
            SetWindowPos(
                self.h.get(),
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
            )
        } == 0
        {
            Err(error())
        } else {
            Ok(())
        }
    }
    pub fn image(&self, image: Raster, base: (f64, f64)) -> Result<(), String> {
        let mut s = self.spec.borrow_mut();
        self.source.borrow_mut().clear();
        if let Some(layer) = self.layer.borrow_mut().as_mut() {
            layer.painted = None;
        }
        s.content = PinContent::Image(image);
        s.base_size = base;
        drop(s);
        self.render()
    }
    pub fn patch(&self, patch: PinPatch) -> Result<(), String> {
        let mut s = self.spec.borrow_mut();
        if let Some(v) = patch.saved {
            s.saved = v
        }
        let r = &mut s.record;
        if let Some(v) = patch.transform {
            r.transform = v
        }
        if let Some(v) = patch.position {
            (r.x, r.y) = v
        }
        if let Some(v) = patch.scale {
            r.scale = v.clamp(0.05, 16.)
        }
        if let Some(v) = patch.opacity {
            r.opacity = v.clamp(0., 1.)
        }
        if let Some(v) = patch.click_through {
            r.click_through = v
        }
        let transparent = r.click_through;
        drop(s);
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
            self.hover.set(false)
        }
        self.render()
    }
    fn render(&self) -> Result<(), String> {
        let s = self.spec.borrow();
        let (w, h) = size(&s);
        let bar = self.hover.get();
        let (width, height) = if bar { (w.max(360), h.max(30)) } else { (w, h) };
        // Keep the DC alive without holding a RefCell borrow across reentrant DPI messages.
        let mut layer = match self.layer.take() {
            Some(layer) if layer.size == (width, height) => layer,
            old => match Surface::new(width, height) {
                Ok(surface) => Layer {
                    surface,
                    size: (width, height),
                    painted: None,
                },
                Err(e) => {
                    self.layer.replace(old);
                    return Err(e);
                }
            },
        };
        let surface = &mut layer.surface;
        let key = (w, h, bar, bar && s.saved);
        if layer.painted != Some(key) {
            content(
                &s,
                surface,
                &mut self.source.borrow_mut(),
                w,
                h,
                width,
                height,
            )?;
            if bar {
                let labels = if s.language.starts_with("zh") {
                    [
                        if s.saved { "取消保留" } else { "保留" },
                        "OCR",
                        "翻译",
                        "复制",
                        "...",
                        "拖出",
                    ]
                } else {
                    [
                        if s.saved { "Unkeep" } else { "Keep" },
                        "OCR",
                        "Translate",
                        "Copy",
                        "...",
                        "Drag",
                    ]
                };
                for (i, text) in labels.iter().enumerate() {
                    label(surface.dc, rect(i as i32 * 60, 0, 60, 30), text)
                }
                for row in surface
                    .bytes()
                    .chunks_exact_mut(width as usize * 4)
                    .take(30)
                {
                    for alpha in row[..360 * 4].iter_mut().skip(3).step_by(4) {
                        *alpha = 255
                    }
                }
            }
            layer.painted = Some(key);
        }
        let r = &s.record;
        let dst = POINT {
            x: r.x.round() as i32,
            y: r.y.round() as i32,
        };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (r.opacity * 255.).round() as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        drop(s);
        let ok = unsafe {
            UpdateLayeredWindow(
                self.h.get(),
                null_mut(),
                &dst,
                &SIZE {
                    cx: width,
                    cy: height,
                },
                surface.dc,
                &POINT::default(),
                0,
                &blend,
                ULW_ALPHA,
            )
        };
        if self.layer.borrow().is_none() {
            self.layer.replace(Some(layer));
        }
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
        let s = self.spec.borrow();
        let r = &s.record;
        if self.resized.take() {
            self.event(PinEvent::Resize { scale: r.scale });
            self.event(PinEvent::Move { x: r.x, y: r.y });
        }
        if self.faded.take() {
            self.event(PinEvent::Opacity(r.opacity));
        }
    }

    fn zoom(&self, scale: f64, p: POINT) {
        let mut s = self.spec.borrow_mut();
        let r = &mut s.record;
        let old = r.clone();
        let scale = scale.clamp(0.05, 16.);
        let ratio = scale / r.scale.max(0.05);
        let x = p.x as f64 + (r.x - p.x as f64) * ratio;
        let y = p.y as f64 + (r.y - p.y as f64) * ratio;
        (r.scale, r.x, r.y) = (scale, x, y);
        drop(s);
        if self.render().is_ok() {
            self.queue_wheel(&self.resized);
        } else {
            self.spec.borrow_mut().record = old;
        }
    }
    fn menu(&self, p: POINT) {
        let cmd = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let labels = if self.spec.borrow().language.starts_with("zh") {
                [
                    "旋转 90°",
                    "水平翻转",
                    "垂直翻转",
                    "鼠标穿透",
                    "另存为",
                    "重置大小",
                    "关闭",
                ]
            } else {
                [
                    "Rotate 90°",
                    "Flip H",
                    "Flip V",
                    "Click-through",
                    "Save As",
                    "Reset Size",
                    "Close",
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
            4 => {
                let _ = self.patch(PinPatch {
                    click_through: Some(true),
                    ..Default::default()
                });
                self.event(PinEvent::ClickThrough(true));
            }
            5 => self.event(PinEvent::SaveAs),
            6 => self.zoom(1., p),
            7 => {
                let _ = self.close(true);
            }
            _ => {}
        }
    }
    fn export(&self) -> Result<(), String> {
        let s = self.spec.borrow();
        let image = match &s.content {
            PinContent::Image(r) => r.clone(),
            _ => {
                let (w, h) = size(&s);
                let mut surface = Surface::new(w, h)?;
                content(&s, &mut surface, &mut Vec::new(), w, h, w, h)?;
                let bytes = surface.bytes();
                if let PinContent::Color([r, g, b, a]) = s.content {
                    for p in bytes.chunks_exact_mut(4) {
                        p.copy_from_slice(&[b, g, r, a]);
                    }
                }
                Raster {
                    width: w as u32,
                    height: h as u32,
                    stride: w as usize * 4,
                    bgra: Arc::from(&*bytes),
                }
            }
        };
        drop(s);
        self.event(PinEvent::DragOut);
        drag::start(self.h.get(), &image)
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
            WM_LBUTTONDBLCLK
                if !(self.hover.get()
                    && (0..30).contains(&((l >> 16) as i16 as i32))
                    && (0..360).contains(&(l as i16 as i32))) =>
            {
                let _ = self.close(true);
            }
            WM_MOUSEMOVE => {
                if let Some((dx, dy)) = self.drag.get() {
                    let p = cursor();
                    let (x, y) = (p.x - dx, p.y - dy);
                    {
                        let mut s = self.spec.borrow_mut();
                        (s.record.x, s.record.y) = (x.into(), y.into());
                    }
                    unsafe {
                        SetWindowPos(
                            h,
                            null_mut(),
                            x,
                            y,
                            0,
                            0,
                            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
                        );
                    }
                } else if !self.hover.replace(true) {
                    unsafe {
                        TrackMouseEvent(&mut TRACKMOUSEEVENT {
                            cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                            dwFlags: TME_LEAVE,
                            hwndTrack: h,
                            dwHoverTime: 0,
                        });
                    }
                    let _ = self.render();
                }
            }
            WM_TIMER if w == WHEEL_TIMER => self.flush_wheel(h),
            WM_MOUSELEAVE => {
                self.flush_wheel(h);
                self.hover.set(false);
                let _ = self.render();
            }
            WM_LBUTTONDOWN => {
                self.flush_wheel(h);
                let (x, y) = (l as i16 as i32, (l >> 16) as i16 as i32);
                if self.hover.get() && (0..30).contains(&y) && (0..360).contains(&x) {
                    match x / 60 {
                        0 => {
                            let keep = !self.spec.borrow().saved;
                            self.spec.borrow_mut().saved = keep;
                            self.event(PinEvent::Keep(keep));
                            let _ = self.render();
                        }
                        1 => self.event(PinEvent::Ocr),
                        2 => self.event(PinEvent::Translate),
                        3 => self.event(PinEvent::Copy),
                        4 => self.menu(cursor()),
                        _ => {
                            if let Err(message) = self.export() {
                                emit(
                                    &self.sink,
                                    NativeEvent::Failed {
                                        session: None,
                                        code: "drag_failed".into(),
                                        message,
                                    },
                                )
                            }
                        }
                    }
                } else {
                    self.drag.set(Some((x, y)));
                    unsafe {
                        SetCapture(h);
                    }
                }
            }
            WM_LBUTTONUP | WM_CAPTURECHANGED => {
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
                }
            }
            WM_RBUTTONUP => self.menu(cursor()),
            WM_MOUSEWHEEL => {
                let delta = (w >> 16) as i16 as f64 / 120.;
                let r = self.spec.borrow().record.clone();
                if down(VK_MENU) {
                    let opacity = (r.opacity + delta * 0.05).clamp(0.1, 1.);
                    self.spec.borrow_mut().record.opacity = opacity;
                    if self.render().is_ok() {
                        self.queue_wheel(&self.faded);
                    } else {
                        self.spec.borrow_mut().record.opacity = r.opacity;
                    }
                } else {
                    self.zoom(r.scale * 1.1f64.powf(delta), cursor())
                }
            }
            WM_KEYDOWN if w as u16 == VK_0 => self.zoom(1., cursor()),
            WM_DPICHANGED | WM_DISPLAYCHANGE => {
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
                        GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut info)
                    } != 0
                    {
                        let b = info.rcWork;
                        r.x = p.x.clamp(b.left, (b.right - 32).max(b.left)).into();
                        r.y = p.y.clamp(b.top, (b.bottom - 32).max(b.top)).into();
                    }
                }
                let (x, y) = (r.x, r.y);
                drop(s);
                self.event(PinEvent::Move { x, y });
                let _ = self.render();
            }
            _ => return None,
        }
        Some(0)
    }
}
