use super::*;

impl Painter {
    pub(super) unsafe fn focus_ring(&self, l: &Layout) {
        if let Some(action) = l.focus {
            if let Some((_, b)) = l.targets().into_iter().find(|(a, _)| *a == action) {
                self.brush.SetColor(&rgb(WHITE));
                self.target
                    .DrawRoundedRectangle(&b.inset(-2.).rounded(14.), &self.brush, 2., None);
            }
        }
    }

    pub(super) unsafe fn phone_edge(&self, v: Box2, r: f32) {
        for (inset, c) in [
            (7., 0x0d0e13),
            (5., 0x525460),
            (4., 0x2d303c),
            (3., 0x08090e),
        ] {
            self.fill(v.inset(-inset), r + inset, c);
        }
        if v.h > v.w && v.h > 350. {
            for y in [0.24, 0.323] {
                self.fill(
                    rect(v.x - 8., v.y + v.h * y, 3., v.h * 0.062),
                    1.5,
                    0x676875,
                );
            }
            self.fill(
                rect(v.x + v.w + 5., v.y + v.h * 0.31, 3., v.h * 0.1),
                1.5,
                0x676875,
            );
        }
    }

    pub(super) unsafe fn lockup(&self, b: Box2, glyph: &str, label: &str, ink: u32) {
        if glyph.is_empty() {
            self.text(b, 0, ink, label);
            return;
        }
        let width = (label.chars().count() as f32 * 7.25 + 24.).min(b.w);
        let x = b.x + (b.w - width) * 0.5;
        self.text(rect(x, b.y, 20., b.h), 17, ink, glyph);
        self.text(
            rect(x + 21., b.y, (width - 18.).max(0.), b.h),
            16,
            ink,
            label,
        );
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn toggle(
        &self,
        b: Box2,
        c: Command,
        amount: f32,
        heat: f32,
        ready: bool,
        label: &str,
        lang: &str,
    ) {
        let sound = c == Command::Audio;
        let (tone, bg, icon, shortcut) = if sound {
            (TEAL, 0x203e3b, "\u{E767}", "Ctrl+M")
        } else {
            (ACCENT, 0x393053, "\u{E765}", "Ctrl+K")
        };
        let on = amount > 0.5;
        let ink = if ready {
            mix(WHITE, tone, amount)
        } else {
            0x9494a6
        };
        self.fill(b, 22., mix(mix(SURFACE, bg, amount), tone, heat * 0.12));
        self.text(
            rect(b.x + 12., b.y + b.h * 0.07, 29., b.h * 0.32),
            if b.h < 78. { 8 } else { 11 },
            ink,
            icon,
        );
        let t = rect(b.x + b.w - 54., b.y + b.h * 0.23 - 10., 39., 21.);
        self.fill(t, 11., mix(0x505163, tone, amount));
        self.fill(
            rect(t.x + 3. + 18. * amount, t.y + 3., 15., 15.),
            8.,
            mix(0xd5d4e3, BG, amount),
        );
        self.text(
            rect(b.x + 15., b.y + b.h * 0.392, b.w - 22., b.h * 0.29),
            if b.h < 78. { 2 } else { 6 },
            ink,
            label,
        );
        self.text(
            rect(b.x + 15., b.y + b.h * 0.65, b.w - 20., b.h * 0.26),
            12,
            if on { ink } else { MUTED },
            if on && !sound { lang } else { shortcut },
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) unsafe fn controls(
        &self,
        l: &Layout,
        hub: &Hub,
        ready: bool,
        fps: u32,
        hover: Option<Action>,
        pressed: Option<Action>,
        testing: Option<Instant>,
    ) {
        use Action::*;
        let paused = hub.stopped;
        if let Some(d) = l.tools {
            self.dashboard(l, hub, d, ready, fps, hover, pressed);
        } else if let Some(d) = l.deck {
            let s = d.h / 666.;
            let row = |x: f32, y: f32, w: f32, h: f32| rect(d.x + x, d.y + s * y, w, s * h);
            let ink = if ready { TEAL } else { 0xffd39b };
            self.text(
                row(1., 0., d.w - 48., 39.),
                if s < 0.86 { 3 } else { 7 },
                WHITE,
                "iPhone 17 Pro",
            );
            self.fill(row(3., 52., 8., 8.), 5., ink);
            let status = if hub.exchange.still.is_some() {
                "Стоп-кадр   ·   Esc, чтобы убрать".into()
            } else if paused {
                "Wi-Fi   ·   Сеанс остановлен".into()
            } else if !ready {
                "Подключение…".into()
            } else if fps > 0 {
                format!(
                    "Wi-Fi   ·   {fps} кадр/с   ·   {}",
                    hub.exchange.stats.clock()
                )
            } else {
                "Wi-Fi   ·   Подключено".into()
            };
            self.text(row(21., 43., d.w - 24., 26.), 2, ink, &status);
            let current = hover.or(l.focus);
            let hint = match current {
                Some(Pin) if l.pinned => "Открепить окно",
                Some(Pin) => "Поверх других окон",
                Some(Siri) => "Siri   ·   F4",
                Some(Home) => "Домой   ·   Home",
                Some(Lock) => "Заблокировать   ·   F3",
                Some(Prev) => "Назад   ·   ←",
                Some(Next) => "Вперёд   ·   →",
                Some(Min) => "Минимальная яркость",
                Some(Pause) => "Ctrl+P",
                Some(Panel) => "Мини   ·   F2 или ПКМ",
                Some(Tools) => "Панель сеанса · F8",
                _ => "",
            };
            let clipboard = match current {
                Some(Quick(Command::Push)) => "Ctrl+Shift+V",
                Some(Quick(Command::Read)) => "Ctrl+Shift+C",
                _ => "",
            };
            self.text(
                row(3., 193., d.w - 124., 32.),
                2,
                if hint.is_empty() { MUTED } else { ACCENT },
                if hint.is_empty() {
                    "Управление"
                } else {
                    hint
                },
            );
            self.text(row(3., 487., d.w - 6., 32.), 2, MUTED, "Буфер обмена");
            self.text(row(110., 487., d.w - 114., 32.), 15, ACCENT, clipboard);
            for (y, icon, label) in [
                (355., "\u{E767}", "Громкость"),
                (419., "\u{E706}", "Яркость"),
            ] {
                self.fill(row(0., y, d.w, 58.), 17., SURFACE);
                self.text(row(12., y, 24., 58.), 8, MUTED, icon);
                self.text(row(44., y, d.w - 202., 58.), 2, WHITE, label);
            }
            self.fill(row(2., 592., d.w - 4., 1.), 0., LINE);
        }
        for k in &l.keys {
            if l.tools.is_some() && k.a != Start {
                continue;
            }
            let enabled = k.a.available(ready);
            let hot = hover == Some(k.a) && enabled;
            let down = pressed == Some(k.a) && enabled;
            let pressure = l.visual.map_or(down as u8 as f32, |v| v.press(k.a));
            let heat = if enabled {
                l.visual.map_or(hot as u8 as f32, |v| v.heat(k.a))
            } else {
                0.
            };
            let b = k.r.inset(2. * pressure);
            if let Quick(c @ (Command::Audio | Command::Keyboard)) = k.a {
                if !l.small {
                    self.toggle(
                        b,
                        c,
                        if c == Command::Audio {
                            l.visual
                                .map_or(hub.exchange.audio as u8 as f32, |v| v.sound)
                        } else {
                            l.visual
                                .map_or(hub.exchange.keyboard.enabled as u8 as f32, |v| v.keyboard)
                        },
                        heat,
                        enabled,
                        k.label,
                        &if hub.exchange.prefs.follow {
                            format!("ПК {} · F6", hub.exchange.languages.label())
                        } else {
                            "Язык · F6".to_owned()
                        },
                    );
                    continue;
                }
            }
            let (mut color, mut ink, rad): (u32, u32, f32) = match k.a {
                Home => (ACCENT, 0x241742, 28.),
                Siri => (0x392937, PINK, 17.),
                Prev | Next => (0x34304a, 0xe1d6ff, 23.),
                Quick(Command::Audio) if hub.exchange.audio => (TEAL, BG, 21.),
                Quick(Command::Keyboard) if hub.exchange.keyboard.enabled => (ACCENT, BG, 21.),
                Quick(Command::Push | Command::Read) => (0x292b3a, 0xe1defa, 16.),
                Quick(Command::Eco) if hub.exchange.prefs.eco => (0x203e3b, TEAL, 16.),
                Quick(Command::Eco) => (SURFACE, MUTED, 16.),
                Start => (TEAL, BG, 24.),
                Pause if paused => (0x203e3b, TEAL, 24.),
                Pause => (0x452a35, PINK, 24.),
                Pin if l.pinned => (ACCENT, BG, 20.),
                Min => (0x494030, 0xffdc9e, 14.),
                Softer | Louder | Dim | Light => (RAISED, WHITE, 14.),
                Panel if l.deck.is_none() && !l.small => (0x38334d, ACCENT, 21.),
                _ => (SURFACE, WHITE, 18.),
            };
            if !enabled {
                color = 0x20212a;
                ink = 0x9191a1
            }
            if heat > 0. || pressure > 0. {
                color = mix(color, ink, heat * 0.12 + pressure * 0.13);
            }
            self.fill(b, rad.min(b.h * 0.5), color);
            let label = match k.a {
                Quick(Command::Eco) => hub.exchange.prefs.eco_label(),
                Pause if paused => "Старт",
                _ => k.label,
            };
            let glyph = match k.a {
                Home => "\u{e80f}",
                Lock => "\u{e72e}",
                Siri => "\u{e720}",
                Quick(Command::Push) => "\u{e8c8}",
                Quick(Command::Read) => "\u{e77f}",
                Pause if paused => "\u{e768}",
                Pause => "\u{e71a}",
                Start => "\u{e768}",
                Panel => "\u{e740}",
                Tools => "\u{e712}",
                Pin => {
                    if l.pinned {
                        "\u{e77a}"
                    } else {
                        "\u{e718}"
                    }
                }
                Prev => "\u{e76b}",
                Next => "\u{e76c}",
                _ => "",
            };
            if matches!(k.a, Prev | Next | Pin) {
                self.text(b, 8, ink, glyph);
            } else if l.small {
                self.text(
                    b,
                    if label.chars().count() > 6 { 4 } else { 16 },
                    ink,
                    label,
                );
            } else if matches!(k.a, Dim | Light | Softer | Louder) {
                self.text(b, 1, ink, label);
            } else {
                self.lockup(b, glyph, label, ink);
            }
        }
        if let Some(t) = testing {
            let v = l.video;
            let w = v.w.min(200.);
            let b = rect(v.x + (v.w - w) / 2., v.y + 24., w, 36.);
            self.fill(b, 17., ACCENT);
            self.text(
                b,
                4,
                BG,
                &format!(
                    "Тест экрана · {} с",
                    5u64.saturating_sub(t.elapsed().as_secs())
                ),
            );
        }
    }
}

pub(super) fn mix(a: u32, b: u32, t: f32) -> u32 {
    let chan = |shift: u32| {
        (((a >> shift) & 255) as f32 * (1. - t) + ((b >> shift) & 255) as f32 * t).round() as u32
    };
    (chan(16) << 16) | (chan(8) << 8) | chan(0)
}
