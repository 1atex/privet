//! Query only PBAP PhonebookSize, never vCards.
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};

fn main() -> Result<(), String> {
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| "WinRT unavailable")?;
    let result = telephony::probe_sizes();
    unsafe { RoUninitialize() };
    result
}
