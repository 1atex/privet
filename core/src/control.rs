use anyhow::Result;
use idevice::{IdeviceSocket, core_device::*, rsd::RsdHandshake, tcp::handle::AdapterHandle};
use std::collections::VecDeque;
use tokio::time::{Duration, Instant, sleep, sleep_until, timeout};

pub type Point = (f32, f32);
#[derive(Debug, PartialEq)]
pub enum Input {
    Down(Point),
    Move(Point),
    Up(Point),
    Swipe(Point, Point),
    Button(String),
    Clipboard(crate::Transfer),
    Key(u16, bool),
    Chord {
        modifier: u16,
        key: u16,
        shift: bool,
    },
    ReleaseKeys,
    Keyboard(bool),
}

pub(crate) struct Keyboard {
    driver: UniversalHidServiceClient<IdeviceSocket>,
    service: MainKeyboardService,
}
impl Keyboard {
    async fn detach(&mut self) -> Result<()> {
        let _ = self
            .driver
            .set_main_keyboard_usages(&mut self.service, [])
            .await;
        self.driver.remove_main_keyboard(&mut self.service).await?;
        Ok(())
    }
}
// A repeat or a late release can race with a full-state report. The desired
// key state is already in effect. Preserve genuine wire and service failures.
fn key_result(down: bool, result: Result<(), MainKeyboardError>) -> Result<()> {
    match (down, result) {
        (_, Ok(()))
        | (true, Err(MainKeyboardError::KeyAlreadyPressed))
        | (false, Err(MainKeyboardError::KeyNotPressed)) => Ok(()),
        (_, Err(error)) => Err(error.into()),
    }
}
const TAP_HOLD: Duration = Duration::from_millis(32);
const SAMPLE: Duration = Duration::from_millis(12);

#[derive(Clone, Copy)]
struct Swipe {
    from: Point,
    to: Point,
    duration: Duration,
}
impl Swipe {
    fn new(from: Point, to: Point) -> Self {
        let distance = (to.0 - from.0).abs().max((to.1 - from.1).abs());
        Self {
            from,
            to,
            duration: SAMPLE * if distance <= 0.32 { 7 } else { 12 },
        }
    }
    fn position(self, elapsed: Duration) -> Point {
        if elapsed >= self.duration {
            return self.to;
        }
        let t = elapsed.as_secs_f32() / self.duration.as_secs_f32();
        // Ease out to avoid turning shortened wheel strokes into fast flicks.
        let t = t * (2. - t);
        (
            self.from.0 + (self.to.0 - self.from.0) * t,
            self.from.1 + (self.to.1 - self.from.1) * t,
        )
    }
}
#[derive(Clone, Copy)]
enum Motion {
    Lift,
    Swipe(Swipe),
}
#[derive(Clone, Copy)]
pub(crate) struct Contact {
    position: Point,
    start: Instant,
    scheduled: Option<(Instant, Motion)>,
}

