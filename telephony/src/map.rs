//! MAP Message Access Service. One short RFCOMM connection per interaction.
//! Never disconnect another MAP client or retry a PUT after an ambiguous error.
use super::*;
use quick_xml::{events::Event, Reader, XmlVersion};
use std::time::{Duration, Instant};
use windows::{
    Devices::Bluetooth::Rfcomm::{RfcommDeviceService, RfcommServiceId},
    Networking::Sockets::{SocketProtectionLevel, StreamSocket},
    Storage::Streams::{DataReader, DataWriter},
};

const MAS_TARGET: [u8; 16] = [
    0xbb, 0x58, 0x2b, 0x40, 0x42, 0x0c, 0x11, 0xdb, 0xb0, 0xde, 0x08, 0x00, 0x20, 0x0c, 0x9a, 0x66,
];
const BAD: &str = "Некорректный ответ MAP";
const LIMIT: usize = 512 * 1024;
const MAX_MESSAGES: usize = 20;

fn endpoint(key: &str) -> Result<HSTRING> {
    let mas = RfcommServiceId::FromShortId(0x1132).map_err(win)?;
    service(
        RfcommDeviceService::GetDeviceSelector(&mas).map_err(win)?,
        key,
        "MAP",
    )
}

macro_rules! complete {
    ($op:expr) => {{
        let job = $op.map_err(win)?;
        let deadline = Instant::now() + Duration::from_secs(8);
        while job.Status().map_err(win)?.0 == 0 {
            if Instant::now() >= deadline {
                let _ = job.Cancel();
                return Err("iPhone не ответил по Bluetooth".into());
            }
            thread::sleep(Duration::from_millis(8));
        }
        job.join().map_err(win)?
    }};
}

struct Link {
    _service: RfcommDeviceService,
    socket: StreamSocket,
    reader: DataReader,
    writer: DataWriter,
    connection: Vec<u8>,
    max_packet: usize,
}

impl Drop for Link {
    fn drop(&mut self) {
        let _ = self.socket.Close();
        let _ = self._service.Close();
    }
}

fn header(into: &mut Vec<u8>, kind: u8, payload: &[u8]) {
    into.push(kind);
    into.extend(((payload.len() + 3) as u16).to_be_bytes());
    into.extend(payload);
}
fn name(into: &mut Vec<u8>, folder: &str) {
    let value: Vec<u8> = folder
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_be_bytes)
        .collect();
    header(into, 1, &value);
}

fn parse_headers(mut bytes: &[u8]) -> Result<Vec<(u8, &[u8])>> {
    let mut out = Vec::new();
    while let Some(&id) = bytes.first() {
        let (prefix, len) = match id >> 6 {
            2 => (1, 2),
            3 => (1, 5),
            _ => (
                3,
                u16::from_be_bytes(bytes.get(1..3).ok_or(BAD)?.try_into().unwrap()) as usize,
            ),
        };
        let value = bytes.get(prefix..len).ok_or(BAD)?;
        out.push((id, value));
        bytes = &bytes[len..];
    }
    Ok(out)
}

impl Link {
    fn open(id: &HSTRING) -> Result<Self> {
        let service = complete!(RfcommDeviceService::FromIdAsync(id));
        let socket = StreamSocket::new().map_err(win)?;
        complete!(socket.ConnectWithProtectionLevelAsync(
            &service.ConnectionHostName().map_err(win)?,
            &service.ConnectionServiceName().map_err(win)?,
            SocketProtectionLevel::BluetoothEncryptionWithAuthentication
        ));
        let reader =
            DataReader::CreateDataReader(&socket.InputStream().map_err(win)?).map_err(win)?;
        let writer =
            DataWriter::CreateDataWriter(&socket.OutputStream().map_err(win)?).map_err(win)?;
        let mut link = Self {
            _service: service,
            socket,
            reader,
            writer,
            connection: vec![],
            max_packet: 65535,
        };
        let mut hello = vec![0x10, 0x00, 0xff, 0xff];
        header(&mut hello, 0x46, &MAS_TARGET);
        let reply = link.success(0x80, &hello)?;
        if reply.len() < 4 {
            return Err(BAD.into());
        }
        link.max_packet = u16::from_be_bytes([reply[2], reply[3]]) as usize;
        for (kind, value) in parse_headers(&reply[4..])? {
            if kind == 0xcb {
                link.connection = vec![0xcb];
                link.connection.extend(value);
            }
        }
        for folder in ["telecom", "msg"] {
            let mut path = vec![2, 0];
            path.extend(&link.connection);
            name(&mut path, folder);
            link.success(0x85, &path)?;
        }
        Ok(link)
    }

