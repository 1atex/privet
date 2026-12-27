//! Controlled power test. No display, input injection, clipboard or saved frames.
use anyhow::{Result, ensure};
use privet_core::{Client, Event};
use std::{
    sync::Arc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
fn main() -> Result<()> {
    let seconds: u64 = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "135".into())
        .parse()?;
    ensure!((5..=600).contains(&seconds));
    let frames = Arc::new(AtomicU64::new(0));
    let count = frames.clone();
    let client = Client::start(move |e| {
        if let Event::Frame(..) = e {
            count.fetch_add(1, Ordering::Relaxed);
        }
    });
    for _ in 0..seconds {
        std::thread::sleep(Duration::from_secs(1));
    }
    drop(client);
    let total = frames.load(Ordering::Relaxed);
    println!("{total} decoded frames");
    ensure!(total > 0);
    Ok(())
}
