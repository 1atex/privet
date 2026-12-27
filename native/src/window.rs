//! Geometry for one top-level window on its Win32 UI thread. Win32 can re-enter
//! the window procedure during SetWindowPos, ShowWindow or SetWindowRgn.
use std::{cell::Cell, path::PathBuf};
use windows::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    UI::{HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const PAD: f64 = 7.;
const MIN_SHORT: f64 = 142.;
const PHONE: f64 = 1206. / 2622.;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    dpi: u32,
}
impl Place {
    fn parse(line: &str) -> Option<Self> {
        let mut words = line.split_ascii_whitespace();
        let mut n = || words.next()?.parse::<i32>().ok();
        let p = Self {
            x: n()?,
            y: n()?,
            w: n()?,
            h: n()?,
            dpi: n()? as u32,
        };
        (words.next().is_none()
            && [p.x, p.y].iter().all(|v| (-200_000..=200_000).contains(v))
            && [p.w, p.h].iter().all(|v| (64..=65536).contains(v))
            && (72..=960).contains(&p.dpi))
        .then_some(p)
    }
    fn rect(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
    fn fit(self, work: RECT, dpi: u32, aspect: Option<f64>, center: bool) -> Self {
        let scale = dpi as f64 / 96.;
        let zoom = dpi as f64 / self.dpi as f64;
        let (max_w, max_h) = (work.right - work.left, work.bottom - work.top);
        let (w, h) = if let Some(a) = aspect {
            phone_size(self.w.min(self.h) as f64 * zoom, scale, a, max_w, max_h)
        } else {
            let dimension = |v: i32, min: f64, max: i32| {
                ((v as f64 * zoom).max(min * scale).round() as i32).min(max)
            };
            (
                dimension(self.w, 308., max_w),
                dimension(self.h, 602., max_h),
            )
        };
        let (x, y) = if center {
            (self.x + (self.w - w) / 2, self.y + (self.h - h) / 2)
        } else {
            (self.x, self.y)
        };
        Self {
            x: x.clamp(work.left, work.right - w),
            y: y.clamp(work.top, work.bottom - h),
            w,
            h,
            dpi,
        }
    }
}
fn phone_size(short: f64, scale: f64, aspect: f64, max_w: i32, max_h: i32) -> (i32, i32) {
    let frame = 2. * PAD * scale;
    let (x, y) = (aspect.max(1.), (1. / aspect).max(1.));
    let video = (short - frame)
        .max(MIN_SHORT * scale)
        .min((max_w as f64 - frame) / x)
        .min((max_h as f64 - frame) / y)
        .max(0.);
    (
        ((video * x + frame).round() as i32).min(max_w),
        ((video * y + frame).round() as i32).min(max_h),
    )
}

#[derive(Clone, Copy)]
struct Window {
    positions: [Option<Place>; 2],
    mini: bool,
    aspect: f64,
    busy: bool,
    maximized: bool,
    clip: (i32, i32),
}
thread_local! {
    static WINDOW:Cell<Window>=const { Cell::new(Window{
        positions:[None;2], mini:false, aspect:PHONE,busy:false,maximized:false,clip:(0,0)
    }) };
}
pub fn mini() -> bool {
    WINDOW.get().mini
}
fn change(update: impl FnOnce(&mut Window)) {
    let mut state = WINDOW.get();
    update(&mut state);
    WINDOW.set(state);
}
fn path() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(
        PathBuf::from(std::env::var_os("LOCALAPPDATA")?)
            .join("Privet")
            .join("window.txt"),
    )
}
fn save() {
    let Some(file) = path() else { return };
    let mut data = String::new();
    for p in WINDOW.get().positions {
        if let Some(Place { x, y, w, h, dpi }) = p {
            data.push_str(&format!("{x} {y} {w} {h} {dpi}"));
        }
        data.push('\n');
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, data);
}
unsafe fn current(hwnd: HWND) -> Option<Place> {
    let mut r = RECT::default();
    GetWindowRect(hwnd, &mut r).ok()?;
    Some(Place {
        x: r.left,
        y: r.top,
        w: r.right - r.left,
        h: r.bottom - r.top,
        dpi: GetDpiForWindow(hwnd).max(96),
    })
}
unsafe fn remember(hwnd: HWND) {
    if !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() {
        if let Some(p) = current(hwnd) {
            change(|s| s.positions[s.mini as usize] = Some(p));
        }
    }
}
unsafe fn monitor(rect: &RECT) -> Option<(RECT, u32)> {
    let mon = MonitorFromRect(rect, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !GetMonitorInfoW(mon, &mut info).as_bool() {
        return None;
    }
    let (mut x, mut y) = (96, 96);
    if GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut x, &mut y).is_err() {
        x = GetDpiForSystem();
    }
    Some((info.rcWork, x.max(96)))
}
unsafe fn silhouette(hwnd: HWND) {
    let mut r = RECT::default();
    if GetClientRect(hwnd, &mut r).is_err() {
        return;
    }
    let (w, h) = (r.right, r.bottom);
    if w < 2 || h < 2 || WINDOW.get().clip == (w, h) {
        return;
    }
    let pad = PAD * GetDpiForWindow(hwnd).max(96) as f64 / 96.;
    let diameter = ((w.min(h) as f64 - 2. * pad) * 0.29 + 2. * pad).round() as i32;
    let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter);
    if region.is_invalid() {
        return;
    }
    change(|s| s.clip = (w, h));
    if SetWindowRgn(hwnd, Some(region), true) == 0 {
        // Windows only takes ownership on success.
        let _ = DeleteObject(HGDIOBJ(region.0));
        change(|s| s.clip = (0, 0));
    }
}
unsafe fn position(hwnd: HWND, p: Place, center: bool) {
    let Some((work, dpi)) = monitor(&p.rect()) else {
        return;
    };
    let p = p.fit(work, dpi, mini().then_some(WINDOW.get().aspect), center);
    change(|s| s.busy = true);
    let _ = SetWindowPos(
        hwnd,
        None,
        p.x,
        p.y,
        p.w,
        p.h,
        SWP_NOACTIVATE | SWP_NOZORDER | SWP_FRAMECHANGED,
    );
    if mini() {
        silhouette(hwnd);
    }
    change(|s| s.busy = false);
    remember(hwnd);
    let _ = InvalidateRect(Some(hwnd), None, false);
}
pub unsafe fn restore(hwnd: HWND) {
    let Some(fallback) = current(hwnd) else {
        return;
    };
    let text = path()
        .and_then(|f| std::fs::read_to_string(f).ok())
        .unwrap_or_default();
    let mut lines = text.lines();
    let normal = lines.next().and_then(Place::parse).unwrap_or(fallback);
    change(|s| s.positions = [Some(normal), lines.next().and_then(Place::parse)]);
    position(hwnd, normal, false);
}
pub unsafe fn toggle(hwnd: HWND) {
    if WINDOW.get().busy || IsIconic(hwnd).as_bool() {
        return;
    }
    let entering = !mini();
    let zoomed = IsZoomed(hwnd).as_bool();
    change(|s| {
        s.busy = true;
        if entering {
            s.maximized = zoomed;
        }
    });
    if zoomed {
        let _ = ShowWindow(hwnd, SW_RESTORE);
    }
    remember(hwnd);
    let Some(here) = current(hwnd) else {
        change(|s| s.busy = false);
        return;
    };
    change(|s| {
        s.mini = entering;
        s.clip = (0, 0);
    });
    let target = WINDOW.get().positions[entering as usize].unwrap_or_else(|| {
        let short = (265. * here.dpi as f64 / 96.).round() as i32;
        Place {
            x: here.x + (here.w - short) / 2,
            y: here.y + (here.h - short) / 2,
            w: short,
            h: short,
            dpi: here.dpi,
        }
    });
    let old = GetWindowLongW(hwnd, GWL_STYLE) as u32;
    let style = if entering {
        (old & !WS_OVERLAPPEDWINDOW.0)
            | WS_POPUP.0
            | WS_THICKFRAME.0
            | WS_SYSMENU.0
            | WS_MINIMIZEBOX.0
    } else {
        (old & !WS_POPUP.0) | WS_OVERLAPPEDWINDOW.0
    };
    SetWindowLongW(hwnd, GWL_STYLE, style as i32);
    let border = if entering {
        DWMWA_COLOR_NONE
    } else {
        DWMWA_COLOR_DEFAULT
    };
    let _ = DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR, (&border as *const u32).cast(), 4);
    if !entering {
        SetWindowRgn(hwnd, None, true);
    }
    position(hwnd, target, entering && target.w == target.h);
    change(|s| s.busy = false);
    if !entering && WINDOW.get().maximized {
        let _ = ShowWindow(hwnd, SW_MAXIMIZE);
    }
    save();
}
pub unsafe fn set_aspect(hwnd: HWND, width: u32, height: u32) {
    if width == 0 || height == 0 {
        return;
    }
    let a = (width as f64 / height as f64).clamp(0.25, 4.);
    let s = WINDOW.get();
    if s.busy || (s.aspect - a).abs() < 0.0001 || IsIconic(hwnd).as_bool() {
        return;
    }
    change(|s| s.aspect = a);
    if s.mini {
        if let Some(p) = current(hwnd) {
            position(hwnd, p, true);
        }
    }
}
fn resize(r: &mut RECT, edge: u32, scale: f64, a: f64, work: RECT) {
    let from_width = match edge {
        WMSZ_LEFT | WMSZ_RIGHT => true,
        WMSZ_TOP | WMSZ_BOTTOM => false,
        _ => a >= 1.,
    };
    let frame = 2. * PAD * scale;
    let short = if from_width {
        ((r.right - r.left) as f64 - frame) / a.max(1.)
    } else {
        ((r.bottom - r.top) as f64 - frame) / (1. / a).max(1.)
    };
    let (w, h) = phone_size(
        short + frame,
        scale,
        a,
        work.right - work.left,
        work.bottom - work.top,
    );
    if matches!(edge, WMSZ_LEFT | WMSZ_TOPLEFT | WMSZ_BOTTOMLEFT) {
        r.left = r.right - w;
    } else {
        r.right = r.left + w;
    }
    if matches!(edge, WMSZ_TOP | WMSZ_TOPLEFT | WMSZ_TOPRIGHT) {
        r.top = r.bottom - h;
    } else {
        r.bottom = r.top + h;
    }
}
fn hit(p: Place, x: i32, y: i32) -> u32 {
    let edge = (6 * p.dpi as i32 + 48) / 96;
    let (l, r, t, b) = (x < edge, x >= p.w - edge, y < edge, y >= p.h - edge);
    let corner = (p.w.min(p.h) as f64 * 0.19) as i32;
    if (t && x < corner) || (l && y < corner) {
        HTTOPLEFT
    } else if (t && x > p.w - corner) || (r && y < corner) {
        HTTOPRIGHT
    } else if (b && x < corner) || (l && y > p.h - corner) {
        HTBOTTOMLEFT
    } else if (b && x > p.w - corner) || (r && y > p.h - corner) {
        HTBOTTOMRIGHT
    } else if l {
        HTLEFT
    } else if r {
        HTRIGHT
    } else if t {
        HTTOP
    } else if b {
        HTBOTTOM
    } else {
        HTCLIENT
    }
}

