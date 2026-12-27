//! ANCS wire codec for a single outstanding Control Point command.
#![forbid(unsafe_code)]

#[cfg(windows)]
mod client;
#[cfg(windows)]
pub use client::{start, start_with_calls, CallControl, Update};

/// Opaque, one-use handle for one version of an incoming call in one session.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CallToken(u64);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CallAction {
    Positive,
    Negative,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct IncomingCall {
    pub token: CallToken,
    /// None means iOS did not offer this action. Use the supplied label verbatim.
    pub positive: Option<String>,
    pub negative: Option<String>,
}

const POSITIVE: u8 = 1 << 3;
const NEGATIVE: u8 = 1 << 4;
const LABEL_ATTRS: &[(u8, usize)] = &[(6, 256), (7, 256)];

const APP_LIMIT: usize = 512;
const TITLE_LIMIT: usize = 256;
const MESSAGE_LIMIT: usize = 4096;
const NAME_LIMIT: usize = 512;
const NOTIFICATION_ATTRS: &[(u8, usize)] = &[(0, APP_LIMIT), (1, TITLE_LIMIT), (3, MESSAGE_LIMIT)];
const APP_ATTRS: &[(u8, usize)] = &[(0, NAME_LIMIT)];

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSize,
    UnknownEvent(u8),
    InvalidAppId,
    UnexpectedHeader,
    UnexpectedAttribute,
    TooLong,
    InvalidUtf8,
    TrailingBytes,
    Closed,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Event {
    Added,
    Modified,
    Removed,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Notification {
    pub event: Event,
    pub flags: u8,
    pub category: u8,
    pub category_count: u8,
    pub uid: u32,
}

impl TryFrom<&[u8]> for Notification {
    type Error = Error;

    fn try_from(bytes: &[u8]) -> Result<Self, Error> {
        let &[event, flags, category, category_count, a, b, c, d] = bytes else {
            return Err(Error::InvalidSize);
        };
        let event = match event {
            0 => Event::Added,
            1 => Event::Modified,
            2 => Event::Removed,
            other => return Err(Error::UnknownEvent(other)),
        };
        Ok(Self {
            event,
            flags,
            category,
            category_count,
            uid: u32::from_le_bytes([a, b, c, d]),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Notification {
        uid: u32,
        app_id: String,
        title: String,
        message: String,
    },
    Application {
        app_id: String,
        display_name: String,
    },
    ActionLabels {
        positive: String,
        negative: String,
    },
}

/// One Control Point payload and its bounded Data Source reassembler.
pub struct Request {
    command: Vec<u8>,
    prefix_len: usize,
    attrs: &'static [(u8, usize)],
    limit: usize,
    bytes: Vec<u8>,
    closed: bool,
}

impl Request {
    pub fn notification(uid: u32) -> Self {
        let mut command = vec![0];
        command.extend(uid.to_le_bytes());
        Self::new(command, NOTIFICATION_ATTRS)
    }

    // Attribute IDs 6 and 7 take no max-length parameter. No app ID, title,
    // message, date or caller identity is requested by this command.
    #[cfg(any(windows, test))]
    fn call_labels(uid: u32, flags: u8) -> Option<Self> {
        let attrs = match flags & (POSITIVE | NEGATIVE) {
            POSITIVE => &LABEL_ATTRS[..1],
            NEGATIVE => &LABEL_ATTRS[1..],
            0 => return None,
            _ => LABEL_ATTRS,
        };
        let mut command = vec![0];
        command.extend(uid.to_le_bytes());
        Some(Self::new(command, attrs))
    }

    /// Fetch DisplayName separately. Command 0 only returns the app identifier.
    pub fn application(app_id: &str) -> Result<Self, Error> {
        if app_id.is_empty() || app_id.len() > APP_LIMIT || app_id.contains('\0') {
            return Err(Error::InvalidAppId);
        }
        let mut command = vec![1];
        command.extend(app_id.as_bytes());
        command.push(0);
        Ok(Self::new(command, APP_ATTRS))
    }

    fn new(mut command: Vec<u8>, attrs: &'static [(u8, usize)]) -> Self {
        let prefix_len = command.len();
        let mut limit = prefix_len;
        for &(id, max) in attrs {
            command.push(id);
            if command[0] == 0 && matches!(id, 1..=3) {
                command.extend((max as u16).to_le_bytes());
            }
            limit += 3 + max;
        }
        Self {
            command,
            prefix_len,
            attrs,
            limit,
            bytes: Vec::new(),
            closed: false,
        }
    }

    pub fn command(&self) -> &[u8] {
        &self.command
    }

    /// None means more bytes are required. On success or error discard this request.
    pub fn push(&mut self, part: &[u8]) -> Result<Option<Reply>, Error> {
        if self.closed {
            return Err(Error::Closed);
        }
        self.closed = true;
        if part.len() > self.limit - self.bytes.len() {
            return Err(Error::TooLong);
        }
        self.bytes.extend_from_slice(part);
        let result = self.parse();
        if matches!(result, Ok(None)) {
            self.closed = false;
        }
        result
    }

    fn parse(&self) -> Result<Option<Reply>, Error> {
        let n = self.bytes.len().min(self.prefix_len);
        if self.bytes[..n] != self.command[..n] {
            return Err(Error::UnexpectedHeader);
        }
        let Some(mut tail) = self.bytes.get(self.prefix_len..) else {
            return Ok(None);
        };
        let mut fields = [""; 3];
        for (slot, &(id, max)) in fields.iter_mut().zip(self.attrs) {
            if tail.first().is_some_and(|&actual| actual != id) {
                return Err(Error::UnexpectedAttribute);
            }
            if tail.len() < 3 {
                return Ok(None);
            }
            let size = u16::from_le_bytes([tail[1], tail[2]]) as usize;
            if size > max {
                return Err(Error::TooLong);
            }
            tail = &tail[3..];
            if tail.len() < size {
                return Ok(None);
            }
            *slot = std::str::from_utf8(&tail[..size]).map_err(|_| Error::InvalidUtf8)?;
            tail = &tail[size..];
        }
        if !tail.is_empty() {
            return Err(Error::TrailingBytes);
        }
        let reply = if self.attrs[0].0 >= 6 {
            let (mut positive, mut negative) = (String::new(), String::new());
            for (&(id, _), value) in self.attrs.iter().zip(fields) {
                match id {
                    6 => positive = value.into(),
                    7 => negative = value.into(),
                    _ => return Err(Error::UnexpectedAttribute),
                }
            }
            Reply::ActionLabels { positive, negative }
        } else if self.command[0] == 0 {
            let [_, a, b, c, d, ..] = self.command[..] else {
                return Err(Error::InvalidSize);
            };
            if fields[0].contains('\0') {
                return Err(Error::InvalidAppId);
            }
            Reply::Notification {
                uid: u32::from_le_bytes([a, b, c, d]),
                app_id: fields[0].into(),
                title: fields[1].into(),
                message: fields[2].into(),
            }
        } else {
            let app_id = std::str::from_utf8(&self.command[1..self.prefix_len - 1])
                .map_err(|_| Error::InvalidUtf8)?;
            Reply::Application {
                app_id: app_id.into(),
                display_name: fields[0].into(),
            }
        };
        Ok(Some(reply))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_requests_advertised_labels_and_handles_fragments() {
        let uid = 0x12345678;
        assert!(Request::call_labels(uid, 3).is_none());
        for flags in [POSITIVE, NEGATIVE, POSITIVE | NEGATIVE] {
            let mut command = vec![0, 0x78, 0x56, 0x34, 0x12];
            let mut response = command.clone();
            for (id, label, bit) in [(6, "Принять", POSITIVE), (7, "Отбой", NEGATIVE)] {
                if flags & bit != 0 {
                    command.push(id);
                    response.extend([id, label.len() as u8, 0]);
                    response.extend(label.as_bytes());
                }
            }
            for n in 0..response.len() {
                let mut req = Request::call_labels(uid, flags).unwrap();
                assert_eq!(req.command(), command);
                assert_eq!(req.push(&response[..n]), Ok(None));
                assert_eq!(
                    req.push(&response[n..]),
                    Ok(Some(Reply::ActionLabels {
                        positive: if flags & POSITIVE != 0 {
                            "Принять"
                        } else {
                            ""
                        }
                        .into(),
                        negative: if flags & NEGATIVE != 0 {
                            "Отбой"
                        } else {
                            ""
                        }
                        .into(),
                    }))
                );
            }
        }
    }
}