    fn read(&self, data: &mut [u8]) -> Result<()> {
        if !data.is_empty() {
            let count = data.len() as u32;
            if complete!(self.reader.LoadAsync(count)) != count {
                return Err(BAD.into());
            }
            self.reader.ReadBytes(data).map_err(win)?;
        }
        Ok(())
    }

    fn request(&self, op: u8, data: &[u8]) -> Result<(u8, Vec<u8>)> {
        let len = data.len() + 3;
        if len > self.max_packet {
            return Err("Пакет превышает лимит MAP телефона".into());
        }
        let mut packet = vec![op];
        packet.extend((len as u16).to_be_bytes());
        packet.extend(data);
        self.writer.WriteBytes(&packet).map_err(win)?;
        if complete!(self.writer.StoreAsync()) as usize != len {
            return Err("Соединение MAP прервано".into());
        }
        let mut h = [0; 3];
        self.read(&mut h)?;
        let size = u16::from_be_bytes([h[1], h[2]]).checked_sub(3).ok_or(BAD)?;
        let mut payload = vec![0; size as usize];
        self.read(&mut payload)?;
        match h[0] {
            0x90 | 0xa0 => Ok((h[0], payload)),
            0xc1 | 0xc3 => Err("iPhone отказал MAP. Проверьте доступ к уведомлениям".into()),
            0xd3 => Err("MAP занят или недоступен".into()),
            status => Err(format!("Ответ MAP 0x{status:02X}")),
        }
    }

    fn success(&self, op: u8, data: &[u8]) -> Result<Vec<u8>> {
        let (status, response) = self.request(op, data)?;
        if status != 0xa0 {
            return Err(BAD.into());
        }
        Ok(response)
    }

    fn inbox(&self) -> Result<(Vec<Message>, usize)> {
        inbox(&self.connection, |op, data| self.request(op, data))
    }

    fn push(&self, body: &[u8]) -> Result<()> {
        push(&self.connection, self.max_packet, body, |op, data| {
            self.request(op, data)
        })
    }
}

type Exchange<'a> = dyn FnMut(u8, &[u8]) -> Result<(u8, Vec<u8>)> + 'a;

fn get(
    connection: &[u8],
    request: &mut Exchange<'_>,
    kind: &[u8],
    item: &str,
    params: &[u8],
) -> Result<Vec<u8>> {
    let mut data = connection.to_vec();
    header(&mut data, 0x42, kind);
    name(&mut data, item);
    header(&mut data, 0x4c, params);
    let mut body = Vec::new();
    for _ in 0..64 {
        let (status, response) = request(0x83, &data)?;
        for (id, chunk) in parse_headers(&response)? {
            if matches!(id, 0x48 | 0x49) {
                if body.len() + chunk.len() > LIMIT {
                    return Err("Слишком большой ответ MAP".into());
                }
                body.extend(chunk);
            }
        }
        match status {
            0xa0 => return Ok(body),
            0x90 => data.truncate(connection.len()),
            _ => return Err(BAD.into()),
        }
    }
    Err("Превышено число пакетов MAP".into())
}

// Listing and body retrieval are both GET operations. Never set message status.
fn inbox(
    connection: &[u8],
    mut request: impl FnMut(u8, &[u8]) -> Result<(u8, Vec<u8>)>,
) -> Result<(Vec<Message>, usize)> {
    let xml = get(
        connection,
        &mut request,
        b"x-bt/MAP-msg-listing\0",
        "inbox",
        &[1, 2, 0, MAX_MESSAGES as u8, 0x13, 1, 255],
    )?;
    let entries = parse_listing(&xml)?;
    let mut messages = Vec::new();
    let mut previews = 0;
    let mut interrupted = false;
    for (handle, mut msg) in entries {
        let mut text = None;
        if !interrupted
            && !handle.is_empty()
            && handle.len() <= 16
            && handle.bytes().all(|c| c.is_ascii_hexdigit())
        {
            match get(
                connection,
                &mut request,
                b"x-bt/message\0",
                &handle,
                &[0x0a, 1, 0, 0x14, 1, 1],
            ) {
                Ok(bytes) => text = extract_body(&bytes),
                // A failed exchange can leave the connection mid-packet. Preserve
                // remaining previews instead of repeatedly using a broken link.
                Err(_) => interrupted = true,
            }
        }
        if let Some(text) = text {
            msg.text = text;
        } else {
            previews += 1;
        }
        messages.push(msg);
    }
    messages.sort_by(|a, b| b.date.cmp(&a.date));
    Ok((messages, previews))
}