pub unsafe fn handle(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let s = WINDOW.get();
    match msg {
        WM_NCCALCSIZE | WM_NCPAINT | WM_NCLBUTTONDBLCLK if s.mini => return Some(LRESULT(0)),
        WM_NCHITTEST if s.mini => {
            if GetKeyState(VK_MENU.0 as i32) < 0 {
                return Some(LRESULT(HTCAPTION as isize));
            }
            let p = current(hwnd)?;
            let x = lp.0 as i16 as i32 - p.x;
            let y = (lp.0 >> 16) as i16 as i32 - p.y;
            return Some(LRESULT(hit(p, x, y) as isize));
        }
        WM_GETMINMAXINFO if s.mini => {
            let info = (lp.0 as *mut MINMAXINFO).as_mut()?;
            let scale = GetDpiForWindow(hwnd).max(96) as f64 / 96.;
            let (x, y) = phone_size(0., scale, s.aspect, 65536, 65536);
            info.ptMinTrackSize = POINT { x, y };
            return Some(LRESULT(0));
        }
        WM_DPICHANGED if s.busy => return Some(LRESULT(0)),
        _ if s.busy => return None,
        WM_RBUTTONDOWN | WM_NCRBUTTONDOWN if s.mini => return Some(LRESULT(0)),
        WM_RBUTTONUP | WM_NCRBUTTONUP if s.mini => {
            if GetKeyState(VK_LBUTTON.0 as i32) >= 0 {
                toggle(hwnd);
            }
            return Some(LRESULT(0));
        }
        WM_SYSCOMMAND if s.mini && (wp.0 as u32 & 0xfff0) == SC_MAXIMIZE => {
            return Some(LRESULT(0))
        }
        WM_SIZING if s.mini => {
            let r = (lp.0 as *mut RECT).as_mut()?;
            let (work, dpi) = monitor(r)?;
            resize(r, wp.0 as u32, dpi as f64 / 96., s.aspect, work);
            return Some(LRESULT(1));
        }
        WM_SIZE if s.mini && wp.0 as u32 != SIZE_MINIMIZED => silhouette(hwnd),
        WM_DPICHANGED if s.mini => {
            let r = (lp.0 as *const RECT).as_ref()?;
            let p = Place {
                x: r.left,
                y: r.top,
                w: r.right - r.left,
                h: r.bottom - r.top,
                dpi: (wp.0 as u16 as u32).max(96),
            };
            position(hwnd, p, false);
            return Some(LRESULT(0));
        }
        WM_DISPLAYCHANGE | WM_SETTINGCHANGE | WM_EXITSIZEMOVE
            if !IsIconic(hwnd).as_bool() && !IsZoomed(hwnd).as_bool() =>
        {
            if msg == WM_SETTINGCHANGE && wp.0 as u32 != SPI_SETWORKAREA.0 {
                return None;
            }
            position(hwnd, current(hwnd)?, false);
            save();
        }
        WM_CLOSE | WM_QUERYENDSESSION => {
            remember(hwnd);
            save();
        }
        _ => {}
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::core::*;
    #[test]
    fn stored_placements_survive_monitor_removal_and_dpi_change() {
        let p = Place::parse("-1830 400 880 900 96").unwrap();
        let work = RECT {
            left: 0,
            top: 0,
            right: 1280,
            bottom: 720,
        };
        let r = p.fit(work, 144, None, false);
        assert_eq!((r.x, r.y, r.w, r.h), (0, 0, 1280, 720));
        assert!(Place::parse("8 8 1080 945 0").is_none());
        assert!(Place::parse("2147483647 0 640 480 96").is_none());
        for a in [PHONE, 1. / PHONE] {
            let r = p.fit(work, 144, Some(a), false);
            assert!(r.x >= 0 && r.y >= 0 && r.x + r.w <= 1280 && r.y + r.h <= 720);
            assert!(((r.w as f64 - 21.) / (r.h as f64 - 21.) - a).abs() < 0.01);
            for edge in 1..=8 {
                let mut b = RECT {
                    left: 10,
                    top: 15,
                    right: 450,
                    bottom: 650,
                };
                resize(&mut b, edge, 1., a, work);
                assert!(
                    ((b.right - b.left - 14) as f64 / (b.bottom - b.top - 14) as f64 - a).abs()
                        < 0.01
                );
            }
        }
        assert_eq!(hit(p, 3, 200), HTLEFT);
        assert_eq!(hit(p, 400, 400), HTCLIENT);
    }

    #[test]
    fn hidden_window_roundtrip() -> Result<()> {
        unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            handle(hwnd, msg, wp, lp).unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
        }
        unsafe {
            let instance =
                HINSTANCE(windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.0);
            let name = w!("Privet.Hidden.WindowGeometry");
            let class = WNDCLASSW {
                lpfnWndProc: Some(proc),
                hInstance: instance,
                lpszClassName: name,
                ..Default::default()
            };
            assert_ne!(RegisterClassW(&class), 0);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                name,
                name,
                WS_OVERLAPPEDWINDOW,
                10,
                10,
                700,
                780,
                None,
                None,
                Some(instance),
                None,
            )?;
            restore(hwnd);
            let normal = current(hwnd).unwrap();
            toggle(hwnd);
            assert!(mini());
            let portrait = current(hwnd).unwrap();
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            assert_eq!((portrait.w, portrait.h), (client.right, client.bottom));
            assert!(portrait.w < portrait.h);
            set_aspect(hwnd, 2622, 1206);
            let wide = current(hwnd).unwrap();
            assert!(wide.w > wide.h);
            assert!(!IsWindowVisible(hwnd).as_bool());
            handle(hwnd, WM_RBUTTONUP, WPARAM(0), LPARAM(0));
            assert!(!mini());
            assert_eq!(current(hwnd), Some(normal));
            assert!(!IsWindowVisible(hwnd).as_bool());
            DestroyWindow(hwnd)?;
            UnregisterClassW(name, Some(instance))?;
        }
        Ok(())
    }
}
