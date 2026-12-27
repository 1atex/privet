#![windows_subsystem = "windows"]
// No connect, unpair, phone numbers or access to call history.
use std::{
    io::Write,
    path::PathBuf,
    time::{Duration, Instant},
};
use windows::{
    core::*,
    ApplicationModel::{Calls::*, Core::*},
    Devices::Enumeration::*,
    Foundation::{IPropertyValue, TypedEventHandler},
    Security::Authorization::AppCapabilityAccess::AppCapability,
    Storage::ApplicationData,
    Win32::System::WinRT::*,
    UI::Core::*,
};
use windows_collections::IIterable;
use windows_future::AsyncStatus;

fn folder() -> Result<PathBuf> {
    Ok(PathBuf::from(
        ApplicationData::Current()?
            .LocalFolder()?
            .Path()?
            .to_string(),
    ))
}
fn log(msg: impl std::fmt::Display) {
    if let Ok(path) = folder() {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path.join("check.log"))
        {
            let _ = writeln!(f, "{msg}");
        }
    }
}
fn check(window: Option<&CoreWindow>) -> Result<()> {
    for name in ["phoneCall", "phoneLineTransportManagement"] {
        let v = AppCapability::Create(&HSTRING::from(name)).and_then(|c| c.CheckAccess());
        log(format_args!(
            "{name}={:?}",
            v.map(|a| a.0).map_err(|e| e.code())
        ));
    }
    let raw = std::fs::read_to_string(folder()?.join("target.txt")).unwrap_or_default();
    let target = raw.trim().to_ascii_lowercase();
    if target.len() != 12 || !target.bytes().all(|c| c.is_ascii_hexdigit()) {
        log("no target");
        return Ok(());
    }
    let selector = PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(
        PhoneLineTransport::Bluetooth,
    )?;
    let prop = h!("System.Devices.PhoneLineTransportDevice.Connected");
    let props: IIterable<HSTRING> = vec![prop.clone()].into();
    let devices =
        DeviceInformation::FindAllAsyncAqsFilterAndAdditionalProperties(&selector, &props)?
            .join()?;
    let mut matched = vec![];
    for idx in 0..devices.Size()? {
        let device = devices.GetAt(idx)?;
        let id = device
            .Id()?
            .to_string()
            .to_ascii_lowercase()
            .replace([':', '-'], "");
        if id.contains(&target) {
            matched.push(device);
        }
    }
    log(format_args!("matches={}", matched.len()));
    let [d] = matched.as_slice() else {
        return Ok(());
    };
    let conn = d
        .Properties()?
        .Lookup(prop)
        .and_then(|p| p.cast::<IPropertyValue>()?.GetBoolean());
    log(format_args!(
        "line_connected={:?}",
        conn.map_err(|e| e.code())
    ));
    let id = d.Id()?;
    let t = PhoneLineTransportDevice::FromId(&id)?;
    let access = DeviceAccessInformation::CreateFromId(&id)?.CurrentStatus()?;
    log(format_args!(
        "registered={} route={} device_access={}",
        t.IsRegistered()?,
        t.AudioRoutingStatus()?.0,
        access.0
    ));
    let end = Instant::now() + Duration::from_secs(8);
    let pump = || -> Result<()> {
        if let Some(w) = window {
            w.Dispatcher()?
                .ProcessEvents(CoreProcessEventsOption::ProcessAllIfPresent)?;
        } else {
            use windows::Win32::UI::WindowsAndMessaging::*;
            unsafe {
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(10));
        Ok(())
    };
    if let Some(w) = window {
        while !w.Visible()? && Instant::now() < end {
            pump()?;
        }
        log(format_args!("corewindow_visible={}", w.Visible()?));
    }
    let op = t.RequestAccessAsync()?;
    while op.Status()? == AsyncStatus::Started && Instant::now() < end {
        pump()?;
    }
    if op.Status()? == AsyncStatus::Started {
        op.Cancel()?;
        log("access timeout");
        return Ok(());
    }
    let access = op.GetResults()?;
    log(format_args!("transport_access={}", access.0));
    if access == DeviceAccessStatus::Allowed
        && !t.IsRegistered()?
        && folder()?.join("test-registration").is_file()
    {
        t.RegisterApp()?;
        log(format_args!(
            "register returned; immediate={:?}",
            t.IsRegistered().ok()
        ));
        for _ in 0..200 {
            pump()?;
        }
        let fresh = PhoneLineTransportDevice::FromId(&id)?;
        log(format_args!(
            "after 2s same={:?} fresh={:?}",
            t.IsRegistered().ok(),
            fresh.IsRegistered().ok()
        ));
        if t.IsRegistered()? || fresh.IsRegistered()? {
            if folder()?.join("connect").is_file() {
                let result = t.ConnectAsync().and_then(|op| op.join());
                log(format_args!(
                    "connect={:?} route={:?}",
                    result.map_err(|e| e.code()),
                    t.AudioRoutingStatus().map(|s| s.0).ok()
                ));
            }
            t.UnregisterApp()?;
            log(format_args!("after unregister={:?}", t.IsRegistered().ok()));
        }
    }
    Ok(())
}
fn run(window: Option<&CoreWindow>) {
    log(if window.is_some() { "UWP" } else { "Desktop" });
    if let Err(e) = check(window) {
        log(format_args!("error={:?}", e.code()));
    }
    log("done");
}

#[implement(IFrameworkViewSource)]
struct Source;
impl IFrameworkViewSource_Impl for Source_Impl {
    fn CreateView(&self) -> Result<IFrameworkView> {
        Ok(View.into())
    }
}
#[implement(IFrameworkView)]
struct View;
impl IFrameworkView_Impl for View_Impl {
    fn Initialize(&self, view: Ref<CoreApplicationView>) -> Result<()> {
        view.ok()?.Activated(&TypedEventHandler::new(|_, _| {
            CoreWindow::GetForCurrentThread()?.Activate()
        }))?;
        Ok(())
    }
    fn SetWindow(&self, _: Ref<CoreWindow>) -> Result<()> {
        Ok(())
    }
    fn Load(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
    fn Run(&self) -> Result<()> {
        let w = CoreWindow::GetForCurrentThread()?;
        w.Dispatcher()?
            .ProcessEvents(CoreProcessEventsOption::ProcessAllIfPresent)?;
        run(Some(&w));
        Ok(())
    }
    fn Uninitialize(&self) -> Result<()> {
        Ok(())
    }
}
fn main() -> Result<()> {
    let desktop = std::env::args_os().any(|a| a == "--desktop");
    unsafe {
        RoInitialize(if desktop {
            RO_INIT_SINGLETHREADED
        } else {
            RO_INIT_MULTITHREADED
        })?;
    }
    if desktop {
        run(None);
    } else {
        let source: IFrameworkViewSource = Source.into();
        CoreApplication::Run(&source)?;
    }
    unsafe {
        RoUninitialize();
    }
    Ok(())
}
