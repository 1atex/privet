#![windows_subsystem = "windows"]
mod bridge;
mod clipboard;
mod compose;
mod keyboard;
mod policy;
mod sections;
mod toast;
mod ui;
mod window;
use bridge::{Bridge, Frame};
use sections::{Do, Hub, Page};
use std::cell::RefCell;
use std::time::{Duration, Instant};
use ui::{Action, Layout, Painter};
use windows::{
    core::*,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

thread_local! { static STATE:RefCell<Option<App>> = const { RefCell::new(None) }; }
const WM_MOUSELEAVE: u32 = 0x02a3;
const FRAME_READY: u32 = WM_APP + 1;

#[derive(Default)]
struct Visibility {
    eco: bool,
    hidden_since: Option<Instant>,
    paused: bool,
}
impl Visibility {
    fn update(&mut self, now: Instant, hidden: bool, keep_playing: bool) -> Option<bool> {
        let next = if hidden && !keep_playing {
            now.duration_since(*self.hidden_since.get_or_insert(now))
                >= Duration::from_secs(if self.eco { 3 } else { 8 })
        } else {
            self.hidden_since = None;
            false
        };
        (std::mem::replace(&mut self.paused, next) != next).then_some(next)
    }
}

struct App {
    hub: Hub,
    bridge: Bridge,
    painter: Option<Painter>,
    frame: Option<Frame>,
    serial: u64,
    connected: bool,
    switch_mode: bool,
    new_aspect: Option<(u32, u32)>,
    motion: ui::Motion,
    hover: Option<Action>,
    focus: Option<Action>,
    pressed: Option<Action>,
    finger: Option<(f32, f32)>,
    wheel: policy::Wheel,
    timer_ms: u32,
    testing: Option<Instant>,
    fps: u32,
    frames: u32,
    stamp: Instant,
    visibility: Visibility,
    idle: policy::Idle,
    connect_on_start: bool,
    call_trace: Option<std::fs::File>,
    last_call_trace: String,
}
impl App {
    fn new(hwnd: HWND) -> Self {
        let window = hwnd.0 as usize;
        let connect_on_start = std::env::args_os().any(|a| a == "--connect-calls");
        let mut hub = Hub::default();
        hub.select(Page::Calls);
        if !connect_on_start || std::env::args_os().any(|a| a == "--audio") {
            hub.select(Page::Mirror);
        }
        let call_trace = if std::env::args_os().any(|a| a == "--diagnostics") {
            std::env::var_os("LOCALAPPDATA").and_then(|root| {
                let dir = std::path::PathBuf::from(root).join("Privet");
                std::fs::create_dir_all(&dir).ok()?;
                std::fs::File::create(dir.join("calls.log")).ok()
            })
        } else {
            None
        };
        let bridge = Bridge::new(move || {
            // Pixels stay in the latest-frame slot, never in the message.
            let _ =
                unsafe { PostMessageW(Some(HWND(window as _)), FRAME_READY, WPARAM(0), LPARAM(0)) };
        });
        hub.stopped = bridge.stopped();
        hub.exchange.prefs = policy::Preferences::load();
        Self {
            hub,
            connect_on_start,
            call_trace,
            last_call_trace: String::new(),
            bridge,
            painter: None,
            frame: None,
            serial: 0,
            connected: false,
            switch_mode: false,
            new_aspect: None,
            motion: ui::Motion::default(),
            hover: None,
            focus: None,
            pressed: None,
            finger: None,
            wheel: policy::Wheel::default(),
            timer_ms: 100,
            testing: None,
            fps: 0,
            frames: 0,
            stamp: Instant::now(),
            visibility: Visibility::default(),
            idle: policy::Idle::default(),
        }
    }
    fn visibility(&mut self, minimized: bool, foreground: bool) {
        if minimized {
            self.drop_still();
        }
        self.visibility.eco = self.hub.exchange.prefs.eco;
        let hidden = minimized
            || self.hub.page != Page::Mirror
            || (self.hub.exchange.prefs.focus_pause && !foreground);
        if let Some(pause) = self.visibility.update(
            Instant::now(),
            hidden,
            self.hub.exchange.background && self.bridge.audio_enabled(),
        ) {
            self.bridge.set_hidden(pause);
        }
    }
    unsafe fn observe_language(&mut self, hwnd: HWND) {
        let e = &mut self.hub.exchange;
        if !e.keyboard.enabled {
            e.languages.detach();
            return;
        }
        if self.hub.page != Page::Mirror
            || self.frame.is_none()
            || GetFocus() != hwnd
            || GetForegroundWindow() != hwnd
        {
            return;
        }
        let language = GetKeyboardLayout(0).0 as usize as u16;
        if e.languages.observe(language, e.prefs.follow) {
            e.start(hwnd, &self.bridge, clipboard::Command::Language);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    fn check_idle(&mut self) -> bool {
        let running = !self.hub.stopped
            && self.hub.exchange.prefs.eco
            && !(self.hub.exchange.background && self.bridge.audio_enabled());
        let now = Instant::now();
        if self.finger.is_some() || self.pressed.is_some() {
            self.idle.touch(now);
        }
        let next = self
            .idle
            .remaining(now, running.then_some(self.hub.exchange.prefs.timeout));
        if next == Some(0) {
            self.trigger(Action::Pause);
            self.hub.exchange.eco_stop = true;
            return true;
        }
        let was = std::mem::replace(&mut self.hub.exchange.idle_warning, next);
        next != was
    }
    fn tick(&mut self) -> bool {
        let connected = !self.hub.stopped && self.bridge.connected();
        let mut dirty = self.connected != connected;
        if !connected {
            if self.connected {
                self.hub.exchange.stop_input(&self.bridge);
            }
            self.frame = None;
            self.wheel = policy::Wheel::default();
            self.finger = None;
        } else if let Some(frame) = self.bridge.take_frame() {
            if self
                .frame
                .as_ref()
                .is_some_and(|f| f.width != frame.width || f.height != frame.height)
            {
                self.cancel();
            }
            if self
                .frame
                .as_ref()
                .is_none_or(|f| f.width != frame.width || f.height != frame.height)
            {
                self.new_aspect = Some((frame.width, frame.height));
            }
            self.serial += 1;
            self.frames += 1;
            self.frame = Some(frame);
            dirty = true;
        }
        self.hub
            .exchange
            .stats
            .update(Instant::now(), connected && !self.visibility.paused);
        self.connected = connected;
        if self.stamp.elapsed().as_secs_f32() >= 1. {
            if self.frame.is_none() {
                self.hub.mirror_status = self.bridge.status();
            }
            self.fps = (self.frames as f32 / self.stamp.elapsed().as_secs_f32()).round() as u32;
            if !self.hub.stopped {
                self.hub.exchange.stats.sample(self.fps);
            }
            self.frames = 0;
            self.stamp = Instant::now();
            dirty |= !self.hub.stopped || self.hub.exchange.menu;
        }
        if self
            .testing
            .is_some_and(|t| t.elapsed() >= Duration::from_secs(5))
        {
            self.testing = None;
            dirty = true;
        }
        let ringing =
            self.hub.data.can_answer || (self.hub.data.can_connect && self.hub.incoming.is_some());
        let changed = self.hub.poll();
        if !ringing
            && (self.hub.data.can_answer
                || (self.hub.data.can_connect && self.hub.incoming.is_some()))
        {
            self.pressed = None;
            self.trigger(Action::Navigate(Page::Calls));
        }
        if self.hub.data.can_dial || self.hub.data.can_end {
            self.connect_on_start = false;
        }
        if changed {
            if let Some(trace) = &mut self.call_trace {
                use std::io::Write;
                let info = &self.hub.data;
                let status = format!("{} | {}", info.calls, info.audio);
                if self.last_call_trace != status {
                    let _ = writeln!(trace, "{status}");
                    self.last_call_trace = status;
                }
            }
        }
        if self.connect_on_start && self.hub.data.can_connect {
            self.connect_on_start = false;
            if let Some(phone) = &self.hub.phone {
                phone.connect();
            }
        }
        changed || (self.hub.page == Page::Mirror && dirty)
    }
    fn trigger(&mut self, a: Action) {
        match a {
            Action::Navigate(page) => {
                if page != Page::Mirror {
                    self.drop_still();
                }
                self.hub.exchange.menu = false;
                self.cancel();
                if page != Page::Mirror {
                    self.hub.exchange.stop_input(&self.bridge);
                }
                self.hover = None;
                self.focus = None;
                self.hub.select(page);
                if page != Page::Mirror && window::mini() {
                    self.switch_mode = true;
                }
            }
            Action::Feature(Do::Bluetooth) => unsafe {
                let target = w!("ms-settings:bluetooth");
                let result = windows::Win32::UI::Shell::ShellExecuteW(
                    None,
                    w!("open"),
                    target,
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
                self.hub.hint =
                    ((result.0 as isize) <= 32).then_some("Не удалось открыть приложение Windows");
            },
            Action::Feature(action) => {
                if matches!(
                    action,
                    Do::Answer
                        | Do::Connect
                        | Do::RoutePc
                        | Do::CallAction(_, ancs_wire::CallAction::Positive)
                ) {
                    self.bridge.stop_audio();
                }
                self.hub.action(action)
            }
            Action::Freeze => {
                if self.hub.exchange.still.is_some() {
                    self.trigger(Action::Start);
                } else if !self.hub.stopped && self.bridge.connected() {
                    if let Some(frame) = self.frame.take() {
                        self.trigger(Action::Pause);
                        self.hub.exchange.menu = false;
                        self.hub.exchange.still = Some(frame);
                    }
                }
            }
            Action::Start if !self.hub.stopped => (),
            Action::Start | Action::Pause => {
                self.drop_still();
                self.cancel();
                self.hub.exchange.stop_input(&self.bridge);
                if self.hub.stopped {
                    self.hub.exchange.stats = policy::Stats::default();
                    self.stamp = Instant::now();
                    self.fps = 0;
                    self.frames = 0;
                } else {
                    self.hub.exchange.stats.update(Instant::now(), false);
                }
                self.bridge.toggle_pause();
                self.idle = policy::Idle::default();
                self.hub.exchange.idle_warning = None;
                self.hub.exchange.eco_stop = false;
                self.hub.stopped = self.bridge.stopped();
                self.hub.mirror_status.clear();
                self.frame = None;
                self.hover = None;
                self.focus = None;
                self.hub.exchange.audio = self.bridge.audio_enabled();
            }
            Action::Extend => {
                self.idle.touch(Instant::now());
                self.hub.exchange.idle_warning = None;
            }
            Action::Tools => {
                self.cancel();
                self.hub.exchange.release_keys(&self.bridge);
                self.hub.exchange.menu = !self.hub.exchange.menu;
                self.focus = None;
                self.hover = None;
            }
            Action::Panel => {
                self.hub.exchange.menu = false;
                self.cancel();
                self.hub.exchange.release_keys(&self.bridge);
                self.switch_mode = true;
                self.focus = None;
                self.hover = None;
            }
            Action::Quick(_) | Action::Pin => unreachable!(),
            Action::Prev => self.bridge.swipe(0.18, 0.5, 0.82, 0.5),
            Action::Next => self.bridge.swipe(0.82, 0.5, 0.18, 0.5),
            Action::Test if self.testing.is_some() || self.frame.is_none() => (),
            _ => {
                if a == Action::Test {
                    self.testing = Some(Instant::now());
                }
                self.bridge.button(a.name());
            }
        }
    }
    fn drop_still(&mut self) {
        if self.hub.exchange.still.take().is_some() {
            self.painter = None;
        }
    }
    fn scroll_if_ready(&mut self) {
        if self.hub.page == Page::Mirror
            && self.frame.is_some()
            && self.finger.is_none()
            && self.bridge.connected()
        {
            if let Some((x, y, end_x, end_y)) = self.wheel.take(Instant::now()) {
                self.bridge.swipe(x, y, end_x, end_y);
            }
        } else {
            self.wheel = policy::Wheel::default();
        }
    }
    unsafe fn refresh_timer(&mut self, hwnd: HWND) {
        let delay = if IsIconic(hwnd).as_bool() {
            250
        } else if self.motion.running() || self.wheel.pending() {
            16
        } else if self.hub.stopped {
            160
        } else {
            100
        };
        if self.timer_ms != delay && SetTimer(Some(hwnd), 1, delay, None) != 0 {
            self.timer_ms = delay;
        }
    }
    fn cancel(&mut self) {
        self.wheel = policy::Wheel::default();
        if let Some((x, y)) = self.finger.take() {
            self.bridge.release(x, y);
        }
        self.pressed = None;
    }
}

unsafe fn dpi(hwnd: HWND) -> f32 {
    GetDpiForWindow(hwnd).max(96) as f32 / 96.
}
unsafe fn activate(app: &mut App, hwnd: HWND, a: Action, pinned: bool) {
    match a {
        Action::Pin => {
            let z = if pinned { HWND_NOTOPMOST } else { HWND_TOPMOST };
            let _ = SetWindowPos(
                hwnd,
                Some(z),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
        Action::Quick(cmd) => {
            if matches!(
                cmd,
                clipboard::Command::Timeout(_) | clipboard::Command::Eco
            ) {
                app.idle.touch(Instant::now());
                app.hub.exchange.idle_warning = None;
            }
            app.hub.exchange.start(hwnd, &app.bridge, cmd);
        }
        _ => app.trigger(a),
    }
}
unsafe fn dispatch(app: &mut App, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    match msg {
        WM_WTSSESSION_CHANGE if wp.0 == 7 => {
            app.drop_still();
            if !app.hub.stopped {
                app.trigger(Action::Pause);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            return Some(LRESULT(0));
        }
        WM_POWERBROADCAST if wp.0 as u32 == PBT_APMSUSPEND => {
            app.drop_still();
            if !app.hub.stopped {
                app.trigger(Action::Pause);
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            return Some(LRESULT(1));
        }
        WM_INPUTLANGCHANGE | WM_SETFOCUS => {
            app.observe_language(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
            return None;
        }
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_LBUTTONDOWN | WM_MOUSEWHEEL | WM_MOUSEHWHEEL
        | WM_NCLBUTTONDOWN
            if app.hub.page == Page::Mirror =>
        {
            app.idle.touch(Instant::now());
            if msg == WM_KEYDOWN {
                app.observe_language(hwnd);
            }
        }
        WM_MOUSEMOVE if app.finger.is_some() => app.idle.touch(Instant::now()),
        _ => (),
    }
    // Frames are signalled by the decoder. A timer only handles animation,
    // power policy and Bluetooth events. Neither message needs a new layout.
    if matches!(msg, FRAME_READY | WM_TIMER) {
        app.visibility(IsIconic(hwnd).as_bool(), GetForegroundWindow() == hwnd);
        let mut dirty = app.tick() || app.motion.running();
        if app.wheel.pending() {
            app.scroll_if_ready();
        }
        let was_input = app.hub.exchange.keyboard.enabled;
        dirty |= app.hub.exchange.tick(hwnd, &app.bridge);
        if was_input != app.hub.exchange.keyboard.enabled {
            app.observe_language(hwnd);
        }
        dirty |= app.check_idle();
        app.refresh_timer(hwnd);
        if dirty {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        return Some(LRESULT(0));
    }
    let scale = dpi(hwnd);
    let mut r = RECT::default();
    GetClientRect(hwnd, &mut r).ok()?;
    let (w, h) = (r.right.max(1) as u32, r.bottom.max(1) as u32);
    let aspect = app
        .frame
        .as_ref()
        .or(app.hub.exchange.still.as_ref())
        .map(|f| f.width as f32 / f.height as f32)
        .unwrap_or_else(|| {
            if window::mini() {
                (w as f32 - 14. * scale).max(1.) / (h as f32 - 14. * scale).max(1.)
            } else {
                1206. / 2622.
            }
        });
    let mut layout = Layout::screen(
        w as f32 / scale,
        h as f32 / scale,
        aspect,
        !window::mini(),
        &app.hub,
    );
    let pinned = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0;
    if pinned {
        layout.mark_pinned();
    }
    let mut point = POINT {
        x: lp.0 as i16 as i32,
        y: (lp.0 >> 16) as i16 as i32,
    };
    if matches!(msg, WM_MOUSEWHEEL | WM_MOUSEHWHEEL) {
        let _ = ScreenToClient(hwnd, &mut point);
    }
    let (x, y) = (point.x as f32 / scale, point.y as f32 / scale);
    let ready = app.frame.is_some();
    // Observe both ordinary and system keys (Alt) only inside this window.
    // Shortcut dispatch still receives every key used to extend a selection.
    if app.hub.exchange.keyboard.enabled {
        match msg {
            WM_KEYDOWN | WM_SYSKEYDOWN | WM_KEYUP | WM_SYSKEYUP => {
                let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
                let repeat = down && lp.0 & (1 << 30) != 0;
                let scan = keyboard::scan(((lp.0 >> 16) & 0x1ff) as u16, wp.0 as u16);
                if !ready
                    || app.hub.page != Page::Mirror
                    || GetFocus() != hwnd
                    || GetForegroundWindow() != hwnd
                    || [
                        VK_LWIN, VK_RWIN, VK_RMENU, VK_LBUTTON, VK_RBUTTON, VK_MBUTTON,
                    ]
                    .iter()
                    .any(|key| GetKeyState(key.0 as i32) < 0)
                {
                    app.hub.exchange.keyboard.cancel_layout();
                } else if !app.hub.exchange.prefs.follow
                    && app.hub.exchange.keyboard.layout_event(scan, down, repeat)
                {
                    app.hub
                        .exchange
                        .start(hwnd, &app.bridge, clipboard::Command::Language);
                    return Some(LRESULT(0));
                }
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN | WM_NCLBUTTONDOWN | WM_MOUSEWHEEL
            | WM_MOUSEHWHEEL | WM_ENTERSIZEMOVE => app.hub.exchange.keyboard.cancel_layout(),
            _ => (),
        }
    }
    let hit = layout.hit(x, y).filter(|a| {
        a.available(ready)
            && (*a != Action::Quick(clipboard::Command::Language)
                || app.hub.exchange.keyboard.enabled)
    });
    layout.focus = app.focus;
    let mut dirty = true;
    match msg {
        WM_PAINT => {
            layout.animate(&mut app.motion, &app.hub, app.hover, app.pressed);
            let mut ps = PAINTSTRUCT::default();
            let _ = BeginPaint(hwnd, &mut ps);
            if app.painter.is_none() {
                app.painter = Painter::new(hwnd, w, h, scale).ok();
            }
            if let Some(p) = app.painter.as_mut() {
                if p.paint(
                    w,
                    h,
                    scale,
                    &layout,
                    app.frame.as_ref().or(app.hub.exchange.still.as_ref()),
                    app.serial,
                    app.hover,
                    app.pressed,
                    app.fps,
                    app.testing,
                    &app.hub,
                )
                .is_err()
                {
                    app.painter = None;
                }
            }
            let _ = EndPaint(hwnd, &ps);
            app.refresh_timer(hwnd);
            dirty = false;
        }
        WM_ERASEBKGND => return Some(LRESULT(1)),
        WM_SIZE => app.visibility(IsIconic(hwnd).as_bool(), GetForegroundWindow() == hwnd),
        WM_LBUTTONDOWN => {
            app.wheel = policy::Wheel::default();
            app.focus = None;
            if let Some(action) = hit {
                app.pressed = Some(action);
                let _ = SetCapture(hwnd);
            } else if app.hub.page == Page::Mirror
                && layout.video.contains(x, y)
                && app.frame.is_some()
            {
                let pos = layout.video.fraction(x, y);
                app.finger = Some(pos);
                app.bridge.touch(pos.0, pos.1);
                let _ = SetCapture(hwnd);
            }
        }
        WM_MOUSEMOVE => {
            if app.hover.is_none() && hit.is_some() {
                let mut watch = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut watch);
            }
            dirty = app.hover != hit;
            app.hover = hit;
            if app.finger.is_some() {
                let pos = layout.video.fraction(x, y);
                app.bridge.touch(pos.0, pos.1);
                app.finger = Some(pos);
            }
            if app.hover.is_some() || ready && layout.video.contains(x, y) {
                if let Ok(cursor) = LoadCursorW(None, IDC_HAND) {
                    let _ = SetCursor(Some(cursor));
                }
            }
        }
        WM_MOUSELEAVE => app.hover = None,
        WM_LBUTTONUP => {
            if app.finger.take().is_some() {
                let pos = layout.video.fraction(x, y);
                app.bridge.release(pos.0, pos.1);
            }
            if let Some(a) = app.pressed.take().filter(|v| Some(*v) == hit) {
                activate(app, hwnd, a, pinned);
            }
            let _ = ReleaseCapture();
        }
        WM_KILLFOCUS | WM_CAPTURECHANGED | WM_CANCELMODE | WM_ENTERMENULOOP => {
            if msg == WM_KILLFOCUS {
                app.focus = None;
            }
            if msg != WM_CAPTURECHANGED {
                app.hub.exchange.release_keys(&app.bridge);
            }
            app.cancel();
            app.hover = None;
        }
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let delta = (wp.0 >> 16) as i16 as i32;
            if app.hub.page != Page::Mirror && msg == WM_MOUSEWHEEL {
                app.hub.scroll(-(delta as f32) * 0.6, layout.limit);
                app.hover = None;
            } else if ready
                && app.finger.is_none()
                && layout.video.contains(x, y)
                && !app.visibility.paused
            {
                let horizontal = msg == WM_MOUSEHWHEEL || (wp.0 & 4) != 0;
                let step = if msg == WM_MOUSEHWHEEL { -delta } else { delta };
                app.wheel.push(
                    Instant::now(),
                    horizontal,
                    step,
                    layout.video.fraction(x, y),
                );
                app.scroll_if_ready();
                app.refresh_timer(hwnd);
            }
        }
        WM_KEYUP | WM_SYSKEYUP if app.hub.exchange.keyboard.enabled => {
            if matches!(
                VIRTUAL_KEY(wp.0 as u16),
                VK_PACKET | VK_PROCESSKEY | VK_SNAPSHOT | VK_PAUSE
            ) {
                return None;
            }
            let scan = keyboard::scan(((lp.0 >> 16) & 0x1ff) as u16, wp.0 as u16);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            app.hub.exchange.keyboard.up(scan, ctrl, shift, &app.bridge);
            return None;
        }
        WM_KEYDOWN => {
            if GetFocus() != hwnd
                || GetForegroundWindow() != hwnd
                || [VK_LWIN, VK_RWIN, VK_MENU]
                    .iter()
                    .any(|k| GetKeyState(k.0 as i32) < 0)
            {
                return None;
            }
            let key = VIRTUAL_KEY(wp.0 as u16);
            let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
            let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
            if lp.0 & (1 << 30) != 0 {
                if app.hub.page == Page::Mirror
                    && ready
                    && !layout.covers_display()
                    && !matches!(key, VK_PACKET | VK_PROCESSKEY | VK_SNAPSHOT | VK_PAUSE)
                {
                    let scan = keyboard::scan(((lp.0 >> 16) & 0x1ff) as u16, wp.0 as u16);
                    app.hub
                        .exchange
                        .keyboard
                        .repeat(scan, ctrl, shift, &app.bridge);
                }
                return Some(LRESULT(0));
            }
            if app.hub.page == Page::Mirror && !ctrl && key == VK_F9 {
                app.trigger(Action::Freeze);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return Some(LRESULT(0));
            }
            if app.hub.page == Page::Mirror
                && !ctrl
                && key == VK_ESCAPE
                && !app.hub.exchange.menu
                && app.hub.exchange.still.is_some()
            {
                app.drop_still();
                let _ = InvalidateRect(Some(hwnd), None, false);
                return Some(LRESULT(0));
            }
            if app.hub.page == Page::Mirror
                && !ctrl
                && (key == VK_F8 || (key == VK_ESCAPE && app.hub.exchange.menu))
            {
                if window::mini() {
                    app.trigger(Action::Panel);
                }
                app.trigger(Action::Tools);
                let _ = InvalidateRect(Some(hwnd), None, false);
                return Some(LRESULT(0));
            }
            if app.hub.page == Page::Mirror && ready && app.hub.exchange.keyboard.enabled {
                if let Some(cmd) = clipboard::Command::edit_key(key, ctrl, shift) {
                    app.hub.exchange.start(hwnd, &app.bridge, cmd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return Some(LRESULT(0));
                }
            }
            if key == VK_F7 && app.hub.page == Page::Mirror && !ctrl {
                app.hub.exchange.idle_warning = None;
                let _ = InvalidateRect(Some(hwnd), None, false);
                return Some(LRESULT(0));
            }
            if key == VK_F6
                && app.hub.page == Page::Mirror
                && ready
                && !ctrl
                && !shift
                && app.hub.exchange.keyboard.enabled
            {
                app.hub
                    .exchange
                    .start(hwnd, &app.bridge, clipboard::Command::Language);
                return Some(LRESULT(0));
            }
            if key == VK_F2 && app.hub.page == Page::Mirror && !ctrl {
                app.trigger(Action::Panel);
                return Some(LRESULT(0));
            }
            if !ctrl && (!app.hub.exchange.keyboard.enabled || layout.covers_display()) {
                if key == VK_TAB {
                    app.focus = layout.focus_after(app.focus, shift, ready);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return Some(LRESULT(0));
                }
                if matches!(key, VK_RETURN | VK_SPACE) && app.focus.is_some() {
                    if let Some(a) = app.focus.filter(|a| {
                        a.available(ready) && layout.targets().iter().any(|(t, _)| t == a)
                    }) {
                        activate(app, hwnd, a, pinned);
                    }
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return Some(LRESULT(0));
                }
                if app.hub.keypad() {
                    let edit = match key {
                        VK_RETURN if !app.hub.number.is_empty() => Some(Do::Dial),
                        VK_BACK => Some(Do::Erase),
                        VK_OEM_PLUS if shift => Some(Do::Digit('+')),
                        VK_ADD => Some(Do::Digit('+')),
                        _ if !shift && (0x30..=0x39).contains(&wp.0) => {
                            Some(Do::Digit(wp.0 as u8 as char))
                        }
                        _ if (0x60..=0x69).contains(&wp.0) => {
                            Some(Do::Digit((wp.0 as u8 - 0x60 + b'0') as char))
                        }
                        _ => None,
                    };
                    if let Some(edit) = edit {
                        app.focus = None;
                        app.hub.action(edit);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        return Some(LRESULT(0));
                    }
                }
            }
            if ctrl && app.hub.page == Page::Mirror {
                app.focus = None;
                if shift && key == VK_F3 && app.call_trace.is_some() {
                    app.trigger(Action::Test);
                    return Some(LRESULT(0));
                }
                if key == VK_P && !shift {
                    app.trigger(Action::Pause);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return Some(LRESULT(0));
                }
                if key == VK_X && !shift && app.hub.exchange.keyboard.enabled && ready {
                    app.hub
                        .exchange
                        .start(hwnd, &app.bridge, clipboard::Command::Cut);
                    return Some(LRESULT(0));
                }
                if let Some(cmd) = clipboard::Command::from_key(key, shift) {
                    app.hub.exchange.start(hwnd, &app.bridge, cmd);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    return Some(LRESULT(0));
                }
            }
            let a = if (0x31..=0x34).contains(&wp.0) && ctrl {
                Action::Navigate(Page::ALL[wp.0 - 0x31])
            } else if app.hub.page != Page::Mirror {
                match key {
                    VK_ESCAPE if app.hub.detail.is_some() => Action::Feature(Do::CloseDetails),
                    VK_ESCAPE if app.hub.book.is_some() => Action::Feature(Do::CloseBook),
                    VK_ESCAPE => Action::Navigate(Page::Mirror),
                    VK_UP | VK_DOWN | VK_NEXT | VK_PRIOR | VK_HOME | VK_END => {
                        let delta = match key {
                            VK_UP => -60.,
                            VK_DOWN => 60.,
                            VK_NEXT => 240.,
                            VK_PRIOR => -240.,
                            VK_HOME => -layout.limit,
                            _ => layout.limit,
                        };
                        app.hub.scroll(delta, layout.limit);
                        let _ = InvalidateRect(Some(hwnd), None, false);
                        return Some(LRESULT(0));
                    }
                    _ => return None,
                }
            } else {
                let scan = keyboard::scan(((lp.0 >> 16) & 0x1ff) as u16, wp.0 as u16);
                if layout.covers_display() {
                    return Some(LRESULT(0));
                }
                if app.frame.is_some()
                    && !matches!(key, VK_PACKET | VK_PROCESSKEY | VK_SNAPSHOT | VK_PAUSE)
                    && app
                        .hub
                        .exchange
                        .keyboard
                        .down(scan, ctrl, shift, &app.bridge)
                {
                    return Some(LRESULT(0));
                }
                match key {
                    VK_HOME => Action::Home,
                    VK_LEFT => Action::Prev,
                    VK_RIGHT => Action::Next,
                    VK_ESCAPE if window::mini() => Action::Panel,
                    VK_F3 => Action::Lock,
                    VK_F4 => Action::Siri,
                    VK_OEM_PLUS | VK_ADD => Action::Louder,
                    VK_OEM_MINUS | VK_SUBTRACT => Action::Softer,
                    VK_ESCAPE => {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        return Some(LRESULT(0));
                    }
                    _ => return None,
                }
            };
            if a.available(ready) {
                app.trigger(a);
            }
        }
        _ => return None,
    }
    if dirty {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
    Some(LRESULT(0))
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(result) = window::handle(hwnd, msg, wp, lp) {
        return result;
    }
    match msg {
        WM_GETMINMAXINFO => {
            let info = &mut *(lp.0 as *mut MINMAXINFO);
            let d = dpi(hwnd);
            info.ptMinTrackSize = POINT {
                x: (308. * d) as i32,
                y: (602. * d) as i32,
            };
            return LRESULT(0);
        }
        WM_DPICHANGED => {
            let r = &*(lp.0 as *const RECT);
            let _ = SetWindowPos(
                hwnd,
                None,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
            return LRESULT(0);
        }
        WM_DESTROY => {
            let _ = WTSUnRegisterSessionNotification(hwnd);
            PostQuitMessage(0);
            return LRESULT(0);
        }
        _ => {}
    }
    // SetCapture/ReleaseCapture may synchronously deliver another message.
    let answer = STATE.with(|s| dispatch(s.try_borrow_mut().ok()?.as_mut()?, hwnd, msg, wp, lp));
    answer.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
}
#[link(name = "wtsapi32")]
extern "system" {
    fn WTSRegisterSessionNotification(hwnd: HWND, flags: u32) -> i32;
    fn WTSUnRegisterSessionNotification(hwnd: HWND) -> i32;
}
unsafe fn open() -> Result<()> {
    let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    let h = HINSTANCE(GetModuleHandleW(None)?.0);
    let class = w!("Privet.Mirror");
    if let Ok(existing) = FindWindowW(class, None) {
        if IsIconic(existing).as_bool() {
            let _ = ShowWindow(existing, SW_RESTORE);
        }
        let _ = SetForegroundWindow(existing);
        return Ok(());
    }
    let wc = WNDCLASSW {
        lpfnWndProc: Some(wnd_proc),
        hInstance: h,
        hCursor: LoadCursorW(None, IDC_ARROW)?,
        lpszClassName: class,
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err(Error::from_thread());
    }
    let mut area = RECT::default();
    SystemParametersInfoW(
        SPI_GETWORKAREA,
        0,
        Some((&mut area as *mut RECT).cast()),
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
    )?;
    let d = GetDpiForSystem() as f32 / 96.;
    let height = ((area.bottom - area.top) as f32 - 36. * d).min(895. * d);
    let width = ((height - 146. * d) * 1206. / 2622. + 302. * d)
        .max(824. * d)
        .min((area.right - area.left) as f32);
    let hwnd = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        class,
        w!("Привет   ·   iPhone 17 Pro"),
        WS_OVERLAPPEDWINDOW,
        (area.left + area.right - width as i32) / 2,
        (area.top + area.bottom - height as i32) / 2,
        width as i32,
        height as i32,
        None,
        None,
        Some(h),
        None,
    )?;
    for (attr, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32),
        (DWMWA_CAPTION_COLOR, 0x1c1514),
    ] {
        let _ = DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
    }
    let _ = WTSRegisterSessionNotification(hwnd, 0);
    window::restore(hwnd);
    STATE.with(|s| s.replace(Some(App::new(hwnd))));
    SetTimer(Some(hwnd), 1, 100, None);
    let _ = ShowWindow(hwnd, SW_SHOW);
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
        let _ = TranslateMessage(&msg);
        DispatchMessageW(&msg);
        let changes = STATE.with(|s| {
            let mut state = s.borrow_mut();
            let app = state.as_mut()?;
            Some((app.new_aspect.take(), std::mem::take(&mut app.switch_mode)))
        });
        if let Some((aspect, toggle)) = changes {
            if let Some((width, height)) = aspect {
                window::set_aspect(hwnd, width, height);
            }
            if toggle {
                window::toggle(hwnd);
            }
        }
        // Never borrow STATE across a system dialog.
        let dial = STATE.with(|s| s.borrow_mut().as_mut()?.hub.dial.take());
        if let Some(initial) = dial {
            if let Some(number) = compose::dial(hwnd, initial) {
                STATE.with(|s| {
                    if let Some(app) = s.borrow_mut().as_mut() {
                        if let Some(phone) = &app.hub.phone {
                            if phone.snapshot().can_dial {
                                app.bridge.stop_audio();
                                app.hub.number.clear();
                                phone.dial(number);
                            }
                        }
                    }
                });
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        let release = STATE.with(|s| {
            s.borrow_mut()
                .as_mut()
                .is_some_and(|app| std::mem::take(&mut app.hub.release_line))
        });
        if release && MessageBoxW(Some(hwnd),w!("Освободить телефонную линию для других приложений? Сопряжение Bluetooth сохранится. Для возврата в «Связь с телефоном» включите «Звонки» в параметрах мобильного устройства Windows."),w!("Отключить линию iPhone"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION)==IDYES {
            STATE.with(|s| {
                if let Some(phone)=s.borrow().as_ref().and_then(|a|a.hub.phone.as_ref()) {
                    phone.release_line();
                }
            });
        }
        let draft = STATE.with(|s| s.borrow_mut().as_mut()?.hub.draft.take());
        if let Some(number) = draft {
            if let Some((number, text)) = compose::ask(hwnd, number) {
                STATE.with(|s| {
                    if let Some(a) = s.borrow_mut().as_mut() {
                        a.hub.send(&number, &text)
                    }
                });
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
    if let Some(mut app) = STATE.with(|s| s.take()) {
        app.hub.exchange.release_keys(&app.bridge);
    }
    Ok(())
}
#[test]
fn eco_background_pause_and_audio_override() {
    let mut v = Visibility {
        eco: true,
        ..Default::default()
    };
    let t = Instant::now();
    assert_eq!(v.update(t, true, false), None);
    assert_eq!(
        v.update(t + Duration::from_secs(3), true, false),
        Some(true)
    );
    assert_eq!(
        v.update(t + Duration::from_secs(4), false, false),
        Some(false)
    );
    assert_eq!(v.update(t + Duration::from_secs(10), true, true), None);
}
#[test]
fn background_pause_requires_eight_seconds_unless_background_playback_requested() {
    let mut state = Visibility::default();
    let t = Instant::now();
    let mut step =
        |seconds, hidden, audio| state.update(t + Duration::from_secs(seconds), hidden, audio);
    assert_eq!(step(0, true, false), None);
    assert_eq!(step(7, false, false), None);
    assert_eq!(step(8, true, false), None);
    assert_eq!(step(15, true, false), None);
    assert_eq!(step(16, true, false), Some(true));
    assert_eq!(step(20, true, false), None);
    assert_eq!(step(21, true, true), Some(false));
    assert_eq!(step(40, true, true), None);
    assert_eq!(step(42, true, false), None);
    assert_eq!(step(50, true, false), Some(true));
    assert_eq!(step(51, false, false), Some(false));
}
fn main() {
    unsafe {
        if let Err(e) = open() {
            let msg = HSTRING::from(e.to_string());
            MessageBoxW(None, &msg, w!("Привет"), MB_ICONERROR | MB_OK);
        }
    }
}
