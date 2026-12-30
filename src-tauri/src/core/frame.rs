#![allow(dead_code)]
use super::{
    history::TransformState,
    pin_state::PinRecord,
    snap::{LogicalRect, SnapCandidate},
};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ImageEncoder, ImageFormat, RgbaImage, imageops};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub struct Raster {
    pub width: u32,
    pub height: u32,
    pub stride: usize,
    pub bgra: Arc<[u8]>,
}

impl Raster {
    pub fn from_rgba(width: u32, height: u32, rgba: impl Into<Vec<u8>>) -> Result<Self, String> {
        let mut data = rgba.into();
        if width == 0
            || height == 0
            || (width as usize * 4).checked_mul(height as usize) != Some(data.len())
        {
            return Err("invalid_raster".into());
        }
        for p in data.chunks_exact_mut(4) {
            p.swap(0, 2)
        }
        Ok(Self {
            width,
            height,
            stride: width as usize * 4,
            bgra: data.into(),
        })
    }
    pub fn from_png_bytes(bytes: &[u8]) -> Result<Self, String> {
        let img = image::load_from_memory_with_format(bytes, ImageFormat::Png)
            .map_err(|e| e.to_string())?
            .into_rgba8();
        Self::from_rgba(img.width(), img.height(), img.into_raw())
    }
    pub fn sample_pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let i = self
            .stride
            .checked_mul(y as usize)?
            .checked_add(x as usize * 4)?;
        let [b, g, r, a] = *self.bgra.get(i..)?.first_chunk::<4>()?;
        Some([r, g, b, a])
    }
    fn rgba(&self) -> RgbaImage {
        let row = self.width as usize * 4;
        let mut data = Vec::with_capacity(row * self.height as usize);
        for y in 0..self.height as usize {
            let start = y * self.stride;
            data.extend_from_slice(&self.bgra[start..start + row]);
        }
        for pixel in data.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        RgbaImage::from_raw(self.width, self.height, data).unwrap()
    }
    fn encode(img: RgbaImage) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub)
            .write_image(
                &img,
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }
    pub fn to_png_bytes(&self) -> Result<Vec<u8>, String> {
        Self::encode(self.rgba())
    }
    pub fn make_thumbnail_png(&self, max_side: u32) -> Result<Vec<u8>, String> {
        if max_side == 0 {
            return Err("empty_thumbnail".into());
        }
        if self.width.max(self.height) <= max_side {
            return self.to_png_bytes();
        }
        let longest = self.width.max(self.height) as u64;
        let scale = |n: u32| ((n as u64 * max_side as u64 + longest / 2) / longest).max(1) as u32;
        let (w, h) = (scale(self.width), scale(self.height));
        // Average each source box in BGRA order, swapping channels only at output.
        let bound =
            |i: u32, src: u32, dst: u32| (i as u64 * src as u64).div_ceil(dst as u64) as usize;
        Self::encode(RgbaImage::from_fn(w, h, |x, y| {
            let left = bound(x, self.width, w);
            let right = bound(x + 1, self.width, w);
            let top = bound(y, self.height, h);
            let bottom = bound(y + 1, self.height, h);
            let mut sums = [0u64; 4];
            for row in top..bottom {
                let start = row * self.stride;
                for p in self.bgra[start + left * 4..start + right * 4].chunks_exact(4) {
                    sums[0] += p[2] as u64;
                    sums[1] += p[1] as u64;
                    sums[2] += p[0] as u64;
                    sums[3] += p[3] as u64;
                }
            }
            let n = ((right - left) * (bottom - top)) as u64;
            image::Rgba(sums.map(|s| ((s + n / 2) / n) as u8))
        }))
    }
    pub fn apply_transform(&self, t: TransformState) -> Self {
        if t == TransformState::default() {
            return self.clone();
        }
        let mut img = self.rgba();
        img = match t.rotation % 360 {
            90 => imageops::rotate90(&img),
            180 => imageops::rotate180(&img),
            270 => imageops::rotate270(&img),
            _ => img,
        };
        if t.flip_x {
            imageops::flip_horizontal_in_place(&mut img)
        }
        if t.flip_y {
            imageops::flip_vertical_in_place(&mut img)
        }
        Self::from_rgba(img.width(), img.height(), img.into_raw())
            .expect("nonempty transformed raster")
    }
    pub fn crop_rect(&self, x: u32, y: u32, w: u32, h: u32) -> Option<Self> {
        if w == 0 || h == 0 || x.checked_add(w)? > self.width || y.checked_add(h)? > self.height {
            return None;
        }
        let stride = w as usize * 4;
        let mut out = Vec::new();
        for row in y..y + h {
            let offset = row as usize * self.stride + x as usize * 4;
            out.extend_from_slice(self.bgra.get(offset..offset + stride)?);
        }
        Some(Self {
            width: w,
            height: h,
            stride,
            bgra: out.into(),
        })
    }
    pub fn to_luma(&self) -> Vec<u8> {
        (0..self.height)
            .flat_map(|y| {
                (0..self.width).map(move |x| {
                    let [r, g, b, _] = self.sample_pixel(x, y).unwrap_or_default();
                    ((77 * r as u32 + 150 * g as u32 + 29 * b as u32) >> 8) as u8
                })
            })
            .collect()
    }
}