fn push(
    connection: &[u8],
    max_packet: usize,
    mut body: &[u8],
    mut request: impl FnMut(u8, &[u8]) -> Result<(u8, Vec<u8>)>,
) -> Result<()> {
    let mut data = connection.to_vec();
    header(&mut data, 0x42, b"x-bt/message\0");
    name(&mut data, "outbox");
    header(&mut data, 0x4c, &[0x0b, 1, 0, 0x0c, 1, 0, 0x14, 1, 1]);
    while !body.is_empty() {
        // Packet header + Body/End-of-Body header take six bytes in total.
        let room = max_packet
            .min(65535)
            .checked_sub(data.len() + 6)
            .filter(|n| *n > 0)
            .ok_or("Недостаточный лимит пакета MAP")?;
        let len = body.len().min(room);
        let last = len == body.len();
        header(&mut data, if last { 0x49 } else { 0x48 }, &body[..len]);
        let (code, _) = request(if last { 0x82 } else { 0x02 }, &data)?;
        if code != if last { 0xa0 } else { 0x90 } {
            return Err(BAD.into());
        }
        body = &body[len..];
        data.truncate(connection.len());
    }
    Ok(())
}

fn parse_listing(xml: &[u8]) -> Result<Vec<(String, Message)>> {
    let mut reader = Reader::from_reader(xml);
    let mut entries = Vec::new();
    let mut root = false;
    let mut finished = false;
    loop {
        match reader.read_event().map_err(|_| BAD)? {
            Event::Eof => break,
            Event::Start(node) if node.name().as_ref() == "MAP-msg-listing" => {
                if root {
                    return Err(BAD.into());
                }
                root = true
            }
            Event::Empty(node) if node.name().as_ref() == "MAP-msg-listing" => {
                if root {
                    return Err(BAD.into());
                }
                root = true;
                finished = true;
            }
            Event::End(node) if node.name().as_ref() == "MAP-msg-listing" => finished = true,
            Event::Start(node) | Event::Empty(node) if node.name().as_ref() == "msg" => {
                if !root || finished {
                    return Err(BAD.into());
                }
                if entries.len() >= MAX_MESSAGES {
                    continue;
                }
                let mut m = Message::default();
                let mut handle = String::new();
                for attr in node.attributes() {
                    let attr = attr.map_err(|_| BAD)?;
                    let value = attr
                        .normalized_value(XmlVersion::Implicit1_0)
                        .map_err(|_| BAD)?
                        .into_owned();
                    match attr.key.as_ref() {
                        "handle" => handle = value,
                        "sender_name" => m.sender = value,
                        "sender_addressing" => m.number = value,
                        "subject" => m.text = value,
                        "datetime" => m.date = value,
                        _ => (),
                    }
                }
                entries.push((handle, m));
            }
            _ => (),
        }
    }
    if !root || !finished {
        return Err(BAD.into());
    }
    Ok(entries)
}

