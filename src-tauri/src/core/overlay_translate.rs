use crate::core::frame::Raster;
use crate::platform::OcrBlock;
use serde::{Deserialize, Serialize};

/// A translated text region ready to paint directly over an image in-place (WeChat style).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OverlayBlock {
    /// Normalized top-left bounding box in `[0.0, 1.0]`.
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Estimated single-line height ratio relative to image height (`0.0..1.0`).
    pub line_height: f64,
    /// Sampled local background RGB (used to seamlessly mask the original text).
    pub bg: [u8; 3],
    /// Sampled foreground text RGB (preserves headings, accents, and body text tones).
    pub fg: [u8; 3],
    pub original_text: String,
    pub translated_text: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MergedBlock {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub line_height: f64,
    pub text: String,
}

fn has_cjk(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(
            c as u32,
            0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF
        )
    })
}

fn cjk_ratio(text: &str) -> f64 {
    let mut cjk = 0usize;
    let mut letters = 0usize;
    for ch in text.chars() {
        if matches!(
            ch as u32,
            0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xAC00..=0xD7AF
        ) {
            cjk += 1;
            letters += 1;
        } else if ch.is_alphabetic() {
            letters += 1;
        }
    }
    if letters == 0 {
        0.0
    } else {
        cjk as f64 / letters as f64
    }
}

fn looks_like_url_or_code_only(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("www.") {
        return true;
    }
    if !t.contains(' ')
        && (lower.ends_with(".com")
            || lower.ends_with(".org")
            || lower.ends_with(".io")
            || lower.ends_with(".net")
            || lower.ends_with(".dev")
            || lower.ends_with(".cn"))
    {
        return true;
    }
    !t.chars().any(|c| c.is_alphabetic())
}

/// Returns whether a merged block should be translated into `target_lang`.
pub fn should_translate_block(text: &str, target_lang: &str) -> bool {
    let t = text.trim();
    if looks_like_url_or_code_only(t) {
        return false;
    }
    let ratio = cjk_ratio(t);
    let target = target_lang.to_ascii_lowercase();
    if target.starts_with("zh") {
        // Skip lines that are already predominantly Chinese.
        ratio < 0.55
    } else if target.starts_with("en") {
        // Skip lines that are already predominantly Latin/English when translating to English.
        ratio > 0.15
    } else {
        true
    }
}

/// Groups horizontally-aligned, vertically-adjacent OCR lines into natural paragraphs
/// so translations read fluently and wrap cleanly inside the original layout box.
pub fn merge_paragraphs(raw: &[OcrBlock]) -> Vec<MergedBlock> {
    let mut blocks: Vec<&OcrBlock> = raw
        .iter()
        .filter(|b| !b.text.trim().is_empty() && b.width > 0.002 && b.height > 0.002)
        .collect();
    blocks.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));

    let mut groups: Vec<MergedBlock> = Vec::new();
    for b in blocks {
        let text = b.text.trim();
        let mut merged = false;
        if let Some(prev) = groups.last_mut() {
            let prev_bottom = prev.y + prev.height;
            let gap = b.y - prev_bottom;
            let avg_h = (prev.line_height + b.height) * 0.5;
            let height_ratio = prev.line_height.max(b.height) / prev.line_height.min(b.height);
            let left_delta = (b.x - prev.x).abs();
            let horiz_overlap = (prev.x + prev.width).min(b.x + b.width) - prev.x.max(b.x);
            let min_w = prev.width.min(b.width);
            let same_paragraph = !looks_like_url_or_code_only(&prev.text)
                && !looks_like_url_or_code_only(text)
                && height_ratio <= 1.32
                && gap >= -avg_h * 0.25
                && gap <= avg_h * 0.72
                && left_delta <= avg_h * 1.4
                && horiz_overlap >= min_w * 0.25;

            if same_paragraph {
                let x0 = prev.x.min(b.x);
                let y0 = prev.y.min(b.y);
                let x1 = (prev.x + prev.width).max(b.x + b.width);
                let y1 = (prev.y + prev.height).max(b.y + b.height);
                prev.x = x0;
                prev.y = y0;
                prev.width = x1 - x0;
                prev.height = y1 - y0;
                prev.line_height = avg_h;
                let join_with_space = !has_cjk(&prev.text) || !has_cjk(text);
                if join_with_space {
                    prev.text.push(' ');
                }
                prev.text.push_str(text);
                merged = true;
            }
        }
        if !merged {
            groups.push(MergedBlock {
                x: b.x.clamp(0.0, 1.0),
                y: b.y.clamp(0.0, 1.0),
                width: b.width.clamp(0.0, 1.0),
                height: b.height.clamp(0.0, 1.0),
                line_height: b.height.clamp(0.004, 1.0),
                text: text.to_owned(),
            });
        }
    }
    groups
}

fn median_rgb(samples: &[[u8; 3]]) -> [u8; 3] {
    if samples.is_empty() {
        return [32, 33, 36];
    }
    let mut rs: Vec<u8> = samples.iter().map(|c| c[0]).collect();
    let mut gs: Vec<u8> = samples.iter().map(|c| c[1]).collect();
    let mut bs: Vec<u8> = samples.iter().map(|c| c[2]).collect();
    rs.sort_unstable();
    gs.sort_unstable();
    bs.sort_unstable();
    let mid = samples.len() / 2;
    [rs[mid], gs[mid], bs[mid]]
}

fn color_dist_sq(a: [u8; 3], b: [u8; 3]) -> i32 {
    let dr = i32::from(a[0]) - i32::from(b[0]);
    let dg = i32::from(a[1]) - i32::from(b[1]);
    let db = i32::from(a[2]) - i32::from(b[2]);
    dr * dr + dg * dg + db * db
}

