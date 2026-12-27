use super::*;
use std::time::{Duration, Instant};
use windows::{ApplicationModel::Calls::*, Foundation::TypedEventHandler};
mod audio;

fn trace(message: impl std::fmt::Display) {
    use std::io::Write;
    if std::env::args_os().any(|a| a == "--diagnostics") {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(std::path::PathBuf::from(dir).join("Privet/hfp.log"))
            {
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default();
                let _ = writeln!(f, "{} {message}", stamp.as_millis());
            }
        }
    }
}

struct Calls {
    line: PhoneLine,
    transport: PhoneLineTransportDevice,
    current: Option<PhoneCall>,
    routing: audio::Routing,
    dial_pending: Option<Instant>,
}

// Do not pass dial strings, pauses, DTMF, service codes or URI schemes to HFP.
pub(super) fn dial_number(input: &str) -> Option<String> {
    let input = input.trim_matches(' ');
    if input.len() > 64 {
        return None;
    }
    let mut number = String::new();
    for (i, c) in input.chars().enumerate() {
        match c {
            '0'..='9' => number.push(c),
            '+' if i == 0 => number.push(c),
            ' ' | '(' | ')' | '-' => (),
            _ => return None,
        }
    }
    let digits = number.trim_start_matches('+');
    ((3..=15).contains(&digits.len()) && !number.starts_with("+0")).then_some(number)
}

fn target(id: HSTRING, status: PhoneCallStatus) -> Option<CallTarget> {
    (!id.is_empty() && call_priority(status) != 0).then_some(CallTarget {
        id,
        incoming: status == PhoneCallStatus::Incoming,
    })
}

// Waiting calls retain accept/reject controls. Otherwise show the talking
// call's route even when Windows enumerates a held call last.
fn call_priority(status: PhoneCallStatus) -> u8 {
    match status {
        PhoneCallStatus::Incoming => 4,
        PhoneCallStatus::Talking => 3,
        PhoneCallStatus::Dialing => 2,
        PhoneCallStatus::Held => 1,
        _ => 0,
    }
}

fn transport(key: &str) -> Result<PhoneLineTransportDevice> {
    let selector = PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(
        PhoneLineTransport::Bluetooth,
    )
    .map_err(win)?;
    // The device access status can be denied for the existing HFP owner.
    // Read registration before requesting access or changing the registration.
    PhoneLineTransportDevice::FromId(&service_id(selector, key, "HFP")?).map_err(win)
}

/// Live connection of the voice transport, separate from pairing and A2DP.
pub fn line_connected(id: &HSTRING) -> windows::core::Result<bool> {
    use windows::core::{h, Interface};
    use windows::Foundation::IPropertyValue;
    let prop = h!("System.Devices.PhoneLineTransportDevice.Connected");
    let props: windows_collections::IIterable<HSTRING> = vec![prop.clone()].into();
    let info = DeviceInformation::CreateFromIdAsyncAdditionalProperties(id, &props)?.join()?;
    info.Properties()?
        .Lookup(prop)?
        .cast::<IPropertyValue>()?
        .GetBoolean()
}

