use crate::core::overlay_translate::OverlayBlock;
use crate::platform::OcrBlock;
use ::windows::{
    Win32::{
        Foundation::RECT as WinRect,
        Graphics::{
            Direct2D::{
                Common::{
                    D2D_RECT_F, D2D_SIZE_U, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F,
                    D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED,
                    D2D1_FIGURE_END_OPEN, D2D1_PIXEL_FORMAT,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_BITMAP_PROPERTIES,
                D2D1_CAP_STYLE_ROUND, D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_CLIP,
                D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
                D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES,
                D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
                D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
                D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SolidColorBrush,
                ID2D1StrokeStyle,
            },
            DirectWrite::{
                DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR, DWRITE_TEXT_ALIGNMENT_CENTER,
                DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TRIMMING,
                DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
                DWRITE_WORD_WRAPPING_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
            },
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            Gdi::HDC as WinHdc,
        },
    },
    core::HSTRING,
};
use std::cell::RefCell;
use std::collections::HashMap;
use windows_numerics::Vector2;
use windows_sys::Win32::Graphics::Gdi::GdiFlush;

pub(super) struct D2dCtx {
    pub factory: ID2D1Factory,
    pub dwrite: IDWriteFactory,
    pub rt: ID2D1DCRenderTarget,
    pub round_stroke: ID2D1StrokeStyle,
    formats: HashMap<(u32, i32, u8), IDWriteTextFormat>,
}

impl D2dCtx {
    fn new() -> Result<Self, String> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                .map_err(|e| e.to_string())?;
            let dwrite: IDWriteFactory =
                DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).map_err(|e| e.to_string())?;
            let rt = Self::make_target(&factory)?;
            let round_stroke = factory
                .CreateStrokeStyle(
                    &D2D1_STROKE_STYLE_PROPERTIES {
                        startCap: D2D1_CAP_STYLE_ROUND,
                        endCap: D2D1_CAP_STYLE_ROUND,
                        dashCap: D2D1_CAP_STYLE_ROUND,
                        lineJoin: D2D1_LINE_JOIN_ROUND,
                        miterLimit: 2.0,
                        dashStyle: D2D1_DASH_STYLE_SOLID,
                        dashOffset: 0.0,
                    },
                    None,
                )
                .map_err(|e| e.to_string())?;
            Ok(Self {
                factory,
                dwrite,
                rt,
                round_stroke,
                formats: HashMap::new(),
            })
        }
    }

    fn make_target(factory: &ID2D1Factory) -> Result<ID2D1DCRenderTarget, String> {
        unsafe {
            let rt = factory
                .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                    r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    usage: D2D1_RENDER_TARGET_USAGE_NONE,
                    minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
                })
                .map_err(|e| e.to_string())?;
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            // Grayscale keeps premultiplied alpha crisp on layered windows.
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(rt)
        }
    }

    fn text_format(
        &mut self,
        size: f32,
        weight: i32,
        flags: u8, // bit0: center_x, bit1: center_y, bit2: wrap, bit3: mono
    ) -> Result<IDWriteTextFormat, String> {
        let key = ((size * 10.0).round().max(60.0) as u32, weight, flags);
        if let Some(fmt) = self.formats.get(&key) {
            return Ok(fmt.clone());
        }
        let family = if flags & 8 != 0 {
            "Consolas"
        } else {
            "Segoe UI"
        };
        unsafe {
            let fmt = self
                .dwrite
                .CreateTextFormat(
                    &HSTRING::from(family),
                    None,
                    DWRITE_FONT_WEIGHT(weight),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    key.0 as f32 / 10.0,
                    &HSTRING::from(""),
                )
                .map_err(|e| e.to_string())?;
            fmt.SetTextAlignment(if flags & 1 != 0 {
                DWRITE_TEXT_ALIGNMENT_CENTER
            } else {
                DWRITE_TEXT_ALIGNMENT_LEADING
            })
            .map_err(|e| e.to_string())?;
            fmt.SetParagraphAlignment(if flags & 2 != 0 {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            })
            .map_err(|e| e.to_string())?;
            if flags & 4 != 0 {
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)
                    .map_err(|e| e.to_string())?;
            } else {
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)
                    .map_err(|e| e.to_string())?;
                if let Ok(ellipsis) = self.dwrite.CreateEllipsisTrimmingSign(&fmt) {
                    let _ = fmt.SetTrimming(
                        &DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        },
                        &ellipsis,
                    );
                }
            }
            self.formats.insert(key, fmt.clone());
            Ok(fmt)
        }
    }

    pub fn brush(&self, color: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush, String> {
        unsafe {
            self.rt
                .CreateSolidColorBrush(&color, None)
                .map_err(|e| e.to_string())
        }
    }

    pub fn fill_rect(&self, r: D2D_RECT_F, color: D2D1_COLOR_F) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.FillRectangle(&r, &b);
            }
        }
    }

    pub fn stroke_rect(&self, r: D2D_RECT_F, color: D2D1_COLOR_F, width: f32) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.DrawRectangle(&r, &b, width, None);
            }
        }
    }

    pub fn fill_round_rect(&self, r: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.FillRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                );
            }
        }
    }

    pub fn stroke_round_rect(&self, r: D2D_RECT_F, radius: f32, color: D2D1_COLOR_F, width: f32) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.DrawRoundedRectangle(
                    &D2D1_ROUNDED_RECT {
                        rect: r,
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &b,
                    width,
                    None,
                );
            }
        }
    }

    pub fn fill_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, color: D2D1_COLOR_F) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: cx, Y: cy },
                        radiusX: rx,
                        radiusY: ry,
                    },
                    &b,
                );
            }
        }
    }

    pub fn stroke_ellipse(
        &self,
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        color: D2D1_COLOR_F,
        width: f32,
    ) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.DrawEllipse(
                    &D2D1_ELLIPSE {
                        point: Vector2 { X: cx, Y: cy },
                        radiusX: rx,
                        radiusY: ry,
                    },
                    &b,
                    width,
                    None,
                );
            }
        }
    }

    pub fn draw_line(&self, p0: (f32, f32), p1: (f32, f32), color: D2D1_COLOR_F, width: f32) {
        if let Ok(b) = self.brush(color) {
            unsafe {
                self.rt.DrawLine(
                    Vector2 { X: p0.0, Y: p0.1 },
                    Vector2 { X: p1.0, Y: p1.1 },
                    &b,
                    width,
                    &self.round_stroke,
                );
            }
        }
    }

    pub fn draw_polyline(&self, pts: &[(f32, f32)], color: D2D1_COLOR_F, width: f32, closed: bool) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            sink.BeginFigure(
                Vector2 {
                    X: pts[0].0,
                    Y: pts[0].1,
                },
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            let rest: Vec<Vector2> = pts[1..]
                .iter()
                .map(|&(x, y)| Vector2 { X: x, Y: y })
                .collect();
            sink.AddLines(&rest);
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
            if sink.Close().is_ok()
                && let Ok(b) = self.brush(color)
            {
                self.rt.DrawGeometry(&geo, &b, width, &self.round_stroke);
            }
        }
    }

    pub fn fill_polygon(&self, pts: &[(f32, f32)], color: D2D1_COLOR_F) {
        if pts.len() < 3 {
            return;
        }
        unsafe {
            let Ok(geo) = self.factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink) = geo.Open() else {
                return;
            };
            sink.BeginFigure(
                Vector2 {
                    X: pts[0].0,
                    Y: pts[0].1,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            let rest: Vec<Vector2> = pts[1..]
                .iter()
                .map(|&(x, y)| Vector2 { X: x, Y: y })
                .collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok()
                && let Ok(b) = self.brush(color)
            {
                self.rt.FillGeometry(&geo, &b, None);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_bitmap(
        &self,
        bgra_premul: &[u8],
        src_w: u32,
        src_h: u32,
        src_stride: u32,
        dst: D2D_RECT_F,
        src: Option<D2D_RECT_F>,
        opacity: f32,
        nearest: bool,
    ) {
        if src_w == 0 || src_h == 0 || bgra_premul.is_empty() {
            return;
        }
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        unsafe {
            if let Ok(bmp) = self.rt.CreateBitmap(
                D2D_SIZE_U {
                    width: src_w,
                    height: src_h,
                },
                Some(bgra_premul.as_ptr().cast()),
                src_stride,
                &props,
            ) {
                let mode = if nearest {
                    D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
                } else {
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
                };
                self.rt.DrawBitmap(
                    &bmp,
                    Some(&dst),
                    opacity,
                    mode,
                    src.as_ref().map(|r| r as *const _),
                );
            }
        }
    }

    pub fn measure_text(
        &mut self,
        text: &str,
        size: f32,
        weight: i32,
        mono: bool,
        max_w: f32,
        wrap: bool,
    ) -> (f32, f32) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return (0.0, size * 1.2);
        }
        let flags = (u8::from(wrap) << 2) | (u8::from(mono) << 3);
        let Ok(fmt) = self.text_format(size, weight, flags) else {
            return (text.chars().count() as f32 * size * 0.6, size * 1.25);
        };
        unsafe {
            let Ok(layout) = self.dwrite.CreateTextLayout(&wide, &fmt, max_w, 4096.0) else {
                return (text.chars().count() as f32 * size * 0.6, size * 1.25);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                (m.widthIncludingTrailingWhitespace.ceil(), m.height.ceil())
            } else {
                (text.chars().count() as f32 * size * 0.6, size * 1.25)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        text: &str,
        r: D2D_RECT_F,
        size: f32,
        weight: i32,
        color: D2D1_COLOR_F,
        center_x: bool,
        center_y: bool,
        wrap: bool,
        mono: bool,
    ) {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if wide.is_empty() {
            return;
        }
        let flags = u8::from(center_x)
            | (u8::from(center_y) << 1)
            | (u8::from(wrap) << 2)
            | (u8::from(mono) << 3);
        let Ok(fmt) = self.text_format(size, weight, flags) else {
            return;
        };
        let Ok(brush) = self.brush(color) else {
            return;
        };
        unsafe {
            self.rt.DrawText(
                &wide,
                &fmt,
                &r,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn draw_plate(&self, r: D2D_RECT_F, radius: f32, scale: f32) {
        self.fill_round_rect(r, radius, rgba(22, 23, 26, 0.90));
        self.stroke_round_rect(r, radius, rgba(255, 255, 255, 0.14), (1.0 * scale).max(1.0));
    }

    pub fn draw_tooltip(&mut self, text: &str, anchor: D2D_RECT_F, bounds: D2D_RECT_F, scale: f32) {
        if text.is_empty() {
            return;
        }
        let font = 11.0 * scale;
        let (tw, _) = self.measure_text(
            text,
            font,
            DWRITE_FONT_WEIGHT_MEDIUM.0,
            false,
            600.0 * scale,
            false,
        );
        let pad_x = 8.0 * scale;
        let h = 22.0 * scale;
        let w = tw + pad_x * 2.0;
        let gap = 6.0 * scale;
        let mut x = (anchor.left + anchor.right - w) * 0.5;
        x = x.clamp(
            bounds.left + 4.0 * scale,
            (bounds.right - w - 4.0 * scale).max(bounds.left + 4.0 * scale),
        );
        let y = if anchor.top - gap - h >= bounds.top + 4.0 * scale {
            anchor.top - gap - h
        } else {
            (anchor.bottom + gap).min(bounds.bottom - h - 4.0 * scale)
        };
        let box_r = rect_f(x, y, w, h);
        self.fill_round_rect(box_r, 5.0 * scale, rgba(17, 19, 21, 0.94));
        self.stroke_round_rect(
            box_r,
            5.0 * scale,
            rgba(255, 255, 255, 0.14),
            (1.0 * scale).max(1.0),
        );
        self.draw_text(
            text,
            box_r,
            font,
            DWRITE_FONT_WEIGHT_MEDIUM.0,
            rgba(248, 250, 252, 1.0),
            true,
            true,
            false,
            false,
        );
    }

    pub fn draw_notice(&mut self, text: &str, cx: f32, y: f32, bounds: D2D_RECT_F, scale: f32) {
        if text.is_empty() {
            return;
        }
        let font = 11.5 * scale;
        let (tw, _) = self.measure_text(
            text,
            font,
            DWRITE_FONT_WEIGHT_MEDIUM.0,
            false,
            600.0 * scale,
            false,
        );
        let w = (tw + 18.0 * scale).min((bounds.right - bounds.left - 16.0 * scale).max(60.0));
        let h = 24.0 * scale;
        let x = (cx - w * 0.5).clamp(
            bounds.left + 8.0 * scale,
            (bounds.right - w - 8.0 * scale).max(bounds.left + 8.0 * scale),
        );
        let y = y.clamp(
            bounds.top + 8.0 * scale,
            (bounds.bottom - h - 8.0 * scale).max(bounds.top + 8.0 * scale),
        );
        let box_r = rect_f(x, y, w, h);
        self.fill_round_rect(box_r, 6.0 * scale, rgba(17, 19, 21, 0.92));
        self.stroke_round_rect(
            box_r,
            6.0 * scale,
            rgba(255, 255, 255, 0.16),
            (1.0 * scale).max(1.0),
        );
        self.draw_text(
            text,
            box_r,
            font,
            DWRITE_FONT_WEIGHT_MEDIUM.0,
            rgba(248, 250, 252, 1.0),
            true,
            true,
            false,
            false,
        );
    }

    /// Crisp 16x16 vector icon set aligned with macOS SF Symbols.
    pub fn draw_icon(&self, name: &str, box_r: D2D_RECT_F, size: f32, color: D2D1_COLOR_F) {
        let cx = (box_r.left + box_r.right) * 0.5;
        let cy = (box_r.top + box_r.bottom) * 0.5;
        let u = size / 16.0;
        let p = |x: f32, y: f32| (cx + (x - 8.0) * u, cy + (y - 8.0) * u);
        let sw = (1.35 * u).max(1.05);
        match name {
            "rect" => {
                let (x0, y0) = p(2.5, 3.5);
                let (x1, y1) = p(13.5, 12.5);
                self.stroke_round_rect(
                    D2D_RECT_F {
                        left: x0,
                        top: y0,
                        right: x1,
                        bottom: y1,
                    },
                    1.5 * u,
                    color,
                    sw,
                );
            }
            "arrow" => {
                self.draw_line(p(3.0, 13.0), p(12.5, 3.5), color, sw);
                self.draw_polyline(&[p(6.5, 3.5), p(12.5, 3.5), p(12.5, 9.5)], color, sw, false);
            }
            "pen" => {
                self.draw_polyline(
                    &[
                        p(3.0, 13.0),
                        p(4.0, 9.5),
                        p(11.0, 2.5),
                        p(13.5, 5.0),
                        p(6.5, 12.0),
                        p(3.0, 13.0),
                    ],
                    color,
                    sw,
                    false,
                );
                self.draw_line(p(9.5, 4.0), p(12.0, 6.5), color, sw * 0.85);
            }
            "mosaic" => {
                let s = 3.0 * u;
                for row in 0..3 {
                    for col in 0..3 {
                        let (x, y) = p(3.5 + col as f32 * 3.0, 3.5 + row as f32 * 3.0);
                        let alpha = if (row + col) % 2 == 0 {
                            color.a
                        } else {
                            color.a * 0.35
                        };
                        self.fill_rect(rect_f(x, y, s, s), D2D1_COLOR_F { a: alpha, ..color });
                    }
                }
                let (x0, y0) = p(3.2, 3.2);
                let (x1, y1) = p(12.8, 12.8);
                self.stroke_round_rect(
                    D2D_RECT_F {
                        left: x0,
                        top: y0,
                        right: x1,
                        bottom: y1,
                    },
                    1.0 * u,
                    color,
                    sw * 0.75,
                );
            }
            "text" => {
                self.draw_line(p(3.5, 4.0), p(12.5, 4.0), color, sw);
                self.draw_line(p(8.0, 4.0), p(8.0, 12.5), color, sw);
                self.draw_line(p(6.0, 12.5), p(10.0, 12.5), color, sw * 0.9);
            }
            "undo" => {
                self.draw_polyline(&[p(5.5, 3.5), p(2.5, 6.5), p(5.5, 9.5)], color, sw, false);
                self.draw_polyline(
                    &[
                        p(2.8, 6.5),
                        p(9.5, 6.5),
                        p(12.0, 7.6),
                        p(13.0, 10.0),
                        p(12.0, 12.2),
                        p(9.5, 13.0),
                        p(6.5, 13.0),
                    ],
                    color,
                    sw,
                    false,
                );
            }
            "redo" => {
                self.draw_polyline(
                    &[p(10.5, 3.5), p(13.5, 6.5), p(10.5, 9.5)],
                    color,
                    sw,
                    false,
                );
                self.draw_polyline(
                    &[
                        p(13.2, 6.5),
                        p(6.5, 6.5),
                        p(4.0, 7.6),
                        p(3.0, 10.0),
                        p(4.0, 12.2),
                        p(6.5, 13.0),
                        p(9.5, 13.0),
                    ],
                    color,
                    sw,
                    false,
                );
            }
            "ocr" => {
                // Viewfinder corners + text lines.
                self.draw_polyline(&[p(2.5, 5.5), p(2.5, 2.5), p(5.5, 2.5)], color, sw, false);
                self.draw_polyline(
                    &[p(10.5, 2.5), p(13.5, 2.5), p(13.5, 5.5)],
                    color,
                    sw,
                    false,
                );
                self.draw_polyline(
                    &[p(2.5, 10.5), p(2.5, 13.5), p(5.5, 13.5)],
                    color,
                    sw,
                    false,
                );
                self.draw_polyline(
                    &[p(10.5, 13.5), p(13.5, 13.5), p(13.5, 10.5)],
                    color,
                    sw,
                    false,
                );
                self.draw_line(p(5.2, 6.2), p(10.8, 6.2), color, sw * 0.85);
                self.draw_line(p(5.2, 9.8), p(9.4, 9.8), color, sw * 0.85);
            }
            "translate" => {
                self.stroke_ellipse(cx, cy, 5.5 * u, 5.5 * u, color, sw * 0.9);
                self.stroke_ellipse(cx, cy, 2.6 * u, 5.5 * u, color, sw * 0.75);
                self.draw_line(p(2.8, 6.2), p(13.2, 6.2), color, sw * 0.7);
                self.draw_line(p(2.8, 9.8), p(13.2, 9.8), color, sw * 0.7);
            }
            "copy" => {
                let (a0, b0) = p(5.5, 5.0);
                let (a1, b1) = p(12.8, 13.2);
                self.stroke_round_rect(
                    D2D_RECT_F {
                        left: a0,
                        top: b0,
                        right: a1,
                        bottom: b1,
                    },
                    1.2 * u,
                    color,
                    sw * 0.9,
                );
                self.draw_polyline(
                    &[
                        p(10.2, 5.0),
                        p(10.2, 2.8),
                        p(3.2, 2.8),
                        p(3.2, 10.5),
                        p(5.5, 10.5),
                    ],
                    color,
                    sw * 0.9,
                    false,
                );
            }
            "check" => {
                self.draw_polyline(
                    &[p(3.0, 8.2), p(6.4, 11.8), p(13.0, 4.4)],
                    color,
                    sw * 1.15,
                    false,
                );
            }
            "pin" => {
                self.draw_line(p(5.5, 3.0), p(10.5, 3.0), color, sw);
                self.draw_polyline(
                    &[
                        p(6.2, 3.0),
                        p(5.5, 8.0),
                        p(3.8, 9.5),
                        p(12.2, 9.5),
                        p(10.5, 8.0),
                        p(9.8, 3.0),
                    ],
                    color,
                    sw * 0.9,
                    false,
                );
                self.draw_line(p(8.0, 9.5), p(8.0, 13.8), color, sw);
            }
            "save" => {
                self.draw_line(p(8.0, 2.6), p(8.0, 10.2), color, sw);
                self.draw_polyline(&[p(5.0, 7.2), p(8.0, 10.2), p(11.0, 7.2)], color, sw, false);
                self.draw_polyline(
                    &[p(3.0, 10.2), p(3.0, 13.0), p(13.0, 13.0), p(13.0, 10.2)],
                    color,
                    sw,
                    false,
                );
            }
            "record" => {
                self.stroke_ellipse(cx, cy, 5.5 * u, 5.5 * u, color, sw * 0.9);
                self.fill_ellipse(cx, cy, 2.8 * u, 2.8 * u, color);
            }
            "close" => {
                self.draw_line(p(4.0, 4.0), p(12.0, 12.0), color, sw * 1.05);
                self.draw_line(p(12.0, 4.0), p(4.0, 12.0), color, sw * 1.05);
            }
            "drag" => {
                self.draw_line(p(8.0, 10.2), p(8.0, 2.6), color, sw);
                self.draw_polyline(&[p(5.0, 5.6), p(8.0, 2.6), p(11.0, 5.6)], color, sw, false);
                self.draw_polyline(
                    &[p(3.2, 8.8), p(3.2, 13.0), p(12.8, 13.0), p(12.8, 8.8)],
                    color,
                    sw,
                    false,
                );
            }
            "keep" => {
                self.draw_polyline(
                    &[
                        p(4.5, 2.8),
                        p(11.5, 2.8),
                        p(11.5, 13.2),
                        p(8.0, 10.4),
                        p(4.5, 13.2),
                        p(4.5, 2.8),
                    ],
                    color,
                    sw * 0.95,
                    true,
                );
            }
            "keep_filled" => {
                self.fill_polygon(
                    &[
                        p(4.5, 2.8),
                        p(11.5, 2.8),
                        p(11.5, 13.2),
                        p(8.0, 10.4),
                        p(4.5, 13.2),
                    ],
                    color,
                );
            }
            "more" => {
                for dx in [-4.0f32, 0.0, 4.0] {
                    self.fill_ellipse(cx + dx * u, cy, 1.3 * u, 1.3 * u, color);
                }
            }
            "play" => {
                self.fill_polygon(&[p(5.0, 3.2), p(12.8, 8.0), p(5.0, 12.8)], color);
            }
            "pause" => {
                let (x0, y0) = p(4.4, 3.4);
                self.fill_round_rect(rect_f(x0, y0, 2.6 * u, 9.2 * u), 0.8 * u, color);
                let (x1, y1) = p(9.0, 3.4);
                self.fill_round_rect(rect_f(x1, y1, 2.6 * u, 9.2 * u), 0.8 * u, color);
            }
            "stop" => {
                let (x0, y0) = p(4.0, 4.0);
                self.fill_round_rect(rect_f(x0, y0, 8.0 * u, 8.0 * u), 1.4 * u, color);
            }
            "open_ext" => {
                self.draw_line(p(4.5, 11.5), p(11.5, 4.5), color, sw * 0.95);
                self.draw_polyline(
                    &[p(6.2, 4.5), p(11.5, 4.5), p(11.5, 9.8)],
                    color,
                    sw * 0.95,
                    false,
                );
            }
            "box_shape" => {
                let (x0, y0) = p(3.0, 3.8);
                let (x1, y1) = p(13.0, 12.2);
                self.stroke_round_rect(
                    D2D_RECT_F {
                        left: x0,
                        top: y0,
                        right: x1,
                        bottom: y1,
                    },
                    1.2 * u,
                    color,
                    sw * 0.9,
                );
            }
            "brush_shape" => {
                self.draw_polyline(
                    &[
                        p(3.0, 11.2),
                        p(5.6, 8.6),
                        p(7.2, 10.2),
                        p(11.6, 4.0),
                        p(13.0, 5.4),
                        p(7.6, 12.4),
                        p(3.0, 12.4),
                    ],
                    color,
                    sw * 0.85,
                    true,
                );
            }
            "frost" => {
                for dy in [-3.5f32, 0.0, 3.5] {
                    self.draw_line(p(3.4, 8.0 + dy), p(12.6, 8.0 + dy), color, sw * 0.9);
                }
            }
            "solid" => {
                let (x0, y0) = p(3.2, 3.8);
                self.fill_round_rect(rect_f(x0, y0, 9.6 * u, 8.4 * u), 1.4 * u, color);
            }
            _ => {}
        }
    }

    pub fn draw_translations(&mut self, blocks: &[OverlayBlock], dest: D2D_RECT_F) {
        let dw = dest.right - dest.left;
        let dh = dest.bottom - dest.top;
        if dw <= 2.0 || dh <= 2.0 || blocks.is_empty() {
            return;
        }
        unsafe {
            self.rt
                .PushAxisAlignedClip(&dest, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
        }
        for b in blocks {
            if b.translated_text.trim().is_empty() {
                continue;
            }
            let x = dest.left + b.x as f32 * dw;
            let y = dest.top + b.y as f32 * dh;
            let w = (b.width as f32 * dw).max(16.0);
            let h = (b.height as f32 * dh).max(12.0);
            let pad = (h * 0.06).clamp(2.0, 5.0);
            let box_r = rect_f(x - pad, y - pad * 0.5, w + pad * 2.0, h + pad);
            let bg = rgb(b.bg, 0.94);
            let fg = rgb(b.fg, 1.0);
            self.fill_round_rect(box_r, (h * 0.14).clamp(2.0, 5.0), bg);

            let line_h = (b.line_height as f32 * dh).max(8.0);
            let mut font_size = (line_h * 0.80).clamp(8.5, 42.0);
            let inner_w = (w).max(10.0);
            let inner_h = (h).max(10.0);
            for _ in 0..8 {
                let (_, th) = self.measure_text(
                    &b.translated_text,
                    font_size,
                    DWRITE_FONT_WEIGHT_NORMAL.0,
                    false,
                    inner_w,
                    true,
                );
                if th <= inner_h + 4.0 || font_size <= 8.5 {
                    break;
                }
                font_size = (font_size * 0.88).max(8.5);
            }
            self.draw_text(
                &b.translated_text,
                rect_f(x, y, inner_w, inner_h),
                font_size,
                DWRITE_FONT_WEIGHT_NORMAL.0,
                fg,
                false,
                true,
                true,
                false,
            );
        }
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
    }
}

thread_local! {
    static CTX: RefCell<Option<D2dCtx>> = const { RefCell::new(None) };
}

/// Bind `dc` (32bpp top-down DIBSection) for Direct2D drawing.
/// Never calls `Clear()`, so existing pixels written by CPU remain intact unless overwritten.
pub(super) fn paint<R>(
    dc: windows_sys::Win32::Graphics::Gdi::HDC,
    w: i32,
    h: i32,
    f: impl FnOnce(&mut D2dCtx) -> R,
) -> Option<R> {
    if w <= 0 || h <= 0 || dc.is_null() {
        return None;
    }
    unsafe {
        GdiFlush();
    }
    CTX.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = D2dCtx::new().ok();
        }
        let ctx = slot.as_mut()?;
        let rc = WinRect {
            left: 0,
            top: 0,
            right: w,
            bottom: h,
        };
        unsafe {
            if ctx.rt.BindDC(WinHdc(dc), &rc).is_err() {
                if let Ok(rt) = D2dCtx::make_target(&ctx.factory) {
                    ctx.rt = rt;
                }
                ctx.rt.BindDC(WinHdc(dc), &rc).ok()?;
            }
            ctx.rt.BeginDraw();
        }
        let out = f(ctx);
        let res = unsafe { ctx.rt.EndDraw(None, None) };
        if res.is_err() {
            // Recreate render target cleanly on device loss.
            if let Ok(rt) = D2dCtx::make_target(&ctx.factory) {
                ctx.rt = rt;
            }
        }
        Some(out)
    })
}

pub(super) fn rect_f(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub(super) fn contains_f(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub(super) fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: f32::from(r) / 255.0,
        g: f32::from(g) / 255.0,
        b: f32::from(b) / 255.0,
        a,
    }
}

pub(super) fn rgb(c: [u8; 3], a: f32) -> D2D1_COLOR_F {
    rgba(c[0], c[1], c[2], a)
}

pub(super) fn parse_hex_color(hex: &str) -> D2D1_COLOR_F {
    let raw = hex.trim().trim_start_matches('#');
    if raw.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&raw[0..2], 16),
            u8::from_str_radix(&raw[2..4], 16),
            u8::from_str_radix(&raw[4..6], 16),
        )
    {
        return rgba(r, g, b, 1.0);
    }
    rgba(199, 169, 107, 1.0)
}

pub(super) fn parse_hex_rgb(hex: &str) -> [u8; 3] {
    let raw = hex.trim().trim_start_matches('#');
    if raw.len() == 6
        && let (Ok(r), Ok(g), Ok(b)) = (
            u8::from_str_radix(&raw[0..2], 16),
            u8::from_str_radix(&raw[2..4], 16),
            u8::from_str_radix(&raw[4..6], 16),
        )
    {
        return [r, g, b];
    }
    [199, 169, 107]
}

pub(super) fn is_light(c: D2D1_COLOR_F) -> bool {
    c.r * 0.299 + c.g * 0.587 + c.b * 0.114 > 0.65
}

pub(super) fn is_web_url(s: &str) -> bool {
    reqwest::Url::parse(s.trim())
        .ok()
        .is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.has_host())
}

pub(super) fn font_weight_semibold() -> i32 {
    DWRITE_FONT_WEIGHT_SEMI_BOLD.0
}

pub(super) fn font_weight_medium() -> i32 {
    DWRITE_FONT_WEIGHT_MEDIUM.0
}

pub(super) fn font_weight_bold() -> i32 {
    DWRITE_FONT_WEIGHT_BOLD.0
}

pub(super) fn font_weight_normal() -> i32 {
    DWRITE_FONT_WEIGHT_NORMAL.0
}

// ---------------------------------------------------------------------------
// Inline OCR text selection & QR code pill reader (shared by overlay & pin)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub(super) struct ReaderButton {
    pub box_r: D2D_RECT_F,
    pub pill_r: D2D_RECT_F,
    pub label: String,
    pub icon: &'static str,
    pub action: &'static str,
    pub code_text: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ReaderState {
    pub lines: Vec<OcrBlock>,
    pub codes: Vec<OcrBlock>,
    pub anchor: Option<(usize, usize)>, // (line_idx, char_idx)
    pub focus: Option<(usize, usize)>,
    pub selecting: bool,
    pub hover_line: Option<usize>,
    pub hover_code: Option<usize>,
    pub hover_btn: Option<usize>,
    pub copied_code: Option<String>,
    pub english: bool,
}

impl ReaderState {
    pub fn new(lines: Vec<OcrBlock>, codes: Vec<OcrBlock>, english: bool) -> Self {
        Self {
            lines,
            codes,
            english,
            ..Default::default()
        }
    }

    pub fn has_selection(&self) -> bool {
        self.normalized_range().is_some()
    }

    fn normalized_range(&self) -> Option<((usize, usize), (usize, usize))> {
        let (a, b) = (self.anchor?, self.focus?);
        if a == b || self.lines.is_empty() {
            return None;
        }
        Some(if a <= b { (a, b) } else { (b, a) })
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
        self.focus = None;
        self.selecting = false;
    }

    pub fn select_all(&mut self) {
        if self.lines.is_empty() {
            return;
        }
        let last = self.lines.len() - 1;
        let last_len = self.lines[last].text.chars().count();
        self.anchor = Some((0, 0));
        self.focus = Some((last, last_len));
    }

    pub fn all_text(&self) -> String {
        let mut out = String::new();
        let mut prev_row: Option<usize> = None;
        for line in &self.lines {
            if let Some(pr) = prev_row {
                out.push(if pr == line.row { ' ' } else { '\n' });
            }
            out.push_str(&line.text);
            prev_row = Some(line.row);
        }
        out
    }

    pub fn selected_text(&self) -> Option<String> {
        let ((l0, c0), (l1, c1)) = self.normalized_range()?;
        let mut out = String::new();
        let mut prev_row: Option<usize> = None;
        for (i, line) in self.lines.iter().enumerate().take(l1 + 1).skip(l0) {
            let chars: Vec<char> = line.text.chars().collect();
            let s = if i == l0 { c0.min(chars.len()) } else { 0 };
            let e = if i == l1 {
                c1.min(chars.len())
            } else {
                chars.len()
            };
            if s >= e {
                continue;
            }
            if let Some(pr) = prev_row {
                out.push(if pr == line.row { ' ' } else { '\n' });
            }
            out.extend(&chars[s..e]);
            prev_row = Some(line.row);
        }
        (!out.is_empty()).then_some(out)
    }

    fn line_rect(b: &OcrBlock, dest: D2D_RECT_F) -> D2D_RECT_F {
        let dw = dest.right - dest.left;
        let dh = dest.bottom - dest.top;
        rect_f(
            dest.left + b.x as f32 * dw,
            dest.top + b.y as f32 * dh,
            (b.width as f32 * dw).max(2.0),
            (b.height as f32 * dh).max(2.0),
        )
    }

    fn stop_x(line: &OcrBlock, r: D2D_RECT_F, char_idx: usize, count: usize) -> f32 {
        let frac = if line.stops.len() > char_idx {
            line.stops[char_idx] as f32
        } else if count > 0 {
            char_idx as f32 / count as f32
        } else {
            0.0
        };
        r.left + (r.right - r.left) * frac.clamp(0.0, 1.0)
    }

    fn hit_caret(&self, px: f32, py: f32, dest: D2D_RECT_F) -> Option<(usize, usize)> {
        if self.lines.is_empty() {
            return None;
        }
        let mut best: Option<(usize, f32)> = None;
        for (i, line) in self.lines.iter().enumerate() {
            let r = Self::line_rect(line, dest);
            let dy = if py < r.top {
                r.top - py
            } else if py > r.bottom {
                py - r.bottom
            } else {
                0.0
            };
            let dx = if px < r.left {
                r.left - px
            } else if px > r.right {
                px - r.right
            } else {
                0.0
            };
            let dist = dy * 2.5 + dx;
            if best.is_none_or(|(_, d)| dist < d) {
                best = Some((i, dist));
            }
        }
        let (li, dist) = best?;
        if dist > 48.0 && !self.selecting {
            return None;
        }
        let line = &self.lines[li];
        let r = Self::line_rect(line, dest);
        let count = line.text.chars().count();
        let mut closest = 0usize;
        let mut best_dx = f32::INFINITY;
        for ci in 0..=count {
            let sx = Self::stop_x(line, r, ci, count);
            let d = (px - sx).abs();
            if d < best_dx {
                best_dx = d;
                closest = ci;
            }
        }
        Some((li, closest))
    }

    pub fn buttons(
        &self,
        dest: D2D_RECT_F,
        bounds: D2D_RECT_F,
        avoid: Option<D2D_RECT_F>,
        scale: f32,
    ) -> Vec<ReaderButton> {
        let mut out = Vec::new();
        let h = 26.0 * scale;
        let gap = 6.0 * scale;
        let place = |w: f32, target: D2D_RECT_F| -> D2D_RECT_F {
            let mut x = (target.left + target.right - w) * 0.5;
            x = x.clamp(
                bounds.left + 4.0 * scale,
                (bounds.right - w - 4.0 * scale).max(bounds.left + 4.0 * scale),
            );
            let mut y = target.bottom + gap;
            if y + h > bounds.bottom - 4.0 * scale {
                y = (target.top - gap - h).max(bounds.top + 4.0 * scale);
            }
            let mut cand = rect_f(x, y, w, h);
            if let Some(av) = avoid
                && rects_intersect(cand, av)
            {
                let above = target.top - gap - h;
                if above >= bounds.top + 4.0 * scale && !rects_intersect(rect_f(x, above, w, h), av)
                {
                    cand = rect_f(x, above, w, h);
                } else {
                    cand = rect_f(x, (av.top - gap - h).max(bounds.top + 4.0 * scale), w, h);
                }
            }
            cand
        };

        for code in &self.codes {
            let cr = Self::line_rect(code, dest);
            let web = is_web_url(&code.text);
            let copied = self.copied_code.as_deref() == Some(code.text.as_str());
            let copy_lbl = if copied {
                if self.english { "Copied" } else { "已复制" }
            } else if self.english {
                "Copy QR"
            } else {
                "复制码"
            };
            let w0 = (if self.english { 74.0 } else { 66.0 }) * scale;
            let w1 = if web {
                (if self.english { 62.0 } else { 54.0 }) * scale
            } else {
                0.0
            };
            let total = w0 + if web { w1 + 1.0 * scale } else { 0.0 };
            let pill = place(total, cr);
            out.push(ReaderButton {
                box_r: rect_f(pill.left, pill.top, w0, h),
                pill_r: pill,
                label: copy_lbl.into(),
                icon: if copied { "check" } else { "copy" },
                action: "copy_qr",
                code_text: Some(code.text.clone()),
            });
            if web {
                out.push(ReaderButton {
                    box_r: rect_f(pill.left + w0 + 1.0 * scale, pill.top, w1, h),
                    pill_r: pill,
                    label: (if self.english { "Open" } else { "打开" }).into(),
                    icon: "open_ext",
                    action: "open_qr",
                    code_text: Some(code.text.clone()),
                });
            }
        }

        if let Some(((l0, c0), (l1, c1))) = self.normalized_range() {
            let first = &self.lines[l0];
            let last = &self.lines[l1];
            let r0 = Self::line_rect(first, dest);
            let r1 = Self::line_rect(last, dest);
            let target = D2D_RECT_F {
                left: r0.left.min(r1.left),
                top: r0.top,
                right: Self::stop_x(first, r0, c0.max(1), first.text.chars().count())
                    .max(Self::stop_x(last, r1, c1, last.text.chars().count())),
                bottom: r1.bottom,
            };
            let w0 = (if self.english { 64.0 } else { 58.0 }) * scale;
            let w1 = (if self.english { 58.0 } else { 54.0 }) * scale;
            let pill = place(w0 + w1 + 1.0 * scale, target);
            out.push(ReaderButton {
                box_r: rect_f(pill.left, pill.top, w0, h),
                pill_r: pill,
                label: (if self.english { "Copy" } else { "复制" }).into(),
                icon: "copy",
                action: "copy_sel",
                code_text: None,
            });
            out.push(ReaderButton {
                box_r: rect_f(pill.left + w0 + 1.0 * scale, pill.top, w1, h),
                pill_r: pill,
                label: (if self.english { "Clear" } else { "清除" }).into(),
                icon: "",
                action: "clear",
                code_text: None,
            });
        } else if !self.lines.is_empty() {
            let w0 = (if self.english { 76.0 } else { 78.0 }) * scale;
            let pill = place(w0, dest);
            out.push(ReaderButton {
                box_r: pill,
                pill_r: pill,
                label: (if self.english {
                    "Copy All"
                } else {
                    "复制全部"
                })
                .into(),
                icon: "copy",
                action: "copy_all",
                code_text: None,
            });
        }
        out
    }

    pub fn hover(
        &mut self,
        px: f32,
        py: f32,
        dest: D2D_RECT_F,
        bounds: D2D_RECT_F,
        avoid: Option<D2D_RECT_F>,
        scale: f32,
    ) -> bool {
        let btns = self.buttons(dest, bounds, avoid, scale);
        let next_btn = btns.iter().position(|b| contains_f(b.box_r, px, py));
        let next_code = self
            .codes
            .iter()
            .position(|c| contains_f(Self::line_rect(c, dest), px, py));
        let next_line = self
            .lines
            .iter()
            .position(|l| contains_f(Self::line_rect(l, dest), px, py));
        let changed = self.hover_btn != next_btn
            || self.hover_code != next_code
            || self.hover_line != next_line;
        self.hover_btn = next_btn;
        self.hover_code = next_code;
        self.hover_line = next_line;
        changed
    }

    #[allow(clippy::too_many_arguments)]
    pub fn press(
        &mut self,
        px: f32,
        py: f32,
        dest: D2D_RECT_F,
        bounds: D2D_RECT_F,
        avoid: Option<D2D_RECT_F>,
        scale: f32,
        double_click: bool,
    ) -> Option<ReaderButton> {
        let btns = self.buttons(dest, bounds, avoid, scale);
        if let Some(btn) = btns.into_iter().find(|b| contains_f(b.box_r, px, py)) {
            if btn.action == "copy_qr" {
                self.copied_code = btn.code_text.clone();
            } else if btn.action == "clear" {
                self.clear_selection();
            }
            return Some(btn);
        }
        if let Some((li, ci)) = self.hit_caret(px, py, dest) {
            if double_click {
                let len = self.lines[li].text.chars().count();
                self.anchor = Some((li, 0));
                self.focus = Some((li, len));
                self.selecting = false;
            } else {
                self.anchor = Some((li, ci));
                self.focus = Some((li, ci));
                self.selecting = true;
            }
        } else {
            self.clear_selection();
        }
        None
    }

    pub fn drag(&mut self, px: f32, py: f32, dest: D2D_RECT_F) -> bool {
        if !self.selecting {
            return false;
        }
        if let Some(pos) = self.hit_caret(px, py, dest)
            && self.focus != Some(pos)
        {
            self.focus = Some(pos);
            return true;
        }
        false
    }

    pub fn release(&mut self) {
        self.selecting = false;
    }

    pub fn draw(
        &self,
        ctx: &mut D2dCtx,
        dest: D2D_RECT_F,
        bounds: D2D_RECT_F,
        avoid: Option<D2D_RECT_F>,
        accent: D2D1_COLOR_F,
        scale: f32,
    ) {
        let sel_fill = D2D1_COLOR_F { a: 0.36, ..accent };
        let range = self.normalized_range();
        for (i, line) in self.lines.iter().enumerate() {
            let r = Self::line_rect(line, dest);
            let is_hover = self.hover_line == Some(i);
            let base_alpha = if is_hover { 0.22 } else { 0.08 };
            ctx.fill_round_rect(r, 2.5 * scale, rgba(255, 255, 255, base_alpha));
            if is_hover {
                ctx.stroke_round_rect(
                    r,
                    2.5 * scale,
                    D2D1_COLOR_F { a: 0.55, ..accent },
                    (1.0 * scale).max(1.0),
                );
            }
            if let Some(((l0, c0), (l1, c1))) = range
                && i >= l0
                && i <= l1
            {
                let count = line.text.chars().count();
                let x0 = Self::stop_x(line, r, if i == l0 { c0 } else { 0 }, count);
                let x1 = Self::stop_x(line, r, if i == l1 { c1 } else { count }, count);
                if x1 > x0 {
                    ctx.fill_round_rect(
                        D2D_RECT_F {
                            left: x0,
                            top: r.top,
                            right: x1,
                            bottom: r.bottom,
                        },
                        2.0 * scale,
                        sel_fill,
                    );
                }
            }
        }
        for (i, code) in self.codes.iter().enumerate() {
            let r = Self::line_rect(code, dest);
            let a = if self.hover_code == Some(i) {
                0.95
            } else {
                0.78
            };
            ctx.stroke_round_rect(
                r,
                4.0 * scale,
                D2D1_COLOR_F { a, ..accent },
                (1.8 * scale).max(1.5),
            );
        }
        let btns = self.buttons(dest, bounds, avoid, scale);
        let mut drawn_pills: Vec<D2D_RECT_F> = Vec::new();
        for (i, btn) in btns.iter().enumerate() {
            if !drawn_pills.iter().any(|p| {
                (p.left - btn.pill_r.left).abs() < 0.5 && (p.top - btn.pill_r.top).abs() < 0.5
            }) {
                ctx.draw_plate(btn.pill_r, 6.0 * scale, scale);
                drawn_pills.push(btn.pill_r);
            }
            if self.hover_btn == Some(i) {
                ctx.fill_round_rect(
                    rect_f(
                        btn.box_r.left + 2.0 * scale,
                        btn.box_r.top + 2.0 * scale,
                        btn.box_r.right - btn.box_r.left - 4.0 * scale,
                        btn.box_r.bottom - btn.box_r.top - 4.0 * scale,
                    ),
                    4.0 * scale,
                    rgba(255, 255, 255, 0.16),
                );
            }
            let text_r = if !btn.icon.is_empty() {
                let icon_sz = 12.0 * scale;
                let ix = btn.box_r.left + 7.0 * scale;
                ctx.draw_icon(
                    btn.icon,
                    rect_f(ix, btn.box_r.top, icon_sz, btn.box_r.bottom - btn.box_r.top),
                    icon_sz,
                    rgba(248, 250, 252, 0.96),
                );
                D2D_RECT_F {
                    left: ix + icon_sz + 3.0 * scale,
                    top: btn.box_r.top,
                    right: btn.box_r.right - 4.0 * scale,
                    bottom: btn.box_r.bottom,
                }
            } else {
                btn.box_r
            };
            ctx.draw_text(
                &btn.label,
                text_r,
                11.0 * scale,
                DWRITE_FONT_WEIGHT_MEDIUM.0,
                rgba(248, 250, 252, 0.96),
                btn.icon.is_empty(),
                true,
                false,
                false,
            );
        }
    }
}

fn rects_intersect(a: D2D_RECT_F, b: D2D_RECT_F) -> bool {
    a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top
}
