//! Native edits keep keyboard navigation, selection, the clipboard and IME support.
//! Dialog state lives on the calling thread only, for the duration of the modal loop.
use std::cell::{Cell, RefCell};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetFocus, SetFocus},
            WindowsAndMessaging::*,
        },
    },
};

const NUMBER: i32 = 100;
const BODY: i32 = 101;
const ACTION: i32 = 102; // Intentionally not IDOK. Enter in an edit must never submit.
const NOTE: i32 = 103;
const COUNT: i32 = 104;
const PREVIEW: i32 = 105;
const CANCEL: i32 = 2;
const EM_SETLIMITTEXT: u32 = 0xc5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sms,
    Dial,
    Confirm,
}
impl Kind {
    fn title(self) -> &'static str {
        match self {
            Self::Sms => "Новое сообщение",
            Self::Dial => "Звонок через iPhone",
            Self::Confirm => "Подтверждение звонка",
        }
    }
    fn hint(self) -> &'static str {
        match self {
            Self::Sms => "Введите от 3 до 15 цифр. Можно начать с +.",
            Self::Dial => "От 5 до 15 цифр, можно начать с +.\r\nНе для экстренных вызовов.",
            Self::Confirm => "",
        }
    }
}

#[derive(Default)]
struct Template(Vec<u16>);
impl Template {
    fn dword(&mut self, v: u32) {
        self.0.extend([v as u16, (v >> 16) as u16]);
    }
    fn text(&mut self, s: &str) {
        self.0.extend(s.encode_utf16().chain([0]));
    }
    fn control(&mut self, atom: u16, id: i32, style: u32, b: [u16; 4], text: &str) {
        if !self.0.len().is_multiple_of(2) {
            self.0.push(0);
        }
        self.dword(WS_CHILD.0 | WS_VISIBLE.0 | style);
        self.dword(0);
        self.0.extend(b);
        self.0.extend([id as u16, 0xffff, atom]);
        self.text(text);
        self.0.push(0);
        self.0[4] += 1;
    }
    fn create(kind: Kind) -> Vec<u32> {
        let mut t = Self::default();
        let (height, action) = match kind {
            Kind::Sms => (233, "Отправить"),
            Kind::Dial => (128, "Проверить номер"),
            Kind::Confirm => (99, "Позвонить"),
        };
        t.dword(
            WS_CAPTION.0
                | WS_SYSMENU.0
                | WS_POPUP.0
                | WS_CLIPCHILDREN.0
                | (DS_CENTER | DS_SETFONT | DS_MODALFRAME) as u32,
        );
        t.dword(0);
        t.0.extend([0, 0, 0, 276, height, 0, 0]);
        t.text(kind.title());
        t.0.push(10);
        t.text("Segoe UI");
        if kind == Kind::Confirm {
            t.control(
                0x82,
                -1,
                0,
                [16, 13, 244, 14],
                "Позвонить через iPhone на этот номер?",
            );
            t.control(0x82, PREVIEW, 0, [16, 34, 244, 16], "");
        } else {
            t.control(
                0x82,
                -1,
                0,
                [16, 12, 244, 13],
                if kind == Kind::Sms {
                    "Номер получателя"
                } else {
                    "Номер телефона"
                },
            );
            t.control(
                0x81,
                NUMBER,
                WS_TABSTOP.0 | ES_AUTOHSCROLL as u32,
                [21, 34, 234, 13],
                "",
            );
            if kind == Kind::Sms {
                t.control(0x82, -1, 0, [16, 64, 158, 13], "Текст сообщения");
                t.control(0x82, COUNT, 2, [181, 64, 79, 13], "0 / 500"); // SS_RIGHT
                t.control(
                    0x81,
                    BODY,
                    WS_TABSTOP.0
                        | WS_VSCROLL.0
                        | (ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL) as u32,
                    [21, 86, 234, 66],
                    "",
                );
            }
            t.control(0x82, NOTE, 0, [16, height - 67, 244, 27], kind.hint());
        }
        let button = WS_TABSTOP.0 | BS_OWNERDRAW as u32;
        // The confirmation opens on Cancel. No submit action has BS_DEFPUSHBUTTON.
        t.control(0x80, CANCEL, button, [79, height - 35, 70, 23], "Отмена");
        t.control(0x80, ACTION, button, [156, height - 35, 107, 23], action);
        t.0.chunks(2)
            .map(|p| p[0] as u32 | ((p.get(1).copied().unwrap_or_default() as u32) << 16))
            .collect()
    }
}