fn find_line(
    device: &PhoneLineTransportDevice,
    key: &str,
    already_connected: bool,
) -> Result<PhoneLine> {
    let watcher = PhoneCallManager::RequestStoreAsync()
        .map_err(win)?
        .join()
        .map_err(win)?
        .RequestLineWatcher()
        .map_err(win)?;
    let (tx, rx) = mpsc::channel();
    let token = watcher
        .LineAdded(&TypedEventHandler::<
            PhoneLineWatcher,
            PhoneLineWatcherEventArgs,
        >::new(move |_, args| {
            if let Some(evt) = args.as_ref() {
                let _ = tx.send(evt.LineId()?);
            }
            Ok(())
        }))
        .map_err(win)?;
    watcher.Start().map_err(win)?;
    let started = Instant::now();
    let connected = if already_connected {
        Ok(true)
    } else {
        device
            .ConnectAsync()
            .and_then(|op| op.join())
            .map_err(|e| format!("Подключение · {}", win(e)))
    };
    trace(format_args!(
        "connect={connected:?} reused={already_connected} elapsed={}ms registered={:?} route={:?}",
        started.elapsed().as_millis(),
        device.IsRegistered().ok(),
        device.AudioRoutingStatus().ok().map(|s| s.0)
    ));
    let mut matched = None;
    let deadline = Instant::now()
        + if matches!(connected, Ok(true)) {
            Duration::from_secs(8)
        } else {
            Duration::from_millis(850)
        };
    while Instant::now() < deadline {
        let Ok(id) = rx.recv_timeout(Duration::from_millis(200)) else {
            continue;
        };
        let Ok(line) = PhoneLine::FromIdAsync(id).and_then(|op| op.join()) else {
            continue;
        };
        if line.Transport().ok() != Some(PhoneLineTransport::Bluetooth) {
            continue;
        }
        if let Ok(id) = line.TransportDeviceId() {
            trace(format_args!(
                "BT line matched={} state={:?}",
                matches_device(&id, key) || device.DeviceId().ok().as_ref() == Some(&id),
                line.NetworkState().ok().map(|s| s.0)
            ));
            if matches_device(&id, key) || device.DeviceId().ok().as_ref() == Some(&id) {
                matched = Some(line);
                break;
            }
        }
    }
    let _ = watcher.Stop();
    let _ = watcher.RemoveLineAdded(token);
    if !matches!(connected, Ok(true))
        && device.DeviceId().and_then(|id| line_connected(&id)).ok() != Some(true)
    {
        return Err(connected
            .err()
            .unwrap_or_else(|| "Windows не подключила линию HFP".into()));
    }
    matched.ok_or_else(|| "Windows не предоставила линию iPhone".into())
}

impl Calls {
    fn connect(key: &str, device: PhoneLineTransportDevice, automatic: bool) -> Result<Self> {
        if automatic && !device.IsRegistered().map_err(win)? {
            return Err("iPhone сопряжён · Подключите звонки".into());
        }
        let registered = device.IsRegistered().map_err(win)?;
        trace(format_args!(
            "initial registered={registered} automatic={automatic} route={:?}",
            device.AudioRoutingStatus().ok().map(|s| s.0)
        ));
        let live = device.DeviceId().and_then(|id| line_connected(&id)).ok();
        trace(format_args!("line_connected={live:?}"));
        let reuse = registered && live == Some(true);
        if !reuse {
            // Active Windows transports can return zero RFCOMM services. Reuse an existing
            // connection and verify the actual device in find_line before any call action.
            let address = u64::from_str_radix(key, 16).map_err(|_| "Неверный адрес iPhone")?;
            let phone = BluetoothDevice::FromBluetoothAddressAsync(address)
                .and_then(|op| op.join())
                .map_err(win)?;
            use windows::Devices::Bluetooth::{BluetoothCacheMode, Rfcomm::RfcommServiceId};
            let hfp = RfcommServiceId::FromShortId(0x111f).map_err(win)?;
            let discovery = phone
                .GetRfcommServicesForIdWithCacheModeAsync(&hfp, BluetoothCacheMode::Uncached)
                .and_then(|op| op.join())
                .map_err(win)?;
            trace(format_args!(
                "discovery error={} count={}",
                discovery.Error().map_err(win)?.0,
                discovery.Services().map_err(win)?.Size().map_err(win)?
            ));
            if discovery.Error().map_err(win)?
                != windows::Devices::Bluetooth::BluetoothError::Success
                || discovery.Services().map_err(win)?.Size().map_err(win)? == 0
            {
                if !registered {
                    return Err("Нет ответа HFP · Проверьте Bluetooth на iPhone".into());
                }
                trace("empty discovery for registered transport, checking Windows access");
            }
            if automatic && !registered {
                return Err("Регистрация изменилась · Подключите звонки".into());
            }
            let access = device
                .RequestAccessAsync()
                .and_then(|op| op.join())
                .map_err(|e| {
                    trace(format_args!("access HRESULT=0x{:08X}", e.code().0));
                    format!("Доступ к HFP · {}", win(e))
                })?;
            trace(format_args!("access status={}", access.0));
            match access {
                DeviceAccessStatus::Allowed => (),
                DeviceAccessStatus::DeniedBySystem => {
                    return Err("Windows запретила доступ · Отключите «Звонки» в параметрах мобильного устройства Windows и повторите".into())
                }
                DeviceAccessStatus::DeniedByUser => {
                    return Err("Разрешите звонки в параметрах Windows".into())
                }
                _ => return Err("Нет разрешения Windows на звонки".into()),
            }
            if !registered && !device.IsRegistered().map_err(win)? {
                device
                    .RegisterApp()
                    .map_err(|e| format!("Регистрация · {}", win(e)))?;
                if !device.IsRegistered().map_err(win)? {
                    std::thread::sleep(Duration::from_millis(450));
                }
            }
        } else {
            trace("existing connected line");
        }
        trace(format_args!(
            "after registration={:?}",
            device.IsRegistered().ok()
        ));
        if !device.IsRegistered().map_err(win)? {
            return Err("Нет регистрации · Проверьте обновление пакета «Привет»".into());
        }
        let line = find_line(&device, key, reuse)?;
        Ok(Self {
            line,
            transport: device,
            current: None,
            routing: audio::Routing::default(),
            dial_pending: None,
        })
    }

