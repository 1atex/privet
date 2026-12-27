//! Native bridge. Only the most recent decoded frame waits for Direct2D.
use privet_core::{
    media::{HEIGHT, WIDTH},
    Client, ClipboardResult, Event, Input, Point, Transfer,
};
use std::{
    io,
    sync::{Arc, Mutex},
};

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

#[derive(Default)]
struct State {
    status: &'static str,
    frame: Option<(Frame, u32)>,
    rotation: u32,
    connected: bool,
    pressed: Option<(Point, u32)>,
    pending: bool,
    clipboard: Option<ClipboardResult>,
    audio: Option<&'static str>,
    keyboard: Option<bool>,
}
pub struct Bridge {
    shared: Arc<Mutex<State>>,
    client: Client,
    measurement: Mutex<Option<std::sync::mpsc::Receiver<String>>>,
}

fn point(x: f32, y: f32, rotation: u32) -> Point {
    let (x, y) = (x.clamp(0., 1.), y.clamp(0., 1.));
    match rotation {
        90 => (y, 1. - x),
        180 => (1. - x, 1. - y),
        270 => (1. - y, x),
        _ => (x, y),
    }
}
impl State {
    fn touch(&mut self, x: f32, y: f32) -> Option<Input> {
        if let Some((last, rotation)) = &mut self.pressed {
            let p = point(x, y, *rotation);
            if p == *last {
                return None;
            }
            *last = p;
            Some(Input::Move(p))
        } else {
            let p = point(x, y, self.rotation);
            self.pressed = Some((p, self.rotation));
            Some(Input::Down(p))
        }
    }
    fn release(&mut self, x: f32, y: f32) -> Option<Input> {
        // A rotation can reach take_frame() before the UI cancels its old drag.
        let (_, rotation) = self.pressed.take()?;
        Some(Input::Up(point(x, y, rotation)))
    }
}

impl crate::keyboard::Sink for &Bridge {
    fn key(&mut self, key: u16, down: bool) {
        self.enqueue(|_| Some(Input::Key(key, down)));
    }
    fn shortcut(&mut self, modifier: u16, key: u16, shift: bool) {
        self.enqueue(|_| {
            Some(Input::Chord {
                modifier,
                key,
                shift,
            })
        });
    }
}
impl Bridge {
    pub fn new(wake: impl Fn() + Send + 'static) -> Self {
        let shared = Arc::new(Mutex::new(State::default()));
        let target = shared.clone();
        // Only the graphical client waits for an explicit start. CLI examples still connect directly.
        let paused = !std::env::args_os().any(|a| a == "--stream" || a == "--audio");
        let client = Client::start_with_pause(paused, move |event| match event {
            Event::Status(status) => {
                let mut s = target.lock().unwrap();
                let clipboard = if s.pending {
                    Some(Err("Связь с iPhone прервана"))
                } else {
                    s.clipboard.take()
                };
                let old = std::mem::replace(
                    &mut *s,
                    State {
                        clipboard,
                        status,
                        ..State::default()
                    },
                );
                s.audio = old.audio;
                drop(s);
                drop(old);
            }
            Event::Audio(text) => target.lock().unwrap().audio = Some(text),
            Event::Keyboard(connected) => target.lock().unwrap().keyboard = Some(connected),
            Event::Clipboard(result) => {
                let mut s = target.lock().unwrap();
                s.pending = false;
                s.clipboard = Some(result);
            }
            Event::Frame(pixels, rotation) => {
                if let Ok(frame) = make_frame(WIDTH, HEIGHT, rotation, pixels) {
                    let mut s = target.lock().unwrap();
                    s.connected = true;
                    // Never hold the input lock while freeing a superseded frame.
                    let old = s.frame.replace(frame);
                    drop(s);
                    if old.is_none() {
                        wake();
                    }
                    drop(old);
                }
            }
        });
        Self {
            shared,
            client,
            measurement: Mutex::new(None),
        }
    }
    pub fn measure(&self) {
        let mut current = self.measurement.lock().unwrap();
        if current.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        *current = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(privet_core::battery::measure());
        });
    }
    pub fn take_measurement(&self) -> Option<String> {
        let mut current = self.measurement.lock().unwrap();
        let value = match current.as_ref()?.try_recv() {
            Ok(value) => value,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => "Нет данных батареи".into(),
        };
        *current = None;
        Some(value)
    }
    pub fn status(&self) -> String {
        self.shared.lock().unwrap().status.into()
    }
    pub fn stopped(&self) -> bool {
        self.client.stopped()
    }
    pub fn toggle_pause(&self) {
        self.client.toggle_pause();
    }
    pub fn set_hidden(&self, hidden: bool) {
        self.client.set_hidden(hidden);
    }
    pub fn toggle_audio(&self) {
        self.client.toggle_audio();
    }
    pub fn audio_enabled(&self) -> bool {
        self.client.audio_enabled()
    }
    pub fn stop_audio(&self) {
        if self.audio_enabled() {
            self.client.set_audio(false);
        }
    }
    pub fn take_audio_status(&self) -> Option<&'static str> {
        self.shared.lock().unwrap().audio.take()
    }
    pub fn keyboard(&self, enabled: bool) {
        self.enqueue(|_| Some(Input::Keyboard(enabled)));
    }
    pub fn take_keyboard(&self) -> Option<bool> {
        self.shared.lock().unwrap().keyboard.take()
    }
    pub fn release_keys(&self) {
        self.client.send(Input::ReleaseKeys);
    }
    fn transfer(&self, request: Transfer) {
        let mut s = self.shared.lock().unwrap();
        if s.pending || s.clipboard.is_some() {
            return;
        }
        if !s.connected {
            s.clipboard = Some(Err("Нет связи с iPhone"));
            return;
        }
        s.pending = true;
        self.client.send(Input::Clipboard(request));
    }
    pub fn paste(&self, text: String, insert: bool) {
        self.transfer(Transfer::Send { text, insert })
    }
    pub fn cut(&self) {
        self.transfer(Transfer::Cut);
    }
    pub fn copy(&self, selection: bool) {
        self.transfer(Transfer::Receive { selection })
    }
    pub fn take_clipboard(&self) -> Option<ClipboardResult> {
        self.shared.lock().unwrap().clipboard.take()
    }
    pub fn connected(&self) -> bool {
        self.shared.lock().unwrap().connected
    }
    pub fn take_frame(&self) -> Option<Frame> {
        let mut s = self.shared.lock().unwrap();
        let (frame, rotation) = s.frame.take()?;
        s.rotation = rotation;
        Some(frame)
    }
    fn enqueue(&self, make: impl FnOnce(&mut State) -> Option<Input>) {
        let mut s = self.shared.lock().unwrap();
        if !s.connected {
            return;
        }
        if let Some(input) = make(&mut s) {
            self.client.send(input)
        }
    }
    pub fn touch(&self, x: f32, y: f32) {
        self.enqueue(|s| s.touch(x, y))
    }

    pub fn release(&self, x: f32, y: f32) {
        self.enqueue(|s| s.release(x, y))
    }

    pub fn swipe(&self, x: f32, y: f32, end_x: f32, end_y: f32) {
        self.enqueue(|s| {
            s.pressed
                .is_none()
                .then(|| Input::Swipe(point(x, y, s.rotation), point(end_x, end_y, s.rotation)))
        })
    }

    pub fn button(&self, name: &str) {
        if matches!(
            name,
            "home"
                | "siri"
                | "lock"
                | "volume-up"
                | "volume-down"
                | "mute"
                | "brightness-down"
                | "brightness-up"
                | "brightness-min"
                | "display-test"
        ) {
            self.enqueue(|_| Some(Input::Button(name.to_owned())))
        }
    }
}

