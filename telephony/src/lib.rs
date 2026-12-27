use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
        Arc, Mutex,
    },
    thread,
};
use windows::{
    core::HSTRING,
    Devices::{
        Bluetooth::{BluetoothConnectionStatus, BluetoothDevice, BluetoothMajorClass},
        Enumeration::{DeviceAccessInformation, DeviceAccessStatus, DeviceInformation},
    },
    Win32::System::WinRT::*,
};
mod calls;
pub use calls::line_connected;
mod map;
mod pbap;
mod vcard;
pub use pbap::probe_sizes;

#[derive(Clone, PartialEq, Default)]
pub struct CallEntry {
    pub name: String,
    pub number: String,
    pub when: String,
    pub direction: String,
}

/// One explicit request. The UI owns the results only while displaying the list.
pub fn phone_book(favorites: bool) -> mpsc::Receiver<Result<Vec<CallEntry>>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) };
        if let Err(e) = init {
            let _ = tx.send(Err(win(e)));
            return;
        }
        let _ = tx.send(pbap::load(favorites));
        unsafe { RoUninitialize() };
    });
    rx
}
type Result<T> = std::result::Result<T, String>;
type Shared = Arc<Mutex<Snapshot>>;

#[derive(Clone, PartialEq, Default)]
pub struct Snapshot {
    pub calls: String,
    pub audio: String,
    pub can_route_pc: bool,
    pub can_route_phone: bool,
    pub sms: String,
    pub can_connect: bool,
    pub can_dial: bool,
    pub can_answer: bool,
    pub can_end: bool,
    pub can_send: bool,
    pub messages: Vec<Message>,
    target: Option<CallTarget>,
    displayed: Option<CallTarget>,
    call_busy: bool,
}

#[derive(Clone, PartialEq, Default)]
pub struct Message {
    pub sender: String,
    pub number: String,
    pub text: String,
    pub date: String,
}

enum Action {
    Connect,
    Release,
    Dial(String),
    Control(Control, CallTarget),
}
#[derive(Clone, PartialEq)]
struct CallTarget {
    id: HSTRING,
    incoming: bool,
}
#[derive(Clone, Copy)]
enum Control {
    Answer,
    End,
    RoutePc,
    RoutePhone,
}
enum Mail {
    Refresh,
    Send(String, String),
}

pub struct Phone {
    state: Shared,
    calls: Sender<Action>,
    mail: Sender<Mail>,
    mail_busy: Arc<AtomicBool>,
}

fn win(error: windows::core::Error) -> String {
    match error.code().0 as u32 {
        0x80070005 => "Windows не предоставила доступ".into(),
        0x80073d54 => "Нужно приложение с идентификатором пакета Windows".into(),
        0x8007048f | 0x8007274c | 0x80072751 => "Нет связи с iPhone по Bluetooth".into(),
        0x80070020 | 0x80072740 => "Профиль занят другим приложением".into(),
        code => format!("Ошибка Windows 0x{code:08X}"),
    }
}

fn find(selector: HSTRING) -> Result<Vec<DeviceInformation>> {
    let devices = DeviceInformation::FindAllAsyncAqsFilter(&selector)
        .map_err(win)?
        .join()
        .map_err(win)?;
    (0..devices.Size().map_err(win)?)
        .map(|i| devices.GetAt(i).map_err(win))
        .collect()
}

fn phone_key() -> Result<String> {
    let address = std::env::var("PRIVET_BT_ADDRESS").ok().or_else(|| {
        let file = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Privet")
            .join("bluetooth.txt");
        std::fs::read_to_string(file).ok()
    });
    if let Some(address) = address {
        let key = address
            .trim()
            .trim_start_matches('\u{feff}')
            .to_ascii_lowercase()
            .replace([':', '-'], "");
        if key.len() != 12 || !key.bytes().all(|c| c.is_ascii_hexdigit()) || key == "000000000000" {
            return Err("Проверьте Bluetooth-адрес привязанного iPhone".into());
        }
        return Ok(key);
    }
    let paired = find(BluetoothDevice::GetDeviceSelectorFromPairingState(true).map_err(win)?)?;
    let mut keys = Vec::new();
    for d in paired {
        let Ok(dev) = BluetoothDevice::FromIdAsync(&d.Id().map_err(win)?).and_then(|op| op.join())
        else {
            continue;
        };
        if dev.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected)
            && (dev.ClassOfDevice().and_then(|c| c.MajorClass()).ok()
                == Some(BluetoothMajorClass::Phone)
                || d.Name()
                    .map_err(win)?
                    .to_string()
                    .to_lowercase()
                    .contains("iphone"))
        {
            keys.push(format!("{:012x}", dev.BluetoothAddress().map_err(win)?));
        }
    }
    match keys.len() {
        1 => Ok(keys.remove(0)),
        0 => Err("Подключите iPhone по Bluetooth".into()),
        _ => Err("Нужно выбрать один из подключённых телефонов".into()),
    }
}

fn service_id(selector: HSTRING, key: &str, profile: &str) -> Result<HSTRING> {
    let mut ids = Vec::new();
    for device in find(selector)? {
        let id = device.Id().map_err(win)?;
        if matches_device(&id, key) {
            ids.push(id);
        }
    }
    if ids.len() != 1 {
        return Err(format!("Нет однозначного профиля {profile} для iPhone"));
    }
    Ok(ids.remove(0))
}