    fn active(&self) -> Result<(Option<PhoneCall>, PhoneCallStatus, bool)> {
        let result = self
            .line
            .GetAllActivePhoneCallsAsync()
            .map_err(win)?
            .join()
            .map_err(win)?;
        if result.OperationStatus().map_err(win)? != PhoneLineOperationStatus::Succeeded {
            return Err("Линия iPhone недоступна".into());
        }
        let calls = result.AllActivePhoneCalls().map_err(win)?;
        let mut current = None;
        let mut status = PhoneCallStatus::Ended;
        let count = calls.Size().map_err(win)?;
        for i in 0..count {
            let item = calls.GetAt(i).map_err(win)?;
            let st = item.Status().map_err(win)?;
            if call_priority(st) > call_priority(status) {
                status = st;
                current = Some(item);
                if st == PhoneCallStatus::Incoming {
                    break;
                }
            }
        }
        Ok((current, status, count != 0))
    }

    fn ensure_connected(&self) -> Result<()> {
        if !self.transport.IsRegistered().map_err(win)?
            || matches!(
                self.line.NetworkState().map_err(win)?,
                PhoneNetworkState::Deregistered | PhoneNetworkState::Denied
            )
        {
            return Err("Линия отключена".into());
        }
        Ok(())
    }

    fn update(&mut self, s: &Shared) -> Result<()> {
        let (current, status, busy) = self.active()?;
        if busy || self.dial_pending.is_some_and(|t| Instant::now() >= t) {
            self.dial_pending = None;
        }
        self.current = current;
        let label = match status {
            PhoneCallStatus::Incoming => "Входящий звонок",
            PhoneCallStatus::Talking => "Идёт разговор",
            PhoneCallStatus::Dialing => "Идёт набор номера",
            PhoneCallStatus::Held => "Звонок на удержании",
            _ => {
                self.ensure_connected()?;
                if self.dial_pending.is_some() {
                    "Идёт набор номера…"
                } else if busy {
                    "Статус звонка уточняется…"
                } else {
                    "Линия подключена · Нет звонков"
                }
            }
        };
        let selected = self
            .current
            .as_ref()
            .and_then(|c| c.CallId().ok())
            .and_then(|id| target(id, status));
        if self.dial_pending.is_some() {
            // DialWithResultAsync may finish before the line enumerates the call.
            return Ok(());
        }
        let audio = self.routing.refresh(&self.transport, self.current.as_ref());
        let mut data = s.lock().unwrap();
        if data.call_busy {
            return Ok(());
        }
        let controllable = selected.is_some();
        data.target = selected;
        data.audio = audio.label;
        data.can_route_pc = controllable && audio.to_pc;
        data.can_route_phone = controllable && audio.to_phone;
        data.can_connect = false;
        data.can_dial = !busy;
        data.can_answer = controllable && status == PhoneCallStatus::Incoming;
        data.can_end = controllable;
        data.calls = label.into();
        Ok(())
    }

