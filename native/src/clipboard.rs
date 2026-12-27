//! Mirror tools. Plain-text transfer only, no automatic clipboard sync.
use crate::bridge::Bridge;
use std::time::{Duration, Instant};
use windows::{
    core::w,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, Memory::*},
        UI::Input::KeyboardAndMouse::*,
    },
};

const MAX_UTF8: usize = 256 * 1024;
// CRLF pairs on Windows can require two code units per transmitted LF.
const MAX_UTF16: usize = 2 * MAX_UTF8;
const CF_UNICODETEXT: u32 = 13;
const TOO_LARGE: &str = "Лимит текста — 256 КБ";
const BAD_TEXT: &str = "Некорректный текст";
const EMPTY: &str = "В буфере нет текста";
const BUSY: &str = "Буфер Windows занят";
const WRITE_ERROR: &str = "Не удалось записать текст";
const CHANGED: &str = "Буфер Windows уже изменился";
type Result<T> = std::result::Result<T, &'static str>;

fn check(text: &str) -> Result<()> {
    if text.is_empty() {
        Err(EMPTY)
    } else if text.len() > MAX_UTF8 {
        Err(TOO_LARGE)
    } else if text.contains('\0') {
        Err(BAD_TEXT)
    } else {
        Ok(())
    }
}

fn decode(data: &[u16]) -> Result<String> {
    // GlobalSize can be larger than the requested block. Never read beyond
    // either the first terminator or the maximum possible UTF-16 length.
    let stop = data
        .iter()
        .position(|v| *v == 0)
        .ok_or(if data.len() > MAX_UTF8 {
            TOO_LARGE
        } else {
            BAD_TEXT
        })?;
    if stop > MAX_UTF16 {
        return Err(TOO_LARGE);
    }
    let text = String::from_utf16(&data[..stop])
        .map_err(|_| BAD_TEXT)?
        .replace("\r\n", "\n");
    check(&text)?;
    Ok(text)
}

fn encode(text: &str) -> Result<Vec<u16>> {
    check(text)?;
    Ok(text
        .replace("\r\n", "\n")
        .replace('\n', "\r\n")
        .encode_utf16()
        .chain([0])
        .collect())
}

struct Open;
impl Open {
    fn new(hwnd: HWND) -> Result<Self> {
        unsafe { OpenClipboard(Some(hwnd)) }.map_err(|_| BUSY)?;
        Ok(Self)
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

struct Lock(HGLOBAL, *mut u16);
impl Lock {
    fn new(handle: HGLOBAL) -> Result<Self> {
        let p = unsafe { GlobalLock(handle) }.cast::<u16>();
        if p.is_null() {
            Err(BUSY)
        } else {
            Ok(Self(handle, p))
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalUnlock(self.0);
        }
    }
}

struct Block(HGLOBAL);
impl Block {
    fn from_units(units: &[u16]) -> Result<Self> {
        let b = Self(
            unsafe { GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(units)) }
                .map_err(|_| WRITE_ERROR)?,
        );
        let lock = Lock::new(b.0)?;
        unsafe {
            std::ptr::copy_nonoverlapping(units.as_ptr(), lock.1, units.len());
        }
        Ok(b)
    }
    fn publish(self, format: u32) -> Result<()> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0 .0))) }.map_err(|_| WRITE_ERROR)?;
        // SetClipboardData now owns this allocation.
        std::mem::forget(self);
        Ok(())
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        unsafe {
            let _ = GlobalFree(Some(self.0));
        }
    }
}
fn read(hwnd: HWND) -> Result<String> {
    let _clipboard = Open::new(hwnd)?;
    let handle = HGLOBAL(
        unsafe { GetClipboardData(CF_UNICODETEXT) }
            .map_err(|_| EMPTY)?
            .0,
    );
    let len = (unsafe { GlobalSize(handle) } / 2).min(MAX_UTF16 + 1);
    let lock = Lock::new(handle)?;
    decode(unsafe { std::slice::from_raw_parts(lock.1, len) })
}

fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
fn unchanged(original: u32, current: u32) -> Result<()> {
    if original == 0 || original != current {
        Err(CHANGED)
    } else {
        Ok(())
    }
}
fn write(hwnd: HWND, text: &str, original: u32) -> Result<()> {
    let data = Block::from_units(&encode(text)?)?;
    // Tell Windows not to sync or retain the incoming text in clipboard history.
    let private =
        unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
    if private == 0 {
        return Err(WRITE_ERROR);
    }
    let flag = Block::from_units(&[1, 0])?;
    let _clipboard = Open::new(hwnd)?;
    // Check *after* taking the exclusive clipboard lock to avoid a lost update.
    unchanged(original, sequence())?;
    unsafe { EmptyClipboard() }.map_err(|_| WRITE_ERROR)?;
    flag.publish(private)?;
    data.publish(CF_UNICODETEXT)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    Copy,
    Cut,
    Read,
    Paste,
    Push,
    Measure,
    Keyboard,
    Language,
    Audio,
    Background,
    Follow,
    Eco,
    Timeout(u64),
    FocusPause,
}
impl Command {
    pub fn edit_key(key: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Option<Self> {
        match (key, ctrl, shift) {
            (VK_INSERT, true, false) => Some(Self::Copy),
            (VK_INSERT, false, true) => Some(Self::Paste),
            (VK_DELETE, false, true) => Some(Self::Cut),
            _ => None,
        }
    }
    pub fn from_key(key: VIRTUAL_KEY, shift: bool) -> Option<Self> {
        match (key, shift) {
            (VK_C, false) => Some(Self::Copy),
            (VK_C, true) => Some(Self::Read),
            (VK_V, false) => Some(Self::Paste),
            (VK_V, true) => Some(Self::Push),
            (VK_B, false) => Some(Self::Measure),
            (VK_K, false) => Some(Self::Keyboard),
            (VK_M, false) => Some(Self::Audio),
            _ => None,
        }
    }
}

#[derive(Default)]
pub struct Exchange {
    // Kept separate from App.frame so live input can never target a still image.
    pub still: Option<crate::bridge::Frame>,
    pub menu: bool,
    pub stats: crate::policy::Stats,
    pub reading: Option<(String, Instant)>,
    pub keyboard: crate::keyboard::Keyboard,
    attaching: bool,
    pub audio: bool,
    pub background: bool,
    pub prefs: crate::policy::Preferences,
    pub languages: crate::policy::Languages,
    pub idle_warning: Option<u64>,
    pub eco_stop: bool,
    pending: Option<(Command, u32)>,
    notice: Option<(String, bool, Instant)>,
    pub measuring: bool,
}
impl Exchange {
    pub fn label(&self) -> Option<(&str, bool)> {
        if let Some((text, ok, _)) = &self.notice {
            Some((text, *ok))
        } else if self.measuring {
            Some(("Замер батареи…", true))
        } else {
            self.pending.map(|_| ("Обмен текстом…", true))
        }
    }
    pub fn fail(&mut self, text: &'static str) {
        self.notice = Some((text.into(), false, Instant::now() + Duration::from_secs(4)));
    }
    fn info(&mut self, text: &'static str) {
        self.notice = Some((text.into(), true, Instant::now() + Duration::from_secs(4)));
    }
    pub fn release_keys(&mut self, bridge: &Bridge) {
        if self.keyboard.reset() {
            bridge.release_keys();
        }
    }
    pub fn stop_input(&mut self, bridge: &Bridge) {
        self.release_keys(bridge);
        self.languages.detach();
        let attaching = std::mem::take(&mut self.attaching);
        if std::mem::take(&mut self.keyboard.enabled) || attaching {
            bridge.keyboard(false);
            self.info("Ввод с ПК выключен");
        }
    }
    pub fn start(&mut self, hwnd: HWND, bridge: &Bridge, cmd: Command) {
        self.release_keys(bridge);
        if matches!(
            cmd,
            Command::Eco | Command::Follow | Command::FocusPause | Command::Timeout(_)
        ) {
            match cmd {
                Command::FocusPause => self.prefs.focus_pause = !self.prefs.focus_pause,
                Command::Follow => {
                    self.prefs.follow = !self.prefs.follow;
                    self.languages.detach();
                    if self.keyboard.enabled {
                        self.languages.observe(
                            unsafe { GetKeyboardLayout(0) }.0 as usize as u16,
                            self.prefs.follow,
                        );
                    }
                }
                Command::Timeout(secs @ (0 | 30 | 120 | 300)) => {
                    self.prefs.eco = secs != 0;
                    if secs != 0 {
                        self.prefs.timeout = secs;
                        self.background = false;
                    }
                }
                Command::Eco => {
                    self.prefs.eco = !self.prefs.eco;
                    if self.prefs.eco {
                        self.background = false;
                    }
                    self.info(self.prefs.eco_label());
                }
                _ => return,
            }
            if self.prefs.save().is_err() {
                self.fail("Не удалось сохранить настройки");
            }
            return;
        }
        if cmd == Command::Background {
            self.background = !self.background;
            self.info(if self.background {
                "Со звуком трансляция продолжится в фоне"
            } else {
                if self.prefs.eco {
                    "Автопауза через 3 секунды в фоне"
                } else {
                    "Автопауза через 8 секунд в фоне"
                }
            });
            return;
        }
        if bridge.stopped() && cmd != Command::Measure {
            self.info("Сначала запустите экран · Ctrl+P");
            return;
        }
        if cmd == Command::Language {
            if self.keyboard.enabled && bridge.connected() {
                self.keyboard.next_layout(bridge);
            }
            return;
        }
        if cmd == Command::Keyboard {
            if self.keyboard.enabled || self.attaching {
                self.stop_input(bridge);
            } else if bridge.connected() {
                self.attaching = true;
                bridge.keyboard(true);
                self.info("Подключаем клавиатуру…");
            } else {
                self.fail("Нет связи с iPhone");
            }
            return;
        }
        if cmd == Command::Audio {
            bridge.toggle_audio();
            self.audio = bridge.audio_enabled();
            self.info(if self.audio {
                "Подключаем звук iPhone…"
            } else {
                "Звук iPhone выключен"
            });
            return;
        }
        if cmd == Command::Measure {
            if !self.measuring {
                self.notice = None;
                bridge.measure();
                self.measuring = true;
            }
            return;
        }
        if self.pending.is_some() {
            return;
        }
        self.notice = None;
        if !bridge.connected() {
            self.fail("Нет связи с iPhone");
            return;
        }
        let seq = match cmd {
            Command::Measure
            | Command::Keyboard
            | Command::Language
            | Command::Audio
            | Command::Eco
            | Command::Timeout(_)
            | Command::FocusPause
            | Command::Follow
            | Command::Background => {
                unreachable!()
            }
            Command::Cut | Command::Copy | Command::Read => {
                let seq = sequence();
                if seq == 0 {
                    self.fail(BUSY);
                    return;
                }
                if cmd == Command::Cut {
                    bridge.cut()
                } else {
                    bridge.copy(cmd == Command::Copy);
                }
                seq
            }
            Command::Paste | Command::Push => {
                let text = match read(hwnd) {
                    Ok(text) => text,
                    Err(message) => {
                        self.fail(message);
                        return;
                    }
                };
                bridge.paste(text, cmd == Command::Paste);
                0
            }
        };
        self.pending = Some((cmd, seq));
    }
    pub fn tick(&mut self, hwnd: HWND, bridge: &Bridge) -> bool {
        if let Some(ok) = bridge.take_keyboard() {
            if std::mem::take(&mut self.attaching) && ok {
                self.keyboard.enabled = true;
                self.info(if self.prefs.follow {
                    "Язык вслед за Windows\nЕсли не совпадает, нажмите F6"
                } else {
                    "Ввод с ПК · Ctrl+K\nЯзык · Ctrl+Shift или Alt+Shift"
                });
            } else if !ok {
                self.keyboard.enabled = false;
                self.keyboard.reset();
                self.fail("Клавиатура недоступна");
            }
            return true;
        }
        let audio = bridge.audio_enabled();
        let changed = self.audio != audio;
        self.audio = audio;
        if let Some(text) = bridge.take_audio_status() {
            self.info(text);
            return true;
        }
        if let Some((cmd, seq)) = self.pending {
            if let Some(result) = bridge.take_clipboard() {
                self.pending = None;
                let outcome = match result {
                    Ok(Some(text))
                        if matches!(cmd, Command::Cut | Command::Copy | Command::Read) =>
                    {
                        write(hwnd, &text, seq).map(|_| "Текст в буфере Windows")
                    }
                    Ok(None) if cmd == Command::Paste => Ok("Вставка запрошена"),
                    Ok(None) if cmd == Command::Push => Ok("Текст в буфере iPhone"),
                    Err(e) => Err(e),
                    _ => Err("Неожиданный ответ iPhone"),
                };
                match outcome {
                    Ok(text) => {
                        self.notice =
                            Some((text.into(), true, Instant::now() + Duration::from_secs(4)))
                    }
                    Err(msg) => self.fail(msg),
                }
                return true;
            }
        }
        if self.measuring {
            if let Some(reading) = bridge.take_measurement() {
                self.measuring = false;
                let now = Instant::now();
                self.reading = Some((reading.clone(), now));
                if !self.menu && self.pending.is_none() {
                    self.notice = Some((reading, true, now + Duration::from_secs(6)));
                }
                return true;
            }
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, _, t)| *t <= Instant::now())
        {
            self.notice = None;
            return true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_selection_chords_leave_navigation_alone() {
        assert_eq!(
            Command::edit_key(VK_INSERT, true, false),
            Some(Command::Copy)
        );
        assert_eq!(
            Command::edit_key(VK_INSERT, false, true),
            Some(Command::Paste)
        );
        assert_eq!(
            Command::edit_key(VK_DELETE, false, true),
            Some(Command::Cut)
        );
        assert_eq!(Command::edit_key(VK_DELETE, true, true), None);
    }
    #[test]
    fn roundtrip_russian_and_surrogate_pair() {
        let src = "Привет 👋\nстрока 2";
        let buf = encode(src).unwrap();
        assert_eq!(decode(&buf).unwrap(), src);
        assert!(buf.windows(2).any(|p| p == [13, 10]));
        assert_eq!(decode(&[65, 0, 66]).unwrap(), "A");
    }
    #[test]
    fn reject_malformed_text_and_oversize_utf8() {
        assert_eq!(decode(&[0xD800, 0]), Err(BAD_TEXT));
        assert_eq!(decode(&[65]), Err(BAD_TEXT));
        assert_eq!(encode("a\0b"), Err(BAD_TEXT));
        assert_eq!(decode(&[0]), Err(EMPTY));
        let limit = "я".repeat(MAX_UTF8 / 2);
        assert!(encode(&limit).is_ok());
        assert_eq!(encode(&(limit + "!")), Err(TOO_LARGE));
        assert_eq!(decode(&vec![0x436; MAX_UTF8 + 1]), Err(TOO_LARGE));
        let linefeeds = "\n".repeat(MAX_UTF8);
        assert_eq!(
            decode(&encode(&linefeeds).unwrap()).unwrap().len(),
            MAX_UTF8
        );
    }
    #[test]
    fn reject_changed_or_unavailable_sequence() {
        assert!(unchanged(100, 100).is_ok());
        assert_eq!(unchanged(100, 101), Err(CHANGED));
        assert_eq!(unchanged(0, 0), Err(CHANGED));
    }
    #[test]
    fn mapped_keys() {
        assert_eq!(Command::from_key(VK_C, false), Some(Command::Copy));
        assert_eq!(Command::from_key(VK_V, true), Some(Command::Push));
        assert_eq!(Command::from_key(VK_C, true), Some(Command::Read));
        assert_eq!(Command::from_key(VK_V, false), Some(Command::Paste));
        assert_eq!(Command::from_key(VK_B, false), Some(Command::Measure));
        assert_eq!(Command::from_key(VK_B, true), None);
        assert_eq!(Command::from_key(VK_K, false), Some(Command::Keyboard));
        assert_eq!(Command::from_key(VK_M, false), Some(Command::Audio));
        assert_eq!(Command::from_key(VK_F2, false), None);
    }
}