#[derive(Clone, Copy)]
struct Pulse {
    code: u64,
    hold: Duration,
    count: u8,
}
impl Pulse {
    fn new(name: &str) -> Option<Self> {
        let (code, hold, count) = match name {
            "home" => (0x40, 50, 1),
            "siri" => (0xcf, 1000, 1),
            "lock" => (0x30, 50, 1),
            "volume-up" => (0xe9, 50, 1),
            "volume-down" => (0xea, 50, 1),
            "mute" => (0xe2, 50, 1),
            "brightness-up" => (0x6f, 42, 1),
            "brightness-down" => (0x70, 42, 1),
            "brightness-min" => (0x70, 42, 16),
            "display-test" => (0x72, 42, 2),
            _ => return None,
        };
        Some(Self {
            code,
            hold: Duration::from_millis(hold),
            count,
        })
    }
}
pub(crate) struct Buttons {
    pulse: Pulse,
    down: bool,
    next: Instant,
    queue: VecDeque<Pulse>,
}
impl Buttons {
    fn released(&mut self, now: Instant) -> bool {
        self.down = false;
        if self.pulse.count > 1 {
            self.pulse.count -= 1;
            self.next =
                now + Duration::from_millis(if self.pulse.code == 0x72 { 4958 } else { 22 });
            true
        } else if let Some(pulse) = self.queue.pop_front() {
            self.pulse = pulse;
            self.next = now;
            true
        } else {
            false
        }
    }
}
pub(crate) struct Controls {
    pub hid: IndigoHidClient<IdeviceSocket>,
    pub contact: Option<Contact>,
    pub held: Option<Buttons>,
    pub keyboard: Option<Keyboard>,
    pub adapter: AdapterHandle,
    pub rsd: RsdHandshake,
}
async fn wait_input(input: impl Future<Output = Input>, deadline: Instant) -> Option<Input> {
    if deadline <= Instant::now() {
        return None;
    }
    tokio::select! {
        cmd = input => Some(cmd),
        _ = sleep_until(deadline) => None,
    }
}
impl Controls {
    // Keep a single writer per HID stream. Only the timer wait is cancellable.
    // A held button or generated swipe must not delay physical key releases.
    pub async fn next_input(&mut self, input: impl Future<Output = Input>) -> Result<Input> {
        tokio::pin!(input);
        let cmd = loop {
            let gesture = self.contact.and_then(|c| c.scheduled.map(|(at, _)| at));
            let button = self.held.as_ref().map(|b| b.next);
            let Some(due) = gesture.into_iter().chain(button).min() else {
                break input.await;
            };
            if let Some(cmd) = wait_input(&mut input, due).await {
                break cmd;
            }
            timeout(Duration::from_secs(8), self.advance(due)).await??;
        };
        // A service handshake can take seconds. Never leave a finger or a
        // physical button down for its duration.
        if matches!(cmd, Input::Clipboard(_) | Input::Keyboard(_)) {
            timeout(Duration::from_secs(8), async {
                self.lift(None).await?;
                if let Some(b) = self.held.as_ref().filter(|b| b.down) {
                    let at = b.next;
                    sleep_until(at).await;
                    self.advance(at).await?;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await??;
        }
        Ok(cmd)
    }
    async fn advance(&mut self, due: Instant) -> Result<()> {
        if let Some(b) = &mut self.held
            && b.next <= due
        {
            let code = b.pulse.code;
            if b.down {
                self.hid.send_button(12, code, ButtonState::Up).await?;
                if !b.released(Instant::now()) {
                    self.held = None;
                }
            } else {
                b.down = true;
                self.hid.send_button(12, code, ButtonState::Down).await?;
                b.next = Instant::now() + b.pulse.hold;
            }
        }
        if let Some(c) = self.contact
            && let Some((at, plan)) = c.scheduled
            && at <= due
        {
            if let Motion::Swipe(swipe) = plan {
                let elapsed = c.start.elapsed();
                self.drag(swipe.position(elapsed)).await?;
                if elapsed < swipe.duration {
                    // Skip stale positions after a late wakeup or a slow write.
                    let next = (Instant::now() + SAMPLE).min(c.start + swipe.duration);
                    self.contact.as_mut().unwrap().scheduled = Some((next, plan));
                    return Ok(());
                }
            }
            self.lift(None).await?;
        }
        Ok(())
    }
    async fn digit(&mut self, p: Point, kind: DigitizerEventType) -> Result<()> {
        self.hid
            .send_digitizer(
                (p.0 as f64, p.1 as f64),
                None,
                kind,
                DigitizerEdge::None,
                DigitizerTarget::MainScreen,
            )
            .await?;
        Ok(())
    }
    async fn drag(&mut self, p: Point) -> Result<()> {
        let kind = if let Some(c) = &mut self.contact {
            if c.position == p {
                return Ok(());
            }
            c.position = p;
            DigitizerEventType::Position
        } else {
            self.contact = Some(Contact {
                position: p,
                start: Instant::now(),
                scheduled: None,
            });
            DigitizerEventType::Start
        };
        self.digit(p, kind).await
    }
    async fn lift(&mut self, at: Option<Point>) -> Result<()> {
        if let Some(c) = self.contact {
            // If interrupted before the first sample, a bare Start/End would
            // accidentally tap the item under the scroll origin.
            if let Some((_, Motion::Swipe(swipe))) = c.scheduled
                && c.position == swipe.from
            {
                self.drag(swipe.to).await?;
            }
            if c.start.elapsed() < TAP_HOLD {
                sleep_until(c.start + TAP_HOLD).await;
            }
            self.digit(
                at.unwrap_or(self.contact.unwrap().position),
                DigitizerEventType::End,
            )
            .await?;
            self.contact = None;
        }
        Ok(())
    }
    async fn key_up(&mut self) -> Result<()> {
        if let Some(b) = self.held.as_ref()
            && b.down
        {
            self.hid
                .send_button(12, b.pulse.code, ButtonState::Up)
                .await?;
        }
        self.held = None;
        Ok(())
    }
    pub async fn release(&mut self) {
        // Universal HID and Indigo have independent sockets. A stalled touch
        // teardown should never consume the keyboard cleanup timeout.
        let keyboard = self.keyboard.take();
        tokio::join!(
            async {
                let _ = self.key_up().await;
                let _ = self.lift(None).await;
            },
            async {
                if let Some(mut kb) = keyboard {
                    let _ = kb.detach().await;
                }
            }
        );
    }
    pub(crate) async fn release_keys(&mut self) -> Result<()> {
        if let Some(kb) = self.keyboard.as_mut() {
            kb.driver
                .set_main_keyboard_usages(&mut kb.service, [])
                .await?;
        }
        Ok(())
    }
    pub async fn attach(&mut self) -> Result<()> {
        if self.keyboard.is_none() {
            let mut driver: UniversalHidServiceClient<IdeviceSocket> =
                self.rsd.connect(&mut self.adapter).await?;
            let service = driver.create_main_keyboard().await?;
            self.keyboard = Some(Keyboard { driver, service });
            // iOS installs the keyboard in the foreground app after registration.
            sleep(Duration::from_millis(320)).await;
        }
        Ok(())
    }
    pub async fn detach(&mut self) -> Result<()> {
        // Keep ownership during awaits. If a timeout or pause cancels this
        // operation, release() must still have a handle for final cleanup.
        if let Some(kb) = self.keyboard.as_mut() {
            kb.detach().await?;
            self.keyboard = None;
        }
        Ok(())
    }
    pub async fn shortcut(&mut self, key: u16) -> Result<()> {
        self.lift(None).await?;
        let temporary = self.keyboard.is_none();
        self.attach().await?;
        let result = async {
            let kb = self.keyboard.as_mut().unwrap();
            kb.driver
                .set_main_keyboard_usages(
                    &mut kb.service,
                    [KeyboardUsage::new(0xe3)?, KeyboardUsage::new(key)?],
                )
                .await?;
            sleep(Duration::from_millis(50)).await;
            self.release_keys().await
        }
        .await;
        if temporary {
            self.detach().await?;
        }
        result
    }
    pub async fn dispatch(&mut self, cmd: Input) -> Result<()> {
        match cmd {
            Input::Keyboard(true) => self.attach().await?,
            Input::Keyboard(false) => self.detach().await?,
            Input::Chord {
                modifier,
                key,
                shift,
            } => {
                let Some(kb) = self.keyboard.as_mut() else {
                    return Ok(());
                };
                // Enqueue one chord and submit the full pressed set in a single report.
                // Even under backpressure a modifier cannot arrive without its target.
                let layout = modifier == 0xe0 && key == 0x2c && !shift;
                if layout {
                    // iOS expects Control held before tapping Space on a hardware keyboard.
                    kb.driver
                        .set_main_keyboard_usages(&mut kb.service, [KeyboardUsage::new(modifier)?])
                        .await?;
                }
                let extra = shift.then(|| KeyboardUsage::new(0xe1)).transpose()?;
                let keys = [KeyboardUsage::new(modifier)?, KeyboardUsage::new(key)?]
                    .into_iter()
                    .chain(extra);
                kb.driver
                    .set_main_keyboard_usages(&mut kb.service, keys)
                    .await?;
                if layout {
                    sleep(Duration::from_millis(40)).await;
                    kb.driver
                        .set_main_keyboard_usages(&mut kb.service, [KeyboardUsage::new(modifier)?])
                        .await?;
                }
                self.release_keys().await?;
            }
            Input::Key(key, down) => {
                let Some(kb) = self.keyboard.as_mut() else {
                    return Ok(());
                };
                let key = KeyboardUsage::new(key)?;
                let result = if down {
                    kb.driver.main_keyboard_key_down(&mut kb.service, key).await
                } else {
                    kb.driver.main_keyboard_key_up(&mut kb.service, key).await
                };
                key_result(down, result)?;
            }
            Input::ReleaseKeys => self.release_keys().await?,
            Input::Clipboard(_) => anyhow::bail!("Clipboard needs an active RSD session"),
            Input::Down(p) => {
                self.lift(None).await?;
                self.drag(p).await?;
            }
            Input::Move(p) if self.contact.is_some_and(|c| c.scheduled.is_none()) => {
                self.drag(p).await?
            }
            Input::Move(_) => (),
            Input::Up(p) => {
                if let Some(c) = &mut self.contact
                    && c.scheduled.is_none()
                {
                    if c.start.elapsed() < TAP_HOLD {
                        c.position = p;
                        c.scheduled = Some((c.start + TAP_HOLD, Motion::Lift));
                    } else {
                        self.lift(Some(p)).await?;
                    }
                }
            }
            Input::Swipe(from, to) => {
                self.lift(None).await?;
                self.drag(from).await?;
                let c = self.contact.as_mut().unwrap();
                c.scheduled = Some((c.start + SAMPLE, Motion::Swipe(Swipe::new(from, to))));
            }
            Input::Button(name) => {
                let Some(pulse) = Pulse::new(&name) else {
                    return Ok(());
                };
                if let Some(b) = &mut self.held {
                    if b.queue.len() < 48 {
                        b.queue.push_back(pulse);
                    }
                } else {
                    let now = Instant::now();
                    self.held = Some(Buttons {
                        pulse,
                        down: false,
                        next: now,
                        queue: VecDeque::new(),
                    });
                    self.advance(now).await?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_key_edges_do_not_abort_a_session() {
        assert!(key_result(true, Err(MainKeyboardError::KeyAlreadyPressed)).is_ok());
        assert!(key_result(false, Err(MainKeyboardError::KeyNotPressed)).is_ok());
        assert!(key_result(false, Err(MainKeyboardError::StillRegistered)).is_err());
        assert!(key_result(true, Err(MainKeyboardError::KeyNotPressed)).is_err());
    }
    #[test]
    fn late_swipe_samples_stop_at_endpoint() {
        for (from, to, duration_ms) in [
            ((0.5, 0.64), (0.5, 0.36), 84),
            ((0.18, 0.5), (0.82, 0.5), 144),
        ] {
            let s = Swipe::new(from, to);
            assert_eq!(s.duration.as_millis(), duration_ms);
            assert_eq!(s.position(Duration::ZERO), from);
            assert_eq!(s.position(s.duration), to);
            assert_eq!(s.position(Duration::from_secs(1)), to);
            assert_ne!(s.position(SAMPLE), from);
            let mut last = from;
            for i in 1..=16 {
                let p = s.position(SAMPLE * i);
                assert!(p.0 >= last.0 && p.1 <= last.1);
                last = p;
            }
        }
    }
    #[tokio::test]
    async fn key_up_preempts_pending_timer_and_due_timer_cannot_starve() {
        let deadline = Instant::now() + Duration::from_secs(5);
        assert_eq!(
            wait_input(std::future::ready(Input::Key(4, false)), deadline).await,
            Some(Input::Key(4, false))
        );
        let cmd = std::future::ready(Input::ReleaseKeys);
        tokio::pin!(cmd);
        assert_eq!(wait_input(&mut cmd, Instant::now()).await, None);
        assert_eq!(cmd.await, Input::ReleaseKeys);
    }
    #[test]
    fn preserve_hardware_button_semantics() {
        let now = Instant::now();
        let mut b = Buttons {
            pulse: Pulse::new("display-test").unwrap(),
            down: true,
            next: now,
            queue: VecDeque::new(),
        };
        b.queue.push_back(Pulse::new("brightness-min").unwrap());
        assert!(b.released(now + b.pulse.hold));
        assert_eq!(b.next, now + Duration::from_secs(5));
        assert!(b.released(b.next + b.pulse.hold));
        for n in (1..=16).rev() {
            assert_eq!(b.pulse.count, n);
            assert_eq!(b.released(b.next + b.pulse.hold), n > 1);
        }
        assert!(!b.down);
    }
}
