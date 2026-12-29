use super::capture::{Desktop, Surface};
use super::*;
use crate::core::snap::{detect_edge_rect, snap_drag};
use std::time::{Duration, Instant};
thread_local! {static ACTIVE:RefCell<Option<Rc<RefCell<Overlay>>>>=const{RefCell::new(None)};}
struct Display {
    h: HWND,
    dim: Vec<u8>,
    previous: Option<RECT>,
    lens: Option<RECT>,
    canvas: Surface,
}
struct Overlay {
    desktop: Desktop,
    sink: EventSink,
    displays: Vec<Display>,
    controls: bool,
    english: bool,
    pin_shortcut: String,
    frame_color_bgr: u32,
    point: POINT,
    selection: LogicalRect,
    candidate: Option<usize>,
    resolved: Option<(LogicalRect, Option<String>)>,
    locked: bool,
    drag: Option<POINT>,
    drag_start: Option<(POINT, LogicalRect)>,
    grip: Option<usize>,
    latches: [Option<f64>; 2],
    choices: Vec<LogicalRect>,
    index: usize,
    reply: Option<mpsc::Receiver<Vec<LogicalRect>>>,
    changed: Instant,
    pending: bool,
    manual_region: Option<LogicalRect>,
}
fn area(r: LogicalRect) -> RECT {
    rect(r.x as i32, r.y as i32, r.width as i32, r.height as i32)
}
fn point(p: POINT) -> LogicalRect {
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
const TOOLS: [(&str, CaptureAction); 4] = [
    ("Copy Enter", CaptureAction::Copy),
    ("Pin F3", CaptureAction::PinAndCopy),
    ("Save Ctrl+S", CaptureAction::Save),
    ("OCR", CaptureAction::Ocr),
];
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
    fn redraw_lens(&mut self) {
        let cursor = self.frame(self.point);
        for (i, d) in self.displays.iter_mut().enumerate() {
            unsafe {
                if let Some(old) = d.lens.take() {
                    InvalidateRect(d.h, &old, 0);
                }
                if cursor == Some(i) && (!self.locked || self.drag.is_some()) {
                    let b = area(self.desktop.frozen.frames[i].bounds);
                    let lens = rect(
                        self.point.x - b.left - 125,
                        self.point.y - b.top - 150,
                        255,
                        310,
                    );
                    InvalidateRect(d.h, &lens, 0);
                    d.lens = Some(lens);
                }
            }
        }
    }
    fn redraw(&mut self) {
        let selection = area(self.selection);
        let toolbar = self.toolbar();
        self.redraw_lens();
        for (i, d) in self.displays.iter_mut().enumerate() {
            let b = area(self.desktop.frozen.frames[i].bounds);
            let mut dirty = RECT::default();
            unsafe {
                if IntersectRect(&mut dirty, &selection, &b) != 0 {
                    // Handles and the size label extend beyond the selection.
                    dirty.left -= 3;
                    dirty.top -= 30;
                    dirty.right = (dirty.right + 3).max(selection.left + 230);
                    dirty.bottom = (dirty.bottom + 3).max(b.top + 24);
                }
                if let Some((j, t)) = toolbar
                    && j == i
                {
                    let old = dirty;
                    UnionRect(&mut dirty, &old, &t);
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
        self.selection = point(p);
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
            let window = self.choices[0];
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
    fn motion(&mut self, p: POINT) {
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
                self.redraw();
                return;
            }
            self.point = p;
            let mut endpoint = point(p);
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
            return;
        }
        if previous == (self.selection, self.candidate) {
            self.redraw_lens();
        } else {
            self.redraw();
        }
    }
    fn toolbar(&self) -> Option<(usize, RECT)> {
        if !self.locked || self.drag.is_some() {
            return None;
        }
        let r = area(self.selection);
        let i = self
            .frame(POINT {
                x: r.right - 1,
                y: r.bottom - 1,
            })
            .or_else(|| {
                self.frame(POINT {
                    x: r.left,
                    y: r.top,
                })
            })?;
        let b = area(self.desktop.frozen.frames[i].bounds);
        let width = ((528. * self.desktop.scales[i]) as i32).min(b.right - b.left);
        let y = if r.bottom + 40 < b.bottom {
            r.bottom + 6
        } else {
            r.top - 38
        };
        Some((
            i,
            rect(
                (r.right - width)
                    .max(b.left)
                    .min((b.right - width).max(b.left)),
                y.max(b.top).min((b.bottom - 32).max(b.top)),
                width,
                32,
            ),
        ))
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

    fn paint(&mut self, i: usize, target: HDC, dirty: RECT) {
        if dirty.left >= dirty.right || dirty.top >= dirty.bottom {
            return;
        }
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
            // Both frozen buffers are tightly packed top-down BGRA in physical pixels.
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
            let saved = SaveDC(dc);
            IntersectClipRect(dc, dirty.left, dirty.top, dirty.right, dirty.bottom);
            if r.left < w && r.top < h && r.right > 0 && r.bottom > 0 {
                let brush = GetStockObject(WHITE_BRUSH);
                let accent = CreateSolidBrush(self.frame_color_bgr);
                FrameRect(dc, &r, if accent.is_null() { brush } else { accent });
                if !accent.is_null() {
                    DeleteObject(accent);
                }
                for (x, y) in handles(r) {
                    FillRect(dc, &rect(x - 3, y - 3, 6, 6), brush);
                }
                let app = if self.locked && self.drag.is_none() {
                    self.resolved.as_ref().and_then(|(_, app)| app.as_deref())
                } else {
                    self.candidate
                        .and_then(|j| self.desktop.frozen.candidates[j].source_app.as_deref())
                }
                .unwrap_or("");
                label(
                    dc,
                    rect(r.left, (r.top - 30).max(0), 230, 24),
                    &format!("{} × {}   {app}", r.right - r.left, r.bottom - r.top),
                );
            }
            if self.frame(self.point) == Some(i) && (!self.locked || self.drag.is_some()) {
                let x = self.point.x - b.left;
                let y = self.point.y - b.top;
                let left = if x + 130 > w { x - 125 } else { x + 18 };
                let top = if y + 160 > h { y - 150 } else { y + 18 };
                for row in 0..11 {
                    for col in 0..11 {
                        let [red, green, blue, _] = f
                            .raster
                            .sample_pixel((x + col - 5) as u32, (y + row - 5) as u32)
                            .unwrap_or_default();
                        SetDCBrushColor(dc, u32::from_le_bytes([red, green, blue, 0]));
                        FillRect(
                            dc,
                            &rect(left + col * 10, top + row * 10, 10, 10),
                            GetStockObject(DC_BRUSH),
                        );
                    }
                }
                FrameRect(
                    dc,
                    &rect(left + 50, top + 50, 10, 10),
                    GetStockObject(WHITE_BRUSH),
                );
                let color = self.color().unwrap_or_default();
                let text = format_hex(color);
                let luminance = u32::from(color[0]) * 299
                    + u32::from(color[1]) * 587
                    + u32::from(color[2]) * 114;
                let mut text_rect = rect(left, top + 110, 110, 24);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(
                    dc,
                    if luminance >= 128_000 {
                        0x000000
                    } else {
                        0xffffff
                    },
                );
                DrawTextW(
                    dc,
                    wide(&text).as_ptr(),
                    -1,
                    &mut text_rect,
                    DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
                );
                let border = CreateSolidBrush(self.frame_color_bgr);
                if !border.is_null() {
                    FrameRect(dc, &text_rect, border);
                    DeleteObject(border);
                }
            }
            if let Some((j, t)) = self.toolbar()
                && i == j
            {
                let pin_label = if self.pin_shortcut.is_empty() {
                    if self.english {
                        "Pin".to_string()
                    } else {
                        "贴图".to_string()
                    }
                } else if self.english {
                    format!("Pin {}", self.pin_shortcut)
                } else {
                    format!("贴图 {}", self.pin_shortcut)
                };
                let labels: [String; 6] = if self.english {
                    [
                        "Copy Enter".into(),
                        pin_label,
                        "Save Ctrl+S".into(),
                        "OCR".into(),
                        "Record".into(),
                        "Cancel Esc".into(),
                    ]
                } else {
                    [
                        "复制 ↵".into(),
                        pin_label,
                        "保存 Ctrl+S".into(),
                        "OCR".into(),
                        "录制".into(),
                        "取消 Esc".into(),
                    ]
                };
                let width = (t.right - t.left) / 6;
                for (k, s) in labels.iter().enumerate() {
                    label(
                        dc,
                        rect(t.left - b.left + k as i32 * width, t.top - b.top, width, 32),
                        s,
                    );
                }
            }
            RestoreDC(dc, saved);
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
    let o = active.borrow();
    // Display owns each window and destroys it when the session is released.
    let rect = o.selection;
    let event = if let Some(action) = action {
        if let Some(raster) = o.desktop.frozen.crop_logical_rect(rect) {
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
fn message(h: HWND, m: u32, w: usize, i: usize) -> Option<isize> {
    let active = ACTIVE.with_borrow(Clone::clone)?;
    let mut o = active.try_borrow_mut().ok()?;
    let session = o.desktop.frozen.session;
    let p = cursor();
    let mut done = None;
    match m {
        WM_ERASEBKGND => return Some(1),
        WM_PAINT => unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            o.paint(i, dc, ps.rcPaint);
            EndPaint(h, &ps);
        },
        WM_TIMER => o.tick(),
        WM_MOUSEMOVE => o.motion(p),
        WM_LBUTTONDOWN => {
            if let Some((_, t)) = o.toolbar()
                && contains(t, p)
            {
                let k = ((p.x - t.left) * 6 / (t.right - t.left)) as usize;
                if k == TOOLS.len() {
                    let rect = o.selection;
                    let r = area(rect);
                    let frame = o.desktop.frozen.frames.iter().find(|f| {
                        let b = area(f.bounds);
                        rect.width >= 16.
                            && rect.height >= 16.
                            && r.left >= b.left
                            && r.right <= b.right
                            && r.top >= b.top
                            && r.bottom <= b.bottom
                    })?;
                    let event = NativeEvent::RecordingRequested {
                        session,
                        rect,
                        display_id: Some(frame.display_id.clone()),
                        source_app: o.source(),
                        format: None,
                    };
                    let sink = o.sink.clone();
                    recording::ENGLISH.set(o.english);
                    drop(o);
                    ACTIVE.replace(None);
                    drop(active);
                    emit(&sink, event);
                    return Some(0);
                }
                done = Some(TOOLS.get(k).map(|v| v.1));
            } else {
                if !o.locked && (o.point.x != p.x || o.point.y != p.y) {
                    o.hover(p)
                }
                let r = area(o.selection);
                let grip = handles(r)
                    .iter()
                    .position(|&(x, y)| (p.x - x).abs() <= 5 && (p.y - y).abs() <= 5);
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
        WM_LBUTTONUP if o.drag.is_some() => {
            o.drag = None;
            o.drag_start = None;
            o.locked = true;
            o.resolved = Some((o.selection, o.source()));
            unsafe {
                ReleaseCapture();
            }
            o.redraw()
        }
        WM_LBUTTONDBLCLK
            if contains(area(o.selection), p)
                && !o.toolbar().is_some_and(|(_, t)| contains(t, p)) =>
        {
            done = Some(Some(CaptureAction::Copy))
        }
        WM_RBUTTONDOWN | WM_CLOSE | WM_DISPLAYCHANGE => done = Some(None),
        WM_MOUSEWHEEL => o.cycle((w >> 16) as i16 > 0),
        WM_KEYUP if w as u16 == VK_CONTROL && !o.locked => o.motion(p),
        WM_KEYDOWN => match w as u16 {
            VK_ESCAPE => done = Some(None),
            VK_TAB => o.cycle(!down(VK_SHIFT)),
            VK_F3 => done = Some(Some(CaptureAction::PinAndCopy)),
            VK_RETURN => done = Some(Some(CaptureAction::Copy)),
            VK_S if down(VK_CONTROL) => done = Some(Some(CaptureAction::Save)),
            VK_CONTROL if !o.locked => o.motion(p),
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
                    o.redraw()
                } else {
                    unsafe {
                        SetCursorPos(p.x + dx, p.y + dy);
                    }
                }
            }
            _ => return None,
        },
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
fn parse_hex_bgr(hex: &str) -> u32 {
    let raw = hex.trim().trim_start_matches('#');
    if raw.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u32::from_str_radix(&raw[0..2], 16),
            u32::from_str_radix(&raw[2..4], 16),
            u32::from_str_radix(&raw[4..6], 16),
        )
    {
        return r | (g << 8) | (b << 16);
    }
    0xC7 | (0xA9 << 8) | (0x6B << 16)
}

pub(super) fn start(session: u64, options: CaptureOptions, sink: EventSink) -> Result<(), String> {
    if ACTIVE.with_borrow(Option::is_some) {
        return Err("capture_busy".into());
    }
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
            Rc::new(move |h, m, w, _| message(h, m, w, i)),
        )?;
        displays.push(Display {
            h,
            dim,
            canvas,
            previous: None,
            lens: None,
        });
    }
    let p = cursor();
    let mut o = Overlay {
        desktop,
        sink,
        displays,
        controls: options.control_snap,
        english: options.language.starts_with("en"),
        pin_shortcut: options.pin_shortcut,
        frame_color_bgr: parse_hex_bgr(&options.frame_color),
        point: p,
        selection: point(p),
        candidate: None,
        resolved: None,
        locked: false,
        drag: None,
        drag_start: None,
        grip: None,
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