fn make_frame(w: usize, h: usize, rotation: u32, mut pixels: Vec<u8>) -> io::Result<(Frame, u32)> {
    if !(1..=4096).contains(&w)
        || !(1..=4096).contains(&h)
        || pixels.len() != w * h * 4
        || w * h > 8_388_608
        || !matches!(rotation, 0 | 90 | 180 | 270)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid BGRA header",
        ));
    }
    let (width, height) = if rotation == 90 || rotation == 270 {
        (h, w)
    } else {
        (w, h)
    };
    if rotation == 180 {
        pixels.as_chunks_mut::<4>().0.reverse();
    } else if rotation != 0 {
        let mut rotated = vec![0; pixels.len()];
        let src = pixels.as_chunks::<4>().0;
        let dst = rotated.as_chunks_mut::<4>().0;
        // Tile the transpose so each small group of rows stays cache-local.
        for y in (0..h).step_by(16) {
            for x in (0..w).step_by(16) {
                for col in x..(x + 16).min(w) {
                    let row = if rotation == 90 { col } else { w - 1 - col };
                    let line = &mut dst[row * h..(row + 1) * h];
                    for r in y..(y + 16).min(h) {
                        line[if rotation == 90 { h - 1 - r } else { r }] = src[r * w + col];
                    }
                }
            }
        }
        pixels = rotated;
    }
    Ok((
        Frame {
            width: width as u32,
            height: height as u32,
            pixels,
        },
        rotation,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_moves_and_mid_drag_rotation() {
        let mut s = State::default();
        assert_eq!(s.touch(0.25, 0.75), Some(Input::Down((0.25, 0.75))));
        assert_eq!(s.touch(0.25, 0.75), None);
        assert_eq!(s.touch(-1., 0.75), Some(Input::Move((0., 0.75))));
        assert_eq!(s.touch(-2., 0.75), None);
        s.rotation = 90;
        assert_eq!(s.release(0., 0.75), Some(Input::Up((0., 0.75))));
        assert_eq!(s.release(0., 0.75), None);
        assert_eq!(s.touch(0., 0.75), Some(Input::Down((0.75, 1.))));
    }
    #[test]
    fn transpose_handles_partial_tiles() {
        let (w, h) = (37, 51);
        let data = (0..w * h)
            .flat_map(|i| (i as u32).to_le_bytes())
            .collect::<Vec<_>>();
        for rotation in [0, 90, 180, 270] {
            let (f, _) = make_frame(w, h, rotation, data.clone()).unwrap();
            let (roundtrip, _) = make_frame(
                f.width as usize,
                f.height as usize,
                (360 - rotation) % 360,
                f.pixels,
            )
            .unwrap();
            assert_eq!(roundtrip.pixels, data);
        }
    }
    #[test]
    fn inverse_touch_tracks_pixel_rotation() {
        for rotation in [0, 90, 180, 270] {
            let (f, _) = make_frame(2, 3, rotation, (0..6).flat_map(|i| [i; 4]).collect()).unwrap();
            for (i, p) in f.pixels.chunks_exact(4).enumerate() {
                let (x, y) = point(
                    ((i as u32 % f.width) as f32 + 0.5) / f.width as f32,
                    ((i as u32 / f.width) as f32 + 0.5) / f.height as f32,
                    rotation,
                );
                assert_eq!(p[0], (x * 2.) as u8 + 2 * (y * 3.) as u8);
            }
        }
    }
    #[test]
    fn reject_invalid_frame() {
        assert!(make_frame(1, 1, 1, vec![0; 4]).is_err());
        assert!(make_frame(1, 1, 90, vec![]).is_err());
        assert!(make_frame(0, 0, 0, vec![]).is_err());
    }
}