fn luminance(c: [u8; 3]) -> f64 {
    0.299 * f64::from(c[0]) + 0.587 * f64::from(c[1]) + 0.114 * f64::from(c[2])
}

/// Samples a block's surrounding background color and dominant foreground text ink color.
pub fn sample_block_colors(raster: &Raster, block: &MergedBlock) -> ([u8; 3], [u8; 3]) {
    if raster.width == 0 || raster.height == 0 {
        return ([32, 33, 36], [235, 235, 235]);
    }
    let w = raster.width as i32;
    let h = raster.height as i32;
    let x0 = ((block.x * f64::from(w)).floor() as i32).clamp(0, w - 1);
    let y0 = ((block.y * f64::from(h)).floor() as i32).clamp(0, h - 1);
    let x1 = (((block.x + block.width) * f64::from(w)).ceil() as i32).clamp(x0 + 1, w);
    let y1 = (((block.y + block.height) * f64::from(h)).ceil() as i32).clamp(y0 + 1, h);

    let read_rgb = |px: i32, py: i32| -> [u8; 3] {
        let px = px.clamp(0, w - 1) as u32;
        let py = py.clamp(0, h - 1) as u32;
        let [r, g, b, _] = raster.sample_pixel(px, py).unwrap_or([32, 33, 36, 255]);
        [r, g, b]
    };

    // Sample perimeter ring 2px outside the box for the clean local background color.
    let pad = 2;
    let mut bg_samples = Vec::with_capacity(64);
    let step_x = ((x1 - x0) / 16).max(1);
    let step_y = ((y1 - y0) / 8).max(1);
    for x in (x0..x1).step_by(step_x as usize) {
        bg_samples.push(read_rgb(x, y0 - pad));
        bg_samples.push(read_rgb(x, y1 + pad));
    }
    for y in (y0..y1).step_by(step_y as usize) {
        bg_samples.push(read_rgb(x0 - pad, y));
        bg_samples.push(read_rgb(x1 + pad, y));
    }
    let bg = median_rgb(&bg_samples);

    // Sample interior pixels and pick the highest-contrast foreground ink cluster.
    let in_step_x = ((x1 - x0) / 28).max(1);
    let in_step_y = ((y1 - y0) / 14).max(1);
    let mut scored: Vec<(i32, [u8; 3])> = Vec::with_capacity(256);
    for y in (y0..y1).step_by(in_step_y as usize) {
        for x in (x0..x1).step_by(in_step_x as usize) {
            let c = read_rgb(x, y);
            scored.push((color_dist_sq(c, bg), c));
        }
    }
    scored.sort_unstable_by(|a, b| b.0.cmp(&a.0));
    // Take the top 15% highest-contrast pixels (glyph strokes) while avoiding single-pixel noise.
    let take_n = (scored.len() / 7).clamp(3, 48).min(scored.len());
    let fg_candidates: Vec<[u8; 3]> = scored.into_iter().take(take_n).map(|(_, c)| c).collect();
    let mut fg = median_rgb(&fg_candidates);
    if (luminance(fg) - luminance(bg)).abs() < 42.0 {
        fg = if luminance(bg) < 128.0 {
            [236, 236, 236]
        } else {
            [24, 24, 26]
        };
    }
    (bg, fg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn merges_wrapped_body_lines_but_keeps_heading_separate() {
        let raw = vec![
            OcrBlock {
                text: "OpenAI | Research & Deployment".into(),
                x: 0.10,
                y: 0.45,
                width: 0.45,
                height: 0.11,
                stops: Vec::new(),
                row: 0,
            },
            OcrBlock {
                text: "We believe our research will eventually lead to".into(),
                x: 0.10,
                y: 0.62,
                width: 0.72,
                height: 0.06,
                stops: Vec::new(),
                row: 1,
            },
            OcrBlock {
                text: "human-level problems.".into(),
                x: 0.10,
                y: 0.70,
                width: 0.30,
                height: 0.06,
                stops: Vec::new(),
                row: 2,
            },
        ];
        let merged = merge_paragraphs(&raw);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].text, "OpenAI | Research & Deployment");
        assert_eq!(
            merged[1].text,
            "We believe our research will eventually lead to human-level problems."
        );
    }

    #[test]
    fn skips_urls_and_already_chinese_blocks() {
        assert!(!should_translate_block("https://openai.com", "zh-CN"));
        assert!(!should_translate_block("翻译此页", "zh-CN"));
        assert!(should_translate_block(
            "OpenAI | Research & Deployment",
            "zh-CN"
        ));
        assert!(should_translate_block("今天天气不错", "en"));
        assert!(!should_translate_block("Research & Deployment", "en"));
    }

    #[test]
    fn samples_dark_background_and_blue_heading_ink() {
        let (w, h) = (100u32, 40u32);
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                // Dark background #202124
                let is_stroke = (20..80).contains(&x) && (16..24).contains(&y);
                let (r, g, b) = if is_stroke {
                    (138, 180, 248) // Blue heading
                } else {
                    (32, 33, 36)
                };
                bgra[i] = b;
                bgra[i + 1] = g;
                bgra[i + 2] = r;
                bgra[i + 3] = 255;
            }
        }
        let raster = Raster {
            width: w,
            height: h,
            stride: (w * 4) as usize,
            bgra: Arc::from(bgra),
        };
        let block = MergedBlock {
            x: 0.15,
            y: 0.25,
            width: 0.70,
            height: 0.50,
            line_height: 0.50,
            text: "OpenAI".into(),
        };
        let (bg, fg) = sample_block_colors(&raster, &block);
        assert_eq!(bg, [32, 33, 36]);
        assert_eq!(fg, [138, 180, 248]);
    }
}
