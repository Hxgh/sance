use super::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
thread_local! {static CURRENT:Cell<HWND>=const{Cell::new(null_mut())};}
fn win_text(s: &str) -> Vec<u16> {
    wide(&s.replace("\r\n", "\n").replace('\n', "\r\n"))
}
fn provider_name(s: &str, zh: bool) -> String {
    match s {
        "google" => "Google".into(),
        "mymemory" => "MyMemory".into(),
        "openai_compatible" => {
            if zh {
                "OpenAI 兼容".into()
            } else {
                "OpenAI compatible".into()
            }
        }
        "deepl" => "DeepL".into(),
        other => other.to_owned(),
    }
}
pub(super) fn close() {
    let h = CURRENT.replace(null_mut());
    if !h.is_null() {
        unsafe {
            DestroyWindow(h);
        }
    }
}
fn url(text: &str) -> Option<reqwest::Url> {
    let parsed = reqwest::Url::parse(text).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.has_host()).then_some(parsed)
}
fn choice(h: HWND, data: &InspectorPayload) -> Option<&str> {
    let i = unsafe { SendDlgItemMessageW(h, 10, CB_GETCURSEL, 0, 0) };
    data.qr_payloads.get(i as usize).map(String::as_str)
}
fn notify(sink: &EventSink, data: &InspectorPayload, event: PinEvent) {
    emit(
        sink,
        NativeEvent::Pin {
            id: data.entry_id.clone(),
            generation: 0,
            event,
        },
    );
}
fn command(h: HWND, id: usize, data: &InspectorPayload, sink: &EventSink) {
    let copy = match id {
        1 => choice(h, data),
        2 => {
            if let Some(link) = choice(h, data).and_then(url) {
                unsafe {
                    ShellExecuteW(
                        h,
                        wide("open").as_ptr(),
                        wide(link.as_str()).as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    );
                }
            }
            None
        }
        3 => data.ocr_text.as_deref(),
        4 => data.translated_text.as_deref(),
        5 => {
            if !data.loading_ocr && !data.loading_translate {
                notify(
                    sink,
                    data,
                    if data.translated_text.is_some() || data.translate_error.is_some() {
                        PinEvent::RetryTranslation
                    } else {
                        PinEvent::Translate
                    },
                );
            }
            None
        }
        10 => {
            unsafe {
                EnableWindow(
                    GetDlgItem(h, 2),
                    i32::from(choice(h, data).and_then(url).is_some()),
                );
            }
            None
        }
        _ => None,
    };
    if let Some(text) = copy {
        let _ = WindowsPlatform.write_clipboard(&ClipboardPayload::Text(text.into()));
    }
}
fn child(h: HWND, class: &str, s: &str, id: usize, r: RECT, style: u32) -> Result<HWND, String> {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let scale = |v: i32| v.saturating_mul(dpi as i32) / 96;
    let r = rect(
        scale(r.left),
        scale(r.top),
        scale(r.right - r.left),
        scale(r.bottom - r.top),
    );
    unsafe {
        let ctrl = CreateWindowExW(
            0,
            wide(class).as_ptr(),
            win_text(s).as_ptr(),
            WS_VISIBLE | WS_CHILD | style,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            h,
            id as HMENU,
            GetModuleHandleW(null()),
            null(),
        );
        if ctrl.is_null() {
            return Err(error());
        }
        let font = CreateFontW(
            -scale(14),
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET.into(),
            OUT_DEFAULT_PRECIS.into(),
            CLIP_DEFAULT_PRECIS.into(),
            DEFAULT_QUALITY.into(),
            (DEFAULT_PITCH | FF_DONTCARE).into(),
            wide("Segoe UI").as_ptr(),
        );
        SendMessageW(
            ctrl,
            WM_SETFONT,
            if font.is_null() {
                GetStockObject(DEFAULT_GUI_FONT) as usize
            } else {
                font as usize
            },
            1,
        );
        Ok(ctrl)
    }
}
fn layout(h: HWND, d: &InspectorPayload, sink: &EventSink) -> Result<(), String> {
    let zh = d.language.starts_with("zh");
    let copy = if zh { "复制" } else { "Copy" };
    let button = |id, x, y, w, title| child(h, "BUTTON", title, id, rect(x, y, w, 28), WS_TABSTOP);
    let edit = |y, s| {
        child(
            h,
            "EDIT",
            s,
            0,
            rect(10, y, 380, 120),
            WS_BORDER
                | WS_VSCROLL
                | WS_TABSTOP
                | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
        )
    };
    let mut y = 10;
    if !d.qr_payloads.is_empty() {
        let combo = child(
            h,
            "COMBOBOX",
            "",
            10,
            rect(10, y, 246, 180),
            WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
        )?;
        for s in &d.qr_payloads {
            unsafe {
                SendMessageW(combo, CB_ADDSTRING, 0, wide(s).as_ptr() as isize);
            }
        }
        unsafe {
            SendMessageW(combo, CB_SETCURSEL, 0, 0);
        }
        button(1, 260, y, 62, copy)?;
        button(2, 326, y, 64, if zh { "打开" } else { "Open" })?;
        command(h, 10, d, sink);
        y += 38;
    }
    child(
        h,
        "STATIC",
        if d.loading_ocr { "OCR …" } else { "OCR" },
        if y < 200 { 20 } else { 21 },
        rect(10, y + 6, 200, 22),
        0,
    )?;
    button(3, 326, y, 64, copy)?;
    edit(y + 32, d.ocr_text.as_deref().unwrap_or_default())?;
    y += 160;
    let provider = provider_name(
        d.translate_provider
            .as_deref()
            .unwrap_or(if zh { "翻译" } else { "Translation" }),
        zh,
    );
    child(
        h,
        "STATIC",
        if d.loading_translate {
            "…"
        } else {
            &provider
        },
        30,
        rect(10, y + 6, 180, 22),
        0,
    )?;
    button(
        5,
        196,
        y,
        126,
        match (
            zh,
            d.translated_text.is_some() || d.translate_error.is_some(),
        ) {
            (true, true) => "换源重试",
            (true, false) => "翻译",
            (false, true) => "Retry Another",
            (false, false) => "Translate",
        },
    )?;
    button(4, 326, y, 64, copy)?;
    edit(
        y + 32,
        d.translate_error
            .as_deref()
            .or(d.translated_text.as_deref())
            .unwrap_or_default(),
    )?;
    Ok(())
}
pub(super) fn show(payload: InspectorPayload, sink: EventSink) -> Result<(), String> {
    if let Some(h) = (!CURRENT.get().is_null()).then_some(CURRENT.get()) {
        let zh = payload.language.starts_with("zh");
        unsafe {
            SetWindowTextW(
                GetDlgItem(h, 20),
                win_text(payload.ocr_text.as_deref().unwrap_or_default()).as_ptr(),
            );
            SetWindowTextW(
                GetDlgItem(h, 21),
                win_text(
                    payload
                        .translate_error
                        .as_deref()
                        .or(payload.translated_text.as_deref())
                        .unwrap_or_default(),
                )
                .as_ptr(),
            );
            SetWindowTextW(
                GetDlgItem(h, 30),
                wide(&provider_name(
                    payload.translate_provider.as_deref().unwrap_or(if zh {
                        "翻译"
                    } else {
                        "Translation"
                    }),
                    zh,
                ))
                .as_ptr(),
            );
            EnableWindow(GetDlgItem(h, 3), i32::from(payload.ocr_text.is_some()));
            EnableWindow(
                GetDlgItem(h, 4),
                i32::from(payload.translated_text.is_some() || payload.translate_error.is_some()),
            );
            InvalidateRect(h, null(), 1);
        }
        return Ok(());
    }
    close();
    let d = Rc::new(payload);
    let a = d.anchor;
    let mut x = (a.x + a.width) as i32 + 8;
    let mut y = a.y as i32;
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let mut frame = rect(0, 0, 400, if d.qr_payloads.is_empty() { 332 } else { 370 });
    let monitor = unsafe { MonitorFromPoint(POINT { x: x - 9, y }, MONITOR_DEFAULTTONEAREST) };
    let dpi = unsafe { GetDpiForWindow(CURRENT.get()) };
    let (mut dpi, mut dpi_y) = (if dpi == 0 { 96 } else { dpi }, 96);
    unsafe {
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
        AdjustWindowRectExForDpi(&mut frame, style, 0, ex, dpi);
    }
    let (width, height) = (frame.right - frame.left, frame.bottom - frame.top);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        if GetMonitorInfoW(monitor, &mut info) != 0 {
            let b = info.rcWork;
            if x + width > b.right {
                x = a.x as i32 - width - 8
            }
            x = x.clamp(b.left, (b.right - width).max(b.left));
            y = y.clamp(b.top, (b.bottom - height).max(b.top));
        }
    }
    let data = d.clone();
    let events = sink.clone();
    let h = window(
        ex,
        style,
        rect(x, y, width, height),
        null_mut(),
        Rc::new(move |h, m, w, _| match m {
            WM_COMMAND => {
                command(h, w & 65535, &data, &events);
                Some(0)
            }
            WM_CLOSE => {
                notify(&events, &data, PinEvent::Close);
                close();
                Some(0)
            }
            _ => None,
        }),
    )?;
    CURRENT.set(h);
    if let Err(e) = layout(h, &d, &sink) {
        close();
        return Err(e);
    }
    unsafe {
        ShowWindow(h, SW_SHOW);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_web_urls() {
        assert!(url("https://example.org/path").is_some());
        for bad in [
            "file:///test",
            "javascript:alert(1)",
            "https://",
            "not a link",
        ] {
            assert!(url(bad).is_none())
        }
    }
}