fn extract_body(body: &[u8]) -> Option<String> {
    let value = std::str::from_utf8(body).ok()?.replace("\r\n", "\n");
    let msg = value.split_once("\nBEGIN:MSG\n")?.1;
    let (msg, _) = msg.split_once("\nEND:MSG\n")?;
    Some(
        msg.split('\n')
            .map(|line| {
                if line.trim_start_matches('/').starts_with("END:MSG") {
                    line.strip_prefix('/').unwrap_or(line)
                } else {
                    line
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    )
}

fn outgoing(raw: &str, text: &str) -> Result<Vec<u8>> {
    let number: String = raw
        .chars()
        .filter(|ch| !matches!(ch, ' ' | '-' | '(' | ')'))
        .collect();
    let digits = number.strip_prefix('+').unwrap_or(&number);
    if !(3..=15).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err("Проверьте номер получателя".into());
    }
    if text.trim().is_empty() || text.len() > 4096 || text.contains('\0') {
        return Err("Проверьте текст сообщения".into());
    }
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    // Bluetooth MAP §3.1.3: escape before measuring the framed UTF-8 byte length.
    let mut body = String::from("BEGIN:MSG\r\n");
    for line in text.split('\n') {
        if line.trim_start_matches('/').starts_with("END:MSG") {
            body.push('/');
        }
        body.push_str(line);
        body.push_str("\r\n");
    }
    body.push_str("END:MSG\r\n");
    Ok(format!("BEGIN:BMSG\r\nVERSION:1.0\r\nSTATUS:READ\r\nTYPE:SMS_GSM\r\nFOLDER:telecom/msg/outbox\r\nBEGIN:BENV\r\nBEGIN:VCARD\r\nVERSION:2.1\r\nN:\r\nTEL:{number}\r\nEND:VCARD\r\nBEGIN:BBODY\r\nCHARSET:UTF-8\r\nLENGTH:{}\r\n{body}END:BBODY\r\nEND:BENV\r\nEND:BMSG\r\n",body.len()).into_bytes())
}

pub(super) fn monitor(state: Shared, rx: mpsc::Receiver<Mail>, busy: Arc<AtomicBool>) {
    let mut selected = None;
    let status = phone_key()
        .and_then(|key| endpoint(&key))
        .map(|_| "MAP найден · Нажмите «Обновить»".to_owned())
        .unwrap_or_else(|e| e);
    {
        let mut s = state.lock().unwrap();
        if !busy.load(Ordering::Acquire) {
            s.sms = status;
        }
    }
    while let Ok(action) = rx.recv() {
        if matches!(action, Mail::Refresh) {
            selected = None;
            state.lock().unwrap().messages.clear();
        }
        let result = (|| -> Result<String> {
            let key = phone_key()?;
            let id = endpoint(&key)?;
            match action {
                Mail::Refresh => {
                    let link = Link::open(&id)?;
                    let (messages, previews) = link.inbox()?;
                    selected = Some(key);
                    let count = messages.len();
                    state.lock().unwrap().messages = messages;
                    if previews > 0 {
                        Ok(format!("Входящих {count} · Только превью {previews}"))
                    } else {
                        Ok(format!("Входящих {count}"))
                    }
                }
                Mail::Send(number, text) => {
                    if selected.as_ref() != Some(&key) {
                        selected = None;
                        return Err("Устройство сменилось. Обновите список".into());
                    }
                    let body = outgoing(&number, &text)?;
                    Link::open(&id)?
                        .push(&body)
                        .map_err(|e| format!("{e}. Проверьте отправку на iPhone"))?;
                    Ok("iPhone принял сообщение к отправке".into())
                }
            }
        })();
        let mut s = state.lock().unwrap();
        s.can_send = selected.is_some();
        s.sms = result.unwrap_or_else(|e| e);
        busy.store(false, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Uses a real paired device. Folder metadata only, no message content or call actions."]
    fn paired_services() -> Result<()> {
        let key = phone_key()?;
        let active = find(
            BluetoothDevice::GetDeviceSelectorFromConnectionStatus(
                BluetoothConnectionStatus::Connected,
            )
            .map_err(win)?,
        )?;
        let mut matched = false;
        for info in active {
            let dev = BluetoothDevice::FromIdAsync(&info.Id().map_err(win)?)
                .map_err(win)?
                .join()
                .map_err(win)?;
            if format!("{:012x}", dev.BluetoothAddress().map_err(win)?) == key {
                matched = true;
            }
        }
        if !matched {
            return Err("Saved phone not connected via classic Bluetooth".into());
        }
        println!("Cached address matches connected phone");
        let selector=windows::ApplicationModel::Calls::PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(windows::ApplicationModel::Calls::PhoneLineTransport::Bluetooth).map_err(win)?;
        service(selector, &key, "HFP")?;
        let id = endpoint(&key)?;
        println!("Both services matched");
        let link = Link::open(&id)?;
        println!("MAP connected, telecom/msg path selected");
        // A MaxListCount of zero instructs the server to return metadata only.
        let metadata = get(
            &link.connection,
            &mut |op, body| link.request(op, body),
            b"x-bt/MAP-msg-listing\0",
            "inbox",
            &[1, 2, 0, 0],
        )?;
        if !metadata.is_empty() {
            return Err("Provider returned unexpected data".into());
        }
        println!("Inbox metadata query accepted");
        link.success(0x81, &link.connection)?;
        Ok(())
    }

    #[test]
    fn obex_headers_checked() {
        let mut data = vec![0xcb, 0, 0, 0, 2];
        name(&mut data, "A");
        let parsed = parse_headers(&data).unwrap();
        assert_eq!(parsed[0], (0xcb, [0, 0, 0, 2].as_slice()));
        assert_eq!(parsed[1], (1, [0, 65, 0, 0].as_slice()));
        for invalid in [
            &[0xcb, 0, 0][..],
            &[0x42, 0, 2],
            &[1, 255, 255],
            &[0x80],
            &[0x48],
        ] {
            assert!(parse_headers(invalid).is_err());
        }
    }
    #[test]
    fn xml_entities_and_utf8() {
        let data = r#"<MAP-msg-listing version="1.0"><msg sender_name="A &amp; B" sender_addressing="+1234" handle="0001" subject="Привет" /></MAP-msg-listing>"#;
        let listing = parse_listing(data.as_bytes()).unwrap();
        assert_eq!(listing[0].0, "0001");
        assert_eq!(listing[0].1.sender, "A & B");
        assert_eq!(listing[0].1.text, "Привет");
        assert!(parse_listing(b"<other/>").is_err());
    }
    #[test]
    fn bmessage_body_length_counts_octets() {
        let msg = outgoing("+12 (345) 67", "Привет\nТест").unwrap();
        let encoded = String::from_utf8(msg.clone()).unwrap();
        assert!(encoded.contains("TEL:+1234567\r\n"));
        let (body_len, body) = encoded
            .split_once("LENGTH:")
            .unwrap()
            .1
            .split_once("\r\n")
            .unwrap();
        assert_eq!(
            body_len.parse::<usize>().unwrap(),
            body.split_once("END:BBODY").unwrap().0.len()
        );
        assert_eq!(extract_body(&msg).unwrap(), "Привет\nТест");
        assert!(outgoing("+1234\nTEL:1234", "Hi").is_err());
        assert!(encoded.contains("LENGTH:44\r\n"));
        assert!(encoded.contains("CHARSET:UTF-8\r\n"));
        assert!(!encoded.contains("ENCODING:"));
    }

    #[test]
    fn slash_stuffing_and_line_breaks_round_trip() {
        let body = outgoing("12345", "END:MSG\ra\n/END:MSG\r\n//END:MSG\n🙂\n").unwrap();
        let packet = std::str::from_utf8(&body).unwrap();
        assert!(packet.contains("BEGIN:MSG\r\n/END:MSG\r\na\r\n//END:MSG\r\n///END:MSG\r\n"));
        assert_eq!(
            extract_body(&body).unwrap(),
            "END:MSG\na\n/END:MSG\n//END:MSG\n🙂\n"
        );
        let (size, framed) = packet
            .split_once("LENGTH:")
            .unwrap()
            .1
            .split_once("\r\n")
            .unwrap();
        assert_eq!(
            size.parse::<usize>().unwrap(),
            framed.split_once("END:BBODY").unwrap().0.len()
        );
    }

    #[test]
    fn reject_ambiguous_destinations_and_empty_text() {
        for value in [
            "112;911",
            "+123,456",
            "123\rTEL:456",
            "123\0",
            "123\n",
            "++123",
            "+1234567890123456",
            "12",
            "foo",
            "１２３４",
        ] {
            assert!(outgoing(value, "Hi").is_err());
        }
        for bad in ["", "  ", "\n\r", "ok\0bad", &"а".repeat(2049)] {
            assert!(outgoing("123", bad).is_err());
        }
    }

    #[test]
    fn read_inbox_uses_only_get_no_status_writes() {
        let connection = [0xcb, 0, 0, 0, 11];
        let mut requests = 0;
        let xml=br#"<MAP-msg-listing><msg handle="00000000000000AE" subject="preview"/></MAP-msg-listing>"#;
        let (messages, previews) = inbox(&connection, |op, data| {
            assert_eq!(op, 0x83);
            assert!(data.starts_with(&connection));
            let headers = parse_headers(data)?;
            let mut response = Vec::new();
            requests += 1;
            match requests {
                1 => {
                    assert_eq!(headers[1].1, b"x-bt/MAP-msg-listing\0");
                    assert_eq!(headers[2].1, b"\0i\0n\0b\0o\0x\0\0");
                    header(&mut response, 0x48, &xml[..24]);
                    return Ok((0x90, response));
                }
                2 => {
                    assert_eq!(data, connection);
                    header(&mut response, 0x49, &xml[24..]);
                }
                3 => {
                    assert_eq!(headers[1].1, b"x-bt/message\0");
                    assert_eq!(headers[3].1, [0x0a, 1, 0, 0x14, 1, 1]);
                    header(&mut response, 0x49, &outgoing("+123456", "Текст 📨")?);
                }
                _ => panic!("Unexpected extra MAP operation"),
            }
            Ok((0xa0, response))
        })
        .unwrap();
        assert_eq!(requests, 3);
        assert_eq!(previews, 0);
        assert_eq!(messages[0].text, "Текст 📨");
    }

    #[test]
    fn server_errors_surface_and_abort_body_fetch() {
        for xml in [
            "<MAP-msg-listing>",
            "<msg/><MAP-msg-listing/>",
            "<MAP-msg-listing/><msg/>",
        ] {
            assert!(parse_listing(xml.as_bytes()).is_err());
        }
        let mut requests = 0;
        let (messages,previews)=inbox(&[],|_,_|{
            requests+=1;
            if requests>1 {return Err("Timeout".into())}
            let mut response=vec![];
            header(&mut response,0x49,br#"<MAP-msg-listing><msg handle="AA" subject="short"/><msg handle="BB"/></MAP-msg-listing>"#);
            Ok((0xa0,response))
        }).unwrap();
        assert_eq!(requests, 2);
        assert_eq!(previews, 2);
        assert_eq!(messages[0].text, "short");
        assert!(inbox(&[], |_, _| Err("no access".into())).is_err());
    }

    #[test]
    fn bounded_outbox_put_no_duplicate_on_failure() {
        let connection = [0xcb, 0, 0, 0, 9];
        let body = outgoing("+123456", &"Кириллица".repeat(35)).unwrap();
        let mut reconstructed = Vec::new();
        let mut final_count = 0;
        push(&connection, 255, &body, |op, data| {
            assert!(data.len() + 3 <= 255);
            assert!(data.starts_with(&connection));
            let headers = parse_headers(data)?;
            if reconstructed.is_empty() {
                assert_eq!(headers[1].1, b"x-bt/message\0");
                assert_eq!(headers[2].1, b"\0o\0u\0t\0b\0o\0x\0\0");
                assert_eq!(headers[3].1, [0x0b, 1, 0, 0x0c, 1, 0, 0x14, 1, 1]);
            } else {
                assert_eq!(headers.len(), 2);
            }
            let (id, chunk) = headers.last().unwrap();
            reconstructed.extend_from_slice(chunk);
            if op == 0x82 {
                assert_eq!(*id, 0x49);
                final_count += 1;
                Ok((0xa0, vec![]))
            } else {
                assert_eq!(op, 0x02);
                assert_eq!(*id, 0x48);
                Ok((0x90, vec![]))
            }
        })
        .unwrap();
        assert_eq!(final_count, 1);
        assert_eq!(body, reconstructed);
        let mut attempts = 0;
        let failed = push(&connection, 65535, &body, |_, _| {
            attempts += 1;
            Err("Timeout".into())
        });
        assert!(failed.is_err());
        assert_eq!(attempts, 1);
    }

    #[test]
    fn one_user_action_at_a_time() {
        let (mail, rx) = mpsc::channel();
        let phone = Phone {
            calls: mpsc::channel().0,
            state: Arc::new(Mutex::new(Snapshot {
                can_send: true,
                ..Default::default()
            })),
            mail,
            mail_busy: Arc::default(),
        };
        phone.send("123", "test");
        phone.send("123", "test");
        phone.refresh();
        assert!(matches!(rx.try_recv(), Ok(Mail::Send(..))));
        assert!(rx.try_recv().is_err());
        assert!(!phone.snapshot().can_send);
        phone.mail_busy.store(false, Ordering::Release);
        phone.refresh();
        phone.refresh();
        phone.send("123", "test");
        assert!(matches!(rx.try_recv(), Ok(Mail::Refresh)));
        assert!(rx.try_recv().is_err());
    }
}
