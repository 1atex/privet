use crate::{
    CallAction, CallToken, Event, IncomingCall, Notification, Reply, Request, NEGATIVE, POSITIVE,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender, SyncSender},
        Arc, Mutex, Weak,
    },
    time::{Duration, Instant},
};
use windows::{
    core::{Interface, GUID, HSTRING},
    Devices::{
        Bluetooth::{
            BluetoothCacheMode, BluetoothConnectionStatus, BluetoothDevice, BluetoothLEDevice,
            GenericAttributeProfile::{
                GattCharacteristic as Characteristic,
                GattClientCharacteristicConfigurationDescriptorValue as Cccd,
                GattCommunicationStatus as Status, GattDeviceService as Service, GattSession,
                GattValueChangedEventArgs, GattWriteOption,
            },
        },
        Enumeration::DeviceInformation,
    },
    Foundation::{IPropertyValue, TypedEventHandler},
    Storage::Streams::{DataReader, DataWriter},
};
use windows_collections::IIterable;

const ANCS: GUID = GUID::from_u128(0x7905f431_b5ce_4e99_a40f_4b1e122d00d0);
const SOURCE: GUID = GUID::from_u128(0x9fbf120d_6301_42d9_8c58_25e699a21dbd);
const DATA: GUID = GUID::from_u128(0x22eac6e9_24d6_4bb5_be44_b36ace7c7bfb);
const CONTROL: GUID = GUID::from_u128(0x69d1d8f3_45e1_49a8_9821_9bbdfdaad9d9);
const READY: &str = "Уведомления подключены";
const ACCESS: &str = "Разреши системные уведомления на iPhone в настройках Bluetooth этого ПК";
const NO_LINK: &str = "Нет связи с iPhone. Проверь Bluetooth на обоих устройствах";
const NO_SERVICE: &str = "Служба ANCS недоступна. Проверь сопряжение iPhone с Windows";
type Result<T> = std::result::Result<T, Failure>;
struct Failure(String);
impl From<&str> for Failure {
    fn from(msg: &str) -> Self {
        Self(msg.into())
    }
}
impl From<windows::core::Error> for Failure {
    fn from(e: windows::core::Error) -> Self {
        if e.code().0 as u32 == 0x80070005 {
            return ACCESS.into();
        }
        Self(format!("Ошибка Bluetooth 0x{:08X}", e.code().0))
    }
}
fn require_ok(status: Status) -> Result<()> {
    match status {
        Status::Success => Ok(()),
        Status::Unreachable => Err(NO_LINK.into()),
        Status::AccessDenied => Err(ACCESS.into()),
        _ => Err("Ошибка GATT. Проверь разрешение системных уведомлений на iPhone".into()),
    }
}
fn container(info: &DeviceInformation) -> Option<GUID> {
    [
        "System.Devices.ContainerId",
        "System.Devices.Aep.ContainerId",
    ]
    .into_iter()
    .find_map(|prop| {
        info.Properties()
            .ok()?
            .Lookup(&prop.into())
            .ok()?
            .cast::<IPropertyValue>()
            .ok()?
            .GetGuid()
            .ok()
    })
}

