//! Layout and rendering for the four main destinations. Hit testing and paint
//! use the same rectangles, including the clipped scroll area.
use super::*;

const PAD: f32 = 16.;
const TOP: f32 = 76.;
const GAP: f32 = 8.;
const TILE: f32 = 112.;
fn icon(page: Page) -> &'static str {
    match page {
        Page::Mirror => "\u{E8EA}",
        Page::Alerts => "\u{EA8F}",
        Page::Calls => "\u{E717}",
        Page::Messages => "\u{E8BD}",
    }
}
fn accent(page: Page) -> u32 {
    match page {
        Page::Mirror => ACCENT,
        Page::Alerts => 0xffd5a5,
        Page::Calls => TEAL,
        Page::Messages => 0xf2bbd4,
    }
}
struct Button {
    b: Box2,
    a: Do,
    label: &'static str,
    enabled: bool,
    color: u32,
}
pub(super) struct Sections {
    page: Page,
    bounds: Box2,
    status: Box2,
    route: Option<Box2>,
    buttons: Vec<Button>,
    items: Vec<(usize, Box2, Option<Box2>)>,
    viewport: Box2,
    offset: f32,
    limit: f32,
}
impl Sections {
    pub(super) fn targets(&self, out: &mut Vec<(Action, Box2)>) {
        let mut add = |a, b| out.push((Action::Feature(a), b));
        if self.status.h > 0. {
            add(Do::Info, self.status);
        }
        for k in &self.buttons {
            if k.enabled {
                add(k.a, k.b);
            }
        }
        if let Some(b) = self.route {
            add(Do::AudioInfo, b);
        }
        for &(i, b, r) in &self.items {
            let top = b.y.max(self.viewport.y);
            let bottom = (b.y + b.h).min(self.viewport.y + self.viewport.h);
            if bottom - top >= 25. {
                add(Do::Details(i), rect(b.x, top, b.w, bottom - top));
            }
            if let Some(v) = r.filter(|v| v.y >= top && v.y + v.h <= bottom) {
                add(Do::Reply(i), v);
            }
        }
    }
    pub(super) fn hit(&self, x: f32, y: f32) -> Option<Do> {
        for b in &self.buttons {
            if b.enabled && b.b.contains(x, y) {
                return Some(b.a);
            }
        }
        if self.status.contains(x, y) {
            return Some(Do::Info);
        }
        if self.route.is_some_and(|r| r.contains(x, y)) {
            return Some(Do::AudioInfo);
        }
        if self.viewport.contains(x, y) {
            for (i, b, reply) in &self.items {
                if reply.is_some_and(|r| r.contains(x, y)) {
                    return Some(Do::Reply(*i));
                }
                if b.contains(x, y) {
                    return Some(Do::Details(*i));
                }
            }
        }
        None
    }
    fn new(w: f32, h: f32, hub: &Hub) -> Self {
        let width = (w - 2. * PAD).min(770.);
        let x = (w - width) / 2.;
        let bounds = rect(x, TOP, width, h - TOP - PAD);
        let page = hub.page;
        let mut buttons = vec![];
        let mut button = |a, label, b, color, enabled| {
            buttons.push(Button {
                a,
                label,
                b,
                color,
                enabled,
            })
        };
        if let Some(item) = &hub.detail {
            let viewport = rect(x, TOP + 58., width, h - TOP - 74.);
            button(
                Do::CloseDetails,
                "←  Назад",
                rect(x, TOP, 108., 40.),
                ACCENT,
                true,
            );
            let chars_per_line = ((width - 40.) / 10.).max(1.) as usize;
            let lines = detail(item)
                .lines()
                .map(|s| s.chars().count().max(1).div_ceil(chars_per_line))
                .sum::<usize>();
            let limit = (lines as f32 * 22. + 54. - viewport.h).max(0.);
            return Self {
                page,
                bounds,
                status: rect(0., 0., 0., 0.),
                route: None,
                buttons,
                items: vec![],
                viewport,
                offset: hub.offset.min(limit),
                limit,
            };
        }
        if hub.idle_line() {
            let short = h < 680.;
            let head = if short { 46. } else { 58. };
            let status = rect(x, TOP + head, width, if short { 55. } else { 70. });
            button(
                Do::ReleaseLine,
                if width < 340. {
                    "Отключить"
                } else {
                    "Отключить линию"
                },
                rect(
                    x + width - if width < 340. { 104. } else { 158. },
                    TOP + 3.,
                    if width < 340. { 104. } else { 158. },
                    38.,
                ),
                0,
                true,
            );
            let mode_y = status.y + status.h + 12.;
            let third = (width - 12.) / 3.;
            for (i, (a, label)) in [
                (Do::CloseBook, "Набор"),
                (Do::Book(false), "Недавние"),
                (Do::Book(true), "Избранные"),
            ]
            .into_iter()
            .enumerate()
            {
                let selected = match a {
                    Do::Book(f) => hub.book == Some(f),
                    _ => hub.book.is_none(),
                };
                button(
                    a,
                    label,
                    rect(x + (third + 6.) * i as f32, mode_y, third, 42.),
                    if selected { TEAL } else { 0 },
                    i == 0 || hub.loading.is_none(),
                );
            }
            let top = mode_y + 54.;
            if hub.keypad() {
                let width = width.min(374.);
                let x = (w - width) / 2.;
                let margin = if short { 6. } else { 9. };
                let slot = ((h - PAD - top - 8.) / 6.).min(78.);
                let y = top + ((h - PAD - top - 6. * slot) * 0.4).max(0.);
                let col = (width + margin) / 3.;
                for (i, c) in "123456789+0<".chars().enumerate() {
                    let r = rect(
                        x + col * (i % 3) as f32,
                        y + slot * (1 + i / 3) as f32,
                        col - margin,
                        slot - margin,
                    );
                    if c == '<' {
                        button(Do::Erase, "", r, 0, !hub.number.is_empty());
                    } else {
                        button(
                            Do::Digit(c),
                            "",
                            r,
                            0,
                            if c == '+' {
                                hub.number.is_empty()
                            } else {
                                hub.number.trim_start_matches('+').len() < 15
                            },
                        );
                    }
                }
                button(
                    Do::Dial,
                    if hub.number.is_empty() {
                        "Набрать номер"
                    } else {
                        "Проверить номер"
                    },
                    rect(x, y + 5. * slot + 3., width, (slot - 2.).min(58.)),
                    TEAL,
                    true,
                );
                return Self {
                    page,
                    bounds,
                    status,
                    route: None,
                    buttons,
                    items: vec![],
                    viewport: rect(x, y, width, slot - margin),
                    offset: 0.,
                    limit: 0.,
                };
            }
            return Self::list(bounds, status, None, buttons, top, hub);
        }
        let live = hub.in_call();
        let height = if live {
            (h - 404.).clamp(138., 270.)
        } else if page != Page::Calls && (width > 430. || hub.status().chars().count() <= 27) {
            70.
        } else {
            92.
        };
        let status = rect(x, TOP + 54., width, height);
        let mut route = None;
        let mut y = status.y + status.h + 12.;
        let half = (width - GAP) / 2.;
        let mut left = rect(x, y, half, 44.);
        let mut right = rect(x + half + GAP, y, half, 44.);
        match page {
            Page::Alerts => {
                button(
                    Do::Alerts,
                    if hub.receiver.is_some() && !hub.calls_only {
                        "Отключить"
                    } else {
                        "Подключить"
                    },
                    left,
                    accent(page),
                    true,
                );
                button(Do::Bluetooth, "Bluetooth ↗", right, 0, true);
                y += 52.;
                button(
                    Do::Banners,
                    if hub.toasts.enabled() {
                        "Баннеры Windows · Вкл"
                    } else {
                        "Баннеры Windows · Выкл"
                    },
                    rect(x, y, width, 42.),
                    if hub.toasts.enabled() {
                        accent(page)
                    } else {
                        0
                    },
                    hub.receiver.is_some() && !hub.calls_only,
                );
            }
            Page::Calls => {
                if hub.data.can_connect {
                    button(
                        Do::Connect,
                        if width < 360. {
                            "Подключить"
                        } else {
                            "Подключить звонки"
                        },
                        left,
                        TEAL,
                        true,
                    );
                    button(Do::Bluetooth, "Bluetooth ↗", right, 0, true);
                    y += 54.;
                    left.y = y;
                    right.y = y;
                }
                if let Some(call) = hub.incoming.as_ref().filter(|_| hub.data.can_connect) {
                    use ancs_wire::CallAction::*;
                    button(
                        Do::CallAction(call.token, Positive),
                        "✓",
                        left,
                        TEAL,
                        call.positive.is_some(),
                    );
                    button(
                        Do::CallAction(call.token, Negative),
                        "×",
                        right,
                        0xffb6bd,
                        call.negative.is_some(),
                    );
                } else if hub.data.can_connect {
                    button(
                        Do::Fallback,
                        if hub.calls_only {
                            "Отключить ANCS"
                        } else if hub.receiver.is_some() {
                            "Отключить уведомления"
                        } else {
                            "Входящие без звука · ANCS"
                        },
                        rect(x, y, width, 44.),
                        ACCENT,
                        true,
                    );
                } else if live && !hub.data.can_answer {
                    button(
                        Do::End,
                        "Завершить звонок",
                        rect(x, y, width, 48.),
                        0xffb6bd,
                        hub.data.can_end,
                    );
                } else {
                    button(Do::Answer, "Ответить", left, TEAL, hub.data.can_answer);
                    button(
                        Do::End,
                        if hub.data.can_answer {
                            "Отклонить"
                        } else {
                            "Завершить"
                        },
                        right,
                        0xffb6bd,
                        hub.data.can_end,
                    );
                }
                if hub.book.is_none() {
                    route = Some(rect(x, y + 60., width, 78.));
                    y += 146.;
                    left.y = y;
                    right.y = y;
                    button(Do::RoutePc, "На ПК", left, TEAL, hub.data.can_route_pc);
                    button(
                        Do::RoutePhone,
                        "На iPhone",
                        right,
                        TEAL,
                        hub.data.can_route_phone,
                    );
                }
            }
            Page::Messages => {
                button(Do::Refresh, "Обновить", left, 0, true);
                button(
                    Do::Compose,
                    if hub.sending_until.is_some() {
                        "Отправка…"
                    } else {
                        "+   Написать"
                    },
                    right,
                    accent(page),
                    hub.can_send(),
                );
            }
            Page::Mirror => unreachable!(),
        }
        y += 60.;
        Self::list(bounds, status, route, buttons, y, hub)
    }
    fn list(
        bounds: Box2,
        status: Box2,
        route: Option<Box2>,
        buttons: Vec<Button>,
        y: f32,
        hub: &Hub,
    ) -> Self {
        let x = bounds.x;
        let width = bounds.w;
        let page = hub.page;
        let viewport = rect(x, y, width, (bounds.y + bounds.h - y).max(1.));
        let tile = if page == Page::Calls {
            if width >= 500. {
                84.
            } else {
                96.
            }
        } else {
            TILE
        };
        let limit = (hub.len() as f32 * tile - GAP - viewport.h).max(0.);
        let offset = hub.offset.min(limit);
        let mut items = vec![];
        for i in ((offset / tile) as usize)..hub.len() {
            let by = y - offset + i as f32 * tile;
            if by >= y + viewport.h {
                break;
            }
            let reply = (page == Page::Messages
                && hub.can_send()
                && !hub.data.messages[i].number.is_empty())
            .then(|| rect(x + width - 99., by + 10., 86., 32.));
            items.push((i, rect(x, by, width, tile - GAP), reply));
        }
        Self {
            page,
            bounds,
            status,
            route,
            buttons,
            items,
            viewport,
            offset,
            limit,
        }
    }
}
fn detail(item: &crate::sections::Item) -> String {
    [&item.title, &item.source, &item.body]
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n\n")
}
#[test]
fn keypad_limits_number_and_only_requests_the_dialog() {
    let mut hub = Hub::default();
    hub.page = Page::Calls;
    hub.data.can_dial = true;
    for c in "++12345678X90123456".chars() {
        hub.action(Do::Digit(c));
    }
    assert_eq!(hub.number, "+123456789012345");
    assert!(hub.dial.is_none());
    for (w, h) in [(292., 562.), (740., 680.), (840., 920.)] {
        let l = Layout::screen(w, h, 0.46, true, &hub);
        for (action, b) in l.targets() {
            assert!(b.x >= 0. && b.y >= 0. && b.x + b.w <= w && b.y + b.h <= h);
            assert_eq!(l.hit(b.x + b.w / 2., b.y + b.h / 2.), Some(action));
            assert!(!matches!(action, Action::Feature(Do::Digit(_))));
        }
    }
    hub.action(Do::Erase);
    hub.action(Do::Dial);
    assert_eq!(hub.dial.take().as_deref(), Some("+12345678901234"));
    assert!(hub.phone.is_none());
    hub.select(Page::Mirror);
    hub.action(Do::Digit('1'));
    assert!(hub.number.is_empty());
}
#[test]
fn calls_lists_only_prefill_the_confirmed_dialer_and_clear_on_exit() {
    let mut hub = Hub::default();
    hub.page = Page::Calls;
    hub.data.can_dial = true;
    for fav in [false, true] {
        hub.book = Some(fav);
        hub.book_rows = vec![telephony::CallEntry {
            name: "Тест".into(),
            number: "+1 202 555 0143".into(),
            when: "".into(),
            direction: "Входящий".into(),
        }];
        let s = Sections::new(292., 562., &hub);
        assert!(s.route.is_none());
        let row = s.items[0].1;
        let action = s.hit(row.x + 10., row.y + 10.).unwrap();
        assert_eq!(action, Do::Details(0));
        hub.action(action);
        assert_eq!(hub.dial.take().as_deref(), Some("+12025550143"));
        hub.book_rows[0].number = String::new();
        hub.action(action);
        assert!(hub.dial.is_none());
        hub.action(Do::CloseBook);
        assert!(hub.book_rows.is_empty());
    }
}
#[test]
fn idle_line_allows_dial_or_disconnect_without_route_controls() {
    let mut hub = Hub::default();
    hub.page = Page::Calls;
    hub.data.can_dial = true;
    for (w, h) in [(292., 562.), (640., 800.)] {
        let s = Sections::new(w, h, &hub);
        for action in [Do::Dial, Do::ReleaseLine] {
            let b = s.buttons.iter().find(|k| k.a == action).unwrap().b;
            assert!(b.y + b.h <= h);
            assert_eq!(s.hit(b.x + b.w / 2., b.y + b.h / 2.), Some(action));
        }
        assert!(s
            .buttons
            .iter()
            .all(|k| !matches!(k.a, Do::RoutePc | Do::RoutePhone)));
    }
}
#[test]
fn offline_calls_offer_ancs_without_answer_controls() {
    let mut hub = Hub::default();
    hub.page = Page::Calls;
    hub.data.can_connect = true;
    for (w, h) in [(292., 562.), (640., 800.)] {
        let s = Sections::new(w, h, &hub);
        let b = s.buttons.iter().find(|k| k.a == Do::Fallback).unwrap().b;
        assert_eq!(s.hit(b.x + b.w / 2., b.y + b.h / 2.), Some(Do::Fallback));
        assert!(s
            .buttons
            .iter()
            .all(|k| !matches!(k.a, Do::Answer | Do::End)));
    }
}
#[test]
fn route_actions_match_availability_and_status_expands() {
    let mut hub = Hub::default();
    hub.page = Page::Calls;
    hub.data.audio = "Звук на iPhone".into();
    for (pc, phone) in [(true, false), (false, true), (false, false)] {
        hub.data.can_route_pc = pc;
        hub.data.can_route_phone = phone;
        for (w, h) in [(292., 562.), (640., 800.)] {
            let s = Sections::new(w, h, &hub);
            for (a, enabled) in [(Do::RoutePc, pc), (Do::RoutePhone, phone)] {
                let b = s.buttons.iter().find(|k| k.a == a).unwrap().b;
                assert!(b.x + b.w <= w && b.y + b.h <= h);
                assert_eq!(s.hit(b.x + b.w / 2., b.y + b.h / 2.), enabled.then_some(a));
            }
            let r = s.route.unwrap();
            assert_eq!(s.hit(r.x + 5., r.y + 5.), Some(Do::AudioInfo));
        }
    }
    hub.action(Do::AudioInfo);
    assert_eq!(hub.detail.unwrap().body, "Звук на iPhone");
}
impl Layout {
    pub fn screen(w: f32, h: f32, aspect: f32, panel: bool, hub: &Hub) -> Self {
        if !panel && hub.page == Page::Mirror {
            let mut l = Self::new(w, h, aspect, false);
            if hub.stopped {
                l.start_button(hub.exchange.still.is_some());
            }
            l.set_warning(hub);
            return l;
        }
        let mut l = Self::new(w, h - TOP, aspect, true);
        l.video.y += TOP;
        if let Some(d) = &mut l.deck {
            d.y += TOP;
        }
        for k in &mut l.keys {
            k.r.y += TOP;
        }
        if hub.page == Page::Mirror && hub.exchange.menu {
            l.show_tools(w, h, TOP);
        }
        if hub.page == Page::Mirror && hub.stopped && l.video.w > 0. {
            l.start_button(hub.exchange.still.is_some());
        }
        if hub.page == Page::Mirror {
            l.set_warning(hub);
        }
        let full = (w - 32.).min(880.);
        let brand = if w >= 740. { 142. } else { 0. };
        let tab = (full - brand - 12.) / 4.;
        for (i, page) in Page::ALL.into_iter().enumerate() {
            l.tabs.push((
                page,
                rect(
                    (w - full) / 2. + brand + i as f32 * (tab + 4.),
                    10.,
                    tab,
                    48.,
                ),
            ));
        }
        if hub.page != Page::Mirror {
            let s = Sections::new(w, h, hub);
            l.limit = s.limit;
            l.sections = Some(s);
            l.video = rect(0., 0., 0., 0.);
        }
        l
    }
}
impl Painter {
    pub(super) unsafe fn flower(&self, x: f32, y: f32, r: f32, c: u32, center: u32) {
        for i in 0..8 {
            let angle = i as f32 * std::f32::consts::FRAC_PI_4;
            let p = r * 0.38;
            self.fill(
                rect(
                    x + 0.62 * r * angle.cos() - p,
                    y + 0.62 * r * angle.sin() - p,
                    p * 2.,
                    p * 2.,
                ),
                p,
                c,
            );
        }
        self.fill(
            rect(x - r * 0.32, y - r * 0.32, r * 0.64, r * 0.64),
            r * 0.32,
            center,
        );
    }
    pub(super) unsafe fn navigation(
        &self,
        l: &Layout,
        hub: &Hub,
        hover: Option<Action>,
        pressed: Option<Action>,
    ) {
        if let Some((_, first)) = l.tabs.first() {
            let right = l.tabs.last().unwrap().1;
            let brand = first.x >= 142.;
            let start = if brand { first.x - 142. } else { first.x };
            self.fill(rect(start, 66., right.x + right.w - start, 1.), 0., LINE);
            if brand {
                self.flower(start + 19., 34., 17., ACCENT, BG);
                self.text(rect(start + 46., 10., 94., 48.), 3, WHITE, "Привет");
            }
        }
        for &(page, b) in &l.tabs {
            let a = Some(Action::Navigate(page));
            let (bg, fg) = if a == pressed {
                (WHITE, BG)
            } else if hub.page == page {
                (accent(page), BG)
            } else if a == hover {
                (RAISED, WHITE)
            } else {
                (BG, MUTED)
            };
            let selected = hub.page == page;
            let t = l.visual.map_or(1., |v| v.arrival);
            let area = if selected { b.inset((1. - t) * 4.) } else { b };
            self.fill(area, if selected { 15. + 8. * t } else { 13. }, bg);
            let typing = page == Page::Mirror && selected && hub.exchange.keyboard.enabled;
            let icon = if typing { "\u{E765}" } else { icon(page) };
            let title = if typing {
                if b.w < 100. {
                    "Ввод"
                } else {
                    "Ввод с ПК"
                }
            } else if page == Page::Alerts && b.w < 126. {
                if b.w < 72. {
                    "Лента"
                } else {
                    "События"
                }
            } else if page == Page::Messages && b.w < 111. {
                "SMS"
            } else {
                page.label()
            };
            if b.w >= 126. {
                self.lockup(b, icon, title, fg);
            } else {
                self.text(rect(b.x, b.y + 3., b.w, 21.), 8, fg, icon);
                self.text(rect(b.x, b.y + 23., b.w, 21.), 4, fg, title);
            }
            if !selected
                && ((page == Page::Alerts && !hub.notes.is_empty())
                    || (page == Page::Calls
                        && (hub.data.can_answer
                            || (hub.data.can_connect && hub.incoming.is_some()))))
            {
                self.fill(rect(b.x + b.w - 13., b.y + 5., 8., 8.), 4., accent(page));
            }
        }
        if let Some((_, first)) = l.tabs.first() {
            let index = l.visual.map_or_else(
                || {
                    Page::ALL
                        .iter()
                        .position(|p| *p == hub.page)
                        .unwrap_or_default() as f32
                },
                |v| v.index,
            );
            let width = (first.w * 0.28).max(23.);
            self.fill(
                rect(
                    first.x + (first.w - width) / 2. + index * (first.w + 4.),
                    65.,
                    width,
                    3.,
                ),
                1.5,
                accent(hub.page),
            );
        }
    }

