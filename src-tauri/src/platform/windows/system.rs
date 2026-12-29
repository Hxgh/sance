use super::*;
use std::{ffi::OsString, os::windows::ffi::OsStringExt};
use windows_sys::Win32::{
    Security::Credentials::*,
    System::{
        DataExchange::*,
        Memory::*,
        Ole::{CF_DIB, CF_DIBV5, CF_UNICODETEXT},
    },
    UI::Controls::Dialogs::*,
};

fn target(service: &str) -> Result<Vec<u16>, String> {
    if service.contains('\0') {
        return Err("invalid_service".into());
    }
    Ok(wide(&format!("Sance/{service}")))
}
impl SecretStore for WindowsPlatform {
    fn read_secret(&self, service: &str) -> Result<Option<String>, String> {
        let name = target(service)?;
        unsafe {
            let mut p = null_mut();
            if CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut p) == 0 {
                return if GetLastError() == ERROR_NOT_FOUND {
                    Ok(None)
                } else {
                    Err(error())
                };
            }
            let bytes = if (*p).CredentialBlobSize == 0 {
                vec![]
            } else {
                std::slice::from_raw_parts((*p).CredentialBlob, (*p).CredentialBlobSize as usize)
                    .to_vec()
            };
            CredFree(p.cast());
            String::from_utf8(bytes)
                .map(Some)
                .map_err(|_| "invalid_secret".into())
        }
    }
    fn write_secret(&self, service: &str, value: Option<&str>) -> Result<(), String> {
        let mut name = target(service)?;
        unsafe {
            if let Some(value) = value {
                let cred = CREDENTIALW {
                    Type: CRED_TYPE_GENERIC,
                    TargetName: name.as_mut_ptr(),
                    CredentialBlobSize: value.len().try_into().map_err(|_| "secret_too_long")?,
                    CredentialBlob: value.as_ptr().cast_mut(),
                    Persist: CRED_PERSIST_LOCAL_MACHINE,
                    ..Default::default()
                };
                if CredWriteW(&cred, 0) == 0 {
                    return Err(error());
                }
            } else if CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) == 0
                && GetLastError() != ERROR_NOT_FOUND
            {
                return Err(error());
            }
            Ok(())
        }
    }
}