// These two Win32 layouts belong to optional Windows bindings not used by the app.
#[repr(C)]
struct Contrast {
    size: u32,
    flags: u32,
    scheme: *mut u16,
}
#[repr(C)]
struct DrawItem {
    control_type: u32,
    id: u32,
    item: u32,
    action: u32,
    state: u32,
    hwnd: HWND,
    dc: HDC,
    rect: RECT,
    data: usize,
}

const fn rgb(value: u32) -> COLORREF {
    COLORREF(value.swap_bytes() >> 8)
}
const BACK: COLORREF = rgb(0x17181f);
const FIELD: COLORREF = rgb(0x292a35);
const ACCENT: COLORREF = rgb(0xc6b4ff);
const TEXT: COLORREF = rgb(0xf4f2fb);
const MUTED: COLORREF = rgb(0xc1bdce);
const ERROR_INK: COLORREF = rgb(0xffb3bc);

unsafe fn high_contrast() -> bool {
    let mut hc = Contrast {
        size: std::mem::size_of::<Contrast>() as u32,
        flags: 0,
        scheme: std::ptr::null_mut(),
    };
    SystemParametersInfoW(
        SPI_GETHIGHCONTRAST,
        hc.size,
        Some((&mut hc as *mut Contrast).cast()),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    )
    .is_err()
        || hc.flags & 1 != 0
}

unsafe fn title(hwnd: HWND, contrast: bool) {
    for (attr, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(!contrast)),
        (
            DWMWA_CAPTION_COLOR,
            if contrast {
                DWMWA_COLOR_DEFAULT
            } else {
                BACK.0
            },
        ),
        (
            DWMWA_TEXT_COLOR,
            if contrast {
                DWMWA_COLOR_DEFAULT
            } else {
                TEXT.0
            },
        ),
    ] {
        let _ = DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
    }
}

unsafe fn brush(dc: HDC, color: COLORREF) -> HBRUSH {
    SetDCBrushColor(dc, color);
    HBRUSH(GetStockObject(DC_BRUSH).0)
}

unsafe fn rounded(dc: HDC, r: RECT, radius: i32, color: COLORREF) {
    SelectObject(dc, GetStockObject(NULL_PEN));
    SelectObject(dc, GetStockObject(DC_BRUSH));
    SetDCBrushColor(dc, color);
    let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
}

unsafe fn fields(hwnd: HWND, dc: HDC, form: &Form) {
    let saved = SaveDC(dc);
    let mut client = RECT::default();
    let _ = GetClientRect(hwnd, &mut client);
    let contrast = form.contrast.get();
    let background = if contrast {
        GetSysColorBrush(COLOR_BTNFACE)
    } else {
        brush(dc, BACK)
    };
    FillRect(dc, &client, background);
    let unit = (GetDpiForWindow(hwnd).max(96) as i32 + 48) / 96;
    for id in [NUMBER, BODY] {
        let Ok(edit) = GetDlgItem(Some(hwnd), id) else {
            continue;
        };
        let mut r = RECT::default();
        if GetWindowRect(edit, &mut r).is_err() {
            continue;
        }
        let mut corners = [
            POINT {
                x: r.left,
                y: r.top,
            },
            POINT {
                x: r.right,
                y: r.bottom,
            },
        ];
        MapWindowPoints(None, Some(hwnd), &mut corners);
        r = RECT {
            left: corners[0].x,
            top: corners[0].y,
            right: corners[1].x,
            bottom: corners[1].y,
        };
        let pad = (GetDpiForWindow(hwnd).max(96) as i32 * 8) / 96;
        let _ = InflateRect(&mut r, pad, pad);
        let focus = GetFocus() == edit;
        let border = if contrast {
            COLORREF(GetSysColor(if focus {
                COLOR_HIGHLIGHT
            } else {
                COLOR_WINDOWTEXT
            }))
        } else if form.error.get() == id {
            ERROR_INK
        } else if focus {
            ACCENT
        } else {
            rgb(0x595766)
        };
        let line = if focus { 2 * unit } else { unit };
        rounded(dc, r, pad * 3, border);
        let _ = InflateRect(&mut r, -line, -line);
        rounded(
            dc,
            r,
            pad * 3 - line * 2,
            if contrast {
                COLORREF(GetSysColor(COLOR_WINDOW))
            } else {
                FIELD
            },
        );
    }
    let _ = RestoreDC(dc, saved);
}

