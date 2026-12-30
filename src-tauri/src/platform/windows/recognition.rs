use super::*;
use crate::platform::OcrBlock;
use ::windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::*,
    core::HSTRING,
};

fn is_cjk(ch: char) -> bool {
    let cp = ch as u32;
    (0x4E00..=0x9FFF).contains(&cp)
        || (0x3400..=0x4DBF).contains(&cp)
        || (0x3000..=0x30FF).contains(&cp)
        || (0xAC00..=0xD7AF).contains(&cp)
        || (0xFF00..=0xFFEF).contains(&cp)
}

fn char_weight(ch: char) -> f64 {
    if is_cjk(ch) {
        1.9
    } else if matches!(
        ch,
        ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '\'' | '!' | '|'
    ) {
        0.55
    } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
        1.3
    } else {
        1.0
    }
}

fn build_line_block(words: &[(String, f64, f64, f64, f64)], fw: f64, fh: f64) -> Option<OcrBlock> {
    if words.is_empty() || fw <= 0.0 || fh <= 0.0 {
        return None;
    }
    let min_x = words.iter().map(|w| w.1).fold(f64::INFINITY, f64::min);
    let min_y = words.iter().map(|w| w.2).fold(f64::INFINITY, f64::min);
    let max_x = words
        .iter()
        .map(|w| w.1 + w.3)
        .fold(f64::NEG_INFINITY, f64::max);
    let max_y = words
        .iter()
        .map(|w| w.2 + w.4)
        .fold(f64::NEG_INFINITY, f64::max);
    let line_w = (max_x - min_x).max(1e-6);

    let mut text = String::new();
    let mut stops = vec![0.0f64];
    for (idx, (word, wx, _, ww, _)) in words.iter().enumerate() {
        if word.is_empty() {
            continue;
        }
        let start = ((wx - min_x) / line_w).clamp(0.0, 1.0);
        let end = ((wx + ww - min_x) / line_w).clamp(start, 1.0);
        if idx > 0 {
            let prev_cjk = text.chars().last().is_some_and(is_cjk);
            let next_cjk = word.chars().next().is_some_and(is_cjk);
            if !prev_cjk || !next_cjk {
                text.push(' ');
                let prev_stop = *stops.last().unwrap_or(&0.0);
                stops.push(start.max(prev_stop));
            }
        }
        let chars: Vec<char> = word.chars().collect();
        let total_w: f64 = chars.iter().map(|&c| char_weight(c)).sum();
        let span = (end - start).max(0.0);
        let mut acc = 0.0;
        let base = if idx == 0 {
            0.0
        } else {
            *stops.last().unwrap_or(&start)
        };
        if idx == 0 {
            stops[0] = 0.0;
        }
        for ch in chars {
            text.push(ch);
            acc += char_weight(ch);
            let frac = if total_w > 0.0 { acc / total_w } else { 1.0 };
            let s = (start + span * frac).max(base).clamp(0.0, 1.0);
            let last = *stops.last().unwrap_or(&0.0);
            stops.push(s.max(last));
        }
    }
    if text.trim().is_empty() {
        return None;
    }
    if let Some(last) = stops.last_mut() {
        *last = 1.0;
    }
    let stops: Vec<f64> = stops
        .into_iter()
        .map(|v| (v * 10000.0).round() / 10000.0)
        .collect();
    let x = (min_x / fw).clamp(0.0, 1.0);
    let y = (min_y / fh).clamp(0.0, 1.0);
    let width = ((max_x - min_x) / fw).clamp(0.0, 1.0 - x);
    let height = ((max_y - min_y) / fh).clamp(0.0, 1.0 - y);
    Some(OcrBlock {
        text,
        x,
        y,
        width,
        height,
        stops,
        row: 0,
    })
}

fn assign_rows(blocks: &mut [OcrBlock]) {
    blocks.sort_by(|a, b| a.y.total_cmp(&b.y).then_with(|| a.x.total_cmp(&b.x)));
    let mut row = 0usize;
    let mut row_mid = 0.0f64;
    let mut row_h = 0.0f64;
    for (i, b) in blocks.iter_mut().enumerate() {
        let mid = b.y + b.height * 0.5;
        if i == 0 {
            b.row = 0;
            row_mid = mid;
            row_h = b.height;
        } else if (mid - row_mid).abs() <= row_h.max(b.height) * 0.55 {
            b.row = row;
        } else {
            row += 1;
            b.row = row;
            row_mid = mid;
            row_h = b.height;
        }
    }
    blocks.sort_by(|a, b| a.row.cmp(&b.row).then_with(|| a.x.total_cmp(&b.x)));
}