fn find_service(require_binding: bool) -> Result<Service> {
    let path = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .ok_or(NO_SERVICE)?
        .join("Privet")
        .join("bluetooth.txt");
    let target = match std::fs::read_to_string(path) {
        Ok(raw) => {
            let value = raw.trim_start_matches('\u{feff}').trim();
            if value.len() != 12 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err("Проверь привязку iPhone к ПК".into());
            }
            Some(u64::from_str_radix(value, 16).map_err(|_| NO_SERVICE)?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && !require_binding => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err("Для звонков нужна привязка iPhone по USB".into())
        }
        Err(_) => return Err("Не удалось прочитать привязку iPhone".into()),
    };
    let props: IIterable<HSTRING> = vec![
        "System.Devices.ContainerId".into(),
        "System.Devices.Aep.ContainerId".into(),
    ]
    .into();
    let classic = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(
        &BluetoothDevice::GetDeviceSelectorFromPairingState(true)?,
        &props,
    )?
    .join()?;
    let mut ids = vec![];
    for i in 0..classic.Size()? {
        let info = classic.GetAt(i)?;
        let Ok(device) = BluetoothDevice::FromIdAsync(&info.Id()?)?.join() else {
            continue;
        };
        let selected = if let Some(address) = target {
            device.BluetoothAddress()? == address
        } else {
            device.ClassOfDevice()?.MajorClass()?.0 == 2
                && device.ConnectionStatus()? == BluetoothConnectionStatus::Connected
        };
        if selected {
            if let Some(id) = container(&info) {
                ids.push(id);
            }
        }
    }
    if ids.len() != 1 {
        return Err("Подключи нужный iPhone по Bluetooth и обнови привязку".into());
    }
    let services = DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(
        &BluetoothLEDevice::GetDeviceSelectorFromPairingState(true)?,
        &props,
    )?
    .join()?;
    let mut candidates = Vec::new();
    for i in 0..services.Size()? {
        let entry = services.GetAt(i)?;
        if container(&entry).is_some_and(|id| ids.contains(&id)) {
            candidates.push(entry.Id()?);
        }
    }
    if candidates.len() > 1 {
        return Err("Найдено несколько iPhone. Нужен выбор устройства".into());
    }
    let id = candidates.pop().ok_or(NO_SERVICE)?;
    let ble = BluetoothLEDevice::FromIdAsync(&id)?.join()?;
    if !ble.DeviceInformation()?.Pairing()?.IsPaired()? {
        return Err(NO_SERVICE.into());
    }
    let result = ble
        .GetGattServicesForUuidWithCacheModeAsync(ANCS, BluetoothCacheMode::Uncached)?
        .join()?;
    require_ok(result.Status()?)?;
    if result.Services()?.Size()? != 1 {
        return Err(NO_SERVICE.into());
    }
    Ok(result.Services()?.GetAt(0)?)
}

fn characteristic(svc: &Service, id: GUID) -> Result<Characteristic> {
    let result = svc.GetCharacteristicsForUuidAsync(id)?.join()?;
    require_ok(result.Status()?)?;
    let all = result.Characteristics()?;
    if all.Size()? != 1 {
        return Err(NO_SERVICE.into());
    }
    Ok(all.GetAt(0)?)
}

struct Subscription(Characteristic, i64);
struct Maintain(GattSession);
impl Drop for Maintain {
    fn drop(&mut self) {
        let _ = self.0.SetMaintainConnection(false);
    }
}
impl Drop for Subscription {
    fn drop(&mut self) {
        // Windows multiplexes CCCD subscriptions. Leave other consumers alone.
        let _ = self.0.RemoveValueChanged(self.1);
    }
}
fn subscribe(
    ch: Characteristic,
    receive: impl Fn(Vec<u8>) + Send + Sync + 'static,
) -> Result<Subscription> {
    let callback =
        TypedEventHandler::<Characteristic, GattValueChangedEventArgs>::new(move |_, args| {
            // Treat a failed read like a malformed packet. Never silently lose
            // a removal or an action-flag change while an old token is live.
            let bytes = (|| {
                let reader =
                    DataReader::FromBuffer(&args.as_ref()?.CharacteristicValue().ok()?).ok()?;
                let len = reader.UnconsumedBufferLength().ok()? as usize;
                if !(1..=512).contains(&len) {
                    return None;
                }
                let mut bytes = vec![0; len];
                reader.ReadBytes(&mut bytes).ok()?;
                Some(bytes)
            })();
            receive(bytes.unwrap_or_default());
            Ok(())
        });
    let token = ch.ValueChanged(&callback)?;
    let sub = Subscription(ch, token);
    require_ok(
        sub.0
            .WriteClientCharacteristicConfigurationDescriptorAsync(Cccd::Notify)?
            .join()?,
    )?;
    Ok(sub)
}

pub enum Update {
    Status(String),
    Upsert {
        uid: u32,
        /// A new, non-silent event, not subscription history or an edit.
        fresh: bool,
        app: String,
        title: String,
        message: String,
    },
    Remove(u32),
    Clear,
    IncomingCall(Option<IncomingCall>),
    CallStatus(String),
}

const INCOMING: u8 = 1;
const SILENT: u8 = 1;
const PRE_EXISTING: u8 = 1 << 2;
const RING_LIMIT: Duration = Duration::from_secs(45);
const CLICK_LIMIT: Duration = Duration::from_secs(1);
static TOKEN: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy)]
struct Ring {
    token: CallToken,
    uid: u32,
    flags: u8,
    started: Instant,
    published: bool,
    reserved: bool,
}