unsafe fn button(item: &DrawItem, contrast: bool) {
    let dc = item.dc;
    let saved = SaveDC(dc);
    let mut r = item.rect;
    let primary = item.id == ACTION as u32;
    let down = item.state & 1 != 0; // ODS_SELECTED
    let focus = item.state & 16 != 0 || GetFocus() == item.hwnd;
    let ink = if contrast {
        let mut style = DFCS_BUTTONPUSH;
        if down {
            style |= DFCS_PUSHED;
        }
        let _ = DrawFrameControl(dc, &mut r, DFC_BUTTON, style);
        if focus {
            let _ = InflateRect(&mut r, -4, -4);
            let _ = DrawFocusRect(dc, &r);
        }
        COLORREF(GetSysColor(COLOR_BTNTEXT))
    } else {
        FillRect(dc, &r, brush(dc, BACK));
        let height = r.bottom - r.top;
        let step = (height / 20).max(1);
        if focus {
            rounded(dc, r, height, TEXT);
        }
        let inset = if down { 4 * step } else { 2 * step };
        let _ = InflateRect(&mut r, -inset, -inset);
        if focus {
            rounded(dc, r, height, BACK);
            let _ = InflateRect(&mut r, -step, -step);
        }
        let color = match (primary, down) {
            (true, false) => ACCENT,
            (true, true) => rgb(0xded3ff),
            (false, false) => rgb(0x393844),
            (false, true) => rgb(0x504f60),
        };
        rounded(dc, r, height, color);
        if primary {
            rgb(0x281a4b)
        } else {
            TEXT
        }
    };
    let font = SendMessageW(item.hwnd, WM_GETFONT, None, None);
    if font.0 != 0 {
        SelectObject(dc, HGDIOBJ(font.0 as _));
    }
    SetTextColor(dc, ink);
    SetBkMode(dc, TRANSPARENT);
    let mut text = [0; 64];
    let len = GetWindowTextW(item.hwnd, &mut text).max(0) as usize;
    DrawTextW(
        dc,
        &mut text[..len],
        &mut r,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX,
    );
    let _ = RestoreDC(dc, saved);
}

