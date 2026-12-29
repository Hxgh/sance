use super::*;
use ::windows::{
    Win32::{
        System::{Com::IDataObject, Ole::DROPEFFECT_COPY},
        UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop},
    },
    core::HSTRING,
};
use std::{fs, io::Write, time::Duration};
fn dir() -> std::path::PathBuf {
    std::env::temp_dir().join("sance-drag")
}
pub(super) fn start(hwnd: HWND, image: &Raster) -> Result<(), String> {
    let bytes = image.to_png_bytes()?;
    let dir = dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let path = dir.join(format!("{}.png", new_entry_id()));
    fs::File::create_new(&path)
        .and_then(|mut f| f.write_all(&bytes))
        .map_err(|e| e.to_string())?;
    let run = || -> ::windows::core::Result<()> {
        unsafe {
            let item: IShellItem =
                SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None)?;
            let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
            SHDoDragDrop(
                Some(::windows::Win32::Foundation::HWND(hwnd)),
                &data,
                None,
                DROPEFFECT_COPY,
            )?;
        }
        Ok(())
    };
    let result = run();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(60));
        let _ = fs::remove_file(path);
    });
    result.map_err(|e| e.to_string())
}
pub(super) fn cleanup() {
    if let Ok(files) = fs::read_dir(dir()) {
        for entry in files.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|s| s == "png")
                && path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|m| m.elapsed().ok())
                    .is_some_and(|t| t >= Duration::from_secs(60))
            {
                let _ = fs::remove_file(path);
            }
        }
    }
}
