//! Interpolate visual properties only. Hit rectangles and gestures stay put.
use super::*;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

#[derive(Clone, Copy, Default)]
pub(super) struct Visual {
    pub(super) index: f32,
    pub(super) sound: f32,
    pub(super) keyboard: f32,
    pub(super) arrival: f32,
    hot: Option<Action>,
    warmth: f32,
    key: Option<Action>,
    pressure: f32,
}
impl Visual {
    pub(super) fn heat(self, action: Action) -> f32 {
        if self.hot == Some(action) {
            self.warmth
        } else {
            0.
        }
    }
    pub(super) fn press(self, action: Action) -> f32 {
        if self.key == Some(action) {
            self.pressure
        } else {
            0.
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Tween {
    from: f32,
    to: f32,
    start: Option<Instant>,
}
impl Tween {
    fn sample(&mut self, goal: f32, now: Instant, ms: f32, skip: bool) -> f32 {
        if skip {
            self.from = goal;
            self.to = goal;
            self.start = None;
            return goal;
        }
        let t = self.start.map_or(1., |s| {
            (now.saturating_duration_since(s).as_secs_f32() * 1000. / ms).min(1.)
        });
        let current = self.to + (self.from - self.to) * (1. - t).powi(3);
        if t >= 1. {
            self.start = None;
        }
        if self.to != goal {
            self.from = current;
            self.to = goal;
            self.start = Some(now);
        }
        current
    }
}
pub struct Motion {
    enabled: bool,
    init: bool,
    tab: Tween,
    sound: Tween,
    keyboard: Tween,
    hover: Tween,
    press: Tween,
    hot: Option<Action>,
    key: Option<Action>,
}
impl Default for Motion {
    fn default() -> Self {
        let mut enabled = 1i32;
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&mut enabled as *mut i32).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        Self {
            enabled: enabled != 0,
            init: false,
            tab: Tween::default(),
            sound: Tween::default(),
            keyboard: Tween::default(),
            hover: Tween::default(),
            press: Tween::default(),
            hot: None,
            key: None,
        }
    }
}
impl Motion {
    pub fn running(&self) -> bool {
        [self.tab, self.sound, self.keyboard, self.press, self.hover]
            .iter()
            .any(|t| t.start.is_some())
    }
}
impl Layout {
    pub fn animate(
        &mut self,
        m: &mut Motion,
        hub: &Hub,
        hover: Option<Action>,
        pressed: Option<Action>,
    ) {
        let now = Instant::now();
        let skip = !m.enabled || !m.init;
        m.init = true;
        let goal = Page::ALL
            .iter()
            .position(|p| *p == hub.page)
            .unwrap_or_default() as f32;
        let index = m.tab.sample(goal, now, 245., skip);
        let arrival = 1. - (index - goal).abs().min(1.);
        if hover.is_some() && hover != m.hot {
            m.hot = hover;
            m.hover = Tween::default();
        }
        if pressed.is_some() {
            m.key = pressed;
        }
        self.visual = Some(Visual {
            index,
            arrival,
            sound: m
                .sound
                .sample(hub.exchange.audio as u8 as f32, now, 185., skip),
            keyboard: m.keyboard.sample(
                hub.exchange.keyboard.enabled as u8 as f32,
                now,
                185.,
                skip,
            ),
            hot: m.hot,
            key: m.key,
            warmth: m
                .hover
                .sample(hover.is_some() as u8 as f32, now, 130., skip),
            pressure: m.press.sample(
                pressed.is_some() as u8 as f32,
                now,
                155.,
                skip || pressed.is_some(),
            ),
        });
    }
}
#[test]
fn animation_is_bounded_reversible_and_settles() {
    use std::time::Duration;
    let now = Instant::now();
    let mut t = Tween::default();
    assert_eq!(t.sample(1., now, 200., false), 0.);
    let mid = now + Duration::from_millis(80);
    let value = t.sample(1., mid, 200., false);
    assert!(value > 0. && value < 1.);
    assert_eq!(t.sample(0., mid, 200., false), value);
    assert_eq!(
        t.sample(0., mid + Duration::from_millis(201), 200., false),
        0.
    );
    assert!(t.start.is_none());
    assert_eq!(t.sample(1., mid, 200., true), 1.);
    assert!(t.start.is_none());
}
