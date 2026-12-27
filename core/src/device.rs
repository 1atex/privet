use anyhow::{Context, Result, bail, ensure};
use idevice::{
    IdeviceService,
    core_device_proxy::CoreDeviceProxy,
    cryptexd::Cryptex1Assets,
    lockdown::LockdownClient,
    provider::TcpProvider,
    rsd::RsdHandshake,
    tcp::handle::AdapterHandle,
    usbmuxd::{Connection, UsbmuxdAddr},
};
use mdns_sd::{ServiceDaemon, ServiceEvent};
use sha2::{Digest, Sha256};
use std::{
    fs,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::time::timeout;

const WIFI_DOMAIN: &str = "com.apple.mobile.wireless_lockdown";
fn hash(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.as_bytes()))
}
pub fn state() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_else(|| ".".into())).join("Privet")
}
pub fn pin() -> PathBuf {
    state().join("phone.sha256")
}
fn selected() -> Result<String> {
    let digest = fs::read_to_string(pin())
        .context("Сначала подключите iPhone по USB и запустите привязку")?;
    let dir =
        PathBuf::from(std::env::var_os("ProgramData").unwrap_or_else(|| "C:\\ProgramData".into()))
            .join("Apple/Lockdown");
    for file in fs::read_dir(dir)?.flatten() {
        if let Some(name) = file.path().file_stem().and_then(|x| x.to_str())
            && hash(name) == digest.trim()
        {
            return Ok(name.to_string());
        }
    }
    bail!("У Apple Mobile Device нет выбранной пары")
}
pub async fn usb(enable: bool) -> Result<()> {
    let addr = UsbmuxdAddr::default();
    let mut mux = addr.connect(1).await?;
    let devs: Vec<_> = mux
        .get_devices()
        .await?
        .into_iter()
        .filter(|d| matches!(d.connection_type, Connection::Usb))
        .collect();
    ensure!(devs.len() == 1, "Подключите один доверенный iPhone по USB");
    let dev = &devs[0];
    let record = addr.connect(2).await?.get_pair_record(&dev.udid).await?;
    let mut lock = LockdownClient::connect(&dev.to_provider(addr, "Privet")).await?;
    lock.start_session(&record).await?;
    ensure!(
        lock.get_value(Some("ProductType"), None).await?.as_string() == Some("iPhone18,1"),
        "Ожидался iPhone 17 Pro"
    );
    if !enable {
        ensure!(dev.udid == selected()?, "Подключён другой iPhone");
    }
    lock.set_value("EnableWifiConnections", enable.into(), Some(WIFI_DOMAIN))
        .await?;
    ensure!(
        lock.get_value(Some("EnableWifiConnections"), Some(WIFI_DOMAIN))
            .await?
            .as_boolean()
            == Some(enable),
        "Не удалось изменить режим Wi-Fi"
    );
    if enable {
        fs::create_dir_all(state())?;
        if selected().ok().as_ref() != Some(&dev.udid) {
            let _ = fs::remove_file(state().join("bluetooth.txt"));
        }
        fs::write(pin(), hash(&dev.udid))?;
        bluetooth(&mut lock).await;
    }
    lock.stop_session().await?;
    println!("Wi-Fi: {enable}");
    Ok(())
}
pub fn ddi() -> Result<Cryptex1Assets> {
    load_ddi(&state().join("DDI"))
}
fn load_ddi(dir: &Path) -> Result<Cryptex1Assets> {
    let manifest: plist::Dictionary = plist::from_file(dir.join("BuildManifest.plist"))?;
    let id = idevice::tss::select_cryptex_build_identity(&manifest)?.clone();
    Ok(Cryptex1Assets::from_parts(
        fs::read(dir.join("Image.dmg"))?,
        fs::read(dir.join("Image.dmg.trustcache"))?,
        fs::read(dir.join("Image.dmg.cryptex_info"))?,
        fs::read(dir.join("Image.dmg.root_hash"))?,
        id,
    ))
}
async fn verify(ip: Ipv4Addr, udid: &str) -> Result<TcpProvider> {
    ensure!(
        ip.is_private() || ip.is_link_local(),
        "Требуется локальная сеть"
    );
    let mut mux = UsbmuxdAddr::default().connect(3).await?;
    let pairing_file = mux
        .get_pair_record(udid)
        .await
        .context("Apple Mobile Device не вернул запись пары")?;
    let p = TcpProvider {
        addr: ip.into(),
        scope_id: None,
        pairing_file,
        label: "Privet".into(),
    };
    let mut lockdown = LockdownClient::connect(&p).await?;
    lockdown
        .start_session(&p.pairing_file)
        .await
        .context("Проверка доверенной пары")?;
    ensure!(
        lockdown
            .get_value(Some("UniqueDeviceID"), None)
            .await?
            .as_string()
            == Some(udid),
        "Устройство изменилось"
    );
    bluetooth(&mut lockdown).await;
    lockdown.stop_session().await?;
    Ok(p)
}
async fn bluetooth(lockdown: &mut LockdownClient) {
    if let Ok(bt) = lockdown.get_value(Some("BluetoothAddress"), None).await {
        let address = bt
            .as_string()
            .unwrap_or("")
            .replace(':', "")
            .to_ascii_uppercase();
        if address.len() == 12
            && address.bytes().all(|b| b.is_ascii_hexdigit())
            && address != "000000000000"
        {
            let _ = fs::write(state().join("bluetooth.txt"), address);
        }
    }
}
pub fn guard() -> Result<fs::File> {
    fs::create_dir_all(state())?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state().join("session.lock"))?;
    file.try_lock().context("Уже есть сеанс CoreDevice")?;
    Ok(file)
}
// A pause or stop can cancel find() at either await point. Stop the independently
// running mDNS daemon on cancellation as well as normal return and errors.
struct Discovery(ServiceDaemon);
impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.0.shutdown();
    }
}

