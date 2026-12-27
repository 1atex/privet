//! Opt-in offline visual test. No calls to Hub::select, polling, or live services.
use super::*;
use crate::sections::Item;
use std::{fs, path::Path};
use windows::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP},
};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

// The window is never shown. It only supplies the HWND needed to initialize
// the production painter, including its text formats, before switching to GDI.
#[derive(Default)]
struct Surface {
    hwnd: HWND,
    dc: HDC,
    bitmap: HBITMAP,
    original: HGDIOBJ,
    bits: *mut u8,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            if !self.original.is_invalid() {
                SelectObject(self.dc, self.original);
            }
            if !self.bitmap.is_invalid() {
                let _ = DeleteObject(self.bitmap.into());
            }
            if !self.dc.is_invalid() {
                let _ = DeleteDC(self.dc);
            }
            if !self.hwnd.is_invalid() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn gradient() -> Frame {
    let (width, height) = (603, 1311);
    let mut pixels = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        let v = y as f32 / height as f32;
        for x in 0..width {
            let u = x as f32 / width as f32;
            let blue = (-2.4 * (u - 0.1).powi(2) - 6. * (v - 0.24).powi(2)).exp();
            let indigo = (-2. * (u - 0.95).powi(2) - 8. * (v - 0.78).powi(2)).exp();
            pixels.extend_from_slice(&[
                (39. + 95. * blue + 90. * indigo) as u8,
                (17. + 75. * blue + 23. * indigo) as u8,
                (10. + 10. * blue + 49. * indigo) as u8,
                255,
            ]);
        }
    }
    Frame {
        width,
        height,
        pixels,
    }
}

fn sample(page: Page, scene: &str) -> Hub {
    let mut hub = Hub::default();
    hub.page = page;
    match page {
        Page::Mirror => {
            hub.stopped = matches!(scene, "paused" | "reading");
            if scene == "reading" {
                hub.exchange.still = Some(gradient());
            }
            hub.exchange.audio = scene == "mirror";
            if scene == "session" {
                hub.exchange.menu = true;
                hub.exchange.audio = true;
                hub.exchange.stats.seconds = 823;
                hub.exchange.stats.fps = [
                    16, 18, 16, 19, 25, 30, 47, 56, 60, 58, 50, 37, 29, 25, 5, 0, 1, 1, 4, 0, 15,
                    32, 55, 59, 60, 58, 54, 49, 59, 60,
                ];
                hub.exchange.reading = Some(("32,1 °C · 1,94 Вт · 76%".into(), Instant::now()));
            }
            hub.mirror_status = if scene == "paused" {
                "Пауза · Ctrl+P"
            } else {
                "Подключено"
            }
            .into();
        }
        Page::Calls => {
            let incoming = scene == "incoming";
            hub.data.can_dial = !incoming;
            hub.data.can_answer = incoming;
            hub.data.can_end = incoming;
            hub.data.calls = if incoming {
                "Входящий звонок"
            } else {
                "Линия подключена · Нет звонков"
            }
            .into();
            hub.data.audio = "Звук на ПК доступен".into();
            if scene == "history" {
                hub.book = Some(false);
                for (name, number, direction, time) in [
                    ("Марина", "+1 202 555 0143", "Пропущенный", "16:07"),
                    ("Денис Крылов", "+1 202 555 0131", "Исходящий", "15:32"),
                    (
                        "Мастерская на Набережной",
                        "+1 202 555 0105",
                        "Входящий",
                        "12:10",
                    ),
                    ("", "+1 202 555 0190", "Пропущенный", "11:43"),
                    ("Аня", "+1 202 555 0158", "Исходящий", "09:22"),
                ] {
                    hub.book_rows.push(telephony::CallEntry {
                        name: name.into(),
                        number: number.into(),
                        when: format!("27.12.2026 {time}"),
                        direction: direction.into(),
                    });
                }
            }
        }
        Page::Messages => {
            hub.data.can_send = true;
            hub.data.sms = "Входящие · 4 сообщения".into();
            for (sender, number, text, date) in [
                (
                    "Марина",
                    "+12025550143",
                    "Мы уже в кафе, за дальним столиком у окна.",
                    "20261227T162005",
                ),
                (
                    "Мастерская",
                    "+12025550105",
                    "Велосипед готов. Сегодня работаем до семи.",
                    "20261227T153200",
                ),
                (
                    "Денис Крылов",
                    "+12025550131",
                    "Можешь захватить штатив для вечерней съёмки?",
                    "20261227T131000",
                ),
                (
                    "",
                    "+12025550190",
                    "Буду у подъезда через десять минут.",
                    "20261227T111537",
                ),
            ] {
                hub.data.messages.push(telephony::Message {
                    sender: sender.into(),
                    number: number.into(),
                    text: text.into(),
                    date: date.into(),
                });
            }
        }
        Page::Alerts => {
            hub.receiver = Some(std::sync::mpsc::channel().1);
            hub.status = "Уведомления подключены".into();
            for (source, title, body) in [
                (
                    "Календарь",
                    "Встреча в студии",
                    "Сегодня в 17:00 · Зал на втором этаже",
                ),
                (
                    "Telegram",
                    "Аня",
                    "Пришлю фотографии, как только вернусь домой.",
                ),
                (
                    "Погода",
                    "Снег начнётся через 20 минут",
                    "К вечеру осадки усилятся.",
                ),
                (
                    "Напоминания",
                    "Забрать заказ",
                    "Пункт выдачи открыт до 21:00.",
                ),
                ("Музыка", "Плейлист обновлён", "Добавлено 6 новых треков."),
            ] {
                hub.notes.push_back(Item {
                    source: source.into(),
                    title: title.into(),
                    body: body.into(),
                    uid: hub.notes.len() as u32 + 1,
                });
            }
        }
    }
    hub
}