impl Ring {
    fn accepts(self, action: CallAction) -> bool {
        let bit = match action {
            CallAction::Positive => POSITIVE,
            CallAction::Negative => NEGATIVE,
        };
        self.flags & bit != 0
    }

    fn details(self, positive: &str, negative: &str) -> IncomingCall {
        let label = |value: &str, symbol: &str| {
            let value = value.trim();
            if value.is_empty() || value.chars().any(char::is_control) {
                symbol.to_owned()
            } else {
                value.to_owned()
            }
        };
        IncomingCall {
            token: self.token,
            positive: self
                .accepts(CallAction::Positive)
                .then(|| label(positive, "✓")),
            negative: self
                .accepts(CallAction::Negative)
                .then(|| label(negative, "×")),
        }
    }
}

#[derive(Clone, Copy)]
struct Click {
    token: CallToken,
    action: CallAction,
    time: Instant,
}

enum Signal {
    Notification(Notification),
    Labels(Ring),
    Perform(Click),
    Disconnected,
}

// One instance per BLE subscription. The GATT callback invalidates tokens
// immediately, even while the worker is waiting for fragmented attributes.
#[derive(Default)]
struct Calls {
    active: Option<Ring>,
    retired: HashSet<u32>,
    broken: bool,
}

impl Calls {
    fn retire(&mut self) {
        if let Some(old) = self.active.take() {
            self.retired.insert(old.uid);
            if self.retired.len() >= 4096 {
                self.broken = true;
            }
        }
    }

    fn close(&mut self) {
        self.active = None;
        self.broken = true;
    }

    fn expire(&mut self, now: Instant) -> bool {
        let expired = self
            .active
            .is_some_and(|r| now.duration_since(r.started) >= RING_LIMIT);
        if expired {
            self.retire();
        }
        expired
    }

    fn observe(&mut self, n: Notification, now: Instant) -> Option<Ring> {
        self.expire(now);
        let same = self.active.filter(|r| r.uid == n.uid);
        if n.event == Event::Removed || n.category != INCOMING {
            if same.is_some() {
                self.retire();
            }
            return None;
        }
        // Never reconstruct an actionable call from subscription history,
        // ambiguous concurrent calls or a late Modified event.
        if self.broken
            || n.flags & PRE_EXISTING != 0
            || n.category_count != 1
            || self.retired.contains(&n.uid)
            || same.is_some_and(|r| r.reserved)
            || (same.is_none() && n.event != Event::Added)
        {
            self.retire();
            return None;
        }
        if same.is_none() {
            self.retire();
        }
        if self.broken {
            return None;
        }
        let ring = Ring {
            uid: n.uid,
            token: CallToken(TOKEN.fetch_add(1, Ordering::Relaxed)),
            flags: n.flags,
            started: same.map_or(now, |r| r.started),
            published: false,
            reserved: false,
        };
        self.active = Some(ring);
        Some(ring)
    }

    fn current(&self, token: CallToken, now: Instant) -> bool {
        !self.broken
            && self
                .active
                .is_some_and(|r| r.token == token && now.duration_since(r.started) < RING_LIMIT)
    }

    fn publish(&mut self, token: CallToken, now: Instant) -> bool {
        if !self.current(token, now) {
            return false;
        }
        if let Some(r) = self.active.as_mut() {
            if r.reserved || r.published {
                return false;
            }
            r.published = true;
            return true;
        }
        false
    }

    fn reserve(&mut self, token: CallToken, action: CallAction, now: Instant) -> Option<Click> {
        if !self.current(token, now) {
            return None;
        }
        let r = self.active.as_mut()?;
        if !r.published || r.reserved || !r.accepts(action) {
            return None;
        }
        r.reserved = true;
        Some(Click {
            token,
            action,
            time: now,
        })
    }

    fn consume(&mut self, click: Click, now: Instant) -> Option<[u8; 6]> {
        let ring = self
            .active
            .filter(|r| r.token == click.token && r.reserved)?;
        // A failed or timed out write is never eligible for automatic retry.
        self.retire();
        if self.broken
            || !ring.published
            || !ring.accepts(click.action)
            || now.duration_since(ring.started) >= RING_LIMIT
            || now.duration_since(click.time) >= CLICK_LIMIT
        {
            return None;
        }
        let [a, b, c, d] = ring.uid.to_le_bytes();
        let id = match click.action {
            CallAction::Positive => 0,
            CallAction::Negative => 1,
        };
        Some([2, a, b, c, d, id])
    }
}

