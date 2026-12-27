//! Explicit text transfers only. Never subscribe to background clipboard changes.
use crate::control::Controls;
use idevice::{IdeviceSocket, core_device::*, rsd::RsdHandshake, tcp::handle::AdapterHandle};
use tokio::time::{Duration, sleep};

pub type ClipboardResult = Result<Option<String>, &'static str>;
type Board = PasteboardServiceClient<IdeviceSocket>;
const LIMIT: usize = 256 * 1024;
const EMPTY: &str = "В буфере iPhone нет текста";
const FAILED: &str = "Буфер iPhone недоступен";
const CHANGED: &str = "Буфер изменился · повторите";
const TYPES: [&str; 6] = [
    "public.utf8-plain-text",
    "public.plain-text",
    "public.text",
    "public.url",
    "public.utf16-plain-text",
    "public.utf16-external-plain-text",
];

#[derive(PartialEq)]
pub enum Transfer {
    Send { text: String, insert: bool },
    Receive { selection: bool },
    Cut,
}
impl std::fmt::Debug for Transfer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Send { .. } => "Send",
            Self::Receive { .. } => "Receive",
            Self::Cut => "Cut",
        })
    }
}
fn validate(text: &str) -> Result<(), &'static str> {
    if text.is_empty() || text.contains('\0') {
        Err("Нужен обычный текст")
    } else if text.len() > LIMIT {
        Err("Текст больше 256 КБ")
    } else {
        Ok(())
    }
}
fn decode(uti: &str, bytes: &[u8]) -> Result<String, &'static str> {
    if bytes.len() > LIMIT * 2 + 2 {
        return Err("Текст больше 256 КБ");
    }
    let value = if uti.contains("utf16") {
        if !bytes.len().is_multiple_of(2) {
            return Err(EMPTY);
        }
        let big = bytes.starts_with(&[0xfe, 0xff]);
        let units: Vec<_> = bytes
            .chunks_exact(2)
            .map(|p| {
                if big {
                    u16::from_be_bytes([p[0], p[1]])
                } else {
                    u16::from_le_bytes([p[0], p[1]])
                }
            })
            .collect();
        String::from_utf16(&units).map_err(|_| EMPTY)?
    } else {
        String::from_utf8(bytes.to_vec()).map_err(|_| EMPTY)?
    };
    let value = value.trim_start_matches('\u{feff}').trim_end_matches('\0');
    validate(value)?;
    Ok(value.to_owned())
}
async fn count(board: &mut Board) -> Result<i64, &'static str> {
    board
        .get_with_policy(GENERAL_PASTEBOARD, DataInclusionPolicy::AllPromised)
        .await
        .map_err(|_| FAILED)?
        .change_count
        .ok_or(FAILED)
}
async fn read(board: &mut Board, expected: Option<i64>) -> Result<String, &'static str> {
    let snapshot = board
        .get_with_policy(GENERAL_PASTEBOARD, DataInclusionPolicy::PromiseSecondary)
        .await
        .map_err(|_| FAILED)?;
    if expected.is_some() && snapshot.change_count != expected {
        return Err(CHANGED);
    }
    // Prefer already available data. Rich text from Notes can stall the remote
    // service when it is asked to materialize every representation.
    for item in &snapshot.items {
        for uti in TYPES {
            if let Some(entry) = item.data.iter().find(|e| e.uti == uti)
                && let PasteboardPayload::Inline(data) = &entry.payload
            {
                return decode(uti, data);
            }
        }
        for uti in TYPES {
            if let Some(entry) = item.data.iter().find(|e| e.uti == uti)
                && let PasteboardPayload::Promised { size } = entry.payload
            {
                if size.is_some_and(|s| s > (LIMIT * 2 + 2) as i64) {
                    return Err("Текст больше 256 КБ");
                }
                let data = board
                    .resolve(GENERAL_PASTEBOARD, item.index as i64, uti)
                    .await
                    .map_err(|_| FAILED)?
                    .ok_or(EMPTY)?;
                if Some(count(board).await?) != snapshot.change_count {
                    return Err(CHANGED);
                }
                return decode(uti, &data);
            }
        }
    }
    Err(EMPTY)
}
pub(crate) async fn execute(
    transfer: Transfer,
    controls: &mut Controls,
    ad: &mut AdapterHandle,
    rsd: &mut RsdHandshake,
) -> ClipboardResult {
    let mut board: Board = rsd.connect(ad).await.map_err(|_| FAILED)?;
    match transfer {
        Transfer::Send { text, insert } => {
            validate(&text)?;
            board
                .set_text(&text, GENERAL_PASTEBOARD)
                .await
                .map_err(|_| FAILED)?;
            // SET_REPLY alone doesn't guarantee that the requested text is active.
            if read(&mut board, None).await?.replace("\r\n", "\n") != text.replace("\r\n", "\n") {
                return Err(CHANGED);
            }
            if insert {
                controls
                    .shortcut(0x19)
                    .await
                    .map_err(|_| "Текст на iPhone · вставьте вручную")?;
            }
            Ok(None)
        }
        Transfer::Receive { selection: false } => read(&mut board, None).await.map(Some),
        Transfer::Receive { selection: true } | Transfer::Cut => {
            let cut = matches!(transfer, Transfer::Cut);
            let old = count(&mut board).await?;
            controls
                .shortcut(if cut { 0x1b } else { 0x06 })
                .await
                .map_err(|_| {
                    if cut {
                        "Не удалось вырезать"
                    } else {
                        "Не удалось скопировать"
                    }
                })?;
            for _ in 0..15 {
                sleep(Duration::from_millis(90)).await;
                let new = count(&mut board).await?;
                if old != new {
                    return read(&mut board, Some(new)).await.map(Some);
                }
            }
            Err("Нет выделения · Ctrl+Shift+C для буфера")
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unicode_roundtrip() {
        let text = "Ёж 🦔\nМосква";
        for big in [true, false] {
            let bytes = std::iter::once(0xfeff)
                .chain(text.encode_utf16())
                .flat_map(|u| {
                    if big {
                        u.to_be_bytes()
                    } else {
                        u.to_le_bytes()
                    }
                })
                .collect::<Vec<_>>();
            assert_eq!(decode(TYPES[4], &bytes).unwrap(), text);
        }
        assert_eq!(decode(TYPES[0], text.as_bytes()).unwrap(), text);
        assert!(decode(TYPES[4], &[0x01]).is_err());
    }
    #[test]
    fn bounded_and_not_logged() {
        assert!(validate("abc\0def").is_err());
        assert!(validate(&"a".repeat(LIMIT + 1)).is_err());
        assert_eq!(
            format!(
                "{:?}",
                Transfer::Send {
                    text: "secret".into(),
                    insert: true
                }
            ),
            "Send"
        );
    }
}