pub async fn find() -> Result<TcpProvider> {
    let id = selected()?;
    let launch_ip = std::env::args_os().find_map(|s| {
        s.to_str()?
            .strip_prefix("--ip=")
            .map(std::ffi::OsString::from)
    });
    if let Some(raw) = launch_ip.or_else(|| std::env::var_os("PRIVET_IP")) {
        return verify(raw.to_string_lossy().parse()?, &id).await;
    }
    let daemon = Discovery(ServiceDaemon::new()?);
    let events = daemon.0.browse("_apple-mobdev2._tcp.local.")?;
    timeout(Duration::from_secs(8), async {
        while let Ok(event) = events.recv_async().await {
            if let ServiceEvent::ServiceResolved(info) = event {
                for ip in info.get_addresses_v4() {
                    if let Ok(Ok(p)) = timeout(Duration::from_secs(3), verify(ip, &id)).await {
                        return Ok(p);
                    }
                }
            }
        }
        bail!("Поиск Bonjour остановлен")
    })
    .await
    .context("Не найден доверенный iPhone по Wi-Fi")?
}
pub struct Session(
    LockdownClient,
    tokio::task::JoinHandle<()>,
    #[allow(dead_code)] fs::File,
);
impl Drop for Session {
    fn drop(&mut self) {
        self.1.abort();
    }
}
// A diagnostic query can borrow an existing heartbeat. Starting another
// heartbeat on the same pair can interrupt a running mirror.
pub async fn keep_alive(p: &TcpProvider) -> Result<Option<(Session, bool)>> {
    use idevice::provider::IdeviceProvider;
    let owner = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(state().join("heartbeat.lock"))?;
    match owner.try_lock() {
        Ok(()) => (),
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(e) => return Err(e.into()),
    }
    let mut lock = LockdownClient::connect(p).await?;
    let legacy = lock.start_session(&p.pairing_file).await?;
    let (hb_port, hb_ssl) = lock.start_service("com.apple.mobile.heartbeat").await?;
    let mut heartbeat = p.connect(hb_port).await?;
    if hb_ssl {
        heartbeat.start_session(&p.pairing_file, legacy).await?;
    }
    let task = tokio::spawn(async move {
        let mut heartbeat = idevice::heartbeat::HeartbeatClient::new(heartbeat);
        while heartbeat.get_marco(45).await.is_ok() {
            if heartbeat.send_polo().await.is_err() {
                break;
            }
        }
    });
    Ok(Some((Session(lock, task, owner), legacy)))
}
pub async fn open(p: &TcpProvider) -> Result<(AdapterHandle, RsdHandshake, Session)> {
    use idevice::provider::IdeviceProvider;
    let (mut session, legacy) = keep_alive(p).await?.context("Сеанс диагностики занят")?;
    let lock = &mut session.0;
    let (port, ssl) = lock
        .start_service(CoreDeviceProxy::service_name())
        .await
        .context("CoreDeviceProxy port")?;
    let mut channel = p.connect(port).await?;
    if ssl {
        channel
            .start_session(&p.pairing_file, legacy)
            .await
            .context("CoreDeviceProxy TLS")?;
    }
    let proxy = CoreDeviceProxy::new(idevice::Idevice::new(
        Box::new(tokio::io::BufWriter::new(
            channel.get_socket().context("missing socket")?,
        )),
        "Privet",
    ))
    .await
    .context("CDTunnel handshake")?;
    let port = proxy.tunnel_info().server_rsd_port;
    let mut handle = proxy.create_software_tunnel()?.to_async_handle();
    let stream = handle.connect(port).await?;
    let rsd = RsdHandshake::new(stream)
        .await
        .context("Запуск Remote Service Discovery")?;
    Ok((handle, rsd, session))
}