fn service(selector: HSTRING, key: &str, profile: &str) -> Result<HSTRING> {
    let id = service_id(selector, key, profile)?;
    match DeviceAccessInformation::CreateFromId(&id)
        .map_err(win)?
        .CurrentStatus()
        .map_err(win)?
    {
        DeviceAccessStatus::DeniedBySystem => Err(format!("Windows запретила доступ к {profile}")),
        DeviceAccessStatus::DeniedByUser => {
            Err(format!("Разрешите доступ к {profile} в параметрах Windows"))
        }
        _ => Ok(id),
    }
}

fn matches_device(id: &HSTRING, key: &str) -> bool {
    id.to_string()
        .to_ascii_lowercase()
        .replace([':', '-'], "")
        .contains(key)
}

fn worker<F: FnOnce() + Send + 'static>(state: Shared, calls: bool, f: F) {
    thread::spawn(move || {
        if let Err(e) = unsafe { RoInitialize(RO_INIT_MULTITHREADED) } {
            let mut s = state.lock().unwrap();
            if calls {
                s.calls = win(e)
            } else {
                s.sms = win(e)
            }
            return;
        }
        f();
        unsafe { RoUninitialize() };
    });
}

impl Default for Phone {
    fn default() -> Self {
        Self::new()
    }
}

impl Phone {
    pub fn new() -> Self {
        let state = Arc::new(Mutex::new(Snapshot {
            calls: "Поиск линии iPhone…".into(),
            sms: "Поиск профиля сообщений…".into(),
            ..Default::default()
        }));
        let (calls, rx) = mpsc::channel();
        let s = state.clone();
        worker(s.clone(), true, move || calls::monitor(s, rx));
        let (mail, inbox) = mpsc::channel();
        let mail_busy = Arc::new(AtomicBool::new(false));
        let busy = Arc::clone(&mail_busy);
        let s = state.clone();
        worker(s.clone(), false, move || map::monitor(s, inbox, busy));
        Self {
            state,
            calls,
            mail,
            mail_busy,
        }
    }
    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.state.lock().unwrap();
        s.displayed = s.target.clone();
        s.clone()
    }
    pub fn answer(&self) {
        self.control(Control::Answer);
    }
    pub fn end(&self) {
        self.control(Control::End);
    }
    pub fn route_pc(&self) {
        self.control(Control::RoutePc);
    }

    pub fn route_phone(&self) {
        self.control(Control::RoutePhone);
    }

    pub fn dial(&self, number: String) {
        let mut s = self.state.lock().unwrap();
        if !s.can_dial || s.call_busy || s.target.is_some() {
            return;
        }
        let Some(number) = calls::dial_number(&number) else {
            s.calls = "Проверьте номер · Нужно от 3 до 15 цифр".into();
            return;
        };
        s.calls = "Идёт набор номера…".into();
        self.enqueue_call(&mut s, Action::Dial(number));
    }

    pub fn release_line(&self) {
        let mut s = self.state.lock().unwrap();
        if s.can_dial && !s.call_busy && s.target.is_none() {
            self.enqueue_call(&mut s, Action::Release);
        }
    }

    fn control(&self, control: Control) {
        let mut s = self.state.lock().unwrap();
        let enabled = match control {
            Control::Answer => s.can_answer,
            Control::End => s.can_end,
            Control::RoutePc => s.can_route_pc,
            Control::RoutePhone => s.can_route_phone,
        };
        if !enabled || s.call_busy || s.target != s.displayed {
            return;
        }
        if let Some(target) = s.displayed.clone() {
            self.enqueue_call(&mut s, Action::Control(control, target));
        }
    }

    fn enqueue_call(&self, s: &mut Snapshot, action: Action) {
        s.call_busy = true;
        s.can_dial = false;
        s.can_answer = false;
        s.can_end = false;
        s.can_route_pc = false;
        s.can_route_phone = false;
        if self.calls.send(action).is_err() {
            s.call_busy = false;
            s.calls = "Служба звонков недоступна".into();
        }
    }
    pub fn refresh(&self) {
        self.enqueue_mail(Mail::Refresh);
    }
    pub fn connect(&self) {
        let mut s = self.state.lock().unwrap();
        if std::mem::take(&mut s.can_connect) {
            s.calls = "Подключение линии…".into();
            let _ = self.calls.send(Action::Connect);
        }
    }
    pub fn send(&self, number: &str, text: &str) {
        self.enqueue_mail(Mail::Send(number.into(), text.into()));
    }

    fn enqueue_mail(&self, action: Mail) {
        let mut s = self.state.lock().unwrap();
        if (matches!(action, Mail::Send(..)) && !s.can_send)
            || self.mail_busy.swap(true, Ordering::AcqRel)
        {
            return;
        }
        s.can_send = false;
        s.sms = if matches!(action, Mail::Refresh) {
            "Получение входящих…"
        } else {
            "Отправка…"
        }
        .into();
        if self.mail.send(action).is_err() {
            self.mail_busy.store(false, Ordering::Release);
            s.sms = "Служба MAP не запущена".into();
        }
    }
}
