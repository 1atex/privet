//! UI-owned data. Bluetooth starts only on demand. History is kept in memory.
use ancs_wire::Update;
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant},
};
use telephony::{Phone, Snapshot};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    #[default]
    Mirror,
    Alerts,
    Calls,
    Messages,
}

impl Page {
    pub const ALL: [Self; 4] = [Self::Mirror, Self::Alerts, Self::Calls, Self::Messages];
    pub fn label(self) -> &'static str {
        match self {
            Self::Mirror => "Экран",
            Self::Alerts => "Уведомления",
            Self::Calls => "Звонки",
            Self::Messages => "Сообщения",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Do {
    Alerts,
    Banners,
    Refresh,
    Connect,
    Answer,
    End,
    RoutePc,
    RoutePhone,
    AudioInfo,
    Compose,
    Reply(usize),
    Details(usize),
    Bluetooth,
    Dial,
    Digit(char),
    Erase,
    Book(bool),
    CloseBook,
    ReleaseLine,
    Fallback,
    CallAction(ancs_wire::CallToken, ancs_wire::CallAction),
    Info,
    CloseDetails,
}

#[derive(Default, Debug, Clone)]
pub struct Item {
    pub title: String,
    pub source: String,
    pub body: String,
    pub uid: u32,
}

#[derive(Default)]
pub struct Hub {
    pub exchange: crate::clipboard::Exchange,
    pub mirror_status: String,
    pub stopped: bool,
    pub toasts: crate::toast::Toasts,
    pub page: Page,
    pub notes: VecDeque<Item>,
    pub receiver: Option<Receiver<Update>>,
    pub status: String,
    pub phone: Option<Phone>,
    pub data: Snapshot,
    last_poll: Option<Instant>,
    pub offset: f32,
    pub detail: Option<Item>,
    pub draft: Option<String>,
    pub dial: Option<String>,
    pub number: String,
    pub book: Option<bool>,
    pub book_rows: Vec<telephony::CallEntry>,
    pub book_error: String,
    pub loading: Option<Receiver<Result<Vec<telephony::CallEntry>, String>>>,
    pub release_line: bool,
    pub fallback: Option<ancs_wire::CallControl>,
    pub incoming: Option<ancs_wire::IncomingCall>,
    pub calls_only: bool,
    pub call_status: String,
    pub hint: Option<&'static str>,
    pub sending_until: Option<Instant>,
}
#[test]
fn readable_message_time_preserves_non_map_strings() {
    assert_eq!(message_time("20261227T162005"), "27.12.2026  16:20");
    assert_eq!(
        message_time("20261227T162005+0300"),
        "27.12.2026  16:20+0300"
    );
    assert_eq!(message_time("Вчера в 16:20"), "Вчера в 16:20");
}

fn message_time(value: &str) -> String {
    // Bluetooth MAP local time, yyyyMMddTHHmmss. Preserve any offset verbatim.
    let Some(stamp) = value.get(..15) else {
        return value.to_owned();
    };
    if stamp.bytes().enumerate().all(|(i, c)| {
        if i == 8 {
            c == b'T'
        } else {
            c.is_ascii_digit()
        }
    }) {
        format!(
            "{}.{}.{}  {}:{}{}",
            &stamp[6..8],
            &stamp[4..6],
            &stamp[0..4],
            &stamp[9..11],
            &stamp[11..13],
            &value[15..]
        )
    } else {
        value.to_owned()
    }
}
impl Hub {
    fn close_book(&mut self) {
        self.loading = None;
        self.book = None;
        self.book_rows.clear();
        self.book_error.clear();
        self.offset = 0.;
    }
    pub fn select(&mut self, page: Page) {
        self.close_book();
        if page != Page::Calls {
            self.number.clear();
        }
        self.page = page;
        self.offset = 0.;
        self.detail = None;
        self.hint = None;
        if matches!(page, Page::Calls | Page::Messages) && self.phone.is_none() {
            self.phone = Some(Phone::new());
            self.last_poll = None;
        }
    }
    pub fn scroll(&mut self, delta: f32, limit: f32) {
        self.offset = (self.offset + delta).clamp(0., limit);
    }
    fn clear_notes(&mut self) {
        self.toasts.reset();
        self.incoming = None;
        self.notes.clear();
        if self.page == Page::Alerts {
            self.offset = 0.;
            self.detail = None;
        }
    }
    fn update(&mut self, update: Update) {
        match update {
            Update::IncomingCall(ring) => {
                self.incoming = ring;
                self.call_status.clear();
            }
            Update::CallStatus(message) => self.call_status = message,
            Update::Clear => self.clear_notes(),
            Update::Status(s) => self.status = s,
            Update::Remove(id) => {
                self.notes.retain(|n| n.uid != id);
                if self.page == Page::Alerts && self.detail.as_ref().is_some_and(|n| n.uid == id) {
                    self.detail = None;
                }
            }
            Update::Upsert {
                uid,
                fresh,
                app,
                title,
                message,
            } => {
                if !self.calls_only {
                    if let Err(e) = self.toasts.notify(uid, &app, fresh) {
                        self.hint = Some(e);
                    }
                }
                let note = Item {
                    title,
                    source: app,
                    body: message,
                    uid,
                };
                if self.page == Page::Alerts && self.detail.as_ref().is_some_and(|n| n.uid == uid) {
                    self.detail = Some(note.clone());
                }
                if let Some(old) = self.notes.iter_mut().find(|n| n.uid == uid) {
                    *old = note;
                } else {
                    self.notes.push_front(note);
                    self.notes.truncate(128);
                }
            }
        }
    }
    pub fn poll(&mut self) -> bool {
        let mut dirty = false;
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Err(TryRecvError::Empty) => (),
                result => {
                    self.loading = None;
                    match result {
                        Ok(Ok(entries)) => self.book_rows = entries,
                        Ok(Err(err)) => self.book_error = err,
                        _ => self.book_error = "Загрузка прервана".into(),
                    }
                    dirty = true;
                }
            }
        }
        for _ in 0..64 {
            let Some(rx) = &self.receiver else {
                break;
            };
            match rx.try_recv() {
                Ok(update) => self.update(update),
                Err(TryRecvError::Disconnected) => {
                    self.receiver = None;
                    self.fallback = None;
                    self.calls_only = false;
                    self.clear_notes();
                    if self.status.is_empty() {
                        self.status = "Связь прервана".into();
                    }
                }
                Err(TryRecvError::Empty) => break,
            }
            dirty = true;
        }
        if let Some(phone) = &self.phone {
            if self
                .last_poll
                .is_none_or(|t| t.elapsed() >= Duration::from_millis(150))
            {
                let snapshot = phone.snapshot();
                if self.data != snapshot {
                    if self.calls_only && (snapshot.can_dial || snapshot.can_end) {
                        self.receiver = None;
                        self.fallback = None;
                        self.calls_only = false;
                        self.incoming = None;
                    }
                    self.data = snapshot;
                    if self.book.is_some() && !self.data.can_dial {
                        self.close_book();
                    }
                    dirty = true;
                }
                self.last_poll = Some(Instant::now());
            }
        }
        if self.sending_until.is_some_and(|t| Instant::now() > t) {
            self.sending_until = None;
            dirty = true;
        }
        dirty
    }
    pub fn status(&self) -> &str {
        match self.page {
            Page::Alerts if self.calls_only => {
                "Включены только звонки. Подключите все уведомления."
            }
            Page::Alerts if self.status.is_empty() => {
                "Подключите iPhone по Bluetooth и разрешите показ уведомлений на телефоне."
            }
            Page::Alerts => &self.status,
            Page::Calls if !self.data.calls.is_empty() => &self.data.calls,
            Page::Messages if !self.data.sms.is_empty() => &self.data.sms,
            _ => "Проверяем подключение Bluetooth…",
        }
    }
    pub fn item(&self, index: usize) -> Option<Item> {
        match self.page {
            Page::Calls => self.book_rows.get(index).map(|row| Item {
                title: if row.name.is_empty() {
                    row.number.clone()
                } else {
                    row.name.clone()
                },
                source: if row.when.is_empty() {
                    row.direction.clone()
                } else {
                    format!("{} · {}", row.direction, row.when)
                },
                body: if row.number.is_empty() {
                    "Номер скрыт".into()
                } else {
                    row.number.clone()
                },
                uid: 0,
            }),
            Page::Alerts => self.notes.get(index).cloned(),
            Page::Messages => self.data.messages.get(index).map(|msg| Item {
                title: if msg.sender.is_empty() {
                    msg.number.clone()
                } else {
                    msg.sender.clone()
                },
                source: message_time(&msg.date),
                body: msg.text.clone(),
                uid: 0,
            }),
            _ => None,
        }
    }
    pub fn len(&self) -> usize {
        match self.page {
            Page::Alerts => self.notes.len(),
            Page::Calls => self.book_rows.len(),
            Page::Messages => self.data.messages.len(),
            _ => 0,
        }
    }
    pub fn idle_line(&self) -> bool {
        self.page == Page::Calls
            && self.data.can_dial
            && !self.data.can_connect
            && !self.data.can_answer
            && !self.data.can_end
    }
    pub fn in_call(&self) -> bool {
        self.page == Page::Calls
            && !self.data.can_connect
            && (self.data.can_answer || self.data.can_end)
    }
    pub fn keypad(&self) -> bool {
        self.idle_line() && self.detail.is_none() && self.book.is_none()
    }
    pub fn action(&mut self, action: Do) {
        self.hint = None;
        match action {
            Do::Dial if self.data.can_dial => {
                self.dial = Some(if self.keypad() {
                    self.number.clone()
                } else {
                    String::new()
                })
            }
            Do::Digit(c) if self.keypad() => {
                if c == '+' && self.number.is_empty()
                    || c.is_ascii_digit() && self.number.trim_start_matches('+').len() < 15
                {
                    self.number.push(c);
                }
            }
            Do::Erase if self.keypad() => {
                self.number.pop();
            }
            Do::Book(favorites) if self.data.can_dial && self.loading.is_none() => {
                self.close_book();
                self.book = Some(favorites);
                self.loading = Some(telephony::phone_book(favorites));
            }
            Do::CloseBook => self.close_book(),
            Do::Details(i) if self.page == Page::Calls => {
                if self.data.can_dial {
                    if let Some(row) = self.book_rows.get(i) {
                        self.dial = crate::compose::dial_number(&row.number);
                        if self.dial.is_none() {
                            self.hint = Some("Этот номер нельзя набрать");
                        }
                    }
                }
            }
            Do::ReleaseLine if self.data.can_dial => self.release_line = true,
            Do::CallAction(token, action) if self.data.can_connect => {
                if self.incoming.as_ref().is_some_and(|c| c.token == token) {
                    self.incoming = None;
                    self.call_status = if self
                        .fallback
                        .as_ref()
                        .is_some_and(|c| c.perform(token, action))
                    {
                        "Запрос отправляется…"
                    } else {
                        "Вызов уже недоступен"
                    }
                    .into();
                }
            }
            Do::Banners => self.toasts.set_enabled(!self.toasts.enabled()),
            Do::Alerts | Do::Fallback => {
                self.clear_notes();
                self.call_status.clear();
                self.fallback = None;
                if self.receiver.take().is_none() || self.calls_only && action == Do::Alerts {
                    self.calls_only = action == Do::Fallback;
                    self.status = "Ищем iPhone по Bluetooth…".into();
                    let (rx, control) = ancs_wire::start_with_calls(self.calls_only);
                    self.receiver = Some(rx);
                    self.fallback = Some(control);
                } else {
                    self.calls_only = false;
                    self.status.clear();
                }
            }
            Do::Refresh => {
                if let Some(p) = &self.phone {
                    p.refresh();
                    self.last_poll = None;
                }
            }
            Do::Connect if self.data.can_connect => {
                if let Some(p) = &self.phone {
                    p.connect();
                }
            }
            Do::Answer if self.data.can_answer => {
                if let Some(p) = &self.phone {
                    p.answer();
                }
            }
            Do::End if self.data.can_end => {
                if let Some(p) = &self.phone {
                    p.end();
                }
            }
            Do::RoutePc if self.data.can_route_pc => {
                if let Some(p) = &self.phone {
                    p.route_pc();
                    self.last_poll = None;
                }
            }
            Do::RoutePhone if self.data.can_route_phone => {
                if let Some(p) = &self.phone {
                    p.route_phone();
                    self.last_poll = None;
                }
            }
            Do::AudioInfo => {
                self.detail = Some(Item {
                    title: "Звук звонка".into(),
                    body: self.route_status().into(),
                    ..Default::default()
                });
                self.offset = 0.;
            }
            Do::Compose if self.can_send() => self.draft = Some(String::new()),
            Do::Reply(i) if self.can_send() => {
                self.draft = self.data.messages.get(i).map(|m| m.number.clone());
            }
            Do::Details(i) => {
                self.detail = self.item(i);
                self.offset = 0.;
            }
            Do::Info => {
                self.detail = Some(Item {
                    title: self.page.label().into(),
                    body: self.status().into(),
                    ..Default::default()
                });
                self.offset = 0.;
            }
            Do::CloseDetails => {
                self.detail = None;
                self.offset = 0.;
            }
            _ => {}
        }
    }
    pub fn can_send(&self) -> bool {
        self.data.can_send && self.sending_until.is_none()
    }
    pub fn route_status(&self) -> &str {
        if self.data.can_connect && self.fallback.is_some() {
            return if self.call_status.is_empty() {
                &self.status
            } else {
                &self.call_status
            };
        }
        if self.data.audio.is_empty() {
            "Проверяем доступность звука…"
        } else {
            &self.data.audio
        }
    }
    pub fn send(&mut self, number: &str, text: &str) {
        if self.can_send() {
            if let Some(p) = &self.phone {
                p.send(number, text);
                self.sending_until = Some(Instant::now() + Duration::from_secs(3));
                self.last_poll = None;
            }
        } else {
            self.hint = Some("Связь прервана. Сообщение не отправлено.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn notifications_are_updated_and_removed() {
        let mut h = Hub::default();
        h.select(Page::Alerts);
        for id in [1, 2, 1] {
            h.update(Update::Upsert {
                uid: id,
                fresh: true,
                app: "test".into(),
                title: "test".into(),
                message: id.to_string(),
            });
        }
        assert_eq!(h.notes.len(), 2);
        h.action(Do::Details(0));
        assert_eq!(h.detail.as_ref().unwrap().uid, 2);
        h.update(Update::Remove(2));
        assert!(h.detail.is_none());
        h.update(Update::Clear);
        assert!(h.notes.is_empty());
    }
    #[test]
    fn offline_messages_have_no_send_action() {
        let mut h = Hub::default();
        h.action(Do::Compose);
        assert!(h.draft.is_none());
    }
}