#[derive(Clone, Debug)]
pub struct FrozenFrame {
    pub display_id: String,
    pub bounds: LogicalRect,
    pub raster: Raster,
    pub scale_x: f64,
    pub scale_y: f64,
}
#[derive(Clone, Debug)]
pub struct FrozenDesktop {
    pub session: u64,
    pub frames: Vec<FrozenFrame>,
    pub candidates: Vec<SnapCandidate>,
}
impl FrozenDesktop {
    pub fn crop_logical_rect(&self, rect: LogicalRect) -> Option<Raster> {
        let frames: Vec<_> = self
            .frames
            .iter()
            .filter(|f| {
                let b = f.bounds;
                b.x < rect.x + rect.width
                    && b.y < rect.y + rect.height
                    && rect.x < b.x + b.width
                    && rect.y < b.y + b.height
            })
            .collect();
        let scale = frames
            .iter()
            .map(|f| f.scale_x.max(f.scale_y))
            .reduce(f64::max)?;
        let w = (rect.width * scale).round() as u32;
        let h = (rect.height * scale).round() as u32;
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 134_217_728 {
            return None;
        }
        let mut img = RgbaImage::new(w, h);
        for f in frames {
            let b = f.bounds;
            let left = ((b.x - rect.x) * scale).round() as u32;
            let top = ((b.y - rect.y) * scale).round() as u32;
            let right = ((b.x + b.width - rect.x) * scale).round() as u32;
            let bottom = ((b.y + b.height - rect.y) * scale).round() as u32;
            for y in top..bottom.min(h) {
                let sy = ((rect.y - b.y + (y as f64 + 0.5) / scale) * f.scale_y) as u32;
                for x in left..right.min(w) {
                    let sx = ((rect.x - b.x + (x as f64 + 0.5) / scale) * f.scale_x) as u32;
                    if let Some(p) = f.raster.sample_pixel(sx, sy) {
                        img.put_pixel(x, y, image::Rgba(p))
                    }
                }
            }
        }
        Raster::from_rgba(w, h, img.into_raw()).ok()
    }
}
#[derive(Clone, Debug)]
pub enum PinContent {
    Image(Raster),
    Text(String),
    Color([u8; 4]),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureTools {
    pub remember_capture_tools: bool,
    pub default_redact_style: u8,
    pub default_redact_brush: bool,
    pub default_redact_strength: f64,
    pub default_annotation_size: u8,
    pub default_annotation_color: u8,
}
impl Default for CaptureTools {
    fn default() -> Self {
        Self {
            remember_capture_tools: true,
            default_redact_style: 1,
            default_redact_brush: false,
            default_redact_strength: 0.32,
            default_annotation_size: 1,
            default_annotation_color: 0,
        }
    }
}
impl CaptureTools {
    pub fn normalize(&mut self) {
        self.default_redact_style = self.default_redact_style.min(2);
        self.default_redact_strength = self.default_redact_strength.clamp(0.05, 1.);
        self.default_annotation_size = self.default_annotation_size.min(2);
        // Annotation color always defaults to the unified theme accent (slot 0) on new captures.
        self.default_annotation_color = 0;
    }
}
#[derive(Clone, Debug)]
pub struct PinSpec {
    pub frame_color: String,
    pub record: PinRecord,
    pub content: PinContent,
    pub base_size: (f64, f64),
    pub saved: bool,
    pub language: String,
    pub generation: u64,
}
#[derive(Clone, Debug, Default)]
pub struct PinPatch {
    pub saved: Option<bool>,
    pub transform: Option<TransformState>,
    pub click_through: Option<bool>,
    pub opacity: Option<f64>,
    pub scale: Option<f64>,
    pub position: Option<(f64, f64)>,
    pub inspector_state: Option<String>,
}
#[derive(Clone, Debug)]
pub enum PinEvent {
    Keep(bool),
    Ocr,
    Translate,
    RetryTranslation,
    Copy,
    SaveAs,
    Transform(TransformState),
    ClickThrough(bool),
    Move { x: f64, y: f64 },
    Resize { scale: f64 },
    Opacity(f64),
    DragOut,
    Close,
}
#[derive(Clone, Copy, Debug)]
pub enum CaptureAction {
    Copy,
    PinAndCopy,
    Save,
    Ocr,
}
#[derive(Clone, Debug)]
pub enum NativeEvent {
    #[allow(dead_code)]
    RecordingRequested {
        session: u64,
        rect: LogicalRect,
        display_id: Option<String>,
        source_app: Option<String>,
        format: Option<super::recording::RecordingFormat>,
    },
    #[allow(dead_code)]
    TextCopied {
        session: u64,
        text: String,
        source_app: Option<String>,
    },
    CapturePreview {
        desktop: Arc<FrozenDesktop>,
        rect: LogicalRect,
        token: u64,
        translate: bool,
    },
    CaptureTools(CaptureTools),
    Frozen(Arc<FrozenDesktop>),
    CaptureCommitted {
        session: u64,
        rect: LogicalRect,
        action: CaptureAction,
        source_app: Option<String>,
        raster: Raster,
    },
    CaptureColorCopied {
        session: u64,
        hex: String,
        rgb: String,
    },
    CaptureCancelled {
        session: u64,
    },
    PinOpened {
        id: String,
        generation: u64,
    },
    Pin {
        id: String,
        generation: u64,
        event: PinEvent,
    },
    PinClosed {
        id: String,
        generation: u64,
    },
    Failed {
        session: Option<u64>,
        code: String,
        message: String,
    },
}
pub fn decode_qr_codes_with_boxes(raster: &Raster) -> Vec<(String, LogicalRect)> {
    let w = raster.width as usize;
    let h = raster.height as usize;
    if w < 21 || h < 21 {
        return vec![];
    }
    let luma = raster.to_luma();
    let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    let mut found: Vec<(String, LogicalRect)> = Vec::new();
    let fw = w as f64;
    let fh = h as f64;
    for grid in img.detect_grids() {
        let bounds = grid.bounds;
        if let Ok((_, text)) = grid.decode()
            && !found.iter().any(|(existing, _)| existing == &text)
        {
            let min_x = bounds.iter().map(|p| p.x).min().unwrap_or(0) as f64;
            let max_x = bounds.iter().map(|p| p.x).max().unwrap_or(0) as f64;
            let min_y = bounds.iter().map(|p| p.y).min().unwrap_or(0) as f64;
            let max_y = bounds.iter().map(|p| p.y).max().unwrap_or(0) as f64;
            let x = (min_x / fw).clamp(0.0, 1.0);
            let y = (min_y / fh).clamp(0.0, 1.0);
            let width = ((max_x - min_x) / fw).clamp(0.0, 1.0 - x);
            let height = ((max_y - min_y) / fh).clamp(0.0, 1.0 - y);
            found.push((
                text,
                LogicalRect {
                    x,
                    y,
                    width,
                    height,
                },
            ));
        }
    }
    found
}
pub fn decode_qr_codes(raster: &Raster) -> Vec<String> {
    decode_qr_codes_with_boxes(raster)
        .into_iter()
        .map(|(text, _)| text)
        .collect()
}
pub fn parse_clipboard_color(text: &str) -> Option<[u8; 4]> {
    let s = text.trim();
    if let Some(hex) = s.strip_prefix('#') {
        if !matches!(hex.len(), 3 | 6 | 8) || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut rgba = [255; 4];
        let step = if hex.len() == 3 { 1 } else { 2 };
        for (i, chunk) in hex.as_bytes().chunks(step).enumerate() {
            rgba[i] = u8::from_str_radix(std::str::from_utf8(chunk).ok()?, 16).ok()?
                * if step == 1 { 17 } else { 1 };
        }
        return Some(rgba);
    }
    let (name, body) = s.strip_suffix(')')?.split_once('(')?;
    let mut parts = body.split(',').map(str::trim);
    let mut rgba = [255; 4];
    for channel in &mut rgba[..3] {
        let part = parts.next()?;
        if !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *channel = part.parse().ok()?;
    }
    if name.eq_ignore_ascii_case("rgba") {
        let alpha = parts.next()?;
        if !alpha.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
            return None;
        }
        let a = alpha.parse::<f64>().ok()?;
        if !(0.0..=1.0).contains(&a) {
            return None;
        }
        rgba[3] = (a * 255.).round() as u8;
    } else if !name.eq_ignore_ascii_case("rgb") {
        return None;
    }
    parts.next().is_none().then_some(rgba)
}
pub fn format_hex([r, g, b, a]: [u8; 4]) -> String {
    let mut hex = format!("#{r:02X}{g:02X}{b:02X}");
    if a != 255 {
        hex.push_str(&format!("{a:02X}"))
    }
    hex
}
pub fn format_rgb([r, g, b, a]: [u8; 4]) -> String {
    if a == 255 {
        format!("rgb({r}, {g}, {b})")
    } else {
        format!("rgba({r}, {g}, {b}, {:.3})", a as f64 / 255.)
    }
}
pub fn new_entry_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn png_and_thumbnail_4k() {
        let raster = Raster {
            width: 3840,
            height: 2160,
            stride: 3840 * 4,
            bgra: [13, 71, 199, 153].repeat(3840 * 2160).into(),
        };
        let start = std::time::Instant::now();
        let png = raster.to_png_bytes().unwrap();
        let full = start.elapsed();
        let thumb = raster.make_thumbnail_png(320).unwrap();
        eprintln!("4K PNG {full:?}, thumbnail {:?}", start.elapsed() - full);
        for (bytes, size) in [(png, (3840, 2160)), (thumb, (320, 180))] {
            let img = image::load_from_memory_with_format(&bytes, ImageFormat::Png)
                .unwrap()
                .into_rgba8();
            assert_eq!(img.dimensions(), size);
            assert_eq!(img.get_pixel(size.0 - 1, size.1 - 1).0, [199, 71, 13, 153]);
        }
    }
    #[test]
    fn color() {
        for (input, hex) in [
            ("#abc", "#AABBCC"),
            ("#12345678", "#12345678"),
            ("rgb(1, 2, 3)", "#010203"),
            ("rgba(255,0,2,.5)", "#FF000280"),
        ] {
            let c = parse_clipboard_color(input).unwrap();
            assert_eq!(format_hex(c), hex);
            assert_eq!(parse_clipboard_color(&format_rgb(c)), Some(c));
        }
        for text in [
            "abc",
            "#abcd",
            "hello #abc",
            "rgb(256,2,3)",
            "rgb(1,2,3,4)",
            "rgba(1,2,3,NaN)",
            "rgb(1,2,3)!",
        ] {
            assert!(parse_clipboard_color(text).is_none())
        }
    }
    #[test]
    fn transform_crop() {
        let r = Raster::from_rgba(2, 1, [1, 2, 3, 255, 4, 5, 6, 255]).unwrap();
        let r = r.apply_transform(TransformState {
            rotation: 90,
            flip_y: true,
            flip_x: false,
        });
        assert_eq!(r.sample_pixel(0, 0), Some([4, 5, 6, 255]));
        assert!(r.crop_rect(0, 1, 1, 2).is_none());
        let c = r.crop_rect(0, 1, 1, 1).unwrap();
        assert_eq!(
            Raster::from_png_bytes(&c.to_png_bytes().unwrap())
                .unwrap()
                .sample_pixel(0, 0),
            Some([1, 2, 3, 255])
        );
    }
    #[test]
    fn mixed() {
        let rect = |x, width| LogicalRect {
            x,
            y: 0.,
            width,
            height: 1.,
        };
        let frame = |x, n: u32| FrozenFrame {
            display_id: String::new(),
            bounds: rect(x, 1.),
            scale_x: n.into(),
            scale_y: n.into(),
            raster: Raster::from_rgba(n, n, vec![n as u8; (n * n * 4) as usize]).unwrap(),
        };
        let d = FrozenDesktop {
            session: 1,
            frames: vec![frame(-2., 1), frame(0., 2)],
            candidates: vec![],
        };
        let r = d.crop_logical_rect(rect(-2., 3.)).unwrap();
        assert_eq!((r.width, r.height), (6, 2));
        for (x, v) in [(1, 1), (2, 0), (5, 2)] {
            assert_eq!(r.sample_pixel(x, 1), Some([v; 4]))
        }
    }
    #[test]
    fn qr() {
        let bits = [
            0b00000000000000000000000u32,
            0b01111111001011011111110u32,
            0b01000001001001010000010u32,
            0b01011101011110010111010u32,
            0b01011101010010010111010u32,
            0b01011101011101010111010u32,
            0b01000001011110010000010u32,
            0b01111111010101011111110u32,
            0b00000000011100000000000u32,
            0b01011111000010011111000u32,
            0b01000110101011110001010u32,
            0b00101111000001011011100u32,
            0b01011110010111110011110u32,
            0b00000111101001001000000u32,
            0b00000000011001001010100u32,
            0b01111111000010100100100u32,
            0b01000001010000001111100u32,
            0b01011101010010100100100u32,
            0b01011101011011111001000u32,
            0b01011101010101011010000u32,
            0b01000001000111110011000u32,
            0b01111111011001000000100u32,
            0b00000000000000000000000u32,
        ];
        let img = RgbaImage::from_fn(310, 155, |x, y| {
            let (x, y) = (x % 155 / 5, y / 5);
            let dark = (4..27).contains(&x)
                && (4..27).contains(&y)
                && bits[y as usize - 4] & (1 << (26 - x)) != 0;
            image::Rgba([if dark { 0 } else { 255 }; 4])
        });
        assert_eq!(
            decode_qr_codes(&Raster::from_rgba(310, 155, img.into_raw()).unwrap()),
            ["Sance"]
        )
    }
}