fn dib(r: &Raster) -> Vec<u8> {
    let mut bytes = vec![0; 124];
    for (offset, n) in [
        (0, 124u32),
        (4, r.width),
        (8, r.height.wrapping_neg()),
        (12, 1 | (32 << 16)),
        (16, BI_BITFIELDS),
        (20, r.width * r.height * 4),
        (40, 0xff0000),
        (44, 0xff00),
        (48, 0xff),
        (52, 0xff000000),
        (56, 0x73524742),
        (108, 4),
    ] {
        bytes[offset..offset + 4].copy_from_slice(&n.to_le_bytes());
    }
    for row in r.bgra.chunks_exact(r.stride).take(r.height as usize) {
        bytes.extend_from_slice(&row[..r.width as usize * 4]);
    }
    bytes
}
fn decode(bytes: &[u8]) -> Option<Raster> {
    let get = |i: usize| Some(u32::from_le_bytes(bytes.get(i..i + 4)?.try_into().ok()?));
    let header = get(0)? as usize;
    let w = get(4)? as i32;
    let height = get(8)? as i32;
    let h = height.unsigned_abs() as usize;
    let format = get(12)?;
    let bits = format >> 16;
    let compression = get(16)?;
    if !matches!(header, 40 | 52 | 56 | 108 | 124)
        || header > bytes.len()
        || w <= 0
        || h == 0
        || w as usize * h > 64 * 1024 * 1024
        || format & 65535 != 1
        || !matches!(bits, 24 | 32)
        || get(32)? != 0
    {
        return None;
    }
    let mut offset = header;
    let mut alpha = false;
    if compression == BI_BITFIELDS {
        if bits != 32 || get(40)? != 0xff0000 || get(44)? != 0xff00 || get(48)? != 0xff {
            return None;
        }
        if header == 40 {
            offset += 12
        }
        if header >= 56 {
            match get(52)? {
                0 => {}
                0xff000000 => alpha = true,
                _ => return None,
            }
        }
    } else if compression != BI_RGB {
        return None;
    }
    if header == 124 && (get(112)? != 0 || get(116)? != 0) {
        return None;
    }
    let bpp = bits as usize / 8;
    let stride = (w as usize * bpp).next_multiple_of(4);
    let size = get(20)? as usize;
    if size != 0 && size != stride * h {
        return None;
    }
    let pixels = bytes.get(offset..offset + stride * h)?;
    let mut out = Vec::with_capacity(w as usize * h * 4);
    for y in 0..h {
        let start = if height < 0 { y } else { h - 1 - y } * stride;
        for p in pixels[start..start + w as usize * bpp].chunks_exact(bpp) {
            out.extend_from_slice(&[p[0], p[1], p[2], if alpha { p[3] } else { 255 }]);
        }
    }
    Some(Raster {
        width: w as u32,
        height: h as u32,
        stride: w as usize * 4,
        bgra: out.into(),
    })
}
struct Clipboard;
impl Clipboard {
    fn open(h: HWND) -> Result<Self, String> {
        if unsafe { OpenClipboard(h) } == 0 {
            Err(error())
        } else {
            Ok(Self)
        }
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
fn png() -> u32 {
    unsafe { RegisterClipboardFormatW(wide("PNG").as_ptr()) }
}
fn decode_png(bytes: &[u8]) -> Option<Raster> {
    let reader =
        image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
    let (w, h) = reader.into_dimensions().ok()?;
    if u64::from(w) * u64::from(h) > 64 * 1024 * 1024 {
        return None;
    }
    Raster::from_png_bytes(bytes).ok()
}
fn get(format: u32) -> Option<Vec<u8>> {
    unsafe {
        if format == 0 || IsClipboardFormatAvailable(format) == 0 {
            return None;
        }
        let mem = GetClipboardData(format);
        if mem.is_null() {
            return None;
        }
        let size = GlobalSize(mem);
        if size == 0 || size > 300 * 1024 * 1024 {
            return None;
        }
        let p = GlobalLock(mem);
        if p.is_null() {
            return None;
        }
        let bytes = std::slice::from_raw_parts(p.cast::<u8>(), size).to_vec();
        GlobalUnlock(mem);
        Some(bytes)
    }
}
fn put(format: u32, bytes: &[u8]) -> Result<(), String> {
    unsafe {
        if format == 0 {
            return Err("clipboard_format".into());
        }
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if mem.is_null() {
            return Err(error());
        }
        let p = GlobalLock(mem);
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
            GlobalUnlock(mem);
            if !SetClipboardData(format, mem).is_null() {
                return Ok(());
            }
        }
        let err = error();
        GlobalFree(mem);
        Err(err)
    }
}
impl ClipboardProvider for WindowsPlatform {
    fn read_clipboard(&self) -> Result<Option<ClipboardPayload>, String> {
        ui(|h| {
            let _clip = Clipboard::open(h)?;
            if let Some(data) = get(png())
                && let Some(r) = decode_png(&data)
            {
                return Ok(Some(ClipboardPayload::Image(r)));
            }
            for format in [CF_DIBV5, CF_DIB] {
                if let Some(data) = get(format.into())
                    && let Some(r) = decode(&data)
                {
                    return Ok(Some(ClipboardPayload::Image(r)));
                }
            }
            if let Some(data) = get(CF_UNICODETEXT.into()) {
                let units: Vec<_> = data
                    .chunks_exact(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .take_while(|&u| u != 0)
                    .collect();
                let s = String::from_utf16_lossy(&units);
                return Ok(Some(
                    parse_clipboard_color(&s)
                        .map(ClipboardPayload::Color)
                        .unwrap_or(ClipboardPayload::Text(s)),
                ));
            }
            Ok(None)
        })
    }
    fn write_clipboard(&self, payload: &ClipboardPayload) -> Result<(), String> {
        let text = |s: &str| {
            vec![(
                u32::from(CF_UNICODETEXT),
                wide(s)
                    .into_iter()
                    .flat_map(u16::to_le_bytes)
                    .collect::<Vec<_>>(),
            )]
        };
        let formats = match payload {
            ClipboardPayload::Image(r) => {
                vec![(png(), r.to_png_bytes()?), (CF_DIBV5.into(), dib(r))]
            }
            ClipboardPayload::Text(s) => text(s),
            ClipboardPayload::Color(c) => text(&format_hex(*c)),
        };
        ui(move |h| {
            let _clip = Clipboard::open(h)?;
            if unsafe { EmptyClipboard() } == 0 {
                return Err(error());
            }
            for (format, data) in formats {
                put(format, &data)?
            }
            Ok(())
        })
    }
}
pub(super) fn save(name: &str, bytes: &[u8]) -> Result<bool, String> {
    let mut buf = wide(name);
    buf.resize(32768, 0);
    buf[32767] = 0;
    let filter = wide("PNG (*.png)\0*.png\0");
    let ext = wide("png");
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: ext.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(false)
        } else {
            Err(format!("save_dialog: {code}"))
        };
    }
    let end = buf.iter().position(|&v| v == 0).unwrap_or(buf.len());
    std::fs::write(OsString::from_wide(&buf[..end]), bytes).map_err(|e| e.to_string())?;
    Ok(true)
}

