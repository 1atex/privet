//! Register and remove a keyboard on the paired device. No typing or clipboard access.
use anyhow::Result;
use idevice::{IdeviceSocket, core_device::UniversalHidServiceClient};
use privet_core::device;
#[tokio::main]
async fn main() -> Result<()> {
    let _guard = device::guard()?;
    let p = device::find().await?;
    let (mut ad, mut rsd, _session) = device::open(&p).await?;
    let mut client: UniversalHidServiceClient<IdeviceSocket> = rsd.connect(&mut ad).await?;
    println!("Keyboard service connected");
    let mut keyboard = client.create_main_keyboard().await?;
    println!("Keyboard confirmed");
    client.remove_main_keyboard(&mut keyboard).await?;
    println!("Removed");
    Ok(())
}