    fn dial(&mut self, number: String) -> Result<()> {
        self.ensure_connected()?;
        if self.dial_pending.is_some() || self.active()?.2 {
            return Err("Другой звонок уже активен".into());
        }
        let result = self
            .line
            .DialWithResultAsync(&HSTRING::from(number), &HSTRING::new())
            .and_then(|op| op.join())
            .map_err(|e| {
                trace(format_args!("dial HRESULT=0x{:08X}", e.code().0));
                win(e)
            })?;
        let status = result.DialCallStatus().map_err(win)?;
        trace(format_args!("dial status={}", status.0));
        if status != PhoneCallOperationStatus::Succeeded {
            return Err(match status {
                PhoneCallOperationStatus::TimedOut => "Нет подтверждения набора · Проверьте iPhone",
                PhoneCallOperationStatus::ConnectionLost => "Связь с iPhone потеряна",
                PhoneCallOperationStatus::InvalidCallState => "Линия занята",
                _ => "Windows не смогла набрать номер",
            }
            .into());
        }
        self.dial_pending = Some(Instant::now() + Duration::from_secs(8));
        if let Ok(call) = result.DialedCall() {
            self.routing.dialed(&call);
        }
        Ok(())
    }

    fn act(&mut self, action: Action) -> Result<()> {
        let (control, expected) = match action {
            Action::Dial(number) => return self.dial(number),
            Action::Control(control, expected) => (control, expected),
            Action::Connect | Action::Release => return Err("Линия уже подключена".into()),
        };
        let (current, _, _) = self.active()?;
        let call = current.as_ref().ok_or("Звонок уже завершён")?;
        let state = call.Status().map_err(win)?;
        if target(call.CallId().map_err(win)?, state) != Some(expected) {
            return Err("Звонок изменился · Команда отменена".into());
        }
        if matches!(control, Control::RoutePc | Control::RoutePhone) {
            let target = if matches!(control, Control::RoutePc) {
                PhoneCallAudioDevice::LocalDevice
            } else {
                PhoneCallAudioDevice::RemoteDevice
            };
            self.routing.request(&self.transport, call, target);
            return Ok(());
        }
        let answer = matches!(control, Control::Answer);
        let result = if answer {
            if state != PhoneCallStatus::Incoming {
                return Err("Звонок больше не входящий".into());
            }
            call.AcceptIncomingAsync()
        } else if state == PhoneCallStatus::Incoming {
            call.RejectIncomingAsync()
        } else {
            call.EndAsync()
        }
        .map_err(win)?
        .join()
        .map_err(win)?;
        trace(format_args!("control answer={answer} status={}", result.0));
        if result == PhoneCallOperationStatus::Succeeded {
            if answer {
                self.routing.accepted(call);
            }
            Ok(())
        } else {
            Err("Windows не выполнила команду звонка".into())
        }
    }
}