struct Form {
    kind: Kind,
    initial: String,
    result: RefCell<Option<(String, String)>>,
    contrast: Cell<bool>,
    error: Cell<i32>,
}
impl Form {
    fn new(kind: Kind, initial: String) -> Self {
        Self {
            kind,
            initial,
            result: RefCell::default(),
            contrast: Cell::new(false),
            error: Cell::new(0),
        }
    }
    unsafe fn note(&self, hwnd: HWND, id: i32, text: &str) {
        self.error.set(id);
        let _ = SetDlgItemTextW(hwnd, NOTE, &HSTRING::from(text));
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    unsafe fn invalid(&self, hwnd: HWND, id: i32, text: &str) {
        self.note(hwnd, id, text);
        if IsWindowVisible(hwnd).as_bool() {
            if let Ok(edit) = GetDlgItem(Some(hwnd), id) {
                let _ = SetFocus(Some(edit));
            }
        }
    }
    unsafe fn changed(&self, hwnd: HWND, id: i32) {
        if id == BODY {
            let Ok(body) = GetDlgItem(Some(hwnd), BODY) else {
                return;
            };
            let len = GetWindowTextLengthW(body);
            let _ = SetDlgItemTextW(hwnd, COUNT, &HSTRING::from(format!("{len} / 500")));
            if len > 500 {
                self.note(hwnd, BODY, "Сократите сообщение до 500 символов.");
                return;
            }
        }
        if self.error.get() == id {
            self.note(hwnd, 0, self.kind.hint());
        }
    }
    unsafe fn submit(&self, hwnd: HWND) {
        let (number, text) = match self.kind {
            Kind::Confirm => (self.initial.clone(), String::new()),
            Kind::Dial | Kind::Sms => {
                let mut raw = [0; 66];
                let n = GetDlgItemTextW(hwnd, NUMBER, &mut raw) as usize;
                // Keep one spare unit to detect an overlong paste, never use a prefix.
                if n >= raw.len() - 1 {
                    self.invalid(
                        hwnd,
                        NUMBER,
                        "Слишком длинный номер. Уберите лишние символы.",
                    );
                    return;
                }
                let raw = String::from_utf16_lossy(&raw[..n]);
                let dial = self.kind == Kind::Dial;
                let Some(number) = (if dial {
                    dial_number(&raw)
                } else {
                    normalized(&raw, 3)
                }) else {
                    let msg = if raw.trim().is_empty() {
                        "Введите номер телефона."
                    } else if dial {
                        "Нужно 5–15 цифр. После + укажите код страны без начального нуля."
                    } else {
                        "Нужно 3–15 цифр. Знак + допустим только в начале."
                    };
                    self.invalid(hwnd, NUMBER, msg);
                    return;
                };
                if dial {
                    let Some(confirmed) = run(hwnd, Kind::Confirm, number) else {
                        return;
                    };
                    confirmed
                } else {
                    let mut raw = [0; 502];
                    let n = GetDlgItemTextW(hwnd, BODY, &mut raw) as usize;
                    if n > 500 {
                        self.invalid(hwnd, BODY, "Сократите сообщение до 500 символов.");
                        return;
                    }
                    let text = String::from_utf16_lossy(&raw[..n]);
                    if text.trim().is_empty() {
                        self.invalid(hwnd, BODY, "Введите текст сообщения.");
                        return;
                    }
                    (number, text)
                }
            }
        };
        self.result.replace(Some((number, text)));
        let _ = EndDialog(hwnd, 1);
    }
}

fn normalized(value: &str, min: usize) -> Option<String> {
    let number = value.replace([' ', '\u{a0}', '(', ')', '-', '–', '—'], "");
    let digits = number.strip_prefix('+').unwrap_or(&number);
    ((min..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()))
        .then_some(number)
}
pub fn dial_number(value: &str) -> Option<String> {
    normalized(value, 5).filter(|number| !number.starts_with("+0"))
}

unsafe extern "system" fn dialog(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, lp.0);
    }
    let Some(form) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Form).as_ref() else {
        return 0;
    };
    let id = wp.0 as u16 as i32;
    let event = (wp.0 >> 16) as u32;
    match msg {
        WM_INITDIALOG => {
            form.contrast.set(high_contrast());
            title(hwnd, form.contrast.get());
            if form.kind == Kind::Confirm {
                // A failed preview must never leave a usable confirmation button.
                if SetDlgItemTextW(hwnd, PREVIEW, &HSTRING::from(&form.initial)).is_err() {
                    let _ = EndDialog(hwnd, 2);
                    return 0;
                }
            } else {
                for (id, limit) in [(NUMBER, 65), (BODY, 1024)] {
                    if id == NUMBER || form.kind == Kind::Sms {
                        SendDlgItemMessageW(hwnd, id, EM_SETLIMITTEXT, WPARAM(limit), LPARAM(0));
                    }
                }
                let _ = SetDlgItemTextW(hwnd, NUMBER, &HSTRING::from(&form.initial));
            }
            1
        }
        WM_SETTINGCHANGE | WM_THEMECHANGED | WM_SYSCOLORCHANGE => {
            let contrast = high_contrast();
            if form.contrast.replace(contrast) != contrast {
                title(hwnd, contrast);
            }
            let _ = RedrawWindow(
                Some(hwnd),
                None,
                None,
                RDW_INVALIDATE | RDW_ERASE | RDW_ALLCHILDREN,
            );
            0
        }
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            fields(hwnd, dc, form);
            let _ = EndPaint(hwnd, &ps);
            1
        }
        WM_PRINTCLIENT => {
            fields(hwnd, HDC(wp.0 as _), form);
            1
        }
        WM_DRAWITEM if matches!(id, CANCEL | ACTION) && lp.0 != 0 => {
            button(&*(lp.0 as *const DrawItem), form.contrast.get());
            1
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORDLG if !form.contrast.get() => {
            let dc = HDC(wp.0 as _);
            let field = msg == WM_CTLCOLOREDIT;
            let bg = if field { FIELD } else { BACK };
            let ink = if msg == WM_CTLCOLORSTATIC {
                match GetDlgCtrlID(HWND(lp.0 as _)) {
                    NOTE if form.error.get() != 0 => ERROR_INK,
                    NOTE | COUNT => MUTED,
                    PREVIEW => ACCENT,
                    _ => TEXT,
                }
            } else {
                TEXT
            };
            SetTextColor(dc, ink);
            SetBkColor(dc, bg);
            brush(dc, bg).0 as isize
        }
        WM_COMMAND if matches!(id, NUMBER | BODY) => {
            match event {
                EN_SETFOCUS | EN_KILLFOCUS => {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                EN_CHANGE => form.changed(hwnd, id),
                _ => return 0,
            }
            1
        }
        WM_COMMAND
            if id == ACTION
                && event == 0
                && GetDlgItem(Some(hwnd), ACTION).is_ok_and(|btn| btn.0 as isize == lp.0) =>
        {
            form.submit(hwnd);
            1
        }
        WM_COMMAND if id == CANCEL => {
            let _ = EndDialog(hwnd, 2);
            1
        }
        WM_CLOSE => {
            let _ = EndDialog(hwnd, 2);
            1
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            0
        }
        _ => 0,
    }
}

