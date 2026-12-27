//! The session panel never polls the phone. Observations come from frames the
//! mirror already received, plus the last explicit diagnostics request.
use super::*;

fn row(d: Box2, x: f32, y: f32, w: f32, h: f32) -> Box2 {
    let s = d.h / 666.;
    rect(d.x + x, d.y + y * s, w, h * s)
}
impl Layout {
    pub fn covers_display(&self) -> bool {
        self.small && self.tools.is_some()
    }
    pub(super) fn set_warning(&mut self, hub: &Hub) {
        if hub.stopped || hub.exchange.idle_warning.is_none() {
            return;
        }
        let v = self.video;
        let width = (v.w - 10.).clamp(1., 282.);
        self.warning = Some(if let Some(d) = self.tools.filter(|_| self.small) {
            rect(d.x, d.y + 55. * d.h / 666., d.w, 52.)
        } else {
            rect(v.x + (v.w - width) / 2., v.y + v.h - 70., width, 52.)
        });
    }
    pub(super) fn show_tools(&mut self, w: f32, h: f32, top: f32) {
        let d = self.deck.unwrap_or_else(|| {
            let dw = (w - 24.).min(420.);
            let dh = (h - top - 18.).min(666.);
            self.video = rect(0., 0., 0., 0.);
            rect((w - dw) / 2., top + (h - top - dh) / 2., dw, dh)
        });
        self.tools = Some(d);
        self.keys.clear();
        let mut key = |a, label, r| self.keys.push(Key { a, label, r });
        use Action::*;
        use Command::*;
        key(Freeze, "Стоп-кадр · F9", row(d, 0., 0., d.w - 140., 44.));
        key(Pause, "Стоп", row(d, d.w - 134., 0., 80., 44.));
        key(Tools, "Назад", row(d, d.w - 48., 0., 48., 44.));
        key(Quick(Measure), "Замер", row(d, 0., 158., d.w, 78.));
        let segment = (d.w - 12.) / 4.;
        for (i, (s, label)) in [(30, "30 с"), (120, "2 мин"), (300, "5 мин"), (0, "Выкл.")]
            .into_iter()
            .enumerate()
        {
            key(
                Quick(Timeout(s)),
                label,
                row(d, i as f32 * (segment + 4.), 274., segment, 44.),
            );
        }
        for (i, (cmd, label)) in [
            (FocusPause, "Пауза при потере фокуса"),
            (Background, "Звук в фоне"),
            (Follow, "Язык вслед за Windows"),
        ]
        .into_iter()
        .enumerate()
        {
            key(
                Quick(cmd),
                label,
                row(d, 0., 328. + 55. * i as f32, d.w, 51.),
            );
        }
        let third = (d.w - 12.) / 3.;
        for (i, (cmd, label)) in [(Audio, "Звук"), (Keyboard, "Ввод"), (Language, "Язык · F6")]
            .into_iter()
            .enumerate()
        {
            key(
                Quick(cmd),
                label,
                row(d, i as f32 * (third + 6.), 501., third, 46.),
            );
        }
        let half = (d.w - 6.) / 2.;
        for (i, (cmd, label)) in [
            (Paste, "Вставить"),
            (Copy, "Копировать"),
            (Push, "В буфер iPhone"),
            (Read, "В буфер ПК"),
        ]
        .into_iter()
        .enumerate()
        {
            key(
                Quick(cmd),
                label,
                row(
                    d,
                    (i % 2) as f32 * (half + 6.),
                    556. + 56. * (i / 2) as f32,
                    half,
                    51.,
                ),
            );
        }
    }
}

