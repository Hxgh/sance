use super::*;
use windows_sys::Win32::UI::Shell::ShellExecuteW;

const ID_QR_COPY: usize = 1;
const ID_QR_OPEN: usize = 2;
const ID_OCR_COPY: usize = 3;
const ID_TRANS_COPY: usize = 4;
const ID_TRANS_ACTION: usize = 5;
const ID_QR_COMBO: usize = 10;
const ID_OCR_EDIT: usize = 20;
const ID_TRANS_EDIT: usize = 21;
const ID_OCR_LABEL: usize = 22;
const ID_TRANS_LABEL: usize = 30;

thread_local! {
    static CURRENT: RefCell<Option<(HWND, Rc<RefCell<InspectorPayload>>)>> =
        const { RefCell::new(None) };
}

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
    let prev = CURRENT.with_borrow_mut(Option::take);
    if let Some((h, _)) = prev {
        unsafe {
            DestroyWindow(h);
        }
    }
}

fn url(text: &str) -> Option<reqwest::Url> {
    let parsed = reqwest::Url::parse(text).ok()?;
    (matches!(parsed.scheme(), "http" | "https") && parsed.has_host()).then_some(parsed)
}

fn choice(h: HWND, data: &InspectorPayload) -> Option<String> {
    let i = unsafe { SendDlgItemMessageW(h, ID_QR_COMBO as i32, CB_GETCURSEL, 0, 0) };
    if i < 0 {
        return None;
    }
    data.qr_payloads.get(i as usize).cloned()
}

fn notify(sink: &EventSink, entry_id: &str, event: PinEvent) {
    emit(
        sink,
        NativeEvent::Pin {
            id: entry_id.to_owned(),
            generation: 0,
            event,
        },
    );
}

fn command(h: HWND, id: usize, state: &RefCell<InspectorPayload>, sink: &EventSink) {
    let data = state.borrow().clone();
    let copy = match id {
        ID_QR_COPY => choice(h, &data),
        ID_QR_OPEN => {
            if let Some(link) = choice(h, &data).and_then(|s| url(&s)) {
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
        ID_OCR_COPY => data.ocr_text.clone(),
        ID_TRANS_COPY => data.translated_text.clone(),
        ID_TRANS_ACTION => {
            if !data.loading_ocr && !data.loading_translate {
                notify(
                    sink,
                    &data.entry_id,
                    if data.translated_text.is_some() || data.translate_error.is_some() {
                        PinEvent::RetryTranslation
                    } else {
                        PinEvent::Translate
                    },
                );
            }
            None
        }
        ID_QR_COMBO => {
            unsafe {
                EnableWindow(
                    GetDlgItem(h, ID_QR_OPEN as i32),
                    i32::from(choice(h, &data).and_then(|s| url(&s)).is_some()),
                );
            }
            None
        }
        _ => None,
    };
    if let Some(text) = copy {
        let _ = WindowsPlatform.write_clipboard(&ClipboardPayload::Text(text));
    }
}

fn create_ui_font(h: HWND) -> HFONT {
    let dpi = unsafe { GetDpiForWindow(h) }.max(96);
    let height = -(14i32.saturating_mul(dpi as i32) / 96);
    unsafe {
        let font = CreateFontW(
            height,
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
            CLEARTYPE_QUALITY.into(),
            (DEFAULT_PITCH | FF_DONTCARE).into(),
            wide("Segoe UI").as_ptr(),
        );
        if font.is_null() {
            GetStockObject(DEFAULT_GUI_FONT) as HFONT
        } else {
            font
        }
    }
}

fn child(
    h: HWND,
    class: &str,
    s: &str,
    id: usize,
    r: RECT,
    style: u32,
    font: HFONT,
) -> Result<HWND, String> {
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
        SendMessageW(ctrl, WM_SETFONT, font as usize, 1);
        Ok(ctrl)
    }
}

fn trans_action_label(d: &InspectorPayload) -> &'static str {
    let zh = d.language.starts_with("zh");
    match (
        zh,
        d.translated_text.is_some() || d.translate_error.is_some(),
    ) {
        (true, true) => "换源重试",
        (true, false) => "翻译",
        (false, true) => "Retry Another",
        (false, false) => "Translate",
    }
}

fn trans_header_label(d: &InspectorPayload) -> String {
    let zh = d.language.starts_with("zh");
    if d.loading_translate {
        "…".into()
    } else {
        provider_name(
            d.translate_provider
                .as_deref()
                .unwrap_or(if zh { "翻译" } else { "Translation" }),
            zh,
        )
    }
}

fn apply_payload(h: HWND, d: &InspectorPayload) {
    unsafe {
        SetWindowTextW(
            GetDlgItem(h, ID_OCR_LABEL as i32),
            wide(if d.loading_ocr { "OCR …" } else { "OCR" }).as_ptr(),
        );
        SetWindowTextW(
            GetDlgItem(h, ID_OCR_EDIT as i32),
            win_text(d.ocr_text.as_deref().unwrap_or_default()).as_ptr(),
        );
        SetWindowTextW(
            GetDlgItem(h, ID_TRANS_LABEL as i32),
            wide(&trans_header_label(d)).as_ptr(),
        );
        SetWindowTextW(
            GetDlgItem(h, ID_TRANS_ACTION as i32),
            wide(trans_action_label(d)).as_ptr(),
        );
        SetWindowTextW(
            GetDlgItem(h, ID_TRANS_EDIT as i32),
            win_text(
                d.translate_error
                    .as_deref()
                    .or(d.translated_text.as_deref())
                    .unwrap_or_default(),
            )
            .as_ptr(),
        );
        EnableWindow(
            GetDlgItem(h, ID_OCR_COPY as i32),
            i32::from(d.ocr_text.as_deref().is_some_and(|s| !s.is_empty())),
        );
        EnableWindow(
            GetDlgItem(h, ID_TRANS_COPY as i32),
            i32::from(d.translated_text.as_deref().is_some_and(|s| !s.is_empty())),
        );
        EnableWindow(
            GetDlgItem(h, ID_TRANS_ACTION as i32),
            i32::from(!d.loading_ocr && !d.loading_translate),
        );
        InvalidateRect(h, null(), 1);
    }
}