    pub(super) unsafe fn section(
        &self,
        s: &Sections,
        hub: &Hub,
        hover: Option<Action>,
        pressed: Option<Action>,
    ) {
        let page = s.page;
        let b = s.bounds;
        let v = s.viewport;
        let tone = accent(page);
        let colors = |action: Do, color: u32| {
            let a = Some(Action::Feature(action));
            if a == pressed {
                (ACCENT, BG)
            } else if a == hover {
                (WHITE, BG)
            } else if color != 0 {
                (color, BG)
            } else {
                (0x393747, WHITE)
            }
        };
        if hub.detail.is_none() {
            self.text(rect(b.x + 4., TOP, b.w - 16., 45.), 7, WHITE, page.label());
            let status = s.status;
            let strong = hover == Some(Action::Feature(Do::Info));
            self.fill(status, 24., if strong { 0x353444 } else { SURFACE });
            if hub.in_call() {
                let center = b.x + b.w / 2.;
                let r = (status.h * 0.19).min(46.);
                let y = status.y + status.h * 0.36;
                for (scale, t) in [(1.55, 0.04), (1.24, 0.08), (1., 0.19)] {
                    let p = r * scale;
                    self.fill(
                        rect(center - p, y - p, p * 2., p * 2.),
                        p,
                        controls::mix(SURFACE, tone, t),
                    );
                }
                self.text(
                    rect(center - r, y - r, 2. * r, 2. * r),
                    11,
                    tone,
                    "\u{E717}",
                );
                self.text(
                    rect(b.x, status.y + status.h * 0.61, b.w, 36.),
                    if b.w < 300. { 1 } else { 13 },
                    WHITE,
                    hub.hint.unwrap_or_else(|| hub.status()),
                );
                self.text(
                    rect(b.x, status.y + status.h * 0.61 + 34., b.w, 20.),
                    4,
                    MUTED,
                    "iPhone 17 Pro",
                );
            } else {
                let idle = hub.idle_line();
                let pad = if b.w > 390. { 72. } else { 16. };
                if pad > 20. {
                    self.fill(
                        rect(b.x + 14., status.y + status.h / 2. - 22., 44., 44.),
                        18.,
                        controls::mix(SURFACE, tone, 0.14),
                    );
                    self.text(
                        rect(b.x + 14., status.y + status.h / 2. - 22., 44., 44.),
                        8,
                        tone,
                        icon(page),
                    );
                }
                let heading = match page {
                    Page::Alerts => "Уведомления iPhone",
                    Page::Calls if idle => "Линия подключена",
                    Page::Calls if hub.data.can_answer => "Входящий звонок",
                    Page::Calls => "Телефонная линия",
                    Page::Messages => "SMS на iPhone",
                    Page::Mirror => "",
                };
                let info = hub.hint.unwrap_or_else(|| {
                    if idle && !hub.route_status().is_empty() {
                        hub.route_status()
                    } else {
                        hub.status()
                    }
                });
                let compact =
                    idle || status.h <= 70. && info.chars().count() as f32 * 8. < b.w - pad - 36.;
                let dy = if compact { (status.h - 44.) / 2. } else { 8. };
                self.text(
                    rect(b.x + pad, status.y + dy, b.w - pad - 36., 21.),
                    2,
                    tone,
                    heading,
                );
                self.text(
                    rect(
                        b.x + pad,
                        status.y + dy + 22.,
                        b.w - pad - 36.,
                        if compact { 22. } else { status.h - dy - 24. },
                    ),
                    if compact { 5 } else { 9 },
                    WHITE,
                    info,
                );
            }
            self.text(rect(b.x + b.w - 34., status.y, 26., status.h), 1, tone, "›");
            if let Some(r) = s.route {
                let over = hover == Some(Action::Feature(Do::AudioInfo));
                self.fill(r, 22., if over { 0x353444 } else { SURFACE });
                self.text(
                    rect(r.x + 16., r.y + 7., r.w - 44., 21.),
                    2,
                    tone,
                    if hub.data.can_connect && hub.fallback.is_some() {
                        "События iPhone · ANCS"
                    } else {
                        "Звук звонка"
                    },
                );
                self.text(
                    rect(r.x + 16., r.y + 30., r.w - 50., 40.),
                    9,
                    WHITE,
                    hub.route_status(),
                );
                self.text(rect(r.x + r.w - 34., r.y, 26., r.h), 1, tone, "›");
            }
        }
        let keypad = hub.keypad();
        if keypad {
            if hub.number.is_empty() {
                self.text(
                    v,
                    14,
                    MUTED,
                    if v.w < 300. {
                        "Введите номер"
                    } else {
                        "Введите номер с клавиатуры"
                    },
                );
            } else {
                self.text(
                    v,
                    if v.w < 300. && hub.number.len() > 14 {
                        1
                    } else {
                        13
                    },
                    WHITE,
                    &hub.number,
                );
            }
        }
        for k in &s.buttons {
            let (bg, fg) = if k.enabled {
                colors(k.a, k.color)
            } else {
                (0x262530, 0x92899e)
            };
            let normal =
                Some(Action::Feature(k.a)) != hover && Some(Action::Feature(k.a)) != pressed;
            match k.a {
                Do::Digit(_) | Do::Erase => {
                    let bg = if normal && k.enabled { SURFACE } else { bg };
                    self.fill(k.b, k.b.h * 0.45, bg);
                    if let Do::Digit(c) = k.a {
                        self.text(k.b, 13, fg, &c.to_string());
                    } else {
                        self.text(k.b, 8, fg, "\u{E750}");
                    }
                    continue;
                }
                Do::ReleaseLine if normal => {
                    self.text(k.b, 15, MUTED, k.label);
                    continue;
                }
                _ => {}
            }
            self.fill(
                k.b,
                if k.color != 0 { 24. } else { 15. },
                if normal && k.enabled && k.color == 0 {
                    RAISED
                } else {
                    bg
                },
            );
            let label = match (k.a, hub.incoming.as_ref()) {
                (Do::CallAction(_, ancs_wire::CallAction::Positive), Some(c)) => {
                    c.positive.as_deref().unwrap_or("—")
                }
                (Do::CallAction(_, ancs_wire::CallAction::Negative), Some(c)) => {
                    c.negative.as_deref().unwrap_or("—")
                }
                _ => k.label,
            };
            let glyph = match k.a {
                Do::Dial | Do::Answer => "\u{e717}",
                Do::End => "\u{e778}",
                Do::Refresh => "\u{e72c}",
                Do::Banners => "\u{ea8f}",
                Do::Book(true) if k.b.w > 128. => "\u{e734}",
                Do::Book(false) if k.b.w > 128. => "\u{e81c}",
                Do::CloseBook if k.b.w > 128. => "\u{e75f}",
                _ => "",
            };
            if k.b.w < 115. {
                self.text(k.b, 4, fg, label);
            } else {
                self.lockup(k.b, glyph, label, fg);
            }
        }
        if keypad || hub.detail.is_none() && hub.in_call() {
            return;
        }
        self.target
            .PushAxisAlignedClip(&v.raw(), D2D1_ANTIALIAS_MODE_ALIASED);
        if let Some(item) = &hub.detail {
            self.fill(v, 20., SURFACE);
            self.text(
                rect(v.x + 18., v.y + 16. - s.offset, v.w - 36., v.h + s.limit),
                9,
                WHITE,
                &detail(item),
            );
        } else if s.items.is_empty() {
            let center = v.y + v.h.min(320.) / 2.;
            if v.h > 150. {
                self.fill(
                    rect(v.x + v.w / 2. - 32., center - 66., 64., 56.),
                    24.,
                    tone,
                );
                self.text(
                    rect(v.x + v.w / 2. - 32., center - 66., 64., 56.),
                    8,
                    BG,
                    icon(page),
                );
            }
            let title = match page {
                Page::Alerts if hub.receiver.is_some() => "Нет уведомлений",
                Page::Alerts => "Уведомления отключены",
                Page::Calls
                    if hub.data.can_answer || (hub.data.can_connect && hub.incoming.is_some()) =>
                {
                    "Входящий звонок"
                }
                Page::Calls if hub.data.can_end => "Активный вызов",
                Page::Calls if hub.data.can_connect => "Линия отключена",
                Page::Calls if hub.loading.is_some() => "Загрузка с iPhone…",
                Page::Calls if !hub.book_error.is_empty() => "Список недоступен",
                Page::Calls if hub.book.is_some() => "Список пуст",
                Page::Calls if hub.data.can_dial => "Готов к звонкам",
                Page::Calls => "Управление вызовами",
                _ => "Список сообщений пуст",
            };
            let sub = match page {
                Page::Alerts if hub.receiver.is_none() => "Нажмите «Подключить» для начала",
                Page::Alerts => "Уведомления хранятся до отключения",
                Page::Messages => "Нажмите «Обновить» для загрузки",
                Page::Calls if hub.data.can_connect => "ANCS передаёт действия без звука",
                Page::Calls if hub.loading.is_some() => "Bluetooth · PBAP",
                Page::Calls if !hub.book_error.is_empty() => hub.book_error.as_str(),
                Page::Calls if hub.book.is_some() => "Проверьте синхронизацию контактов на iPhone",
                Page::Calls if hub.data.can_dial => "Входящие появятся здесь",
                _ => "Проверяем состояние линии…",
            };
            let y = if v.h > 150. { center } else { center - 24. };
            self.text(rect(v.x, y, v.w, 24.), 0, WHITE, title);
            self.text(
                rect(
                    v.x,
                    y + 25.,
                    v.w,
                    if hub.book.is_some() { 64. } else { 24. },
                ),
                if hub.book.is_some() { 10 } else { 4 },
                MUTED,
                sub,
            );
        } else {
            for &(i, r, reply) in &s.items {
                let Some(item) = hub.item(i) else { continue };
                let over = hover == Some(Action::Feature(Do::Details(i)));
                self.fill(r, 19., if over { 0x353444 } else { SURFACE });
                let title = if item.title.is_empty() {
                    "Без заголовка"
                } else {
                    &item.title
                };
                let body = if item.body.is_empty() {
                    "Текст недоступен"
                } else {
                    &item.body
                };
                let call = page == Page::Calls;
                let missed = call && item.source.starts_with("Пропущенный");
                let color = if missed { PINK } else { tone };
                let avatar = r.w >= 422.;
                let left = if avatar { 72. } else { 16. };
                let start = r.x + left;
                let available = r.w - left - if reply.is_some() { 110. } else { 24. };
                if avatar {
                    let name = if page == Page::Alerts {
                        &item.source
                    } else {
                        title
                    };
                    let initial = name.chars().next().filter(|c| c.is_alphabetic());
                    let glyph = initial
                        .map_or_else(|| icon(page).to_string(), |c| c.to_uppercase().collect());
                    let tint = if missed {
                        PINK
                    } else {
                        [tone, ACCENT, TEAL, 0xffd5a5, 0xa9d2ff]
                            [name.chars().fold(0, |s, c| (s + c as usize) % 5)]
                    };
                    let badge = rect(
                        r.x + 14.,
                        r.y + if call { (r.h - 44.) / 2. } else { 14. },
                        44.,
                        44.,
                    );
                    self.fill(
                        badge,
                        if page == Page::Alerts { 15. } else { 22. },
                        controls::mix(SURFACE, tint, 0.16),
                    );
                    self.text(badge, if initial.is_some() { 1 } else { 8 }, tint, &glyph);
                }
                if call {
                    let wide = r.w >= 500.;
                    let width = available - if wide { 206. } else { 14. };
                    let right = r.x + r.w - 40.;
                    self.text(
                        rect(start, r.y + 10., width, 24.),
                        6,
                        if missed { PINK } else { WHITE },
                        title,
                    );
                    if body != title {
                        self.text(rect(start, r.y + 36., width, 20.), 5, MUTED, body);
                    }
                    if wide {
                        let (direction, when) =
                            item.source.split_once(" · ").unwrap_or((&item.source, ""));
                        self.text(
                            rect(right - 190., r.y + 12., 190., 21.),
                            15,
                            color,
                            direction,
                        );
                        self.text(rect(right - 190., r.y + 36., 190., 20.), 15, MUTED, when);
                    } else {
                        self.text(
                            rect(start, r.y + 58., r.w - left - 22., 21.),
                            12,
                            color,
                            &item.source,
                        );
                    }
                    self.text(rect(right + 5., r.y, 26., r.h), 17, color, "\u{e76c}");
                    continue;
                }
                self.text(
                    rect(start, r.y + 8., available, 22.),
                    2,
                    color,
                    &item.source,
                );
                self.text(rect(start, r.y + 30., available, 25.), 6, WHITE, title);
                self.text(
                    rect(start, r.y + 56., r.w - left - 16., 40.),
                    9,
                    MUTED,
                    body,
                );
                if let Some(reply) = reply {
                    let (bg, fg) = colors(Do::Reply(i), 0);
                    self.fill(reply, 16., bg);
                    self.text(reply, 4, fg, "Ответить");
                }
            }
        }
        if s.limit > 0. {
            let size = (v.h * v.h / (v.h + s.limit)).max(25.);
            self.fill(
                rect(
                    v.x + v.w - 4.,
                    v.y + (v.h - size) * s.offset / s.limit,
                    3.,
                    size,
                ),
                1.5,
                tone,
            );
        }
        self.target.PopAxisAlignedClip();
    }
}