unsafe fn run(hwnd: HWND, kind: Kind, initial: String) -> Option<(String, String)> {
    let template = Template::create(kind);
    let form = Form::new(kind, initial);
    let instance = HINSTANCE(GetModuleHandleW(None).ok()?.0);
    let code = DialogBoxIndirectParamW(
        Some(instance),
        template.as_ptr().cast(),
        Some(hwnd),
        Some(dialog),
        LPARAM((&form as *const Form) as isize),
    );
    if code == -1 {
        MessageBoxW(
            Some(hwnd),
            w!("Не удалось открыть форму."),
            &HSTRING::from(kind.title()),
            MB_ICONERROR | MB_OK,
        );
    }
    if code == 1 {
        form.result.into_inner()
    } else {
        None
    }
}
pub unsafe fn ask(hwnd: HWND, number: String) -> Option<(String, String)> {
    run(hwnd, Kind::Sms, number)
}
/// Only a reviewed and explicitly confirmed number leaves the dialog.
pub fn dial(hwnd: HWND, initial: String) -> Option<String> {
    unsafe { run(hwnd, Kind::Dial, initial).map(|pair| pair.0) }
}

#[test]
fn dial_accepts_only_plain_subscriber_numbers() {
    assert_eq!(dial_number("12345").as_deref(), Some("12345"));
    assert_eq!(
        dial_number(" +7 (000) 000–00-00 ").as_deref(),
        Some("+70000000000")
    );
    assert_eq!(
        dial_number("+123456789012345").as_deref(),
        Some("+123456789012345")
    );
    for bad in [
        "",
        "+",
        "1234",
        "+1234567890123456",
        "+0123456",
        "++12345",
        "12+345",
        "*12345#",
        "#12345",
        "12345;9",
        "12345,0",
        "12345p1",
        "12345\n6",
        "tel:12345",
        "１２３４５",
        "12345\u{202e}",
    ] {
        assert_eq!(dial_number(bad), None);
    }
}