fn bmp(path: &Path, width: u32, height: u32, pixels: &[u8]) -> std::io::Result<()> {
    // BITMAPFILEHEADER followed by a top-down BITMAPINFOHEADER. Write fields
    // explicitly so the packed header never includes Rust struct padding.
    let size = pixels.len() as u32;
    let mut out = Vec::with_capacity(54 + pixels.len());
    out.extend_from_slice(b"BM");
    for n in [54 + size, 0, 54, 40, width, (-(height as i32)) as u32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for n in [BI_RGB.0, size, 0, 0, 0, 0] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(pixels);
    fs::write(path, out)
}

unsafe fn render_size(dir: &Path, frame: &Frame, w: u32, h: u32, scale: f32) -> TestResult {
    let mut surface = Surface {
        hwnd: CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("Direct2D preview"),
            WS_POPUP,
            0,
            0,
            w as i32,
            h as i32,
            None,
            None,
            None,
            None,
        )?,
        dc: CreateCompatibleDC(None),
        ..Default::default()
    };
    if surface.dc.is_invalid() {
        return Err(Error::from_thread().into());
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    surface.bitmap = CreateDIBSection(Some(surface.dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
    surface.bits = bits.cast();
    surface.original = SelectObject(surface.dc, surface.bitmap.into());
    if surface.original.is_invalid() || surface.bits.is_null() {
        return Err("Cannot select preview DIB".into());
    }
    // The painter and target drop before the GDI resources on every exit.
    let mut painter = Painter::new(surface.hwnd, w, h, scale)?;
    let dc_target = painter
        .factory
        .CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: 96. * scale,
            dpiY: 96. * scale,
            ..Default::default()
        })?;
    dc_target.BindDC(
        surface.dc,
        &RECT {
            left: 0,
            top: 0,
            right: w as i32,
            bottom: h as i32,
        },
    )?;
    painter.target = dc_target.cast()?;
    painter.hwnd_target = None;
    painter.brush = painter.target.CreateSolidColorBrush(&rgb(WHITE), None)?;
    painter.layer = painter.target.CreateLayer(None)?;
    for (scene, page) in [
        ("mini", Page::Mirror),
        ("paused", Page::Mirror),
        ("mirror", Page::Mirror),
        ("session", Page::Mirror),
        ("reading", Page::Mirror),
        ("calls", Page::Calls),
        ("history", Page::Calls),
        ("incoming", Page::Calls),
        ("messages", Page::Messages),
        ("alerts", Page::Alerts),
    ] {
        if (scene == "mini") != (w == 306 && h == 649) {
            continue;
        }
        let hub = sample(page, scene);
        let layout = Layout::screen(
            w as f32 / scale,
            h as f32 / scale,
            frame.width as f32 / frame.height as f32,
            scene != "mini",
            &hub,
        );
        painter.paint(
            w,
            h,
            scale,
            &layout,
            matches!(scene, "mirror" | "mini" | "session" | "reading").then_some(frame),
            1,
            None,
            None,
            60,
            None,
            &hub,
        )?;
        GdiFlush().ok()?;
        // EndDraw and GdiFlush have completed. A 32-bit DIB has no row padding.
        let pixels = std::slice::from_raw_parts(surface.bits, w as usize * h as usize * 4);
        assert!(
            pixels.chunks_exact(4).any(|p| p[..3] != pixels[..3]),
            "blank preview: {scene}"
        );
        bmp(&dir.join(format!("{scene}-{w}x{h}.bmp")), w, h, pixels)?;
    }
    Ok(())
}

#[test]
#[ignore = "writes synthetic Direct2D previews to local/previews"]
fn render_previews() -> TestResult {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../local/previews");
    fs::create_dir_all(&dir)?;
    let frame = gradient();
    for (w, h, scale) in [
        (800, 840, 1.),
        (330, 660, 1.),
        (900, 980, 1.5),
        (292, 562, 1.),
        (306, 649, 1.),
    ] {
        unsafe { render_size(&dir, &frame, w, h, scale)? };
    }
    Ok(())
}
