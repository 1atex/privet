//! Decisions are based on elapsed time and local input, never on decoded pixels.
use std::{path::PathBuf, time::Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Preferences {
    pub eco: bool,
    pub follow: bool,
    pub timeout: u64,
    pub focus_pause: bool,
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            eco: true,
            follow: true,
            timeout: 120,
            focus_pause: false,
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
                "timeout=30" => p.timeout = 30,
                "timeout=300" => p.timeout = 300,
                "focus_pause=true" => p.focus_pause = true,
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
            std::fs::write(path, self.serialize())?;
        }
        Ok(())
    }
    fn serialize(self) -> String {
        format!(
            "eco={}\nfollow={}\ntimeout={}\nfocus_pause={}\n",
            self.eco, self.follow, self.timeout, self.focus_pause
        )
    }
    pub fn eco_label(self) -> &'static str {
        match (self.eco, self.timeout) {
            (false, _) => "Эко · выкл",
            (_, 30) => "Эко · 30 с",
            (_, 300) => "Эко · 5 мин",
            _ => "Эко · 2 мин",
        }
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

/// Durations count only time with a live image, including a static screen.
/// A stopped or interrupted session never contributes frames to a later one.
#[derive(Default)]
pub struct Stats {
    pub seconds: u64,
    last: Option<Instant>,
    elapsed: std::time::Duration,
    pub fps: [u8; 30],
}
impl Stats {
    pub fn update(&mut self, now: Instant, live: bool) {
        if let Some(t) = self.last.take() {
            self.elapsed += now.saturating_duration_since(t);
            self.seconds = self.elapsed.as_secs();
        }
        if live {
            self.last = Some(now);
        }
    }
    pub fn sample(&mut self, fps: u32) {
        self.fps.rotate_left(1);
        self.fps[29] = fps.min(255) as u8;
    }
    pub fn clock(&self) -> String {
        let s = self.seconds;
        if s >= 3600 {
            format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
        } else {
            format!("{:02}:{:02}", s / 60, s % 60)
        }
    }
}
#[derive(Default)]
pub struct Idle {
    last: Option<Instant>,
}
impl Idle {
    pub fn touch(&mut self, now: Instant) {
        self.last = Some(now);
    }
    pub fn remaining(&mut self, now: Instant, limit: Option<u64>) -> Option<u64> {
        let Some(limit) = limit else {
            self.last = None;
            return None;
        };
        let elapsed = now.saturating_duration_since(*self.last.get_or_insert(now));
        let remaining = limit.saturating_sub(elapsed.as_secs());
        (remaining <= (limit / 3).min(20)).then_some(remaining)
    }
}

