use super::*;
use ::windows::{
    Globalization::Language,
    Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap},
    Media::Ocr::OcrEngine,
    Storage::Streams::DataWriter,
    Win32::System::WinRT::*,
    core::HSTRING,
};
fn recognize(r: &Raster, languages: &[String]) -> Result<String, String> {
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
    let run = || -> ::windows::core::Result<String> {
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
        Ok(engine
            .RecognizeAsync(&bitmap)?
            .join()?
            .Text()?
            .to_string_lossy())
    };
    run().map_err(|_| "recognition_failed".into())
}
impl OcrProvider for WindowsPlatform {
    fn recognize(&self, raster: &Raster, languages: &[String]) -> Result<OcrResult, String> {
        thread::scope(|scope| {
            let ocr = scope.spawn(|| unsafe {
                RoInitialize(RO_INIT_MULTITHREADED).map_err(|_| "ocr_unavailable")?;
                let text = recognize(raster, languages);
                RoUninitialize();
                text
            });
            let qr_payloads = decode_qr_codes(raster);
            let text = match ocr
                .join()
                .unwrap_or_else(|_| Err("recognition_failed".into()))
            {
                Err(_) if !qr_payloads.is_empty() => String::new(),
                result => result?,
            };
            Ok(OcrResult {
                text,
                qr_payloads,
                blocks: Vec::new(),
            })
        })
    }
}