#[test]
fn hidden_forms_preserve_prefill_validation_and_safe_default() -> Result<()> {
    for kind in [Kind::Sms, Kind::Dial, Kind::Confirm] {
        let template = Template::create(kind);
        let form = Form::new(kind, "+123456".into());
        unsafe {
            let hwnd = CreateDialogIndirectParamW(
                Some(HINSTANCE(GetModuleHandleW(None)?.0)),
                template.as_ptr().cast(),
                None,
                Some(dialog),
                LPARAM((&form as *const Form) as isize),
            )?;
            assert!(!IsWindowVisible(hwnd).as_bool());
            let mut raw = [0; 64];
            let field = if kind == Kind::Confirm {
                PREVIEW
            } else {
                NUMBER
            };
            let n = GetDlgItemTextW(hwnd, field, &mut raw) as usize;
            assert_eq!(String::from_utf16_lossy(&raw[..n]), form.initial);
            assert!(GetDlgItem(Some(hwnd), 1).is_err());
            assert!(GetDlgItem(Some(hwnd), CANCEL).is_ok());
            SendMessageW(hwnd, WM_COMMAND, Some(WPARAM(1)), None);
            assert!(form.result.borrow().is_none());
            if kind != Kind::Confirm {
                SetDlgItemTextW(hwnd, NUMBER, w!("*12345#"))?;
                form.submit(hwnd);
                assert_eq!(form.error.get(), NUMBER);
                SetDlgItemTextW(hwnd, NUMBER, w!("+123456"))?;
                assert_eq!(form.error.get(), 0);
            }
            if kind == Kind::Sms {
                form.submit(hwnd);
                assert_eq!(form.error.get(), BODY);
                SetDlgItemTextW(hwnd, BODY, &HSTRING::from("a".repeat(501)))?;
                form.submit(hwnd);
                assert_eq!(form.error.get(), BODY);
                // WM_SETTEXT deliberately omits EN_CHANGE on a multiline edit.
                // Replace a selection to exercise the actual typing path.
                SendDlgItemMessageW(hwnd, BODY, 0xb1, WPARAM(0), LPARAM(-1));
                SendDlgItemMessageW(
                    hwnd,
                    BODY,
                    0xc2,
                    WPARAM(1),
                    LPARAM(w!("Тест").as_ptr() as isize),
                );
                assert_eq!(form.error.get(), 0);
                let mut count = [0; 32];
                let n = GetDlgItemTextW(hwnd, COUNT, &mut count) as usize;
                assert_eq!(String::from_utf16_lossy(&count[..n]), "4 / 500");
            }
            // Render just the hidden form into a memory DC. Simulate both
            // palettes locally without changing the user's Windows settings.
            let dc = CreateCompatibleDC(None);
            let bitmap = CreateBitmap(128, 128, 1, 32, None);
            let old = SelectObject(dc, HGDIOBJ(bitmap.0));
            for contrast in [false, true] {
                form.contrast.set(contrast);
                SendMessageW(hwnd, WM_PRINTCLIENT, Some(WPARAM(dc.0 as usize)), None);
                let expected = if contrast {
                    COLORREF(GetSysColor(COLOR_BTNFACE))
                } else {
                    BACK
                };
                assert_eq!(GetPixel(dc, 0, 0), expected);
                let btn = GetDlgItem(Some(hwnd), ACTION)?;
                let item = DrawItem {
                    control_type: 4,
                    id: ACTION as u32,
                    item: 0,
                    action: 1,
                    state: 16,
                    hwnd: btn,
                    dc,
                    rect: RECT {
                        left: 0,
                        top: 0,
                        right: 126,
                        bottom: 40,
                    },
                    data: 0,
                };
                SendMessageW(
                    hwnd,
                    WM_DRAWITEM,
                    Some(WPARAM(ACTION as usize)),
                    Some(LPARAM((&item as *const DrawItem) as isize)),
                );
                if !contrast {
                    assert_eq!(GetPixel(dc, 63, 8), ACCENT);
                }
            }
            SelectObject(dc, old);
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(dc);
            assert!(form.result.borrow().is_none());
            DestroyWindow(hwnd)?;
        }
    }
    Ok(())
}