struct Route {
    gate: Weak<Mutex<Calls>>,
    sender: SyncSender<Signal>,
}

type RouteSlot = Mutex<Option<Route>>;

/// A UI action requires the token captured from the displayed incoming call.
/// The caller cannot supply a UID or issue arbitrary ANCS actions.
pub struct CallControl {
    route: Arc<RouteSlot>,
}

impl CallControl {
    /// True means accepted into the worker queue, not that iOS performed the action.
    pub fn perform(&self, token: CallToken, action: CallAction) -> bool {
        let Ok(route) = self.route.try_lock() else {
            return false;
        };
        let Some(route) = route.as_ref() else {
            return false;
        };
        let Some(gate) = route.gate.upgrade() else {
            return false;
        };
        let Ok(mut calls) = gate.try_lock() else {
            return false;
        };
        let Some(click) = calls.reserve(token, action, Instant::now()) else {
            return false;
        };
        if route.sender.try_send(Signal::Perform(click)).is_err() {
            calls.close();
            return false;
        }
        true
    }
}

struct CallMode {
    calls_only: bool,
    route: Weak<RouteSlot>,
}

/// Subscribe to incoming call actions. When calls_only is true, the only
/// attributes requested are iOS's action labels for fresh incoming calls.
pub fn start_with_calls(calls_only: bool) -> (Receiver<Update>, CallControl) {
    let control = CallControl {
        route: Arc::new(Mutex::new(None)),
    };
    let rx = spawn(Some(CallMode {
        calls_only,
        route: Arc::downgrade(&control.route),
    }));
    (rx, control)
}

/// Start a read-only ANCS session on a worker. Drop the receiver to end it.
pub fn start() -> Receiver<Update> {
    spawn(None)
}

fn spawn(mode: Option<CallMode>) -> Receiver<Update> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for attempt in 0..2 {
            match listen(&tx, attempt != 0, mode.as_ref()) {
                Ok(()) => break,
                Err(failure) => {
                    if tx.send(Update::Clear).is_err() {
                        break;
                    }
                    if attempt == 0 && failure.0 == NO_LINK {
                        if tx
                            .send(Update::Status("Нет связи. Повтор через 3 с…".into()))
                            .is_err()
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_secs(3));
                    } else {
                        let _ = tx.send(Update::Status(failure.0));
                        break;
                    }
                }
            }
        }
    });
    rx
}

fn query(
    ch: &Characteristic,
    parts: &Receiver<Vec<u8>>,
    mut request: Request,
) -> Result<Option<Reply>> {
    // ANCS reads are written as Get* requests to the Control Point.
    // A separate path handles explicit PerformNotificationAction writes.
    let writer = DataWriter::new()?;
    writer.WriteBytes(request.command())?;
    let result = ch
        .WriteValueWithOptionAsync(&writer.DetachBuffer()?, GattWriteOption::WriteWithResponse)?
        .join()?;
    if result == Status::ProtocolError {
        // The notification may have been removed before its attributes were requested.
        return Ok(None);
    }
    require_ok(result)?;
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        let part = parts
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| Failure::from("Нет ответа ANCS. Подключи уведомления заново"))?;
        if let Some(reply) = request
            .push(&part)
            .map_err(|_| Failure::from("Ошибка данных ANCS. Подключи уведомления заново"))?
        {
            return Ok(Some(reply));
        }
    }
}

fn fresh(event: Notification) -> bool {
    event.event == Event::Added && event.flags & (SILENT | PRE_EXISTING) == 0
}