pub(super) fn save_file(name: &str, ext: &str, src: &std::path::Path) -> Result<bool, String> {
    let mut buf = wide(name);
    buf.resize(32768, 0);
    buf[32767] = 0;
    let (filter_str, def_ext) = match ext.to_ascii_lowercase().as_str() {
        "mp4" => ("MP4 (*.mp4)\0*.mp4\0", "mp4"),
        "gif" => ("GIF (*.gif)\0*.gif\0", "gif"),
        _ => ("PNG (*.png)\0*.png\0", "png"),
    };
    let filter = wide(filter_str);
    let ext_w = wide(def_ext);
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        lpstrFilter: filter.as_ptr(),
        lpstrDefExt: ext_w.as_ptr(),
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        Flags: OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetSaveFileNameW(&mut dialog) } == 0 {
        let code = unsafe { CommDlgExtendedError() };
        return if code == 0 {
            Ok(false)
        } else {
            Err(format!("save_dialog: {code}"))
        };
    }
    let end = buf.iter().position(|&v| v == 0).unwrap_or(buf.len());
    let dst = std::path::PathBuf::from(OsString::from_wide(&buf[..end]));
    if same_file_path(src, &dst) {
        return Ok(true);
    }
    std::fs::copy(src, dst).map_err(|e| e.to_string())?;
    Ok(true)
}

fn same_file_path(src: &std::path::Path, dst: &std::path::Path) -> bool {
    if let (Ok(a), Ok(b)) = (std::fs::canonicalize(src), std::fs::canonicalize(dst)) {
        return a == b;
    }
    let absolute = |p: &std::path::Path| {
        let p = if p.is_absolute() {
            p.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(p)
        };
        p.to_string_lossy().replace('/', "\\").to_ascii_lowercase()
    };
    absolute(src) == absolute(dst)
}

pub(super) fn copy_file(path: &std::path::Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    // DROPFILES: 20-byte header, fWide=TRUE, double-NUL terminated UTF-16 list.
    let mut data = vec![0u8; 20];
    data[0] = 20;
    data[16] = 1;
    data.extend(
        path.as_os_str()
            .encode_wide()
            .chain([0, 0])
            .flat_map(u16::to_le_bytes),
    );
    ui(move |h| {
        let _clip = Clipboard::open(h)?;
        if unsafe { EmptyClipboard() } == 0 {
            return Err(error());
        }
        put(15, &data)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn detects_same_path_without_copying() {
        let p = std::env::temp_dir().join("sance-save-file-test.tmp");
        assert!(same_file_path(&p, &p));
    }
    #[test]
    fn padded_bgr_rows() {
        let mut data = vec![0; 40];
        for (i, v) in [(0, 40u32), (4, 1), (8, 2), (12, 1 | (24 << 16))] {
            data[i..i + 4].copy_from_slice(&v.to_le_bytes());
        }
        data.extend_from_slice(&[3, 2, 1, 99, 6, 5, 4, 88]);
        let r = decode(&data).unwrap();
        assert_eq!(r.sample_pixel(0, 0), Some([4, 5, 6, 255]));
        assert_eq!(r.sample_pixel(0, 1), Some([1, 2, 3, 255]));
        data.pop();
        assert!(decode(&data).is_none());
    }
    #[test]
    fn dib_round_trip_and_bounds() {
        let image = Raster::from_rgba(1, 2, [1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
        let mut data = dib(&image);
        assert_eq!(decode(&data).unwrap().bgra, image.bgra);
        for end in 0..data.len() {
            assert!(decode(&data[..end]).is_none())
        }
        data[8..12].copy_from_slice(&2i32.to_le_bytes());
        assert_eq!(
            decode(&data).unwrap().sample_pixel(0, 0),
            Some([5, 6, 7, 8])
        );
        for offset in [0, 4, 8, 12, 16, 20, 32, 40, 52, 112] {
            let mut invalid = data.clone();
            invalid[offset..offset + 4].fill(255);
            assert!(decode(&invalid).is_none());
        }
    }
}