pub(super) fn monitor(s: Shared, rx: mpsc::Receiver<Action>) {
    let mut calls: Option<Calls> = None;
    let connect = |automatic| {
        let key = phone_key()?;
        Calls::connect(&key, transport(&key)?, automatic)
    };
    let disconnected = |text: String| {
        let route = phone_key()
            .and_then(|key| transport(&key))
            .ok()
            .and_then(|d| d.AudioRoutingStatus().ok());
        let mut data = s.lock().unwrap();
        data.calls = text;
        data.can_connect = true;
        data.can_dial = false;
        data.target = None;
        data.displayed = None;
        data.call_busy = false;
        data.can_answer = false;
        data.can_end = false;
        data.audio = match route {
            Some(TransportDeviceAudioRoutingStatus::CanRouteToLocalDevice) => {
                "ПК поддерживает звук · Линия «Привета» отключена"
            }
            Some(TransportDeviceAudioRoutingStatus::CannotRouteToLocalDevice) => {
                "Сейчас Windows не может перевести звук на ПК"
            }
            _ => "Линия «Привета» отключена",
        }
        .into();
        data.can_route_pc = false;
        data.can_route_phone = false;
    };
    match connect(true) {
        Ok(mut line) => match line.update(&s) {
            Ok(()) => calls = Some(line),
            Err(e) => disconnected(e),
        },
        Err(e) => disconnected(e),
    }
    loop {
        match rx.recv_timeout(
            if calls
                .as_ref()
                .is_some_and(|c| c.current.is_some() || c.dial_pending.is_some())
            {
                Duration::from_millis(250)
            } else {
                Duration::from_millis(750)
            },
        ) {
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => (),
            Ok(Action::Connect) => match connect(false) {
                Ok(line) => calls = Some(line),
                Err(e) => disconnected(e),
            },
            Ok(Action::Release) => {
                if let Some(line) = calls.as_ref() {
                    let result = (|| -> Result<()> {
                        if line.dial_pending.is_some() || line.active()?.2 {
                            return Err("Сначала завершите звонок".into());
                        }
                        line.transport.UnregisterApp().map_err(win)?;
                        if line.transport.IsRegistered().map_err(win)? {
                            return Err("Windows не освободила линию".into());
                        }
                        Ok(())
                    })();
                    match result {
                        Ok(()) => {
                            calls = None;
                            disconnected("Линия освобождена · Сопряжение сохранено".into());
                        }
                        Err(e) => {
                            let mut data = s.lock().unwrap();
                            data.call_busy = false;
                            data.calls = e;
                        }
                    }
                }
                continue;
            }
            Ok(action) => {
                let result = calls.as_mut().map(|line| line.act(action));
                let mut data = s.lock().unwrap();
                data.call_busy = false;
                if let Some(Err(e)) = result {
                    data.calls = e;
                    continue;
                }
            }
        }
        if let Some(line) = calls.as_mut() {
            if let Err(e) = line.update(&s) {
                disconnected(e);
                calls = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn offline(state: Snapshot) -> (Phone, mpsc::Receiver<Action>) {
        let (calls, rx) = mpsc::channel();
        let phone = Phone {
            calls,
            state: Arc::new(Mutex::new(state)),
            mail: mpsc::channel().0,
            mail_busy: Arc::default(),
        };
        (phone, rx)
    }

    #[test]
    fn reject_service_codes_and_non_numbers() {
        assert_eq!(
            dial_number(" +1 (202) 555-0100 ").as_deref(),
            Some("+12025550100")
        );
        for bad in [
            "",
            "  ",
            "+",
            "12",
            "+01234",
            "12+34",
            "++123",
            "ext123",
            "tel:123",
            "*123#",
            "123,45",
            "123;456",
            "123\n",
            "123\0",
            "１２３",
            "1234567890123456",
        ] {
            assert!(dial_number(bad).is_none());
        }
    }

    #[test]
    fn dial_guard_rejects_busy_or_duplicate_requests() {
        let (phone, rx) = offline(Snapshot::default());
        phone.dial("5550100".into());
        assert!(rx.try_recv().is_err());
        phone.state.lock().unwrap().can_dial = true;
        phone.dial("555#".into());
        assert!(rx.try_recv().is_err());
        phone.dial("555-0100".into());
        phone.dial("555-0100".into());
        assert!(matches!(rx.try_recv(), Ok(Action::Dial(n)) if n == "5550100"));
        assert!(rx.try_recv().is_err());
        assert!(!phone.snapshot().can_dial);
    }

    #[test]
    fn incoming_actions_follow_the_last_displayed_call() {
        let first = target("first".into(), PhoneCallStatus::Incoming);
        let second = target("second".into(), PhoneCallStatus::Incoming);
        let (phone, rx) = offline(Snapshot {
            target: first.clone(),
            can_answer: true,
            can_end: true,
            ..Default::default()
        });
        phone.snapshot();
        phone.state.lock().unwrap().target = second.clone();
        phone.answer();
        phone.end();
        assert!(rx.try_recv().is_err());
        phone.snapshot();
        phone.answer();
        phone.answer();
        let Ok(Action::Control(Control::Answer, queued)) = rx.try_recv() else {
            panic!("expected bound answer command");
        };
        assert!(Some(queued.clone()) == second);
        assert!(Some(queued.clone()) != first);
        assert!(Some(queued) != target("second".into(), PhoneCallStatus::Talking));
        assert!(target(HSTRING::new(), PhoneCallStatus::Incoming).is_none());
        assert!(target("second".into(), PhoneCallStatus::Ended).is_none());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn talking_route_takes_priority_over_held_call() {
        for pair in [
            [PhoneCallStatus::Talking, PhoneCallStatus::Held],
            [PhoneCallStatus::Held, PhoneCallStatus::Talking],
        ] {
            assert_eq!(
                pair.into_iter().max_by_key(|s| call_priority(*s)),
                Some(PhoneCallStatus::Talking)
            );
        }
        assert!(call_priority(PhoneCallStatus::Incoming) > call_priority(PhoneCallStatus::Talking));
    }
}
