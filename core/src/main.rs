use anyhow::Result;
use privet_core::device;
#[tokio::main]
async fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("battery") {
        println!("{}", privet_core::battery::snapshot().await?);
        return Ok(());
    }
    let _guard = device::guard()?;
    match std::env::args().nth(1).as_deref() {
        Some("audio-check") => {
            anyhow::ensure!(
                std::env::var("PRIVET_AUDIO_CHECK").as_deref() == Ok("1"),
                "Set PRIVET_AUDIO_CHECK=1 for the 30s null-output test"
            );
            tokio::time::timeout(
                std::time::Duration::from_secs(52),
                privet_core::check_output(),
            )
            .await??;
        }
        Some(mode @ ("mount" | "display")) => {
            let p = device::find().await?;
            let (mut ad, mut rsd, _session) = device::open(&p).await?;
            if mode == "mount" {
                if rsd
                    .services
                    .contains_key("com.apple.coredevice.displayservice")
                {
                    println!("DDI already available");
                } else {
                    idevice::cryptexd::install_ddi(&mut ad, &mut rsd, &device::ddi()?).await?;
                    println!("DDI mounted");
                }
            } else {
                for (key, svc) in &rsd.services {
                    for name in std::iter::once(key).chain(svc.features.iter().flatten()) {
                        if ["display", "brightness", "backlight", "screen", "curtain"]
                            .iter()
                            .any(|k| name.to_lowercase().contains(k))
                        {
                            println!("{name}");
                        }
                    }
                }
            }
        }
        Some("bind") => device::usb(true).await?,
        Some("wifi-off") => device::usb(false).await?,
        Some("video") => {
            use tokio::time::{Duration, timeout};
            let p = device::find().await?;
            let (mut ad, mut rsd, _session) = device::open(&p).await?;
            println!("RSD active");
            let mut media = privet_core::media::Media::start(&mut ad, &mut rsd).await?;
            let mut count = 0;
            let mut lit = 0;
            let run = timeout(
                Duration::from_secs(7),
                media.frames(|frame| {
                    count += 1;
                    if frame.iter().step_by(128).any(|p| *p > 24) {
                        lit += 1;
                    }
                }),
            )
            .await;
            media.stop().await;
            println!("Frames {count}, with visible pixels {lit}");
            if let Ok(result) = run {
                result?
            }
            anyhow::ensure!(count > 0, "No decoded frames");
        }
        Some("probe") => {
            device::ddi()?;
            println!("DDI cache OK");
            device::find().await?;
            println!("Matched paired device via Bonjour and verified session");
        }
        _ => println!("privet-core: bind | wifi-off | probe | mount | display | battery | video"),
    }
    Ok(())
}