fn recognize(r: &Raster, languages: &[String]) -> Result<(String, Vec<OcrBlock>), String> {
    let max = OcrEngine::MaxImageDimension().map_err(|_| "ocr_unavailable")?;
    let engine = if languages.is_empty() {
        OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| "ocr_unavailable")?
    } else {
        languages
            .iter()
            .find_map(|tag| {
                let language = Language::CreateLanguage(&HSTRING::from(tag.as_str())).ok()?;
                OcrEngine::TryCreateFromLanguage(&language).ok()
            })
            .ok_or("language_unavailable")?
    };
    let small;
    let raster = if r.width.max(r.height) > max {
        small = Raster::from_png_bytes(
            &r.make_thumbnail_png(max)
                .map_err(|_| "recognition_failed")?,
        )
        .map_err(|_| "recognition_failed")?;
        &small
    } else {
        r
    };
    let fw = raster.width as f64;
    let fh = raster.height as f64;
    let run = || -> ::windows::core::Result<(String, Vec<OcrBlock>)> {
        let writer = DataWriter::new()?;
        for row in raster
            .bgra
            .chunks_exact(raster.stride)
            .take(raster.height as usize)
        {
            writer.WriteBytes(&row[..raster.width as usize * 4])?;
        }
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            raster.width as i32,
            raster.height as i32,
            BitmapAlphaMode::Ignore,
        )?;
        let res = engine.RecognizeAsync(&bitmap)?.join()?;
        let mut blocks = Vec::new();
        if let Ok(lines) = res.Lines() {
            for line in lines {
                let mut words = Vec::new();
                if let Ok(ws) = line.Words() {
                    for w in ws {
                        let Ok(rect) = w.BoundingRect() else {
                            continue;
                        };
                        let Ok(text) = w.Text() else {
                            continue;
                        };
                        words.push((
                            text.to_string_lossy(),
                            f64::from(rect.X),
                            f64::from(rect.Y),
                            f64::from(rect.Width),
                            f64::from(rect.Height),
                        ));
                    }
                }
                if let Some(block) = build_line_block(&words, fw, fh) {
                    blocks.push(block);
                }
            }
        }
        assign_rows(&mut blocks);
        let text = if blocks.is_empty() {
            res.Text()?.to_string_lossy()
        } else {
            let mut out = String::new();
            let mut prev_row: Option<usize> = None;
            for b in &blocks {
                if let Some(pr) = prev_row {
                    if pr == b.row {
                        out.push(' ');
                    } else {
                        out.push('\n');
                    }
                }
                out.push_str(&b.text);
                prev_row = Some(b.row);
            }
            out
        };
        Ok((text, blocks))
    };
    run().map_err(|_| "recognition_failed".into())
}

impl OcrProvider for WindowsPlatform {
    fn recognize(&self, raster: &Raster, languages: &[String]) -> Result<OcrResult, String> {
        thread::scope(|scope| {
            let ocr = scope.spawn(|| unsafe {
                RoInitialize(RO_INIT_MULTITHREADED).map_err(|_| "ocr_unavailable")?;
                let result = recognize(raster, languages);
                RoUninitialize();
                result
            });
            let qr = decode_qr_codes_with_boxes(raster);
            let qr_payloads: Vec<String> = qr.iter().map(|(t, _)| t.clone()).collect();
            let codes: Vec<OcrBlock> = qr
                .into_iter()
                .enumerate()
                .map(|(row, (text, rect))| OcrBlock {
                    text,
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    stops: Vec::new(),
                    row,
                })
                .collect();
            let (text, blocks) = match ocr
                .join()
                .unwrap_or_else(|_| Err("recognition_failed".into()))
            {
                Err(_) if !qr_payloads.is_empty() => (String::new(), Vec::new()),
                result => result?,
            };
            Ok(OcrResult {
                codes,
                text,
                qr_payloads,
                blocks,
            })
        })
    }
}
