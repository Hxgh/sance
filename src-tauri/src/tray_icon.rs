use tauri::image::Image;

#[cfg(any(windows, test))]
const UPPER_L: [[f32; 4]; 2] = [[4.0, 5.0, 25.0, 12.0], [4.0, 12.0, 11.0, 24.0]];
#[cfg(any(windows, test))]
const LOWER_L: [[f32; 4]; 2] = [[11.0, 24.0, 32.0, 31.0], [25.0, 12.0, 32.0, 24.0]];

#[cfg(any(windows, test))]
fn rect_coverage(x0: f32, y0: f32, x1: f32, y1: f32, r: [f32; 4]) -> f32 {
    let ix = (x1.min(r[2]) - x0.max(r[0])).max(0.0);
    let iy = (y1.min(r[3]) - y0.max(r[1])).max(0.0);
    ix * iy
}

#[cfg(any(windows, test))]
pub fn rasterize(size: usize, rgb: [u8; 3]) -> Vec<u8> {
    let mut rgba = vec![0u8; size * size * 4];
    let scale = 36.0 / size as f32;
    let cell_area = scale * scale;
    for y in 0..size {
        let y0 = y as f32 * scale;
        let y1 = y0 + scale;
        for x in 0..size {
            let x0 = x as f32 * scale;
            let x1 = x0 + scale;
            let upper = UPPER_L
                .iter()
                .map(|&r| rect_coverage(x0, y0, x1, y1, r))
                .sum::<f32>()
                / cell_area;
            let lower = LOWER_L
                .iter()
                .map(|&r| rect_coverage(x0, y0, x1, y1, r))
                .sum::<f32>()
                / cell_area;
            let a = (upper * 179.0 + lower * 255.0).round().clamp(0.0, 255.0) as u8;
            if a == 0 {
                continue;
            }
            let i = (y * size + x) * 4;
            rgba[i] = rgb[0];
            rgba[i + 1] = rgb[1];
            rgba[i + 2] = rgb[2];
            rgba[i + 3] = a;
        }
    }
    rgba
}

#[cfg(windows)]
fn windows_size() -> usize {
    use std::ptr::null;
    use windows_sys::Win32::UI::{
        HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi},
        WindowsAndMessaging::{FindWindowW, GetSystemMetrics, SM_CXSMICON},
    };
    let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
    // SAFETY: FindWindowW accepts a NUL-terminated UTF-16 class name; metrics calls have no preconditions.
    let raw = unsafe {
        let tray = FindWindowW(class.as_ptr(), null());
        let dpi = if tray.is_null() {
            0
        } else {
            GetDpiForWindow(tray)
        };
        if dpi > 0 {
            GetSystemMetricsForDpi(SM_CXSMICON, dpi)
        } else {
            GetSystemMetrics(SM_CXSMICON)
        }
    };
    if raw <= 0 {
        16
    } else {
        (raw as usize).clamp(16, 64)
    }
}

#[cfg(windows)]
pub fn windows_light_taskbar() -> bool {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let key: Vec<u16> = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "SystemUsesLightTheme\0".encode_utf16().collect();
    let mut data: u32 = 0;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: key/value are NUL-terminated UTF-16 strings; data/size match RRF_RT_REG_DWORD.
    let err = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    err == 0 && data != 0
}

pub fn render() -> tauri::Result<Image<'static>> {
    #[cfg(windows)]
    {
        let rgb = if windows_light_taskbar() {
            [17, 19, 21]
        } else {
            [255, 255, 255]
        };
        let size = windows_size();
        Ok(Image::new_owned(
            rasterize(size, rgb),
            size as u32,
            size as u32,
        ))
    }
    #[cfg(not(windows))]
    {
        Image::from_bytes(include_bytes!("../icons/tray-template.png"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_rasterize_preserves_pure_ink_and_centering() {
        for size in [16usize, 20, 24, 32, 36] {
            let buf = rasterize(size, [255, 255, 255]);
            assert_eq!(buf.len(), size * size * 4);
            let mut bounds = (size, size, 0usize, 0usize);
            for y in 0..size {
                for x in 0..size {
                    let i = (y * size + x) * 4;
                    let a = buf[i + 3];
                    if a > 0 {
                        assert_eq!(&buf[i..i + 3], &[255, 255, 255]);
                        bounds.0 = bounds.0.min(x);
                        bounds.1 = bounds.1.min(y);
                        bounds.2 = bounds.2.max(x);
                        bounds.3 = bounds.3.max(y);
                    }
                }
            }
            assert_eq!(bounds.0, size - 1 - bounds.2);
            assert_eq!(bounds.1, size - 1 - bounds.3);
            let mid = size / 2;
            assert_eq!(buf[(mid * size + mid) * 4 + 3], 0);
        }
        let img36 = rasterize(36, [255, 255, 255]);
        assert_eq!(img36[(8 * 36 + 7) * 4 + 3], 179);
        assert_eq!(img36[(27 * 36 + 28) * 4 + 3], 255);
    }
}
