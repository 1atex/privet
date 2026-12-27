//! Opt-in Windows banners for the current ANCS session. Only an application
//! label reaches this module. Neither a sender nor a message is accepted.
use std::{
    collections::VecDeque,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use windows::{
    core::{Interface, HSTRING},
    ApplicationModel::AppInfo,
    Data::Xml::Dom::XmlDocument,
    Foundation::{DateTime, IReference, PropertyValue},
    Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED},
    UI::Notifications::{
        NotificationMirroring, NotificationSetting, ToastNotification, ToastNotificationManager,
    },
};

const GAP: Duration = Duration::from_secs(5);
const WINDOW: Duration = Duration::from_secs(60);
const UNAVAILABLE: &str = "Windows не смогла показать баннер";
const DISABLED: &str = "Разрешите уведомления «Привета» в параметрах Windows";

#[derive(Default)]
pub struct Toasts {
    enabled: bool,
    seen: VecDeque<u32>,
    sent: VecDeque<Instant>,
}

impl Toasts {
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_enabled(&mut self, value: bool) {
        self.enabled = value;
    }

    /// UIDs have meaning only within a subscription. Require another opt-in
    /// after disconnect, but preserve rate limits across reconnects.
    pub fn reset(&mut self) {
        self.enabled = false;
        self.seen.clear();
    }

    fn admit(&mut self, uid: u32, fresh: bool, now: Instant) -> bool {
        if self.seen.contains(&uid) {
            return false;
        }
        // Never replay suppressed notifications when banners are enabled.
        self.seen.push_front(uid);
        self.seen.truncate(512);
        if !self.enabled || !fresh {
            return false;
        }
        self.sent.retain(|t| now.duration_since(*t) < WINDOW);
        if self.sent.len() >= 4
            || self
                .sent
                .back()
                .is_some_and(|t| now.duration_since(*t) < GAP)
        {
            return false;
        }
        self.sent.push_back(now);
        true
    }

    pub fn notify(&mut self, uid: u32, app: &str, fresh: bool) -> Result<(), &'static str> {
        if !self.admit(uid, fresh, Instant::now()) {
            return Ok(());
        }
        let result = publish(app);
        if result.is_err() {
            self.enabled = false;
        }
        result
    }
}

fn xml(app: &str) -> String {
    // XML 1.0 disallows control characters and U+FFFE/U+FFFF. Strip bidi
    // overrides and line separators too, and keep the label on a single line.
    let mut label = String::new();
    for c in app.trim().chars().take(64) {
        match c {
            '&' => label.push_str("&amp;"),
            '<' => label.push_str("&lt;"),
            '>' => label.push_str("&gt;"),
            '"' => label.push_str("&quot;"),
            '\'' => label.push_str("&apos;"),
            '\u{fffe}' | '\u{ffff}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => (),
            _ if c.is_control() => (),
            _ => label.push(c),
        }
    }
    let label = if label.trim().is_empty() {
        "iPhone"
    } else {
        &label
    };
    format!(
        r#"<toast duration="short"><visual><binding template="ToastGeneric"><text>{label}</text><text>Новое уведомление на iPhone</text></binding></visual><audio silent="true"/></toast>"#
    )
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: constructed only after successful initialization on this UI thread.
        unsafe { RoUninitialize() };
    }
}

fn publish(app: &str) -> Result<(), &'static str> {
    // This is the Win32 UI thread. Release all WinRT interfaces before leaving
    // its apartment, including early exits when notifications are disabled.
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.map_err(|_| UNAVAILABLE)?;
    let _apartment = Apartment;
    let identity = AppInfo::Current()
        .and_then(|info| info.AppUserModelId())
        .map_err(|_| "Запустите установленное приложение «Привет»")?;
    let notifier =
        ToastNotificationManager::CreateToastNotifierWithId(&identity).map_err(|_| UNAVAILABLE)?;
    if notifier.Setting().map_err(|_| UNAVAILABLE)? != NotificationSetting::Enabled {
        return Err(DISABLED);
    }
    let toast = build(app).map_err(|_| UNAVAILABLE)?;
    notifier.Show(&toast).map_err(|_| UNAVAILABLE)
}

fn build(app: &str) -> windows::core::Result<ToastNotification> {
    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml(app)))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    // One short-lived entry for all of ANCS, with no UID in Windows history.
    toast.SetTag(&HSTRING::from("iphone"))?;
    toast.SetNotificationMirroring(NotificationMirroring::Disabled)?;
    toast.SetExpiresOnReboot(true)?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // WinRT ticks are 100 ns since 1601. Remove the entry after one minute.
    let expires: IReference<DateTime> = PropertyValue::CreateDateTime(DateTime {
        UniversalTime: (seconds as i64 + 11_644_473_600 + 60) * 10_000_000,
    })?
    .cast()?;
    toast.SetExpirationTime(&expires)?;
    Ok(toast)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winrt_accepts_payload_without_publishing() -> windows::core::Result<()> {
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED)? };
        let _apartment = Apartment;
        // Build an in-memory object only. No notifier is created.
        let toast = build("Тест <&> «Демо»")?;
        assert_eq!(
            toast.NotificationMirroring()?,
            NotificationMirroring::Disabled
        );
        assert!(toast.ExpiresOnReboot()?);
        assert!(toast.ExpirationTime()?.Value()?.UniversalTime > 0);
        Ok(())
    }

    #[test]
    fn no_replay_on_opt_in_or_disconnect() {
        let mut toasts = Toasts::default();
        let now = Instant::now();
        assert!(!toasts.enabled());
        assert!(!toasts.admit(1, true, now));
        toasts.set_enabled(true);
        assert!(!toasts.admit(1, true, now));
        assert!(!toasts.admit(2, false, now));
        assert!(!toasts.admit(2, true, now));
        assert!(toasts.admit(3, true, now));
        assert!(!toasts.admit(3, true, now + WINDOW));
        toasts.reset();
        assert!(!toasts.enabled());
        toasts.set_enabled(true);
        assert!(toasts.admit(3, true, now + WINDOW));
    }

    #[test]
    fn rapid_notifications_are_dropped_not_queued() {
        let mut toasts = Toasts::default();
        toasts.set_enabled(true);
        let now = Instant::now();
        assert!(toasts.admit(0, true, now));
        assert!(!toasts.admit(1, true, now));
        for i in 1..4 {
            assert!(toasts.admit(i + 1, true, now + GAP * i));
        }
        assert!(!toasts.admit(5, true, now + GAP * 4));
        assert!(!toasts.admit(1, true, now + WINDOW));
        assert!(toasts.admit(6, true, now + WINDOW));
    }

    #[test]
    fn application_labels_are_bounded_escaped_text_only() {
        let doc = xml("Пример & \"X\" '</text><image/>\0\u{202e}\u{ffff}");
        assert!(doc.contains("Пример &amp; &quot;X&quot; &apos;&lt;/text&gt;&lt;image/&gt;"));
        assert!(!doc.contains("<image"));
        assert!(!doc.contains(['\0', '\u{202e}', '\u{ffff}']));
        assert!(doc.contains("silent=\"true\""));
        assert!(xml("\0").contains("<text>iPhone</text>"));
        assert_eq!(xml(&"я".repeat(200)).matches('я').count(), 64);
    }
}
