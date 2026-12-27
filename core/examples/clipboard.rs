//! Run manually, with the viewer closed. A write requires explicit opt-in.
use anyhow::{Result, ensure};
use privet_core::{Client, Event, Input, Transfer};
use std::{sync::mpsc, time::Duration};

fn main() -> Result<()> {
    if std::env::args().nth(1).as_deref() == Some("--check-service") {
        let _guard = privet_core::device::guard()?;
        return tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(async {
                tokio::time::timeout(Duration::from_secs(17), async {
                    let p = privet_core::device::find().await?;
                    let (mut ad, mut rsd, _session) = privet_core::device::open(&p).await?;
                    let _board: idevice::core_device::PasteboardServiceClient<
                        idevice::IdeviceSocket,
                    > = rsd.connect(&mut ad).await?;
                    println!("Pasteboard service handshake OK");
                    Ok(())
                })
                .await?
            });
    }
    ensure!(
        std::env::args().nth(1).as_deref() == Some("--replace-iphone-clipboard"),
        "Rerun with --replace-iphone-clipboard to overwrite the general pasteboard on the paired iPhone"
    );
    let (tx, rx) = mpsc::channel();
    let first = std::sync::atomic::AtomicBool::new(true);
    let client = Client::start(move |evt| match evt {
        Event::Frame(..) if first.swap(false, std::sync::atomic::Ordering::Relaxed) => {
            let _ = tx.send(Ok(None));
        }
        Event::Clipboard(outcome) => {
            let _ = tx.send(outcome);
        }
        Event::Status(msg) => println!("{msg}"),
        _ => (),
    });
    let recv = || -> Result<Option<String>> {
        rx.recv_timeout(Duration::from_secs(18))?
            .map_err(anyhow::Error::msg)
    };
    recv()?;
    let text = "Привет 👋";
    client.send(Input::Clipboard(Transfer::Send {
        text: text.into(),
        insert: false,
    }));
    ensure!(recv()?.is_none(), "Expected SET");
    println!("SET and verification OK");
    client.send(Input::Clipboard(Transfer::Receive { selection: false }));
    ensure!(
        recv()?.as_deref() == Some(text),
        "Unexpected data, contents omitted"
    );
    println!("Independent PULL OK");
    Ok(())
}
