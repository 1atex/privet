//! Read-only check of default communications endpoints. No audio streams,
//! device names, persistent identifiers or telephony APIs are used for output.
use windows::{
    core::Result,
    Win32::{
        Media::Audio::{
            eCapture, eCommunications, eMultimedia, eRender, EDataFlow,
            Endpoints::IAudioEndpointVolume, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
            DEVICE_STATE_ACTIVE,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        },
    },
};

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed once on the current thread after CoInitializeEx succeeds.
        unsafe { CoUninitialize() };
    }
}

fn endpoint_id(device: &IMMDevice) -> Result<Vec<u16>> {
    // SAFETY: GetId returns an allocated NUL-terminated string. Copy only for
    // comparing the two roles in memory, then release the COM allocation.
    unsafe {
        let id = device.GetId()?;
        let result = id.as_wide().to_vec();
        CoTaskMemFree(Some(id.as_ptr().cast()));
        Ok(result)
    }
}

fn check(devices: &IMMDeviceEnumerator, flow: EDataFlow, label: &str) -> Result<bool> {
    // SAFETY: all interfaces are used in their originating apartment.
    // IAudioEndpointVolume only queries global mixer settings; no audio client.
    unsafe {
        let device = devices.GetDefaultAudioEndpoint(flow, eCommunications)?;
        let active = device.GetState()? == DEVICE_STATE_ACTIVE;
        let same = devices
            .GetDefaultAudioEndpoint(flow, eMultimedia)
            .and_then(|other| Ok(endpoint_id(&device)? == endpoint_id(&other)?))
            .map(|equal| if equal { "yes" } else { "no" })
            .unwrap_or("unknown");
        println!("{label}: active={active}, same_as_multimedia={same}");
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        let muted = volume.GetMute()?.as_bool();
        let level = volume.GetMasterVolumeLevelScalar()?;
        println!("{label}: muted={muted}, level={:.1}%", level * 100.0);
        Ok(active && !muted && level > 0.0)
    }
}

fn inspect() -> Result<bool> {
    // SAFETY: this standalone process initializes COM once on the main thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()? };
    let _apartment = Apartment;
    let devices: IMMDeviceEnumerator =
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? };
    let mut ok = true;
    for (flow, label) in [(eCapture, "Call input"), (eRender, "Call output")] {
        match check(&devices, flow, label) {
            Ok(ready) => ok &= ready,
            Err(error) => {
                eprintln!("{label}: HRESULT 0x{:08X}", error.code().0);
                ok = false;
            }
        }
    }
    Ok(ok)
}

fn main() {
    match inspect() {
        Ok(true) => {}
        Ok(false) => std::process::exit(1),
        Err(error) => {
            eprintln!("Core Audio: HRESULT 0x{:08X}", error.code().0);
            std::process::exit(2);
        }
    }
}
