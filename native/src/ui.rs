use crate::bridge::Frame;
use crate::sections::{Do, Hub, Page};
#[path = "controls.rs"]
mod controls;
#[path = "dashboard.rs"]
mod dashboard;
#[path = "motion.rs"]
mod motion;
pub use motion::Motion;
#[path = "pages.rs"]
mod pages;
#[cfg(test)]
#[path = "preview.rs"]
mod preview;
use crate::clipboard::Command;
use std::{mem::ManuallyDrop, time::Instant};
use windows::{
    core::*,
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
};
use windows_numerics::Matrix3x2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Navigate(Page),
    Feature(Do),
    Home,
    Siri,
    Lock,
    Softer,
    Louder,
    Prev,
    Next,
    Dim,
    Light,
    Min,
    Test,
    Pin,
    Tools,
    Extend,
    Freeze,
    Quick(Command),
    Start,
    Pause,
    Panel,
}
impl Action {
    pub fn available(self, ready: bool) -> bool {
        ready
            || matches!(
                self,
                Self::Navigate(_)
                    | Self::Feature(_)
                    | Self::Quick(
                        Command::Eco
                            | Command::Measure
                            | Command::Timeout(_)
                            | Command::FocusPause
                            | Command::Background
                            | Command::Follow
                    )
                    | Self::Extend
                    | Self::Start
                    | Self::Pause
                    | Self::Panel
                    | Self::Tools
                    | Self::Pin
            )
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "home",
            Self::Siri => "siri",
            Self::Lock => "lock",
            Self::Softer => "volume-down",
            Self::Louder => "volume-up",
            Self::Dim => "brightness-down",
            Self::Light => "brightness-up",
            Self::Min => "brightness-min",
            Self::Test => "display-test",
            _ => "",
        }
    }
}

