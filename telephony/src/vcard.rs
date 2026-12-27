//! Bounded PBAP vCard subset. Preserve the phone's order and wall-clock time.
use super::{CallEntry, Result};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_ROWS: usize = 1024;
const MAX_NUMBERS: usize = 32;
const TOO_LARGE: &str = "Слишком большой ответ PBAP";
const MALFORMED: &str = "Повреждённая карточка PBAP";

#[derive(Default)]
struct Card {
    name: String,
    structured: String,
    numbers: Vec<String>,
    direction: &'static str,
    when: String,
}

fn quoted(header: &str) -> bool {
    header.split(';').any(|p| {
        p.eq_ignore_ascii_case("ENCODING=QUOTED-PRINTABLE")
            || p.eq_ignore_ascii_case("QUOTED-PRINTABLE")
    })
}

fn decode_qp(raw: &str) -> String {
    let mut bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    while let Some(&head) = bytes.first() {
        if let [b'=', a, b, tail @ ..] = bytes {
            if let (Some(a), Some(b)) = ((*a as char).to_digit(16), (*b as char).to_digit(16)) {
                out.push((16 * a + b) as u8);
                bytes = tail;
                continue;
            }
        }
        out.push(head);
        bytes = &bytes[1..];
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn text(raw: &str, structured: bool) -> String {
    let mut parts = [const { String::new() }; 5];
    let mut index = 0;
    let mut chars = raw.chars();
    while let Some(c) = chars.next() {
        if structured && c == ';' {
            index += 1;
            if index >= parts.len() {
                break;
            }
            continue;
        }
        let c = match c {
            '\\' => match chars.next() {
                Some('n' | 'N') => ' ',
                Some(other) => other,
                None => '\\',
            },
            _ => c,
        };
        parts[index].push(if c.is_control() { ' ' } else { c });
    }
    // N is family;given;additional;prefix;suffix.
    let name = [3, 1, 2, 0, 4]
        .into_iter()
        .flat_map(|i| parts[i].split_whitespace())
        .collect::<Vec<_>>()
        .join(" ");
    name.chars().take(256).collect()
}

fn date(raw: &str) -> String {
    let bytes = raw.as_bytes();
    if bytes.len() < 13
        || !bytes[8].eq_ignore_ascii_case(&b'T')
        || !bytes[..8]
            .iter()
            .chain(&bytes[9..13])
            .all(u8::is_ascii_digit)
    {
        return String::new();
    }
    let pair = |i: usize| (bytes[i] - b'0') * 10 + bytes[i + 1] - b'0';
    let year = u16::from(pair(0)) * 100 + u16::from(pair(2));
    let days = match pair(4) {
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return String::new(),
    };
    if !(1..=days).contains(&pair(6)) || pair(9) > 23 || pair(11) > 59 {
        return String::new();
    }
    let zone = if raw.ends_with('Z') { " UTC" } else { "" };
    format!(
        "{}.{}.{} {}:{}{zone}",
        &raw[6..8],
        &raw[4..6],
        &raw[..4],
        &raw[9..11],
        &raw[11..13]
    )
}

impl Card {
    fn property(&mut self, header: &str, raw: &str) -> Result<()> {
        let key = header
            .split(';')
            .next()
            .unwrap_or("")
            .rsplit('.')
            .next()
            .unwrap_or("");
        if !["FN", "N", "TEL", "X-IRMC-CALL-DATETIME"]
            .iter()
            .any(|k| key.eq_ignore_ascii_case(k))
        {
            return Ok(());
        }
        if raw.len() > 8192 || header.len() > 1024 {
            return Err(TOO_LARGE.into());
        }
        let decoded;
        let value = if quoted(header) {
            decoded = decode_qp(raw);
            decoded.trim()
        } else {
            raw.trim()
        };
        let has = |needle: &str| {
            header
                .split([';', '=', ',', '"'])
                .any(|s| s.eq_ignore_ascii_case(needle))
        };
        match key.to_ascii_uppercase().as_str() {
            "FN" => self.name = text(value, false),
            "N" => self.structured = text(value, true),
            "TEL" => {
                let number = match value.get(..4) {
                    Some(prefix) if prefix.eq_ignore_ascii_case("tel:") => value[4..].trim(),
                    _ => value,
                };
                if number.is_empty()
                    || number.len() > 128
                    || number.chars().any(char::is_control)
                    || self.numbers.iter().any(|n| n == number)
                {
                    return Ok(());
                }
                if self.numbers.len() >= MAX_NUMBERS {
                    return Err(TOO_LARGE.into());
                }
                if has("PREF") {
                    self.numbers.insert(0, number.into());
                } else {
                    self.numbers.push(number.into());
                }
            }
            "X-IRMC-CALL-DATETIME" => {
                self.when = date(value);
                self.direction = if has("MISSED") {
                    "Пропущенный"
                } else if has("DIALED") || has("DIALLED") || has("OUTGOING") {
                    "Исходящий"
                } else if has("RECEIVED") || has("INCOMING") {
                    "Входящий"
                } else {
                    "Звонок"
                };
            }
            _ => (),
        }
        Ok(())
    }

    fn finish(mut self, favorites: bool, rows: &mut Vec<CallEntry>) -> Result<()> {
        let name = if self.name.is_empty() {
            self.structured
        } else {
            self.name
        };
        let direction = if favorites {
            "Избранное"
        } else if self.direction.is_empty() {
            "Звонок"
        } else {
            self.direction
        };
        if !favorites {
            self.numbers.truncate(1);
            if self.numbers.is_empty() && (!self.direction.is_empty() || !name.is_empty()) {
                self.numbers.push(String::new());
            }
        }
        for number in self.numbers {
            if rows.len() == MAX_ROWS {
                return Err(TOO_LARGE.into());
            }
            rows.push(CallEntry {
                name: name.clone(),
                number,
                when: self.when.clone(),
                direction: direction.into(),
            });
        }
        Ok(())
    }
}

pub(super) fn parse(bytes: &[u8], favorites: bool) -> Result<Vec<CallEntry>> {
    if bytes.len() > MAX_BYTES {
        return Err(TOO_LARGE.into());
    }
    let decoded = String::from_utf8_lossy(bytes);
    let mut lines = decoded.trim_start_matches('\u{feff}').lines().peekable();
    let mut rows = Vec::new();
    let mut card: Option<Card> = None;
    let mut logical = String::new();
    while let Some(line) = lines.next() {
        logical.clear();
        logical.push_str(line);
        let qp = line
            .split_once(':')
            .is_some_and(|(header, _)| quoted(header));
        while let Some(&next) = lines.peek() {
            let folded = next.strip_prefix([' ', '\t']);
            if qp && logical.ends_with('=') {
                logical.pop();
            } else if folded.is_none() {
                break;
            }
            logical.push_str(folded.unwrap_or(next));
            lines.next();
        }
        if logical.eq_ignore_ascii_case("BEGIN:VCARD") {
            if card.is_some() {
                return Err(MALFORMED.into());
            }
            card = Some(Card::default());
        } else if logical.eq_ignore_ascii_case("END:VCARD") {
            card.take().ok_or(MALFORMED)?.finish(favorites, &mut rows)?;
        } else if let (Some(c), Some((header, value))) = (&mut card, logical.split_once(':')) {
            c.property(header, value)?;
        }
    }
    if card.is_some() {
        return Err(MALFORMED.into());
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_calls_keep_order_and_withheld_numbers() {
        let input = concat!(
            "\u{feff}BEGIN:VCARD\r\nVERSION:3.0\r\nN:Old;Name;;;\r\n",
            "FN:Анна\\, Ма\r\n рия\r\nTEL;TYPE=CELL:+15550100\r\n",
            "X-IRMC-CALL-DATETIME;TYPE=MISSED:20240229T193015\r\nEND:VCARD\r\n",
            "BEGIN:VCARD\nVERSION:2.1\nN:Иванов;Иван;Иванович;;\n",
            "TEL;HOME:100\nTEL;PREF:200\nX-IRMC-CALL-DATETIME;DIALED:20230301T000300Z\nEND:VCARD\n",
            "BEGIN:VCARD\nTEL:\nX-IRMC-CALL-DATETIME;received:20230229T084512\nEND:VCARD"
        );
        let rows = parse(input.as_bytes(), false).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "Анна, Мария");
        assert_eq!(rows[0].direction, "Пропущенный");
        assert_eq!(rows[0].when, "29.02.2024 19:30");
        assert_eq!(rows[1].name, "Иван Иванович Иванов");
        assert_eq!(rows[1].number, "200");
        assert_eq!(rows[1].direction, "Исходящий");
        assert_eq!(rows[1].when, "01.03.2023 00:03 UTC");
        assert_eq!(rows[2].direction, "Входящий");
        assert!(rows[2].number.is_empty() && rows[2].when.is_empty());
    }

    #[test]
    fn favorites_decode_soft_breaks_and_expand_distinct_numbers() {
        let input = b"begin:vcard\nVERSION:2.1\nFN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=D0=90=\n=D0=BD=D1=8F\nitem1.TEL;CELL:tel:+1555\n\t0100\nTEL:+15550100\nTEL;HOME:5550101\nend:vcard";
        let rows = parse(input, true).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].number, "+15550100");
        assert_eq!(rows[1].number, "5550101");
        assert!(rows
            .iter()
            .all(|r| r.name == "Аня" && r.direction == "Избранное"));
    }

    #[test]
    fn rejects_excessive_or_truncated_cards() {
        assert!(parse(&vec![0; MAX_BYTES + 1], false).is_err());
        assert!(parse(b"BEGIN:VCARD\nTEL:123", false).is_err());
        let card = "BEGIN:VCARD\nTEL:123\nEND:VCARD\n";
        assert!(parse(card.repeat(MAX_ROWS + 1).as_bytes(), true).is_err());
        assert_eq!(
            parse(card.as_bytes(), false).unwrap()[0].direction,
            "Звонок"
        );
        assert!(parse(b"", true).unwrap().is_empty());
    }
}