fn update(
    event: Notification,
    control: &Characteristic,
    parts: &Receiver<Vec<u8>>,
    names: &mut HashMap<String, String>,
) -> Result<Update> {
    let uid = event.uid;
    if event.event == Event::Removed {
        return Ok(Update::Remove(uid));
    }
    let Some(Reply::Notification {
        app_id,
        title,
        message,
        ..
    }) = query(control, parts, Request::notification(uid))?
    else {
        return Ok(Update::Remove(uid));
    };
    if !names.contains_key(&app_id) && !app_id.is_empty() && names.len() < 256 {
        if let Ok(request) = Request::application(&app_id) {
            if let Some(Reply::Application { display_name, .. }) = query(control, parts, request)? {
                if !display_name.is_empty() {
                    names.insert(app_id.clone(), display_name);
                }
            }
        }
    }
    let app = names.get(&app_id).cloned().unwrap_or_else(|| {
        if app_id.is_empty() {
            "iPhone".to_owned()
        } else {
            app_id
        }
    });
    Ok(Update::Upsert {
        uid,
        fresh: fresh(event),
        app,
        title,
        message,
    })
}

struct Disconnect(BluetoothLEDevice, i64);
impl Drop for Disconnect {
    fn drop(&mut self) {
        let _ = self.0.RemoveConnectionStatusChanged(self.1);
    }
}

fn on_disconnect(
    device: &BluetoothLEDevice,
    gate: Arc<Mutex<Calls>>,
    tx: SyncSender<Signal>,
) -> Result<Disconnect> {
    let handler =
        TypedEventHandler::<BluetoothLEDevice, windows::core::IInspectable>::new(move |_, _| {
            // Even a rapid disconnect/reconnect invalidates every ANCS UID.
            gate.lock().unwrap().close();
            let _ = tx.try_send(Signal::Disconnected);
            Ok(())
        });
    let token = device.ConnectionStatusChanged(&handler)?;
    Ok(Disconnect(device.clone(), token))
}

fn source_event(
    bytes: &[u8],
    mode: Option<bool>,
    shared: &Mutex<Calls>,
    events: &SyncSender<Signal>,
    tx: &Sender<Update>,
) {
    let mut gate = shared.lock().unwrap();
    let Ok(n) = Notification::try_from(bytes) else {
        gate.close();
        let _ = events.try_send(Signal::Disconnected);
        return;
    };
    if gate.broken {
        return;
    }
    let message = if let Some(calls_only) = mode {
        let old = gate.active;
        let ring = gate.observe(n, Instant::now());
        if old.is_some() && old.map(|r| r.token) != gate.active.map(|r| r.token) {
            let _ = tx.send(Update::IncomingCall(None));
        }
        if n.category == INCOMING {
            ring.map(Signal::Labels)
        } else if calls_only {
            None
        } else {
            Some(Signal::Notification(n))
        }
    } else {
        Some(Signal::Notification(n))
    };
    if let Some(message) = message {
        if events.try_send(message).is_err() {
            // Losing even one removal event could make later actions unsafe.
            gate.close();
        }
    }
}

fn publish_call(
    ring: Ring,
    gate: &Mutex<Calls>,
    control: &Characteristic,
    parts: &Receiver<Vec<u8>>,
    tx: &Sender<Update>,
) -> Result<()> {
    if !gate.lock().unwrap().current(ring.token, Instant::now()) {
        return Ok(());
    }
    let labels = if let Some(request) = Request::call_labels(ring.uid, ring.flags) {
        match query(control, parts, request)? {
            Some(Reply::ActionLabels { positive, negative }) => (positive, negative),
            _ => {
                // A protocol error can mean this UID no longer exists.
                let mut gate = gate.lock().unwrap();
                if gate.current(ring.token, Instant::now()) {
                    gate.retire();
                }
                return Ok(());
            }
        }
    } else {
        (String::new(), String::new())
    };
    let mut calls = gate.lock().unwrap();
    if calls.publish(ring.token, Instant::now()) {
        let details = ring.details(&labels.0, &labels.1);
        tx.send(Update::IncomingCall(Some(details)))
            .map_err(|_| Failure::from(NO_LINK))?;
    }
    Ok(())
}