/// Windows wheel deltas can be much smaller than one notch. Coalesce them
/// without interrupting the previous 84 ms HID swipe or queuing a long tail.
#[derive(Default)]
pub struct Wheel {
    pending: i32,
    horizontal: bool,
    position: (f32, f32),
    last_event: Option<Instant>,
    sent: Option<Instant>,
}
impl Wheel {
    pub fn push(&mut self, now: Instant, horizontal: bool, delta: i32, position: (f32, f32)) {
        if self.horizontal != horizontal
            || self.pending.signum() != delta.signum()
            || self
                .last_event
                .is_some_and(|t| now.saturating_duration_since(t).as_millis() > 160)
        {
            self.pending = 0;
        }
        self.horizontal = horizontal;
        self.last_event = Some(now);
        self.pending = (self.pending + delta).clamp(-240, 240);
        self.position = position;
    }
    pub fn pending(&self) -> bool {
        self.pending != 0
    }
    pub fn take(&mut self, now: Instant) -> Option<(f32, f32, f32, f32)> {
        if !self.pending() {
            return None;
        }
        let age = now.saturating_duration_since(self.last_event?).as_millis();
        if age > 220 {
            self.pending = 0;
            return None;
        }
        if self
            .sent
            .is_some_and(|t| now.saturating_duration_since(t).as_millis() < 92)
            || (self.pending.abs() < 120 && age < 32)
        {
            return None;
        }
        let n = self.pending.clamp(-120, 120);
        self.pending -= n;
        if n.abs() < 12 {
            return None;
        }
        self.sent = Some(now);
        let (x, y) = self.position;
        let dist = n as f32 * (0.14 / 120.);
        let x = x.clamp(0.18, 0.82);
        let y = y.clamp(0.2, 0.8);
        Some(if self.horizontal {
            (x - dist, y, x + dist, y)
        } else {
            (x, y - dist, x, y + dist)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn trackpad_deltas_merge_reverse_and_expire() {
        let mut w = Wheel::default();
        let start = Instant::now();
        let t = |ms| start + Duration::from_millis(ms);
        for i in 0..3 {
            w.push(t(i), false, 30, (0., 1.));
            assert!(w.take(t(i)).is_none());
        }
        w.push(t(4), false, 30, (0., 1.));
        let (x, y, x2, y2) = w.take(t(4)).unwrap();
        assert!(x > 0. && x == x2 && y2 < 1. && y2 > y);
        w.push(t(5), false, 240, (0.5, 0.5));
        assert!(w.take(t(41)).is_none());
        w.push(t(42), true, -60, (0.5, 0.5));
        let (x, y, x2, y2) = w.take(t(102)).unwrap();
        assert!(x2 < x && y == y2 && !w.pending());
        w.push(t(110), true, -120, (0.5, 0.5));
        assert!(w.take(t(480)).is_none() && !w.pending());
    }
    #[test]
    fn wheel_bursts_leave_at_most_two_strokes() {
        let mut w = Wheel::default();
        let now = Instant::now();
        for _ in 0..99 {
            w.push(now, false, -120, (0.5, 0.5));
        }
        assert!(w.take(now).is_some());
        assert!(w.take(now + Duration::from_millis(94)).is_some());
        assert!(!w.pending());
    }
    #[test]
    fn session_time_excludes_pauses() {
        let t = Instant::now();
        let mut stats = Stats::default();
        for (s, live) in [
            (0, true),
            (3, false),
            (132, false),
            (180, true),
            (240, false),
        ] {
            stats.update(t + Duration::from_secs(s), live);
        }
        assert_eq!(stats.clock(), "01:03");
        for fps in 0..32 {
            stats.sample(fps);
        }
        assert_eq!((stats.fps[0], stats.fps[29]), (2, 31));
    }
    #[test]
    fn short_timeout_and_preference_upgrade() {
        let mut p = Preferences::parse("follow=false\neco=true\ntimeout=0");
        assert_eq!(p.timeout, 120);
        p.timeout = 30;
        p.focus_pause = true;
        assert_eq!(Preferences::parse(&p.serialize()), p);
        let mut i = Idle::default();
        let t = Instant::now();
        assert_eq!(i.remaining(t, Some(30)), None);
        assert_eq!(i.remaining(t + Duration::from_secs(20), Some(30)), Some(10));
        assert_eq!(i.remaining(t + Duration::from_secs(30), Some(30)), Some(0));
    }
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
        assert_eq!(i.remaining(start, Some(120)), None);
        assert_eq!(i.remaining(t(100), Some(120)), Some(20));
        i.touch(t(104));
        assert_eq!(i.remaining(t(120), Some(120)), None);
        assert_eq!(i.remaining(t(223), Some(120)), Some(1));
        assert_eq!(i.remaining(t(224), Some(120)), Some(0));
        assert_eq!(i.remaining(t(225), None), None);
        assert_eq!(i.remaining(t(900), Some(120)), None);
    }
    #[test]
    fn preferences_fail_closed() {
        assert_eq!(Preferences::parse("junk"), Preferences::default());
        let p = Preferences::parse("follow=false\r\neco=false\r\n");
        assert!(!p.eco && !p.follow);
    }
}
