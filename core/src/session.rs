use crate::{
    audio::Audio,
    control::{Controls, Input},
    device,
    media::Media,
};
use anyhow::{Result, bail};
use idevice::{
    core_device::CoreDeviceServiceClient, rsd::RsdHandshake, tcp::handle::AdapterHandle,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    io::Write,
    sync::{Arc, Mutex},
    thread,
};
use tokio::{
    sync::{Notify, watch},
    time::{Duration, Instant, sleep, timeout},
};

pub enum Event {
    Status(&'static str),
    Frame(Vec<u8>, u32),
    Clipboard(crate::ClipboardResult),
    Audio(&'static str),
    Keyboard(bool),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Settings {
    manual: bool,
    hidden: bool,
    audio: bool,
}
impl Settings {
    fn paused(self) -> bool {
        self.manual || self.hidden
    }
}
#[derive(Default)]
struct Queue {
    // Closed until the first frame of this session. A disconnected client
    // must not retain input or clipboard contents for a later connection.
    pending: Mutex<Option<VecDeque<Input>>>,
    ready: Notify,
    stop: Notify,
    settings: tokio::sync::watch::Sender<Settings>,
}
impl Queue {
    fn open(&self, expected: Settings) {
        let current = self.settings.borrow();
        if !current.paused() && *current == expected {
            *self.pending.lock().unwrap() = Some(VecDeque::new());
        }
    }
    fn close(&self) {
        *self.pending.lock().unwrap() = None;
    }
    fn change(&self, edit: impl FnOnce(&mut Settings)) {
        self.settings.send_if_modified(|settings| {
            let before = *settings;
            edit(settings);
            if before == *settings {
                return false;
            }
            self.close();
            true
        });
    }
    fn push(&self, input: Input) {
        let mut slot = self.pending.lock().unwrap();
        let Some(q) = slot.as_mut() else { return };
        if matches!(input, Input::Move(_)) && matches!(q.back(), Some(Input::Move(_))) {
            q.pop_back();
        }
        if matches!(
            input,
            Input::ReleaseKeys | Input::Key(_, false) | Input::Keyboard(_)
        ) && q.back() == Some(&input)
        {
            return;
        }
        if q.len() >= 48
            && !matches!(
                input,
                Input::Up(_)
                    | Input::Clipboard(_)
                    | Input::ReleaseKeys
                    | Input::Key(_, false)
                    // Dropping a keyboard change would also corrupt later text.
                    | Input::Chord { modifier: 0xe0, key: 0x2c, shift: false }
                    | Input::Keyboard(_)
            )
        {
            return;
        }
        q.push_back(input);
        self.ready.notify_one();
    }
    async fn next(&self) -> Input {
        loop {
            if let Some(cmd) = self
                .pending
                .lock()
                .unwrap()
                .as_mut()
                .and_then(VecDeque::pop_front)
            {
                return cmd;
            }
            self.ready.notified().await;
        }
    }
}

// Do not reserve the process-wide tunnel or truncate the owner's log while
// paused. A CLI diagnostic may temporarily own the lock when we resume.
async fn ready_session<G>(
    q: &Queue,
    changes: &mut watch::Receiver<Settings>,
    owner: &mut Option<G>,
    mut acquire: impl FnMut() -> Result<G>,
    status: impl Fn(&'static str),
) -> Option<Settings> {
    loop {
        let settings = *changes.borrow_and_update();
        if settings.paused() {
            *owner = None;
            status(if settings.manual {
                "Пауза · Ctrl+P"
            } else {
                "Автопауза"
            });
            tokio::select! {
                biased;
                _ = q.stop.notified() => return None,
                _ = changes.changed() => continue,
            }
        }
        if owner.is_none() {
            match acquire() {
                Ok(guard) => *owner = Some(guard),
                Err(_) => {
                    status("Сеанс занят · повтор через 2 с");
                    tokio::select! {
                        biased;
                        _ = q.stop.notified() => return None,
                        _ = changes.changed() => continue,
                        _ = sleep(Duration::from_secs(2)) => continue,
                    }
                }
            }
        }
        return Some(settings);
    }
}

pub struct Client {
    queue: Arc<Queue>,
    worker: Option<thread::JoinHandle<()>>,
}
impl Client {
    pub fn toggle_pause(&self) {
        self.queue.change(|s| {
            s.manual = !s.manual;
            if s.manual {
                s.audio = false;
            }
        });
    }
    pub fn stopped(&self) -> bool {
        self.queue.settings.borrow().manual
    }
    pub fn set_hidden(&self, hidden: bool) {
        self.queue.change(|s| s.hidden = hidden);
    }
    pub fn set_audio(&self, audio: bool) {
        self.queue.change(|s| {
            if !s.manual {
                s.audio = audio;
            }
        });
    }
    pub fn audio_enabled(&self) -> bool {
        self.queue.settings.borrow().audio
    }
    pub fn toggle_audio(&self) {
        self.set_audio(!self.audio_enabled());
    }
    pub fn send(&self, input: Input) {
        self.queue.push(input)
    }
    pub fn start(emit: impl Fn(Event) + Send + 'static) -> Self {
        Self::start_with_pause(false, emit)
    }
    pub fn start_with_pause(initially_paused: bool, emit: impl Fn(Event) + Send + 'static) -> Self {
        let queue = Arc::new(Queue::default());
        let q = queue.clone();
        if initially_paused || std::env::args_os().any(|a| a == "--paused") {
            queue.settings.send_modify(|s| s.manual = true);
        } else if std::env::args_os().any(|a| a == "--audio") {
            queue.settings.send_modify(|s| s.audio = true);
        }
        let mut pause = q.settings.subscribe();
        let worker = thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                emit(Event::Status("Ошибка запуска"));
                return;
            };
            let start = Instant::now();
            let record_to = |log: &Option<std::fs::File>, s: &str| {
                if let Some(mut f) = log.as_ref() {
                    let _ = writeln!(f, "{}s {s}", start.elapsed().as_secs());
                }
            };
            let mut owner = None;
            let acquire = || {
                let guard = device::guard()?;
                let log = std::fs::File::create(device::state().join("session.log")).ok();
                Ok((guard, log))
            };
            rt.block_on(async {
                let mut retry=1;
                while let Some(settings) = ready_session(&q, &mut pause, &mut owner, acquire, |s| emit(Event::Status(s))).await {
                    let record = |s: &str| record_to(&owner.as_ref().unwrap().1, s);
                    let status=|s:&'static str|{record(s);emit(Event::Status(s))};
                    let begin=Instant::now();
                    let prepared=tokio::select!{
                        biased;
                        _=q.stop.notified()=>break,
                        _=pause.changed()=>{retry=1;continue},
                        r=timeout(Duration::from_secs(30),prepare(status,settings.audio))=>r
                    };
                    if let Ok(Ok((mut ad,rsd,_session,mut media,mut controls,mut audio)))=prepared {
                        let mut clipboard_ad=ad.clone();
                        let mut clipboard_rsd=rsd.clone();
                        status("Ждём первый кадр");
                        let rotation=Cell::new(0);
                        let first_frame=Notify::new();
                        let new_frame=Notify::new();
                        let mut count=0u64;
                        let mut stamp=Instant::now();
                        let mut finishing=false;
                        let mut changed=false;
                        if let Some(stream) = audio.as_ref() {
                            record(stream.status);
                            emit(Event::Audio("Звук iPhone включён"));
                        }
                        tokio::select!{
                            biased;
                            _=q.stop.notified()=>finishing=true,
                            _=pause.changed()=>changed=true,
                            _=async{
                                if let Some(stream)=audio.as_mut(){
                                    let _=(&mut stream.task).await;
                                }else{std::future::pending::<()>().await}
                            }=>{
                                q.change(|s|s.audio=false);
                                record("Audio stopped");
                                emit(Event::Audio("Звук отключён · ошибка потока"));
                            }
                            _=media.frames(|pixels|{
                                count+=1;
                                new_frame.notify_one();
                                if count==1{q.open(settings);first_frame.notify_one();}
                                if count==1 || stamp.elapsed()>=Duration::from_secs(15){
                                    stamp=Instant::now();record(&format!("BGRA {count}"));
                                }
                                emit(Event::Frame(pixels,rotation.get()));
                            })=>record("video stopped"),
                            _=orientation(&mut ad,&rsd,&rotation,&new_frame,&record)=>(),
                            // A static screen is allowed to stop producing frames. After
                            // startup Media::pump monitors RTCP and RTP packet liveness.
                            Err(_)=timeout(Duration::from_secs(20), first_frame.notified())=>record("first frame timeout"),
                            _=async{
                                loop{
                                    let Ok(input)=controls.next_input(q.next()).await else {break};
                                    if let Input::Keyboard(enabled)=input {
                                        let attached=matches!(timeout(Duration::from_secs(4),controls.dispatch(Input::Keyboard(enabled))).await,Ok(Ok(())));
                                        if enabled{
                                            record(if attached{"Keyboard attached"}else{"Keyboard unavailable"});
                                            emit(Event::Keyboard(attached));
                                        }
                                        if !attached && !matches!(timeout(Duration::from_secs(1),controls.detach()).await,Ok(Ok(()))){
                                            // The keyboard may still be registered. Do not send
                                            // additional keys on a partially detached service.
                                            break;
                                        }
                                        continue;
                                    }
                                    if let Input::Clipboard(request)=input {
                                        let had_keyboard = controls.keyboard.is_some();
                                        let response=timeout(Duration::from_secs(5),crate::clipboard::execute(
                                            request,&mut controls,&mut clipboard_ad,&mut clipboard_rsd
                                        )).await;
                                        let reset = response.is_err() || (!had_keyboard && controls.keyboard.is_some())
                                            || (matches!(response, Ok(Err(_)))
                                            && !matches!(timeout(Duration::from_millis(500),controls.release_keys()).await,Ok(Ok(()))));
                                        emit(Event::Clipboard(response.unwrap_or(Err("Нет ответа буфера iPhone"))));
                                        if reset {
                                            emit(Event::Keyboard(false));
                                            if !matches!(timeout(Duration::from_millis(500),controls.detach()).await,Ok(Ok(()))){
                                                break;
                                            }
                                        }
                                        continue;
                                    }
                                    if !matches!(timeout(Duration::from_secs(8),controls.dispatch(input)).await,Ok(Ok(()))){break}
                                }
                            }=>record("HID stopped"),
                        }
                        q.close();
                        status("Сеанс завершён");
                        drop(audio);
                        // Independent sockets. Do not leave the encoder running
                        // while a slow input service is releasing its state.
                        let _=tokio::join!(
                            media.stop(),
                            timeout(Duration::from_millis(900),controls.release())
                        );
                        if finishing {break}
                        if changed || pause.has_changed().unwrap_or(true){retry=1;continue}
                        if count>0 && begin.elapsed()>Duration::from_secs(35){retry=1;}
                    } else if settings.audio {
                        q.change(|s|s.audio=false);
                        record("Audio session unavailable");
                        emit(Event::Audio("Нет звука · возврат к видео"));
                        continue;
                    } else if prepared.is_err(){status("Нет ответа iPhone");}
                    else {record("retry");}
                    tokio::select!{ _=q.stop.notified()=>break, _=pause.changed()=>{retry=1;continue}, _=sleep(Duration::from_secs(retry))=>() }
                    retry=(retry*2).min(30);
                }
            });
            rt.shutdown_timeout(Duration::from_millis(300));
            if let Some((_, log)) = &owner {
                record_to(log, "closed");
            }
        });
        Self {
            queue,
            worker: Some(worker),
        }
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        self.queue.close();
        self.queue.stop.notify_one();
        if let Some(t) = self.worker.take() {
            let _ = t.join();
        }
    }
}
// Start consuming RTP immediately, including while video negotiates its own
// stream. A cancelled setup must also stop the audio receiver.
struct Playout {
    status: &'static str,
    task: tokio::task::JoinHandle<Result<()>>,
}
impl Drop for Playout {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn prepare(
    status: impl Fn(&'static str),
    with_audio: bool,
) -> Result<(
    AdapterHandle,
    RsdHandshake,
    device::Session,
    Media,
    Controls,
    Option<Playout>,
)> {
    if !device::pin().exists() {
        status("Нужна привязка по USB");
        bail!("bind")
    }
    status("Поиск по Wi-Fi");
    let p = device::find()
        .await
        .inspect_err(|_| status("Нет связи по Wi-Fi"))?;
    status("Запуск CoreDevice");
    let (mut ad, mut rsd, session) = device::open(&p)
        .await
        .inspect_err(|_| status("CoreDevice недоступен"))?;
    if !rsd
        .services
        .contains_key("com.apple.coredevice.displayservice")
    {
        status("Нужен DDI · mount");
        bail!("DDI")
    }
    status("Подключаем ввод");
    let hid = rsd
        .connect(&mut ad)
        .await
        .inspect_err(|_| status("Indigo недоступен"))?;
    let id = uuid::Uuid::new_v4();
    let audio = if with_audio {
        status("Подключаем звук");
        let mut audio = Audio::start(&mut ad, &mut rsd, id).await?;
        Some(Playout {
            status: audio.output_status(),
            task: tokio::spawn(async move { audio.play().await }),
        })
    } else {
        None
    };
    status("Запуск видео");
    let media = Media::start_session(&mut ad, &mut rsd, id)
        .await
        .inspect_err(|_| status("Нет видеопотока"))?;
    Ok((
        ad.clone(),
        rsd.clone(),
        session,
        media,
        Controls {
            hid,
            contact: None,
            held: None,
            keyboard: None,
            adapter: ad,
            rsd,
        },
        audio,
    ))
}
const DISPLAY_UPDATES: &str = "com.apple.coredevice.feature.displayinfoupdates";
const DISPLAY_INFO: &str = "com.apple.coredevice.feature.getdisplayinfo";

fn display_state(state: &plist::Value) -> Option<(u32, &'static str)> {
    let display = state
        .as_dictionary()?
        .get("displays")?
        .as_array()?
        .iter()
        .filter_map(plist::Value::as_dictionary)
        .find(|d| {
            d.get("displayId")
                .and_then(plist::Value::as_unsigned_integer)
                == Some(1)
        })?;
    let rotation = match display
        .get("currentOrientation")
        .and_then(plist::Value::as_string)
    {
        Some("rot90") => 90,
        Some("rot180") => 180,
        Some("rot270") => 270,
        _ => 0,
    };
    let light = match display
        .get("backlightState")
        .and_then(plist::Value::as_string)
    {
        Some("activeOn") => "panel activeOn",
        Some("off") => "panel off",
        _ => "panel other",
    };
    Some((rotation, light))
}

// idevice 0.1.69's streaming helper is crate-private. Use its CoreDevice v2
// envelope on the public RemoteXPC API only when deviceinfo advertises it.
fn display_request() -> idevice::xpc::XPCObject {
    use idevice::xpc::{Dictionary, XPCObject};
    idevice::xpc!({
        "CoreDevice.CoreDeviceDDIProtocolVersion": 2i64,
        "CoreDevice.action": XPCObject::Dictionary(Dictionary::new()),
        "CoreDevice.coreDeviceVersion": {
            "components": [629u64, 3u64],
            "originalComponentsCount": 2i64,
            "stringValue": "629.3",
        },
        "CoreDevice.deviceIdentifier": uuid::Uuid::new_v4().to_string(),
        "CoreDevice.featureIdentifier": DISPLAY_UPDATES,
        "CoreDevice.input": {
            "actualInput": XPCObject::Dictionary(Dictionary::new()),
            "streamProxy": {"sideChannel": uuid::Uuid::new_v4()},
        },
        "CoreDevice.invocationIdentifier": uuid::Uuid::new_v4().to_string(),
    })
}

fn display_batch(response: &plist::Value) -> Option<&[plist::Value]> {
    let status = response
        .as_dictionary()?
        .get("CoreDevice.XPCMessageKey.sideChannelStatus")?
        .as_dictionary()?;
    if status.contains_key("receivedError") || status.contains_key("finishStreaming") {
        return None;
    }
    Some(
        status
            .get("pushing")?
            .as_dictionary()?
            .get("elements")?
            .as_array()?
            .as_slice(),
    )
}

async fn monitor_display(
    ad: &mut AdapterHandle,
    port: u16,
    apply: &mut impl FnMut(&plist::Value) -> Option<()>,
) -> Option<()> {
    // Require a valid initial snapshot. Unsupported versions, a malformed
    // stream or a hung handshake must not disable the polling fallback.
    let mut xpc = timeout(Duration::from_secs(3), async {
        let mut xpc = idevice::RemoteXpcClient::new(ad.connect(port).await.ok()?)
            .await
            .ok()?;
        xpc.do_handshake().await.ok()?;
        xpc.send_object(display_request(), true).await.ok()?;
        loop {
            let response = xpc.recv_root().await.ok()?;
            if let Some(state) = display_batch(&response)?.last() {
                apply(state)?;
                return Some(xpc);
            }
        }
    })
    .await
    .ok()??;
    loop {
        let response = xpc.recv_root().await.ok()?;
        if let Some(state) = display_batch(&response)?.last() {
            apply(state)?;
        }
    }
}

async fn orientation(
    ad: &mut AdapterHandle,
    rsd: &RsdHandshake,
    rotation: &Cell<u32>,
    new_frame: &Notify,
    record: impl Fn(&str),
) {
    let read = async || -> Option<()> {
        let svc = rsd.services.get("com.apple.coredevice.deviceinfo")?;
        let mut prev = None;
        let mut apply = |state: &plist::Value| {
            let (angle, light) = display_state(state)?;
            rotation.set(angle);
            if prev != Some(light) {
                record(light);
                prev = Some(light);
            }
            Some(())
        };
        if svc
            .features
            .as_ref()
            .is_some_and(|fs| fs.iter().any(|f| f == DISPLAY_UPDATES))
        {
            record("orientation subscription");
            monitor_display(ad, svc.port, &mut apply).await;
        }
        record("orientation polling on frames");
        let mut info = CoreDeviceServiceClient::new(ad.connect(svc.port).await.ok()?)
            .await
            .ok()?;
        loop {
            let state = info
                .invoke_with_plist(DISPLAY_INFO, plist::Dictionary::new())
                .await
                .ok()?;
            apply(&state)?;
            // Coalesce all frames into a single permit. No polling timer
            // remains active on a still display after the last check.
            sleep(Duration::from_secs(5)).await;
            new_frame.notified().await;
        }
    };
    let mut read = read;
    read().await;
    record("orientation unavailable");
    std::future::pending::<()>().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn display_subscription_uses_v2_side_channel_and_empty_input() {
        use idevice::xpc::XPCObject;
        let req = display_request().to_dictionary().unwrap();
        assert_eq!(
            req.get("CoreDevice.featureIdentifier"),
            Some(&XPCObject::String(DISPLAY_UPDATES.to_owned()))
        );
        assert_eq!(
            req.get("CoreDevice.CoreDeviceDDIProtocolVersion"),
            Some(&XPCObject::Int64(2))
        );
        let XPCObject::Dictionary(input) = &req["CoreDevice.input"] else {
            panic!()
        };
        assert!(matches!(&input["actualInput"], XPCObject::Dictionary(d) if d.is_empty()));
        let XPCObject::Dictionary(proxy) = &input["streamProxy"] else {
            panic!()
        };
        assert!(matches!(proxy["sideChannel"], XPCObject::Uuid(_)));
    }

    #[test]
    fn newest_primary_display_snapshot_wins() {
        let response = idevice::xpc!({
            "CoreDevice.XPCMessageKey.sideChannelStatus": {
                "pushing": {"elements": [
                    {"displays": [{"displayId": 1u64, "currentOrientation": "rot0"}]},
                    {"displays": [
                        {"displayId": 9u64, "currentOrientation": "rot90"},
                        {"displayId": 1u64, "currentOrientation": "rot270", "backlightState":"off"}
                    ]}
                ]}
            }
        })
        .to_plist();
        let state = display_batch(&response).unwrap().last().unwrap();
        assert_eq!(display_state(state), Some((270, "panel off")));
        assert!(display_state(&response).is_none());
    }

    #[test]
    fn rejected_or_finished_display_stream_requests_fallback() {
        for value in [
            idevice::xpc!({"CoreDevice.error":"unsupported"}),
            idevice::xpc!({"CoreDevice.XPCMessageKey.sideChannelStatus":{"finishStreaming":true}}),
            idevice::xpc!({"CoreDevice.XPCMessageKey.sideChannelStatus":{"receivedError":"failed"}}),
        ] {
            assert!(display_batch(&value.to_plist()).is_none());
        }
    }

    #[test]
    fn manual_pause_is_independent_of_hidden_window() {
        let client = Client {
            queue: Arc::new(Queue::default()),
            worker: None,
        };
        let paused = || client.queue.settings.borrow().paused();
        assert!(!paused());
        client.set_hidden(true);
        assert!(paused());
        client.set_audio(true);
        assert!(paused());
        client.set_hidden(false);
        assert!(!paused() && client.audio_enabled());
        client.toggle_pause();
        assert!(client.stopped() && !client.audio_enabled());
        client.set_audio(true);
        assert!(!client.audio_enabled());
        client.set_hidden(true);
        client.set_hidden(false);
        client.set_audio(false);
        assert!(paused());
        client.toggle_pause();
        assert!(!paused());
    }

    #[test]
    fn key_release_survives_backpressure() {
        let q = Queue::default();
        q.open(Settings::default());
        for _ in 0..60 {
            q.push(Input::Key(4, true));
        }
        q.push(Input::Key(4, false));
        q.push(Input::ReleaseKeys);
        let mut slot = q.pending.lock().unwrap();
        let pending = slot.as_mut().unwrap();
        assert_eq!(pending.pop_back(), Some(Input::ReleaseKeys));
        assert_eq!(pending.pop_back(), Some(Input::Key(4, false)));
        assert_eq!(pending.len(), 48);
    }
    #[tokio::test]
    async fn language_switch_stays_ordered_when_input_is_backed_up() {
        let q = Queue::default();
        q.open(Settings::default());
        let next_layout = || Input::Chord {
            modifier: 0xe0,
            key: 0x2c,
            shift: false,
        };
        for _ in 0..48 {
            q.push(Input::Key(4, true));
        }
        q.push(Input::ReleaseKeys);
        q.push(next_layout());
        for _ in 0..48 {
            assert_eq!(q.next().await, Input::Key(4, true));
        }
        let slot = q.pending.lock().unwrap();
        let pending = slot.as_ref().unwrap();
        assert_eq!(pending.len(), 2);
        assert_eq!(pending[0], Input::ReleaseKeys);
        assert_eq!(pending[1], next_layout());
    }

    #[tokio::test]
    async fn coalesce_only_motion() {
        let q = Queue::default();
        q.open(Settings::default());
        q.push(Input::Down((0., 0.)));
        for i in 1..=100 {
            q.push(Input::Move((i as f32 / 100., 0.)));
        }
        q.push(Input::Up((1., 0.)));
        assert_eq!(q.next().await, Input::Down((0., 0.)));
        assert_eq!(q.next().await, Input::Move((1., 0.)));
        assert_eq!(q.next().await, Input::Up((1., 0.)));
    }

    #[tokio::test]
    async fn pause_discards_input_and_reopening_requires_a_fresh_frame() {
        let q = Queue::default();
        q.push(Input::Button("home".to_owned()));
        assert!(q.pending.lock().unwrap().is_none());
        q.open(Settings::default());
        q.push(Input::Key(4, true));
        q.push(Input::Clipboard(crate::Transfer::Cut));
        q.change(|s| s.hidden = true);
        q.open(Settings::default());
        q.push(Input::ReleaseKeys);
        assert!(q.pending.lock().unwrap().is_none());
        q.change(|s| s.hidden = false);
        q.push(Input::Button("lock".to_owned()));
        q.open(Settings::default());
        q.push(Input::Key(6, true));
        assert_eq!(q.next().await, Input::Key(6, true));
    }

    #[tokio::test]
    async fn pause_releases_owner_without_trying_to_connect_and_stop_interrupts_wait() {
        let q = Queue::default();
        let mut changes = q.settings.subscribe();
        q.change(|s| s.manual = true);
        let mut owner = Some(());
        let result = ready_session(
            &q,
            &mut changes,
            &mut owner,
            || panic!("paused session tried to acquire a lock"),
            |_| q.stop.notify_one(),
        )
        .await;
        assert!(result.is_none() && owner.is_none());
    }

    #[tokio::test]
    async fn busy_lock_is_cancellable_and_resume_acquires_fresh_owner() {
        let q = Queue::default();
        let mut changes = q.settings.subscribe();
        let mut owner = None;
        let result = ready_session(
            &q,
            &mut changes,
            &mut owner,
            || bail!("busy"),
            |_| q.stop.notify_one(),
        )
        .await;
        assert!(result.is_none());
        q.change(|s| s.hidden = true);
        let result = ready_session(
            &q,
            &mut changes,
            &mut owner,
            || Ok(42),
            |_| q.change(|s| s.hidden = false),
        )
        .await;
        assert_eq!(result, Some(Settings::default()));
        assert_eq!(owner, Some(42));
    }
}