fn layout(
    h: HWND,
    state: &RefCell<InspectorPayload>,
    sink: &EventSink,
    font: HFONT,
) -> Result<(), String> {
    let d = state.borrow().clone();
    let zh = d.language.starts_with("zh");
    let copy = if zh { "复制" } else { "Copy" };
    let button =
        |id, x, y, w, title| child(h, "BUTTON", title, id, rect(x, y, w, 28), WS_TABSTOP, font);
    let edit = |id, y, s| {
        child(
            h,
            "EDIT",
            s,
            id,
            rect(10, y, 380, 120),
            WS_BORDER
                | WS_VSCROLL
                | WS_TABSTOP
                | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
            font,
        )
    };
    let mut y = 10;
    if !d.qr_payloads.is_empty() {
        let combo = child(
            h,
            "COMBOBOX",
            "",
            ID_QR_COMBO,
            rect(10, y, 246, 180),
            WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
            font,
        )?;
        for s in &d.qr_payloads {
            unsafe {
                SendMessageW(combo, CB_ADDSTRING, 0, wide(s).as_ptr() as isize);
            }
        }
        unsafe {
            SendMessageW(combo, CB_SETCURSEL, 0, 0);
        }
        button(ID_QR_COPY, 260, y, 62, copy)?;
        button(ID_QR_OPEN, 326, y, 64, if zh { "打开" } else { "Open" })?;
        command(h, ID_QR_COMBO, state, sink);
        y += 38;
    }
    child(
        h,
        "STATIC",
        if d.loading_ocr { "OCR …" } else { "OCR" },
        ID_OCR_LABEL,
        rect(10, y + 6, 200, 22),
        0,
        font,
    )?;
    button(ID_OCR_COPY, 326, y, 64, copy)?;
    edit(
        ID_OCR_EDIT,
        y + 32,
        d.ocr_text.as_deref().unwrap_or_default(),
    )?;
    y += 160;
    child(
        h,
        "STATIC",
        &trans_header_label(&d),
        ID_TRANS_LABEL,
        rect(10, y + 6, 180, 22),
        0,
        font,
    )?;
    button(ID_TRANS_ACTION, 196, y, 126, trans_action_label(&d))?;
    button(ID_TRANS_COPY, 326, y, 64, copy)?;
    edit(
        ID_TRANS_EDIT,
        y + 32,
        d.translate_error
            .as_deref()
            .or(d.translated_text.as_deref())
            .unwrap_or_default(),
    )?;
    apply_payload(h, &d);
    Ok(())
}

pub(super) fn show(payload: InspectorPayload, sink: EventSink) -> Result<(), String> {
    let reuse = CURRENT.with_borrow(|cur| {
        if let Some((h, state)) = cur {
            let old = state.borrow();
            if old.entry_id == payload.entry_id && old.qr_payloads == payload.qr_payloads {
                return Some((*h, state.clone()));
            }
        }
        None
    });
    if let Some((h, state)) = reuse {
        *state.borrow_mut() = payload.clone();
        apply_payload(h, &payload);
        return Ok(());
    }
    close();
    let state = Rc::new(RefCell::new(payload.clone()));
    let a = payload.anchor;
    let mut x = (a.x + a.width) as i32 + 8;
    let mut y = a.y as i32;
    let style = WS_POPUP | WS_CAPTION | WS_SYSMENU;
    let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let mut frame = rect(
        0,
        0,
        400,
        if payload.qr_payloads.is_empty() {
            332
        } else {
            370
        },
    );
    let monitor = unsafe { MonitorFromPoint(POINT { x: x - 9, y }, MONITOR_DEFAULTTONEAREST) };
    let (mut dpi, mut dpi_y) = (96u32, 96u32);
    unsafe {
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y) != 0 || dpi == 0 {
            dpi = 96;
        }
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
                x = a.x as i32 - width - 8;
            }
            x = x.clamp(b.left, (b.right - width).max(b.left));
            y = y.clamp(b.top, (b.bottom - height).max(b.top));
        }
    }
    let data = state.clone();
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
                let id = data.borrow().entry_id.clone();
                notify(&events, &id, PinEvent::Close);
                close();
                Some(0)
            }
            WM_DESTROY => {
                unsafe {
                    let raw = RemovePropW(h, wide("SanceInspectorFont").as_ptr());
                    if !raw.is_null() {
                        DeleteObject(raw as HGDIOBJ);
                    }
                }
                None
            }
            _ => None,
        }),
    )?;
    let font = create_ui_font(h);
    let default_font = unsafe { GetStockObject(DEFAULT_GUI_FONT) as HFONT };
    let font_owned = !font.is_null() && font != default_font;
    CURRENT.with_borrow_mut(|cur| *cur = Some((h, state.clone())));
    if let Err(e) = layout(h, &state, &sink, font) {
        if font_owned {
            unsafe {
                DeleteObject(font as HGDIOBJ);
            }
        }
        close();
        return Err(e);
    }
    if font_owned {
        // Store handle on the window property so WM_DESTROY frees it without borrowing issues.
        unsafe {
            SetPropW(h, wide("SanceInspectorFont").as_ptr(), font as HANDLE);
        }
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
            assert!(url(bad).is_none());
        }
    }
}