fn perform(
    click: Click,
    gate: &Mutex<Calls>,
    control: &Characteristic,
    device: &BluetoothLEDevice,
    mode: &CallMode,
    tx: &Sender<Update>,
) -> Result<()> {
    if device.ConnectionStatus()? != BluetoothConnectionStatus::Connected {
        return Err(NO_LINK.into());
    }
    let writer = DataWriter::new()?;
    let pending = {
        // Linearize the final check and the start of the write with the
        // Notification Source callback. Never hold the lock during .join().
        let mut calls = gate.lock().unwrap();
        let current = calls.active.is_some_and(|r| r.token == click.token);
        let Some(command) = calls.consume(click, Instant::now()) else {
            if current {
                let _ = tx.send(Update::IncomingCall(None));
            }
            let _ = tx.send(Update::CallStatus("Действие устарело".into()));
            return Ok(());
        };
        if mode.route.upgrade().is_none() || tx.send(Update::IncomingCall(None)).is_err() {
            return Ok(());
        }
        writer.WriteBytes(&command)?;
        let payload = writer.DetachBuffer()?;
        if click.time.elapsed() >= CLICK_LIMIT {
            let _ = tx.send(Update::CallStatus("Действие устарело".into()));
            return Ok(());
        }
        control.WriteValueWithOptionAsync(&payload, GattWriteOption::WriteWithResponse)?
    };
    let message = match pending.join() {
        Ok(Status::Success) => "Запрос передан iPhone",
        Ok(Status::ProtocolError) => "iPhone не выполнил действие",
        _ => "Нет подтверждения от iPhone",
    };
    let _ = tx.send(Update::CallStatus(message.into()));
    Ok(())
}

