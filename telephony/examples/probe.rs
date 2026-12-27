//! Read-only API availability. Does not report identities, numbers or message contents.
use windows::{
    core::*,
    ApplicationModel::Calls::*,
    Devices::{
        Bluetooth::{Rfcomm::*, *},
        Enumeration::*,
    },
    Win32::System::WinRT::*,
};

fn report<T>(name: &str, result: Result<T>) -> Option<T> {
    match result {
        Ok(v) => {
            println!("{name}: available");
            Some(v)
        }
        Err(e) => {
            println!("{name}: {:08X}", e.code().0);
            None
        }
    }
}
fn list(selector: HSTRING) -> Result<DeviceInformationCollection> {
    DeviceInformation::FindAllAsyncAqsFilter(&selector)?.join()
}
fn phone() -> Result<()> {
    let selector = PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(
        PhoneLineTransport::Bluetooth,
    )?;
    let devices = list(selector)?;
    println!("BT phone transports: {}", devices.Size()?);
    for i in 0..devices.Size()? {
        let transport = PhoneLineTransportDevice::FromId(&devices.GetAt(i)?.Id()?)?;
        if let Some(value) = report("IsRegistered", transport.IsRegistered()) {
            println!("registered={value}");
        }
    }
    Ok(())
}
fn profiles() -> Result<()> {
    let target = std::env::var("PRIVET_BT_ADDRESS")
        .ok()
        .or_else(|| {
            std::fs::read_to_string(
                std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
                    .join("Privet/bluetooth.txt"),
            )
            .ok()
        })
        .map(|s| {
            s.trim()
                .trim_start_matches('\u{feff}')
                .to_ascii_lowercase()
                .replace([':', '-'], "")
        })
        .filter(|s| s.len() == 12 && s.bytes().all(|b| b.is_ascii_hexdigit()));
    let active = list(BluetoothDevice::GetDeviceSelectorFromPairingState(true)?)?;
    let mut keys = vec![];
    let mut phones = vec![];
    println!("BT paired: {}", active.Size()?);
    for i in 0..active.Size()? {
        let d = active.GetAt(i)?;
        let dev = BluetoothDevice::FromIdAsync(&d.Id()?)?.join()?;
        let is_phone = dev.ClassOfDevice()?.MajorClass()? == BluetoothMajorClass::Phone;
        if target.as_ref() == Some(&format!("{:012x}", dev.BluetoothAddress()?)) {
            if std::env::args_os().any(|a| a == "--discover-hfp") {
                let result = dev
                    .GetRfcommServicesForIdWithCacheModeAsync(
                        &RfcommServiceId::FromShortId(0x111f)?,
                        BluetoothCacheMode::Uncached,
                    )?
                    .join()?;
                println!(
                    "Live HFP discovery: error={} count={}",
                    result.Error()?.0,
                    result.Services()?.Size()?
                );
            }
            println!(
                "Bound device paired, phone={}, connected={}",
                is_phone,
                dev.ConnectionStatus()? == BluetoothConnectionStatus::Connected
            );
        }
        if is_phone && dev.ConnectionStatus()? == BluetoothConnectionStatus::Connected {
            keys.push(format!("{:012x}", dev.BluetoothAddress()?));
            phones.push(dev);
        }
    }
    println!("Connected classic phones: {}", keys.len());
    for (profile, selector) in ["HFP", "MAS"].into_iter().zip([
        PhoneLineTransportDevice::GetDeviceSelectorForPhoneLineTransport(
            PhoneLineTransport::Bluetooth,
        )?,
        RfcommDeviceService::GetDeviceSelector(&RfcommServiceId::FromShortId(0x1132)?)?,
    ]) {
        let devs = list(selector)?;
        let mut matches = 0;
        for j in 0..devs.Size()? {
            let item = devs.GetAt(j)?;
            let id = item
                .Id()?
                .to_string()
                .to_ascii_lowercase()
                .replace([':', '-'], "");
            if target.as_ref().is_some_and(|k| id.contains(k)) {
                println!(
                    "Bound {profile} access={:?}",
                    DeviceAccessInformation::CreateFromId(&item.Id()?)?
                        .CurrentStatus()?
                        .0
                );
                if profile == "HFP" {
                    println!(
                        "Bound line connected={:?}",
                        telephony::line_connected(&item.Id()?).map_err(|e| e.code())
                    );
                    let t = PhoneLineTransportDevice::FromId(&item.Id()?)?;
                    println!(
                        "Bound registered={:?}, routing={:?}",
                        t.IsRegistered(),
                        t.AudioRoutingStatus().map(|s| s.0)
                    );
                }
            }
            if keys.iter().any(|k| id.contains(k)) {
                matches += 1;
                if let Some(s) = report(
                    "service access",
                    DeviceAccessInformation::CreateFromId(&item.Id()?)
                        .and_then(|d| d.CurrentStatus()),
                ) {
                    println!("access result {}", s.0);
                }
            }
        }
        println!("Address matches: {matches}");
    }
    if let [phone] = phones.as_slice() {
        let services = phone
            .GetRfcommServicesForIdWithCacheModeAsync(
                &RfcommServiceId::FromShortId(0x1132)?,
                BluetoothCacheMode::Cached,
            )?
            .join()?;
        println!(
            "MAS result {} size {}",
            services.Error()?.0,
            services.Services()?.Size()?
        );
    }
    for (name, short) in [("MAS", 0x1132), ("PBAP", 0x112f), ("HFP AG", 0x111f)] {
        let selector =
            RfcommDeviceService::GetDeviceSelector(&RfcommServiceId::FromShortId(short)?)?;
        if let Some(services) = report(name, list(selector)) {
            println!("{name} services: {}", services.Size()?);
            if short == 0x1132 && services.Size()? == 1 {
                let id = services.GetAt(0)?.Id()?;
                let access = DeviceAccessInformation::CreateFromId(&id)?.CurrentStatus()?;
                println!("MAS access: {}", access.0);
            }
        }
    }
    Ok(())
}
fn main() {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED).unwrap() };
    report("PhoneLineTransportDevice", phone());
    report("IsCallActive", PhoneCallManager::IsCallActive());
    report(
        "PhoneCallStore",
        PhoneCallManager::RequestStoreAsync().and_then(|op| op.join()),
    );
    report("Rfcomm", profiles());
    unsafe { RoUninitialize() };
}