impl Painter {
    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn dashboard(
        &self,
        l: &Layout,
        hub: &Hub,
        d: Box2,
        ready: bool,
        fps: u32,
        hover: Option<Action>,
        pressed: Option<Action>,
    ) {
        use Action::*;
        use Command::*;
        let e = &hub.exchange;
        let stats = &e.stats;
        let at = |x, y, w, h| row(d, x, y, w, h);
        let s = d.h / 666.;
        let compact = s < 0.85;
        let chart = at(0., 54., d.w, 98.);
        self.fill(chart, 21., 0x222136);
        let caption = if hub.stopped {
            "Остановлено"
        } else if ready {
            "Трансляция"
        } else {
            "Нет кадров"
        };
        self.text(at(14., 61., 112., 25.), 12, MUTED, caption);
        self.text(
            at(14., 84., 116., 54.),
            if d.w < 300. && stats.seconds >= 3600 {
                6
            } else {
                3
            },
            WHITE,
            &stats.clock(),
        );
        let w = d.w - 145.;
        let n = stats.fps.iter().copied().max().unwrap_or(0).max(60) as f32;
        for (i, val) in stats.fps.iter().enumerate() {
            let h = (44. * (*val as f32) / n).max(3.);
            let bar = at(130. + w * i as f32 / 30., 139. - h, w / 30. - 1.5, h);
            self.fill(bar, 3., if *val == 0 { 0x56506d } else { ACCENT });
        }
        let detail = if ready {
            format!("{fps} кадр/с")
        } else {
            "Кадры в секунду".into()
        };
        self.text(at(120., 61., d.w - 135., 25.), 15, ACCENT, &detail);
        let title = if e.background && e.audio {
            "Стоп отключён для звука"
        } else {
            "Стоп без ввода"
        };
        self.text(at(3., 237., d.w - 6., 36.), 2, MUTED, title);
        for k in l.keys.iter().filter(|k| k.a != Start) {
            let enabled = k.a.available(ready) && (k.a != Quick(Language) || e.keyboard.enabled);
            let heat = if enabled {
                l.visual
                    .map_or((hover == Some(k.a)) as u8 as f32, |v| v.heat(k.a))
            } else {
                0.
            };
            let b = k.r.inset(
                1.7 * l
                    .visual
                    .map_or((pressed == Some(k.a)) as u8 as f32, |v| v.press(k.a)),
            );
            let active = match k.a {
                Quick(Timeout(secs)) => {
                    if e.prefs.eco {
                        e.prefs.timeout == secs
                    } else {
                        secs == 0
                    }
                }
                Quick(FocusPause) => e.prefs.focus_pause,
                Quick(Background) => e.background,
                Quick(Follow) => e.prefs.follow,
                Quick(Audio) => e.audio,
                Quick(Keyboard) => e.keyboard.enabled,
                _ => false,
            };
            let (bg, ink, r) = match k.a {
                Pause if hub.stopped => (TEAL, BG, 24.),
                Pause => (0x452a35, PINK, 24.),
                Tools => (RAISED, WHITE, 20.),
                Freeze if enabled => (0x39314e, ACCENT, 20.),
                Quick(Measure) => (0x1b3433, TEAL, 20.),
                Quick(FocusPause | Background | Follow) => (SURFACE, WHITE, 13.),
                Quick(Timeout(_)) if active => (ACCENT, BG, 24.),
                _ if active => (TEAL, BG, 20.),
                _ if !enabled => (0x20212a, 0x9392a3, 14.),
                _ => (RAISED, WHITE, 14.),
            };
            self.fill(b, r, controls::mix(bg, WHITE, 0.10 * heat));
            let x = b.x;
            let y = b.y;
            match k.a {
                Tools => self.text(b, 8, ink, "\u{E711}"),
                Quick(Measure) => {
                    let label = if e.measuring {
                        "Запрос…".to_string()
                    } else if let Some((_, t)) = &e.reading {
                        match t.elapsed().as_secs() {
                            0..=4 => "Батарея · сейчас".into(),
                            a @ 5..=59 => format!("Батарея · {a} с назад"),
                            a => format!("Батарея · {} мин назад", a / 60),
                        }
                    } else {
                        "Батарея iPhone".into()
                    };
                    self.text(
                        rect(x + 14., y + 6. * s, b.w - 62., 28. * s),
                        12,
                        ink,
                        &label,
                    );
                    let value = e
                        .reading
                        .as_ref()
                        .map_or("Измерить один раз · Ctrl+B", |s| {
                            s.0.as_str()
                        });
                    self.text(
                        rect(x + 14., y + 32. * s, b.w - 56., 38. * s),
                        if compact || d.w < 312. { 2 } else { 6 },
                        WHITE,
                        value,
                    );
                    self.text(rect(x + b.w - 45., y, 40., b.h), 8, ink, "\u{E72C}");
                }
                Quick(FocusPause | Background | Follow) => {
                    let subtitle = match k.a {
                        Quick(FocusPause) => {
                            if e.prefs.eco {
                                "Через 3 с в другом окне"
                            } else {
                                "Через 8 с в другом окне"
                            }
                        }
                        Quick(Background) => "Видео тоже останется включено",
                        _ => "F6 меняет язык на iPhone",
                    };
                    self.text(
                        rect(x + 12., y + 2. * s, b.w - 64., 23. * s),
                        2,
                        WHITE,
                        k.label,
                    );
                    self.text(
                        rect(x + 12., y + 24. * s, b.w - 64., 23. * s),
                        12,
                        MUTED,
                        subtitle,
                    );
                    let track = rect(x + b.w - 48., y + b.h * 0.5 - 10., 38., 20.);
                    self.fill(track, 10., if active { TEAL } else { 0x555469 });
                    self.fill(
                        rect(
                            track.x + if active { 21. } else { 3. },
                            track.y + 3.,
                            14.,
                            14.,
                        ),
                        7.,
                        if active { BG } else { WHITE },
                    );
                }
                Quick(cmd @ (Copy | Paste | Read | Push)) => {
                    let hint = match cmd {
                        Copy => "Ctrl+C",
                        Paste => "Ctrl+V",
                        Read => "Ctrl+Shift+C",
                        _ => "Ctrl+Shift+V",
                    };
                    self.text(rect(x, y + 2. * s, b.w, 24. * s), 16, ink, k.label);
                    self.text(
                        rect(x, y + 24. * s, b.w, 23. * s),
                        4,
                        if enabled { ACCENT } else { ink },
                        hint,
                    );
                }
                Pause if hub.stopped => self.text(b, 16, ink, "Старт"),
                _ => self.text(b, 16, ink, k.label),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn still_image_has_no_live_input_targets() {
        let mut hub = Hub::default();
        hub.stopped = true;
        hub.exchange.still = Some(Frame {
            width: 1,
            height: 1,
            pixels: vec![0; 4],
        });
        for panel in [true, false] {
            let l = Layout::screen(800., 840., 0.46, panel, &hub);
            assert!(!Action::Freeze.available(false));
            assert!(!Action::Lock.available(false));
            assert!(!Action::Quick(Command::Keyboard).available(false));
            let v = l.video;
            assert_eq!(l.hit(v.x + v.w / 2., v.y + v.h / 2.), None);
            assert_eq!(l.hit(v.x + v.w / 2., v.y + v.h - 32.), Some(Action::Start));
        }
    }
    #[test]
    fn tools_have_distinct_targets_and_warning_captures_taps() {
        let mut hub = Hub::default();
        hub.exchange.menu = true;
        hub.stopped = false;
        hub.exchange.idle_warning = Some(8);
        for (w, h) in [
            (292., 562.),
            (330., 660.),
            (568., 564.),
            (800., 840.),
            (1200., 900.),
        ] {
            let l = Layout::screen(w, h, 0.46, true, &hub);
            assert!(l.tools.is_some());
            for (a, b) in l.targets() {
                assert!(
                    b.x >= 0. && b.y >= 0. && b.x + b.w <= w + 0.1 && b.y + b.h <= h + 0.1,
                    "{a:?}"
                );
                assert_eq!(l.hit(b.x + b.w / 2., b.y + b.h / 2.), Some(a));
            }
            let warn = l.warning.unwrap();
            assert_eq!(l.hit(warn.x + 2., warn.y + 2.), Some(Action::Extend));
            if l.small {
                assert_eq!(l.video.w, 0.);
            }
        }
    }
}
