#[cfg(windows)]
fn main() {
    use ancs_wire::{start, Update};
    use std::time::{Duration, Instant};
    let rx = start();
    let deadline = Instant::now() + Duration::from_secs(50);
    let mut seen = false;
    while let Ok(update) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        match update {
            Update::Status(s) => {
                println!("{s}");
                if s == "Уведомления подключены" && seen {
                    break;
                }
                if s == "Уведомления подключены" {
                    seen = true
                }
            }
            Update::Upsert { .. } => {
                println!("Получены атрибуты уведомления. Содержимое скрыто.");
                break;
            }
            _ => {}
        }
    }
    drop(rx);
    std::thread::sleep(Duration::from_secs(3));
    if !seen {
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main() {}