fn listen(tx: &Sender<Update>, refresh: bool, mode: Option<&CallMode>) -> Result<()> {
    let status = |s: &str| tx.send(Update::Status(s.into())).is_ok();
    if !status("Поиск сопряжённого iPhone…") {
        return Ok(());
    }
    let svc = find_service(mode.is_some())?;
    let device = svc.Device()?;
    if !status("Проверка службы уведомлений iPhone…") {
        return Ok(());
    }
    let session = svc.Session()?;
    let _maintain = if session.CanMaintainConnection()? && !session.MaintainConnection()? {
        session.SetMaintainConnection(true)?;
        Some(Maintain(session))
    } else {
        None
    };
    if refresh {
        // A Windows device container and its GATT endpoints can remain cached
        // long after the corresponding phone has gone offline.
        if !status("Проверка живого подключения Bluetooth LE…") {
            return Ok(());
        }
        let fresh = svc
            .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)?
            .join()?;
        require_ok(fresh.Status()?)?;
    }
    let source = characteristic(&svc, SOURCE)?;
    let data = characteristic(&svc, DATA)?;
    let control = characteristic(&svc, CONTROL)?;
    let (event_tx, events) = mpsc::sync_channel(512);
    let (data_tx, parts) = mpsc::sync_channel(512);
    let mut names = HashMap::new();
    if !status("Подписка на уведомления iPhone…") {
        return Ok(());
    }
    let gate = Arc::new(Mutex::new(Calls::default()));
    let _watch = if let Some(mode) = mode {
        let Some(route) = mode.route.upgrade() else {
            return Ok(());
        };
        *route.lock().unwrap() = Some(Route {
            gate: Arc::downgrade(&gate),
            sender: event_tx.clone(),
        });
        Some(on_disconnect(&device, gate.clone(), event_tx.clone())?)
    } else {
        None
    };
    let data_gate = gate.clone();
    let _data_sub = subscribe(data, move |bytes| {
        if bytes.is_empty() || data_tx.try_send(bytes).is_err() {
            data_gate.lock().unwrap().close();
        }
    })?;
    let callback_gate = gate.clone();
    let calls_only = mode.map(|m| m.calls_only);
    let forward = tx.clone();
    let _source_sub = subscribe(source, move |bytes| {
        source_event(&bytes, calls_only, &callback_gate, &event_tx, &forward);
    })?;
    if !status(READY) {
        return Ok(());
    }
    let mut heartbeat = Instant::now();
    loop {
        if mode.is_some_and(|m| m.route.upgrade().is_none()) {
            break;
        }
        {
            let mut calls = gate.lock().unwrap();
            if calls.broken {
                return Err(NO_LINK.into());
            }
            if calls.expire(Instant::now()) && tx.send(Update::IncomingCall(None)).is_err() {
                break;
            }
        }
        if heartbeat.elapsed() >= Duration::from_secs(2) {
            if device.ConnectionStatus()? != BluetoothConnectionStatus::Connected {
                return Err(NO_LINK.into());
            }
            if !status(READY) {
                break;
            }
            heartbeat = Instant::now();
        }
        match events.recv_timeout(Duration::from_secs(1)) {
            Ok(Signal::Notification(event)) => {
                if calls_only == Some(true) {
                    continue;
                }
                let change = update(event, &control, &parts, &mut names)?;
                if tx.send(change).is_err() {
                    break;
                }
            }
            Ok(Signal::Labels(ring)) => publish_call(ring, &gate, &control, &parts, tx)?,
            Ok(Signal::Perform(click)) => {
                if let Some(mode) = mode {
                    perform(click, &gate, &control, &device, mode, tx)?;
                }
            }
            Ok(Signal::Disconnected) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(NO_LINK.into())
            }
            Err(mpsc::RecvTimeoutError::Timeout) => (),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use CallAction::{Negative, Positive};

    fn event(uid: u32) -> Notification {
        Notification {
            event: Event::Added,
            flags: POSITIVE | NEGATIVE,
            category: INCOMING,
            category_count: 1,
            uid,
        }
    }

    #[test]
    fn only_a_new_audible_event_is_fresh() {
        let mut n = event(42);
        assert!(fresh(n));
        for flags in [SILENT, PRE_EXISTING, SILENT | PRE_EXISTING | POSITIVE] {
            n.flags = flags;
            assert!(!fresh(n));
        }
        n.flags = 0;
        for kind in [Event::Modified, Event::Removed] {
            n.event = kind;
            assert!(!fresh(n));
        }
    }

    fn offered(gate: &mut Calls, n: Notification, now: Instant) -> CallToken {
        let r = gate.observe(n, now).unwrap();
        assert!(gate.reserve(r.token, Positive, now).is_none());
        assert!(gate.publish(r.token, now));
        r.token
    }

    #[test]
    fn exact_action_bytes_and_single_use() {
        let now = Instant::now();
        for (action, other, flag, id) in [
            (Positive, Negative, POSITIVE, 0),
            (Negative, Positive, NEGATIVE, 1),
        ] {
            let mut gate = Calls::default();
            let n = Notification {
                flags: flag,
                ..event(0x12345678)
            };
            let token = offered(&mut gate, n, now);
            assert!(gate.reserve(token, other, now).is_none());
            let click = gate.reserve(token, action, now).unwrap();
            assert!(gate.reserve(token, action, now).is_none());
            assert_eq!(
                gate.consume(click, now),
                Some([2, 0x78, 0x56, 0x34, 0x12, id])
            );
            assert!(gate.consume(click, now).is_none());
            assert!(gate.observe(n, now).is_none());
        }
    }

    #[test]
    fn labels_use_only_advertised_actions() {
        let mut gate = Calls::default();
        for flags in [0, POSITIVE, NEGATIVE, POSITIVE | NEGATIVE] {
            let r = gate
                .observe(Notification { flags, ..event(1) }, Instant::now())
                .unwrap();
            let named = r.details("Принять", "Отбой");
            let missing = r.details("", " ");
            assert_eq!(
                named.positive.as_deref(),
                (flags & POSITIVE != 0).then_some("Принять")
            );
            assert_eq!(
                named.negative.as_deref(),
                (flags & NEGATIVE != 0).then_some("Отбой")
            );
            assert_eq!(
                missing.positive.as_deref(),
                (flags & POSITIVE != 0).then_some("✓")
            );
            assert_eq!(
                missing.negative.as_deref(),
                (flags & NEGATIVE != 0).then_some("×")
            );
        }
    }

    #[test]
    fn calls_only_does_not_schedule_queries_for_other_notifications() {
        let gate = Mutex::new(Calls::default());
        let (tx, rx) = mpsc::sync_channel(5);
        let (updates, watch) = mpsc::channel();
        for category in 0..=u8::MAX {
            if category != INCOMING {
                source_event(
                    &[0, 24, category, 1, 1, 0, 0, 0],
                    Some(true),
                    &gate,
                    &tx,
                    &updates,
                );
            }
        }
        assert!(rx.try_recv().is_err());
        assert!(watch.try_recv().is_err());
        source_event(&[0, 24, 1, 1, 2, 0, 0, 0], Some(true), &gate, &tx, &updates);
        assert!(matches!(rx.try_recv(), Ok(Signal::Labels(_))));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn no_action_for_unrelated_old_or_ambiguous_events() {
        let now = Instant::now();
        for n in [
            Notification {
                event: Event::Removed,
                ..event(1)
            },
            Notification {
                event: Event::Modified,
                ..event(1)
            },
            Notification {
                flags: PRE_EXISTING | POSITIVE,
                ..event(1)
            },
            Notification {
                category: 2,
                ..event(1)
            },
            Notification {
                category_count: 2,
                ..event(1)
            },
            Notification {
                category_count: 0,
                ..event(1)
            },
        ] {
            let mut gate = Calls::default();
            assert!(gate.observe(n, now).is_none());
            assert!(gate.active.is_none());
        }
        let mut gate = Calls::default();
        let token = offered(
            &mut gate,
            Notification {
                flags: 3,
                ..event(1)
            },
            now,
        );
        assert!(gate.reserve(token, Positive, now).is_none());
        assert!(gate.reserve(token, Negative, now).is_none());
    }

    #[test]
    fn invalidation_beats_queued_click_and_late_label_reply() {
        let now = Instant::now();
        for next in [
            Notification {
                event: Event::Removed,
                ..event(1)
            },
            Notification {
                event: Event::Modified,
                ..event(1)
            },
            Notification {
                category: 2,
                ..event(1)
            },
            event(2),
        ] {
            let mut gate = Calls::default();
            let token = offered(&mut gate, event(1), now);
            let click = gate.reserve(token, Positive, now).unwrap();
            gate.observe(next, now);
            assert!(gate.consume(click, now).is_none());
            assert!(!gate.publish(token, now));
            assert!(gate.reserve(token, Negative, now).is_none());
        }
    }

    #[test]
    fn same_uid_in_another_session_can_never_replay_click() {
        let now = Instant::now();
        let mut first = Calls::default();
        let token = offered(&mut first, event(1), now);
        let click = first.reserve(token, Positive, now).unwrap();
        first.close();
        assert!(first.consume(click, now).is_none());
        let mut second = Calls::default();
        let new_token = offered(&mut second, event(1), now);
        assert_ne!(token, new_token);
        assert!(second.reserve(token, Positive, now).is_none());
        let _current = second.reserve(new_token, Positive, now).unwrap();
        assert!(second.consume(click, now).is_none());
    }

    #[test]
    fn modifications_do_not_extend_expiry_and_clicks_time_out() {
        let now = Instant::now();
        let mut gate = Calls::default();
        let old = offered(&mut gate, event(1), now);
        let t = now + RING_LIMIT - Duration::from_millis(100);
        let new = offered(
            &mut gate,
            Notification {
                event: Event::Modified,
                ..event(1)
            },
            t,
        );
        assert_ne!(old, new);
        assert!(gate.reserve(old, Positive, t).is_none());
        let click = gate.reserve(new, Negative, t).unwrap();
        assert!(gate.consume(click, now + RING_LIMIT).is_none());
        let new = offered(&mut gate, event(2), now);
        let click = gate.reserve(new, Positive, now).unwrap();
        assert!(gate.consume(click, now + CLICK_LIMIT).is_none());
    }

    #[test]
    fn racing_positive_and_negative_buttons_allow_at_most_one_request() {
        let mut calls = Calls::default();
        let token = offered(&mut calls, event(4), Instant::now());
        let gate = Arc::new(Mutex::new(calls));
        let (sender, rx) = mpsc::sync_channel(5);
        let control = CallControl {
            route: Arc::new(Mutex::new(Some(Route {
                gate: Arc::downgrade(&gate),
                sender,
            }))),
        };
        let (a, b) = std::thread::scope(|s| {
            let a = s.spawn(|| control.perform(token, Positive));
            let b = s.spawn(|| control.perform(token, Negative));
            (a.join().unwrap(), b.join().unwrap())
        });
        assert_ne!(a, b);
        assert!(matches!(rx.try_recv(), Ok(Signal::Perform(_))));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn overflow_and_corrupt_notifications_fail_closed() {
        for bytes in [&[0, 24, 1, 1, 1, 0, 0, 0][..], &[0, 24, 1][..]] {
            let gate = Mutex::new(Calls::default());
            let (tx, _) = mpsc::sync_channel(0);
            let (updates, _) = mpsc::channel();
            source_event(bytes, Some(true), &gate, &tx, &updates);
            assert!(gate.lock().unwrap().broken);
        }
    }
}
