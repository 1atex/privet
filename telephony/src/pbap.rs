//! Explicit, read-only PBAP pulls. Never seize a busy Bluetooth profile.
use super::*;

use std::time::{Duration, Instant};
use windows::{
    Devices::Bluetooth::Rfcomm::{RfcommDeviceService, RfcommServiceId},
    Networking::Sockets::{SocketProtectionLevel, StreamSocket},
    Storage::Streams::{DataReader, DataWriter},
};

const PBAP_TARGET: [u8; 16] = [
    0x79, 0x61, 0x35, 0xf0, 0xf0, 0xc5, 0x11, 0xd8, 0x09, 0x66, 0x08, 0x00, 0x20, 0x0c, 0x9a, 0x66,
];
const BAD: &str = "Некорректный ответ PBAP";
const LIMIT: usize = 512 * 1024;
const COUNT: u16 = 100;

fn endpoint(key: &str) -> Result<HSTRING> {
    let pse = RfcommServiceId::FromShortId(0x112f).map_err(win)?;
    service(
        RfcommDeviceService::GetDeviceSelector(&pse).map_err(win)?,
        key,
        "PBAP",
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
        header(&mut hello, 0x46, &PBAP_TARGET);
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
        if link.max_packet < 255 {
            return Err(BAD.into());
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
            return Err("Пакет превышает лимит PBAP телефона".into());
        }
        let mut packet = vec![op];
        packet.extend((len as u16).to_be_bytes());
        packet.extend(data);
        self.writer.WriteBytes(&packet).map_err(win)?;
        if complete!(self.writer.StoreAsync()) as usize != len {
            return Err("Соединение PBAP прервано".into());
        }
        let mut h = [0; 3];
        self.read(&mut h)?;
        let size = u16::from_be_bytes([h[1], h[2]]).checked_sub(3).ok_or(BAD)?;
        let mut payload = vec![0; size as usize];
        self.read(&mut payload)?;
        match h[0] {
            0x90 | 0xa0 => Ok((h[0], payload)),
            0xc1 | 0xc3 => {
                Err("iPhone отказал PBAP. Проверьте синхронизацию контактов через Bluetooth".into())
            }
            0xc4 => Err("iPhone не предоставляет этот список через PBAP".into()),
            0xd3 => Err("PBAP занят или недоступен".into()),
            status => Err(format!("Ответ PBAP 0x{status:02X}")),
        }
    }

    fn success(&self, op: u8, data: &[u8]) -> Result<Vec<u8>> {
        let (status, response) = self.request(op, data)?;
        if status != 0xa0 {
            return Err(BAD.into());
        }
        Ok(response)
    }

    fn connect() -> Result<Self> {
        // No discovery fallback to an unrelated paired phone.
        if std::env::var_os("PRIVET_BT_ADDRESS").is_none() {
            let path = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(BAD)?)
                .join("Privet/bluetooth.txt");
            if !path.is_file() {
                return Err("Сначала привяжите iPhone".into());
            }
        }
        let key = phone_key()?;
        let id = endpoint(&key)?;
        Self::open(&id)
    }

    fn pull(&self, favorites: bool, mode: Mode) -> Result<Response> {
        pull(&self.connection, favorites, mode, |data| {
            self.request(0x83, data)
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    SizeOnly,
    Entries,
}

fn headers(connection: &[u8], favorites: bool, mode: Mode) -> Vec<u8> {
    let mut data = connection.to_vec();
    name(
        &mut data,
        if favorites {
            "telecom/fav.vcf"
        } else {
            "telecom/cch.vcf"
        },
    );
    header(&mut data, 0x42, b"x-bt/phonebook\0");
    let mut params = vec![4, 2]; // MaxListCount
    match mode {
        Mode::SizeOnly => params.extend([0, 0]),
        Mode::Entries => {
            params.extend(COUNT.to_be_bytes());
            // Only VERSION, FN, N, TEL and X-IRMC-CALL-DATETIME. No photos,
            // addresses, notes, unrelated fields or ResetNewMissedCalls.
            let fields = if favorites { 0x87u64 } else { 0x10000087 };
            params.extend([6, 8]);
            params.extend(fields.to_be_bytes());
            params.extend([7, 1, 1]); // vCard 3.0
        }
    }
    header(&mut data, 0x4c, &params);
    data
}

#[derive(Default)]
struct Response {
    size: Option<u16>,
    body: Vec<u8>,
}

fn read_size(mut params: &[u8], size: &mut Option<u16>) -> Result<()> {
    while !params.is_empty() {
        let [tag, len, rest @ ..] = params else {
            return Err(BAD.into());
        };
        let value = rest.get(..*len as usize).ok_or(BAD)?;
        if *tag == 8 {
            let n = u16::from_be_bytes(value.try_into().map_err(|_| BAD)?);
            if size.replace(n).is_some_and(|v| v != n) {
                return Err(BAD.into());
            }
        }
        params = &rest[value.len()..];
    }
    Ok(())
}

fn pull(
    connection: &[u8],
    favorites: bool,
    mode: Mode,
    mut exchange: impl FnMut(&[u8]) -> Result<(u8, Vec<u8>)>,
) -> Result<Response> {
    let first = headers(connection, favorites, mode);
    let mut reply = Response::default();
    let start = Instant::now();
    for packet in 0..128 {
        if start.elapsed() > Duration::from_secs(20) {
            return Err("Истекло время чтения PBAP".into());
        }
        let (status, response) = exchange(if packet == 0 { &first } else { connection })?;
        for (id, chunk) in parse_headers(&response)? {
            match id {
                0x4c => read_size(chunk, &mut reply.size)?,
                0x48 | 0x49 if !chunk.is_empty() => {
                    if mode == Mode::SizeOnly {
                        return Err("iPhone вернул данные вместо размера PBAP".into());
                    }
                    if reply.body.len() + chunk.len() > LIMIT {
                        return Err("Слишком большой список PBAP".into());
                    }
                    reply.body.extend(chunk);
                }
                _ => (),
            }
        }
        match status {
            0xa0 => return Ok(reply),
            0x90 => (),
            _ => return Err(BAD.into()),
        }
    }
    Err("Слишком много пакетов PBAP".into())
}

pub(super) fn load(favorites: bool) -> Result<Vec<super::CallEntry>> {
    let link = Link::connect()?;
    let bytes = link.pull(favorites, Mode::Entries)?.body;
    let _ = link.success(0x81, &link.connection);
    super::vcard::parse(&bytes, favorites)
}

/// Explicit, metadata-only diagnostic. No contact data requested or logged.
pub fn probe_sizes() -> Result<()> {
    let link = Link::connect()?;
    for (favorites, label) in [(false, "history"), (true, "favorites")] {
        let reply = link.pull(favorites, Mode::SizeOnly)?;
        let size = reply.size.ok_or("iPhone не указал размер PBAP")?;
        println!("{label}={size}");
    }
    link.success(0x81, &link.connection)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const CID: &[u8] = &[0xcb, 0, 0, 0, 1];

    #[test]
    fn size_probe_names_and_max_list_count_only() -> Result<()> {
        for (fav, path) in [(false, "telecom/cch.vcf"), (true, "telecom/fav.vcf")] {
            let response = pull(CID, fav, Mode::SizeOnly, |payload| {
                let h = parse_headers(payload)?;
                assert_eq!(h.len(), 4);
                assert_eq!(h[0], (0xcb, &CID[1..]));
                let name: Vec<u8> = path
                    .encode_utf16()
                    .chain([0])
                    .flat_map(u16::to_be_bytes)
                    .collect();
                assert_eq!(h[1], (1, name.as_slice()));
                assert_eq!(h[2], (0x42, &b"x-bt/phonebook\0"[..]));
                assert_eq!(h[3], (0x4c, &[4, 2, 0, 0][..]));
                Ok((0xa0, vec![0x4c, 0, 10, 9, 1, 1, 8, 2, 1, 0x33]))
            })?;
            assert_eq!(response.size, Some(0x133));
            assert!(response.body.is_empty());
        }
        Ok(())
    }

    #[test]
    fn probe_fails_closed_on_body_and_malformed_size() {
        for payload in [
            vec![0x48, 0, 4, 0],
            vec![0x49, 0, 4, 1],
            vec![0x4c, 0, 6, 8, 1, 2],
            vec![0x4c, 0, 6, 8, 2, 2],
            vec![0x4c, 0, 11, 8, 2, 0, 4, 8, 2, 0, 5],
            vec![0x4c, 0, 2],
        ] {
            assert!(pull(CID, false, Mode::SizeOnly, |_| Ok((0xa0, payload.clone()))).is_err());
        }
    }

    #[test]
    fn manual_download_filter_and_obex_continuation() -> Result<()> {
        for fav in [false, true] {
            let mut first = true;
            let response = pull(CID, fav, Mode::Entries, |payload| {
                if first {
                    first = false;
                    let h = parse_headers(payload)?;
                    let mut params = vec![4, 2, 0, 100, 6, 8];
                    let fields = if fav { 0x87u64 } else { 0x10000087 };
                    params.extend(fields.to_be_bytes());
                    params.extend([7, 1, 1]);
                    assert_eq!(h[3], (0x4c, params.as_slice()));
                    Ok((0x90, vec![0x48, 0, 5, 1, 2]))
                } else {
                    assert_eq!(payload, CID);
                    Ok((0xa0, vec![0x49, 0, 5, 3, 4]))
                }
            })?;
            assert_eq!(response.body, [1, 2, 3, 4]);
        }
        Ok(())
    }

    #[test]
    fn broken_provider_cannot_loop_or_grow_without_bound() {
        assert!(pull(CID, false, Mode::Entries, |_| Ok((0x90, vec![]))).is_err());
        assert!(pull(CID, false, Mode::Entries, |_| {
            let mut packet = Vec::new();
            header(&mut packet, 0x48, &[0; 8192]);
            Ok((0x90, packet))
        })
        .is_err());
    }
}