#[derive(Clone, Copy)]
pub struct Box2 {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}
fn rect(x: f32, y: f32, w: f32, h: f32) -> Box2 {
    Box2 { x, y, w, h }
}
impl Box2 {
    pub fn contains(self, x: f32, y: f32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn fraction(self, x: f32, y: f32) -> (f32, f32) {
        (
            ((x - self.x) / self.w).clamp(0., 1.),
            ((y - self.y) / self.h).clamp(0., 1.),
        )
    }
    fn raw(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
    fn rounded(self, r: f32) -> D2D1_ROUNDED_RECT {
        D2D1_ROUNDED_RECT {
            rect: self.raw(),
            radiusX: r,
            radiusY: r,
        }
    }
    fn inset(self, d: f32) -> Self {
        rect(self.x + d, self.y + d, self.w - d * 2., self.h - d * 2.)
    }
    fn fit(self, aspect: f32) -> Self {
        let w = self.w.min(self.h * aspect);
        let h = w / aspect;
        rect(self.x + (self.w - w) / 2., self.y + (self.h - h) / 2., w, h)
    }
}
struct Key {
    r: Box2,
    a: Action,
    label: &'static str,
}
pub struct Layout {
    pub video: Box2,
    pub focus: Option<Action>,
    pinned: bool,
    visual: Option<motion::Visual>,
    deck: Option<Box2>,
    tools: Option<Box2>,
    warning: Option<Box2>,
    small: bool,
    keys: Vec<Key>,
    tabs: Vec<(Page, Box2)>,
    pub limit: f32,
    sections: Option<pages::Sections>,
}
impl Layout {
    fn start_button(&mut self, still: bool) {
        let v = self.video;
        let width = (v.w - 16.).clamp(1., 184.);
        let y = if still {
            v.y + v.h - 58.
        } else {
            v.y + v.h / 2. - if v.h < 145. { 20. } else { 0. }
        };
        self.keys.push(Key {
            a: Action::Start,
            label: if still && width >= 137. {
                "Продолжить"
            } else if width < 137. {
                "Старт"
            } else {
                "Подключить"
            },
            r: rect(v.x + (v.w - width) / 2., y, width, 42.),
        });
    }
    pub fn mark_pinned(&mut self) {
        self.pinned = true;
    }
    pub fn targets(&self) -> Vec<(Action, Box2)> {
        let mut result: Vec<_> = self
            .tabs
            .iter()
            .map(|(p, r)| (Action::Navigate(*p), *r))
            .collect();
        if let Some(s) = &self.sections {
            s.targets(&mut result);
        } else {
            result.extend(self.keys.iter().map(|k| (k.a, k.r)));
        }
        result
    }
    pub fn focus_after(&self, current: Option<Action>, back: bool, ready: bool) -> Option<Action> {
        let mut items = self.targets();
        items.retain(|(a, _)| a.available(ready));
        if back {
            items.reverse();
        }
        let pos = items
            .iter()
            .position(|(a, _)| Some(*a) == current)
            .map_or(0, |i| i + 1);
        items.get(pos).or_else(|| items.first()).map(|k| k.0)
    }
    pub fn hit(&self, x: f32, y: f32) -> Option<Action> {
        if self.warning.is_some_and(|r| r.contains(x, y)) {
            return Some(Action::Extend);
        }
        if let Some((page, _)) = self.tabs.iter().find(|(_, b)| b.contains(x, y)) {
            return Some(Action::Navigate(*page));
        }
        if let Some(s) = &self.sections {
            return s.hit(x, y).map(Action::Feature);
        }
        self.keys.iter().find(|k| k.r.contains(x, y)).map(|k| k.a)
    }
    pub fn new(w: f32, h: f32, aspect: f32, panel: bool) -> Self {
        use Action::*;
        let small = w < 568.;
        let mut keys = vec![];
        let mut key = |a, label, r| keys.push(Key { a, label, r });
        let (video, deck) = if !panel {
            (
                rect(7., 7., (w - 14.).max(1.), (h - 14.).max(1.)).fit(aspect),
                None,
            )
        } else if small {
            let pad = 12.;
            let y = h - 232.;
            let bw = (w - 2. * pad - 12.) / 3.;
            let c = |i: f32, j: f32| rect(pad + i * (bw + 6.), y + j * 45., bw, 40.);
            key(Quick(Command::Audio), "Звук", c(0., 0.));
            key(Quick(Command::Keyboard), "Ввод", c(1., 0.));
            key(Tools, "Ещё", c(2., 0.));
            key(Prev, "←", c(0., 1.));
            key(Home, "Домой", c(1., 1.));
            key(Next, "→", c(2., 1.));
            key(Softer, "Звук −", c(0., 2.));
            key(Siri, "Siri", c(1., 2.));
            key(Louder, "Звук +", c(2., 2.));
            key(Dim, "Свет −", c(0., 3.));
            key(Min, "Минимум", c(1., 3.));
            key(Light, "Свет +", c(2., 3.));
            key(Lock, "Блок.", c(0., 4.));
            key(Pause, "Стоп", c(1., 4.));
            key(Panel, "Мини", c(2., 4.));
            (rect(10., 11., w - 20., y - 25.).fit(aspect), None)
        } else {
            let width = (w * 0.428).clamp(272., 354.);
            let height = (h - 24.).min(666.);
            let space = (w - width - 72.).min((h - 48.) * aspect).max(0.);
            let gap = ((w - width - space) * 0.41).clamp(20., 72.);
            let dx = (w + space + gap - width) / 2.;
            let d = rect(dx, (h - height) * 0.5, width, height);
            let scale = height / 666.;
            let row =
                |x: f32, y: f32, b: f32, bh: f32| rect(d.x + x, d.y + y * scale, b, bh * scale);
            let half = (width - 10.) / 2.;
            let third = (width - 16.) / 3.;
            let edge = (width * 0.23).floor();
            key(Pin, "Поверх окон", row(width - 44., 10., 44., 48.));
            key(
                Quick(Command::Eco),
                "Эко",
                row(width - 116., 191., 116., 33.),
            );
            key(Quick(Command::Audio), "Звук", row(0., 83., half, 100.));
            key(
                Quick(Command::Keyboard),
                "Клавиатура",
                row(half + 10., 83., half, 100.),
            );
            key(Prev, "←", row(0., 229., edge, 52.));
            key(
                Home,
                "Домой",
                row(edge + 6., 229., width - 2. * edge - 12., 52.),
            );
            key(Next, "→", row(width - edge, 229., edge, 52.));
            key(Siri, "Siri", row(0., 289., half, 50.));
            key(Lock, "Блокировка", row(half + 10., 289., half, 50.));
            for (a, b, y) in [(Softer, Louder, 355.), (Dim, Light, 419.)] {
                key(a, "−", row(width - 106., y + 5., 46., 48.));
                key(b, "+", row(width - 53., y + 5., 46., 48.));
            }
            key(Min, "Мин.", row(width - 162., 424., 52., 48.));
            key(Quick(Command::Push), "На iPhone", row(0., 524., half, 52.));
            key(
                Quick(Command::Read),
                "На ПК",
                row(half + 10., 524., half, 52.),
            );
            key(Pause, "Стоп", row(0., 611., third + 12., 48.));
            key(Tools, "Ещё", row(third + 20., 611., third - 12., 48.));
            key(Panel, "Мини", row(2. * third + 16., 611., third, 48.));
            (
                rect(dx - gap - space, 13., space, h - 28.).fit(aspect),
                Some(d),
            )
        };
        Self {
            video,
            deck,
            tools: None,
            warning: None,
            focus: None,
            pinned: false,
            visual: None,
            small,
            keys,
            tabs: vec![],
            limit: 0.,
            sections: None,
        }
    }
}
fn rgb(v: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((v >> 16) & 255) as f32 / 255.,
        g: ((v >> 8) & 255) as f32 / 255.,
        b: (v & 255) as f32 / 255.,
        a: 1.,
    }
}
const WHITE: u32 = 0xf4f2fb;
const BG: u32 = 0x14151c;
const ACCENT: u32 = 0xc6b4ff;
const TEAL: u32 = 0x80e4c8;
const MUTED: u32 = 0xb6b5c7;
const SURFACE: u32 = 0x21222c;
const RAISED: u32 = 0x30313e;
const LINE: u32 = 0x353643;
const PINK: u32 = 0xffb5c7;
pub struct Painter {
    factory: ID2D1Factory,
    target: ID2D1RenderTarget,
    hwnd_target: Option<ID2D1HwndRenderTarget>,
    layer: ID2D1Layer,
    brush: ID2D1SolidColorBrush,
    fonts: Vec<IDWriteTextFormat>,
    bitmap: Option<ID2D1Bitmap>,
    serial: u64,
}
impl Painter {
    pub unsafe fn new(hwnd: HWND, w: u32, h: u32, scale: f32) -> Result<Self> {
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let target = factory.CreateHwndRenderTarget(
            &D2D1_RENDER_TARGET_PROPERTIES {
                dpiX: 96. * scale,
                dpiY: 96. * scale,
                ..Default::default()
            },
            &D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U {
                    width: w,
                    height: h,
                },
                ..Default::default()
            },
        )?;
        let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let mut fonts = vec![];
        for (size, weight, align) in [
            (
                14.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                21.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                13.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ),
            (22., DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
            (12., DWRITE_FONT_WEIGHT_NORMAL, DWRITE_TEXT_ALIGNMENT_CENTER),
            (
                14.,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ),
            (
                16.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ),
            (28., DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_LEADING),
        ] {
            let f = write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("ru-RU"),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetTextAlignment(align)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            fonts.push(f);
        }
        let icon = write.CreateTextFormat(
            w!("Segoe Fluent Icons"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            18.,
            w!("ru-RU"),
        )?;
        icon.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        icon.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        fonts.push(icon);
        let paragraph = write.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            14.,
            w!("ru-RU"),
        )?;
        paragraph.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        fonts.push(paragraph);
        let waiting = write.CreateTextFormat(
            w!("Segoe UI"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            13.,
            w!("ru-RU"),
        )?;
        waiting.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        waiting.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        waiting.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
        fonts.push(waiting);
        for (face, size, weight, align) in [
            (
                w!("Segoe Fluent Icons"),
                24.,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                w!("Segoe UI"),
                12.,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            ),
            (
                w!("Segoe UI"),
                24.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                w!("Segoe UI"),
                15.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                w!("Segoe UI"),
                13.,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_TRAILING,
            ),
            (
                w!("Segoe UI"),
                13.,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
            (
                w!("Segoe Fluent Icons"),
                15.,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            ),
        ] {
            let f = write.CreateTextFormat(
                face,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("ru-RU"),
            )?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetTextAlignment(align)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            fonts.push(f);
        }
        let brush = target.CreateSolidColorBrush(&rgb(WHITE), None)?;
        let layer = target.CreateLayer(None)?;
        Ok(Self {
            factory,
            target: target.cast()?,
            hwnd_target: Some(target),
            layer,
            brush,
            fonts,
            bitmap: None,
            serial: 0,
        })
    }
    unsafe fn fill(&self, b: Box2, r: f32, c: u32) {
        self.brush.SetColor(&rgb(c));
        self.target.FillRoundedRectangle(&b.rounded(r), &self.brush);
    }
    unsafe fn text(&self, b: Box2, size: usize, c: u32, s: &str) {
        self.brush.SetColor(&rgb(c));
        self.target.DrawText(
            &s.encode_utf16().collect::<Vec<_>>(),
            &self.fonts[size],
            &b.raw(),
            &self.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    unsafe fn upload(&mut self, frame: &Frame, serial: u64) -> Result<()> {
        if serial == self.serial {
            return Ok(());
        }
        let pitch = frame.width * 4;
        if frame.pixels.len() != (pitch as usize) * (frame.height as usize) {
            return Err(Error::from_hresult(
                windows::Win32::Foundation::E_INVALIDARG,
            ));
        }
        let size = D2D_SIZE_U {
            width: frame.width,
            height: frame.height,
        };
        if self
            .bitmap
            .as_ref()
            .is_none_or(|b| b.GetPixelSize() != size)
        {
            self.bitmap = Some(self.target.CreateBitmap(
                size,
                None,
                0,
                &D2D1_BITMAP_PROPERTIES {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_IGNORE,
                    },
                    dpiX: 96.,
                    dpiY: 96.,
                },
            )?);
        }
        if let Some(b) = &self.bitmap {
            b.CopyFromMemory(None, frame.pixels.as_ptr().cast(), pitch)?;
        }
        self.serial = serial;
        Ok(())
    }
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn paint(
        &mut self,
        w: u32,
        h: u32,
        d: f32,
        l: &Layout,
        frame: Option<&Frame>,
        serial: u64,
        hover: Option<Action>,
        pressed: Option<Action>,
        fps: u32,
        testing: Option<Instant>,
        hub: &Hub,
    ) -> Result<()> {
        let size = D2D_SIZE_U {
            width: w,
            height: h,
        };
        if self.target.GetPixelSize() != size {
            if let Some(host) = &self.hwnd_target {
                host.Resize(&size)?;
            }
        }
        self.target.SetDpi(96. * d, 96. * d);
        if let Some(section) = &l.sections {
            self.target.BeginDraw();
            self.target.Clear(Some(&rgb(BG)));
            self.navigation(l, hub, hover, pressed);
            self.section(section, hub, hover, pressed);
            self.focus_ring(l);
            return self.target.EndDraw(None, None);
        }
        let live = frame.is_some() && !hub.stopped;
        if frame.is_none() {
            self.bitmap = None;
        }
        if l.small && l.tools.is_some() {
            self.target.BeginDraw();
            self.target.Clear(Some(&rgb(BG)));
            self.navigation(l, hub, hover, pressed);
            self.controls(l, hub, live, fps, hover, pressed, testing);
            self.focus_ring(l);
            self.status_overlay(l, hub, w as f32 / d);
            return self.target.EndDraw(None, None);
        }
        if let Some(f) = frame {
            self.upload(f, serial)?;
        }
        let v = l.video;
        let rad = v.w.min(v.h) * if l.tabs.is_empty() { 0.145 } else { 0.115 };
        let mask: ID2D1Geometry = self
            .factory
            .CreateRoundedRectangleGeometry(&v.rounded(rad))?
            .cast()?;
        let rt = &self.target;
        rt.BeginDraw();
        rt.Clear(Some(&rgb(BG)));
        self.navigation(l, hub, hover, pressed);
        self.phone_edge(v, rad);
        if let (Some(b), Some(_)) = (&self.bitmap, frame) {
            let mut params = D2D1_LAYER_PARAMETERS {
                contentBounds: v.raw(),
                geometricMask: ManuallyDrop::new(Some(mask)),
                maskTransform: Matrix3x2::identity(),
                opacity: 1.,
                ..Default::default()
            };
            rt.PushLayer(&params, &self.layer);
            rt.DrawBitmap(
                b,
                Some(&v.raw()),
                1.,
                D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                None,
            );
            rt.PopLayer();
            ManuallyDrop::drop(&mut params.geometricMask);
        } else if hub.stopped {
            let x = v.x + v.w / 2.;
            let y = v.y + v.h / 2.;
            if v.h >= 208. {
                self.flower(
                    x,
                    y - 61.,
                    if v.w < 175. { 18. } else { 27. },
                    ACCENT,
                    0x08090e,
                );
                let label = if v.w < 170. {
                    if hub.exchange.eco_stop {
                        "Эко · стоп"
                    } else {
                        "Нет сеанса"
                    }
                } else {
                    if hub.exchange.eco_stop {
                        "Эко · сеанс завершён"
                    } else {
                        "Трансляция выключена"
                    }
                };
                self.text(
                    rect(v.x + 4., y - 37., v.w - 8., 32.),
                    if v.w < 200. { 10 } else { 14 },
                    WHITE,
                    label,
                );
            }
            if v.h >= 145. {
                let hint = if l.tabs.is_empty() {
                    "ПКМ · Вернуть окно"
                } else {
                    "Ctrl+P"
                };
                self.text(rect(v.x, y + 49., v.w, 26.), 4, MUTED, hint);
            }
        } else {
            let x = v.x + v.w / 2.;
            let reserved = if hub.exchange.label().is_some() {
                62.
            } else {
                0.
            };
            let y = v.y + (v.h - reserved) / 2.;
            self.flower(x, y - 26., 28., ACCENT, 0x08090e);
            let status = if hub.mirror_status.is_empty() {
                "Подключение…"
            } else {
                &hub.mirror_status
            };
            self.text(rect(v.x + 6., y, v.w - 12., 65.), 10, WHITE, status);
            if v.h >= 230. && hub.exchange.label().is_none() {
                self.text(rect(v.x, y + 68., v.w, 24.), 4, ACCENT, "iPhone 17 Pro");
            }
        }
        if hub.exchange.still.is_some() {
            let w = (v.w - 14.).clamp(0., 175.);
            let badge = rect(v.x + (v.w - w) / 2., v.y + 12., w, 30.);
            self.fill(badge, 15., 0xffd5a5);
            self.text(
                badge,
                16,
                BG,
                if w >= 123. {
                    "Стоп-кадр · F9"
                } else {
                    "Кадр · F9"
                },
            );
        }
        self.controls(l, hub, live, fps, hover, pressed, testing);
        self.focus_ring(l);
        self.status_overlay(l, hub, w as f32 / d);
        rt.EndDraw(None, None)
    }
    unsafe fn status_overlay(&self, l: &Layout, hub: &Hub, screen_width: f32) {
        let v = l.video;
        if let Some(seconds) = hub.exchange.idle_warning.filter(|_| !hub.stopped) {
            let Some(b) = l.warning else { return };
            self.fill(b, 17., 0xffd5a5);
            self.text(
                b.inset(3.),
                10,
                BG,
                &format!("Стоп через {seconds} с\nF7 · Продолжить"),
            );
        } else if let Some((text, ok)) = hub.exchange.label() {
            let total = l.deck.map_or(screen_width, |p| p.x);
            let width = (total - 22.).clamp(0., 314.);
            let left = (v.x + v.w / 2. - width / 2.).clamp(0., (total - width).max(0.));
            let toast = if let Some(d) = l.tools.filter(|_| l.small) {
                rect(d.x, d.y + 55. * d.h / 666., d.w, 48.)
            } else {
                rect(left, v.y + v.h - 62., width, 48.)
            };
            self.fill(toast, 18., if ok { TEAL } else { 0xffb6bd });
            self.text(toast.inset(5.), 10, BG, text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draw_synthetic_frame_in_hidden_window() -> Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::*;
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("STATIC"),
                w!("D2D smoke test"),
                WS_POPUP,
                0,
                0,
                640,
                800,
                None,
                None,
                None,
                None,
            )?;
            let mut painter = Painter::new(hwnd, 640, 800, 1.)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let frame = Frame {
                width: 240,
                height: 520,
                pixels: vec![181; 240 * 520 * 4],
            };
            for (w, h, dpi, panel) in [
                (640, 800, 1., true),
                (292, 562, 1., true),
                (518, 562, 1., true),
                (440, 660, 1.25, true),
                (900, 900, 1.5, false),
            ] {
                let l = Layout::new(w as f32 / dpi, h as f32 / dpi, 240. / 520., panel);
                painter.paint(w, h, dpi, &l, None, 0, None, None, 0, None, &Hub::default())?;
                painter.paint(
                    w,
                    h,
                    dpi,
                    &l,
                    Some(&frame),
                    1,
                    Some(Action::Home),
                    None,
                    45,
                    None,
                    &Hub::default(),
                )?;
                let mut hub = Hub::default();
                hub.mirror_status = "Пауза · Ctrl+P".into();
                hub.exchange.fail("Буфер Windows уже изменился");
                hub.data.messages.push(telephony::Message {
                    sender: "test".into(),
                    number: "+123".into(),
                    ..Default::default()
                });
                hub.data.can_send = true;
                hub.data.can_connect = true;
                hub.data.audio = "Звук на iPhone".into();
                hub.data.can_route_pc = true;
                hub.exchange.keyboard.enabled = true;
                hub.exchange.audio = true;
                for page in Page::ALL {
                    // Set only the visible page. Do not initialize Bluetooth in tests.
                    hub.page = page;
                    let l = Layout::screen(w as f32 / dpi, h as f32 / dpi, 240. / 520., true, &hub);
                    if page == Page::Mirror {
                        for k in &l.keys {
                            let labels = match k.a {
                                Action::Tools => vec![k.label],
                                Action::Pause => vec![k.label, "Старт"],
                                _ => continue,
                            };
                            for label in labels {
                                let style = if l.small { 4 } else { 0 };
                                let utf16 = label.encode_utf16().collect::<Vec<_>>();
                                let text = write.CreateTextLayout(
                                    &utf16,
                                    &painter.fonts[style],
                                    k.r.w,
                                    k.r.h,
                                )?;
                                let mut metrics = DWRITE_TEXT_METRICS::default();
                                text.GetMetrics(&mut metrics)?;
                                assert!(
                                    metrics.width <= k.r.w && metrics.height <= k.r.h,
                                    "clipped {label}"
                                );
                            }
                        }
                    }
                    if page == Page::Mirror {
                        painter.paint(
                            w,
                            h,
                            dpi,
                            &l,
                            Some(&frame),
                            1,
                            None,
                            None,
                            45,
                            None,
                            &hub,
                        )?;
                    }
                    painter.paint(w, h, dpi, &l, None, 0, None, None, 0, None, &hub)?;
                    if page != Page::Mirror {
                        hub.action(Do::Info);
                        let l =
                            Layout::screen(w as f32 / dpi, h as f32 / dpi, 240. / 520., true, &hub);
                        painter.paint(w, h, dpi, &l, None, 0, None, None, 0, None, &hub)?;
                        hub.action(Do::CloseDetails);
                    }
                }
            }
            drop(painter);
            DestroyWindow(hwnd)?;
        }
        Ok(())
    }

    #[test]
    fn focus_wraps_and_skips_unavailable_controls() {
        for (w, h) in [(292., 562.), (568., 562.), (800., 840.)] {
            let l = Layout::screen(w, h, 0.46, true, &Hub::default());
            for ready in [true, false] {
                let mut focus = None;
                let mut targets = Vec::new();
                for _ in 0..=l.targets().len() {
                    let new = l.focus_after(focus, false, ready).unwrap();
                    if targets.first() == Some(&new) {
                        break;
                    }
                    if focus.is_some() {
                        assert_eq!(l.focus_after(Some(new), true, ready), focus);
                    }
                    assert!(new.available(ready));
                    assert!(!targets.contains(&new));
                    targets.push(new);
                    focus = Some(new);
                }
                assert_eq!(l.focus_after(None, true, ready), focus);
                assert!(targets.contains(&Action::Pause));
                assert_eq!(targets.contains(&Action::Quick(Command::Keyboard)), ready);
            }
        }
    }
    #[test]
    fn tab_switches_do_not_send_touches_to_hidden_video() {
        let mut hub = Hub::default();
        for page in Page::ALL {
            hub.page = page;
            for (w, h) in [(292., 562.), (539., 564.), (765., 820.)] {
                let l = Layout::screen(w, h, 0.46, true, &hub);
                for &(tab, b) in &l.tabs {
                    assert_eq!(
                        l.hit(b.x + b.w / 2., b.y + b.h / 2.),
                        Some(Action::Navigate(tab))
                    );
                    assert!(b.x >= 0. && b.y >= 0. && b.x + b.w <= w && b.y + b.h <= h);
                }
                if page != Page::Mirror {
                    assert!(!l.video.contains(100., 180.));
                }
            }
        }
    }

    #[test]
    fn mini_has_only_video_and_a_start_target_when_off() {
        let mut h = Hub::default();
        for (width, height) in [(300., 636.), (636., 300.)] {
            let aspect = (width - 14.) / (height - 14.);
            let active = Layout::screen(width, height, aspect, false, &h);
            assert!(active.targets().is_empty());
            assert!(
                active.video.contains(8., 8.) && active.video.contains(width - 8., height - 8.)
            );
            h.stopped = true;
            let stopped = Layout::screen(width, height, aspect, false, &h);
            assert_eq!(stopped.targets().len(), 1);
            assert_eq!(
                stopped.hit(width / 2., height / 2. + 18.),
                Some(Action::Start)
            );
            h.stopped = false;
        }
    }

    #[test]
    fn layouts_have_distinct_hit_targets() {
        for (w, h) in [
            (292., 495.),
            (517., 614.),
            (518., 495.),
            (665., 820.),
            (1280., 720.),
        ] {
            for aspect in [1206. / 2622., 2622. / 1206.] {
                for panel in [true, false] {
                    let l = Layout::new(w, h, aspect, panel);
                    assert_eq!(l.keys.iter().any(|k| k.a == Action::Tools), panel);
                    assert_eq!(l.keys.iter().any(|k| k.a == Action::Pause), panel);
                    assert!((l.video.w / l.video.h - aspect).abs() < 0.001);
                    for k in &l.keys {
                        let b = k.r;
                        assert!(b.x >= 0. && b.y >= 0. && b.x + b.w <= w && b.y + b.h <= h);
                        assert_eq!(l.hit(b.x + b.w / 2., b.y + b.h / 2.), Some(k.a));
                        assert!(!l.video.contains(b.x + b.w / 2., b.y + b.h / 2.));
                    }
                }
            }
        }
    }
}
