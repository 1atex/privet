//! Decisions are based on elapsed time and local input, never on decoded pixels.
use std::{path::PathBuf, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    pub eco: bool,
    pub follow: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            eco: true,
            follow: true,
        }
    }
}
impl Preferences {
    fn path() -> Option<PathBuf> {
        if cfg!(test) {
            return None;
        }
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Privet/preferences.txt"))
    }
    fn parse(value: &str) -> Self {
        let mut p = Self::default();
        for line in value.lines() {
            match line {
                "eco=false" => p.eco = false,
                "follow=false" => p.follow = false,
                _ => (),
            }
        }
        p
    }
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |s| Self::parse(&s))
    }
    pub fn save(self) -> std::io::Result<()> {
        if let Some(path) = Self::path() {
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir)?;
            }
            std::fs::write(path, format!("eco={}\nfollow={}\n", self.eco, self.follow))?;
        }
        Ok(())
    }
}

/// iOS exposes a relative next-keyboard command. Track Windows transitions
/// without claiming to have read back a keyboard name from the phone.
#[derive(Default)]
pub struct Languages {
    last: Option<u16>,
}
impl Languages {
    pub fn detach(&mut self) {
        self.last = None;
    }
    pub fn observe(&mut self, language: u16, follow: bool) -> bool {
        // Ignore the transient unassigned input locale, and different variants
        // of a single primary language (e.g. US and UK English).
        let primary = language & 0x3ff;
        if primary == 0 {
            return false;
        }
        self.last.replace(primary).is_some_and(|p| p != primary) && follow
    }
    pub fn label(&self) -> &'static str {
        match self.last {
            Some(0x19) => "RU",
            Some(0x09) => "EN",
            Some(0x22) => "UK",
            Some(0x07) => "DE",
            Some(0x0c) => "FR",
            Some(0x0a) => "ES",
            Some(0x11) => "JA",
            Some(0x04) => "ZH",
            Some(0x15) => "PL",
            Some(0x1f) => "TR",
            Some(0x3f) => "KK",
            _ => "ПК",
        }
    }
}

pub const IDLE_SECONDS: u64 = 120;
#[derive(Default)]
pub struct Idle {
    last: Option<Instant>,
}
impl Idle {
    pub fn touch(&mut self, now: Instant) {
        self.last = Some(now);
    }
    pub fn remaining(&mut self, now: Instant, running: bool) -> Option<u64> {
        if !running {
            self.last = None;
            return None;
        }
        let elapsed = now.saturating_duration_since(*self.last.get_or_insert(now));
        let remaining = IDLE_SECONDS.saturating_sub(elapsed.as_secs());
        (remaining <= 20).then_some(remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn only_actual_changes_switch() {
        let mut l = Languages::default();
        assert!(!l.observe(0x409, true));
        assert!(!l.observe(0x809, true));
        assert!(!l.observe(0, true));
        assert!(l.observe(0x419, true));
        assert_eq!(l.label(), "RU");
        assert!(!l.observe(0x419, true));
        assert!(!l.observe(0x409, false));
        assert!(!l.observe(0x409, true));
        l.detach();
        assert!(!l.observe(0x419, true));
    }
    #[test]
    fn eco_warning_and_cancel() {
        let mut i = Idle::default();
        let start = Instant::now();
        let t = |s| start + Duration::from_secs(s);
        assert_eq!(i.remaining(start, true), None);
        assert_eq!(i.remaining(t(100), true), Some(20));
        i.touch(t(104));
        assert_eq!(i.remaining(t(120), true), None);
        assert_eq!(i.remaining(t(223), true), Some(1));
        assert_eq!(i.remaining(t(224), true), Some(0));
        assert_eq!(i.remaining(t(225), false), None);
        assert_eq!(i.remaining(t(900), true), None);
    }
    #[test]
    fn preferences_fail_closed() {
        assert_eq!(Preferences::parse("junk"), Preferences::default());
        let p = Preferences::parse("follow=false\r\neco=false\r\n");
        assert!(!p.eco && !p.follow);
    }
}
