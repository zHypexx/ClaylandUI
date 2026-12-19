//! Anteprime dal vivo delle finestre sopra la barra (miniature DWM: le disegna Windows,
//! costo quasi nullo). Clic = passa alla finestra, X o clic centrale = la chiude.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Arc;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::*;
use crate::svg::Ic;
use crate::tray::Px;

const WIN_H: f32 = 240.0;
const PAD: f32 = 8.0;
const GAP: f32 = 8.0;
const T_CLOSE: usize = 1;

struct Card {
    hwnd: isize,
    title: String,
    thumb: isize,
    rect: Rc,
    thumb_rc: Rc,
    min: bool,
}

struct Pv {
    hwnd: HWND,
    g: Option<Gfx>,
    scale: f32,
    mon: RECT,
    key: String,
    cards: Vec<Card>,
    boxr: Rc,
    hot: Option<(usize, bool)>,
    tracking: bool,
    icon: Option<(usize, ID2D1BitmapBrush1, f32)>,
    icon_px: Option<Arc<Px>>,
    shown: bool,
}

thread_local! {
    static PV: RefCell<Option<Pv>> = const { RefCell::new(None) };
}

fn class() -> PCWSTR {
    w!("ClaylandUIPreview")
}

fn create(mon: RECT, scale: f32) -> Option<Pv> {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class(),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let pw = mon.right - mon.left;
        let ph = (WIN_H * scale).round() as i32;
        let hwnd = CreateWindowExW(ex, class(), w!("Anteprime"), WS_POPUP, mon.left, mon.bottom - ph, pw, ph, None, None, hinst, None).ok()?;
        crate::sys::capture_affinity(hwnd);
        let g = Gfx::new(hwnd, pw as u32, ph as u32, scale).ok();
        Some(Pv { hwnd, g, scale, mon, key: String::new(), cards: Vec::new(), boxr: Rc::new(0.0, 0.0, 0.0, 0.0), hot: None, tracking: false, icon: None, icon_px: None, shown: false })
    }
}

/// Mostra le anteprime delle finestre `wins` sopra l'oggetto della barra `anchor` (pixel schermo).
pub fn show(key: &str, anchor: RECT, mon: RECT, scale: f32, wins: &[(isize, String)], icon: Option<Arc<Px>>, edge: u8) {
    PV.with(|cell| {
        let mut slot = cell.borrow_mut();
        let need_new = match slot.as_ref() {
            Some(p) => p.mon != mon || (p.scale - scale).abs() > 0.01,
            None => true,
        };
        if need_new {
            if let Some(p) = slot.take() {
                destroy(p);
            }
            *slot = create(mon, scale);
        }
        let Some(p) = slot.as_mut() else { return };
        let same = p.shown && p.key == key && p.cards.len() == wins.len() && p.cards.iter().zip(wins).all(|(c, w)| c.hwnd == w.0 && c.title == w.1);
        if same {
            return;
        }
        clear_thumbs(p);
        p.key = key.to_string();
        p.hot = None;
        if p.icon_px.as_ref().map(Arc::as_ptr) != icon.as_ref().map(Arc::as_ptr) {
            p.icon = None;
            p.icon_px = icon.clone();
            if let (Some(px), Some(g)) = (&icon, &p.g) {
                if let Some((_, br)) = g.bitmap_from_pbgra(px.w, px.h, &px.px) {
                    p.icon = Some((Arc::as_ptr(px) as usize, br, px.w as f32));
                }
            }
        }
        // misure: schede da 220, più strette se le finestre sono tante
        let s = p.scale;
        let ph = (WIN_H * s).round() as i32;
        let gap = (8.0 * s) as i32;
        // finestra accanto alla barra, dal lato dello schermo libero
        let acy = (anchor.top + anchor.bottom) / 2;
        let wy = (acy - ph / 2).clamp(p.mon.top, p.mon.bottom - ph);
        let (wx, wy, ww) = match edge {
            crate::cfg::EDGE_TOP => (p.mon.left, anchor.bottom + gap, p.mon.right - p.mon.left),
            crate::cfg::EDGE_LEFT => (anchor.right + gap, wy, p.mon.right - anchor.right - gap),
            crate::cfg::EDGE_RIGHT => (p.mon.left, wy, anchor.left - gap - p.mon.left),
            _ => (p.mon.left, anchor.top - gap - ph, p.mon.right - p.mon.left),
        };
        let mw = ww as f32 / s;
        let n = wins.len().max(1) as f32;
        let cw = ((mw - 40.0 - 2.0 * PAD - GAP * (n - 1.0)) / n).clamp(120.0, 220.0);
        let th = (cw * 0.58).round();
        let ch = 34.0 + th + 10.0;
        let bw = 2.0 * PAD + n * cw + (n - 1.0) * GAP;
        let bh = 2.0 * PAD + ch;
        let acx = ((anchor.left + anchor.right) as f32 / 2.0 - wx as f32) / s;
        let (bx, by) = match edge {
            crate::cfg::EDGE_TOP => ((acx - bw / 2.0).clamp(8.0, (mw - bw - 8.0).max(8.0)), 0.0),
            crate::cfg::EDGE_LEFT => (0.0, (((acy - wy) as f32 / s) - bh / 2.0).clamp(0.0, WIN_H - bh)),
            crate::cfg::EDGE_RIGHT => ((mw - bw).max(0.0), (((acy - wy) as f32 / s) - bh / 2.0).clamp(0.0, WIN_H - bh)),
            _ => ((acx - bw / 2.0).clamp(8.0, (mw - bw - 8.0).max(8.0)), WIN_H - bh),
        };
        p.boxr = Rc::new(bx.round(), by.round(), bw.round(), bh);
        unsafe {
            let _ = SetWindowPos(p.hwnd, HWND_TOPMOST, wx, wy, ww, ph, SWP_NOACTIVATE);
        }
        for (i, (h, title)) in wins.iter().enumerate() {
            let x = bx + PAD + i as f32 * (cw + GAP);
            let rect = Rc::new(x, by + PAD, cw, ch);
            let area = Rc::new(x + 10.0, by + PAD + 34.0, cw - 20.0, th);
            let hw = HWND(*h as *mut c_void);
            let min = unsafe { IsIconic(hw).as_bool() };
            let mut thumb = 0isize;
            let mut thumb_rc = area;
            unsafe {
                if !min {
                    if let Ok(t) = DwmRegisterThumbnail(p.hwnd, hw) {
                        thumb = t;
                        let sz = DwmQueryThumbnailSourceSize(t).unwrap_or_default();
                        if sz.cx > 0 && sz.cy > 0 {
                            let k = (area.w / sz.cx as f32).min(area.h / sz.cy as f32).min(1.0 / s);
                            let (tw, tth) = (sz.cx as f32 * k, sz.cy as f32 * k);
                            thumb_rc = Rc::new(area.x + (area.w - tw) / 2.0, area.y + (area.h - tth) / 2.0, tw, tth);
                        }
                        let props = DWM_THUMBNAIL_PROPERTIES {
                            dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_VISIBLE | DWM_TNP_OPACITY,
                            rcDestination: RECT {
                                left: (thumb_rc.x * s).round() as i32,
                                top: (thumb_rc.y * s).round() as i32,
                                right: ((thumb_rc.x + thumb_rc.w) * s).round() as i32,
                                bottom: ((thumb_rc.y + thumb_rc.h) * s).round() as i32,
                            },
                            fVisible: TRUE,
                            opacity: 255,
                            ..Default::default()
                        };
                        let _ = DwmUpdateThumbnailProperties(t, &props);
                    }
                }
            }
            p.cards.push(Card { hwnd: *h, title: title.clone(), thumb, rect, thumb_rc, min });
        }
        render(p);
        unsafe {
            let _ = ShowWindow(p.hwnd, SW_SHOWNOACTIVATE);
        }
        p.shown = true;
    });
}

pub fn hide() {
    PV.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(p) = slot.as_mut() {
                clear_thumbs(p);
                p.shown = false;
                p.key.clear();
                unsafe {
                    let _ = ShowWindow(p.hwnd, SW_HIDE);
                    let _ = KillTimer(p.hwnd, T_CLOSE);
                }
            }
        }
    });
}

pub fn open_key() -> Option<String> {
    PV.with(|cell| cell.try_borrow().ok().and_then(|s| s.as_ref().filter(|p| p.shown).map(|p| p.key.clone())))
}

/// Il mouse è sopra le anteprime.
pub fn contains_cursor() -> bool {
    PV.with(|cell| {
        let Ok(s) = cell.try_borrow() else { return true };
        let Some(p) = s.as_ref().filter(|p| p.shown) else { return false };
        let mut pt = POINT::default();
        let mut wr = RECT::default();
        unsafe {
            let _ = GetCursorPos(&mut pt);
            let _ = GetWindowRect(p.hwnd, &mut wr);
        }
        let x = (pt.x - wr.left) as f32 / p.scale;
        let y = (pt.y - wr.top) as f32 / p.scale;
        // un po' di margine verso la barra, per passarci sopra senza che si chiudano
        Rc::new(p.boxr.x - 6.0, p.boxr.y - 6.0, p.boxr.w + 12.0, p.boxr.h + 30.0).contains(x, y)
    })
}

fn clear_thumbs(p: &mut Pv) {
    for c in p.cards.drain(..) {
        if c.thumb != 0 {
            unsafe {
                let _ = DwmUnregisterThumbnail(c.thumb);
            }
        }
    }
}

fn destroy(mut p: Pv) {
    clear_thumbs(&mut p);
    drop(p.g.take());
    unsafe {
        let _ = DestroyWindow(p.hwnd);
    }
}

fn render(p: &mut Pv) {
    let Some(g) = p.g.as_ref() else { return };
    g.begin();
    let b = p.boxr;
    g.fill_rr(b, 14.0, crate::theme::panel().a(0.96));
    g.stroke_rr(b.inset(0.5, 0.5), 13.5, crate::theme::ink().a(0.08), 1.0);
    for (i, c) in p.cards.iter().enumerate() {
        let hot = p.hot.map(|h| h.0) == Some(i);
        let close_hot = p.hot == Some((i, true));
        if hot {
            g.fill_rr(c.rect, 10.0, crate::theme::ink().a(0.08));
        }
        let r = c.rect;
        if let Some((_, br, src)) = &p.icon {
            g.image_rr(br, *src, Rc::new(r.x + 10.0, r.y + 9.0, 16.0, 16.0), 0.0, 1.0);
        }
        g.text(&c.title, 12.5, 600, Rc::new(r.x + 32.0, r.y + 4.0, r.w - 32.0 - 34.0, 26.0), Al::L, crate::theme::fg());
        let xr = close_rect(c);
        if hot {
            if close_hot {
                g.fill_rr(xr, 6.0, Col(0.9, 0.25, 0.25, 1.0));
            }
            g.svg(Ic::Close, 13.0, xr, crate::theme::fg(), false);
        }
        let area = Rc::new(r.x + 10.0, r.y + 34.0, r.w - 20.0, r.h - 44.0);
        g.fill_rr(area, 8.0, crate::theme::ink().a(0.04));
        if c.min || c.thumb == 0 {
            if let Some((_, br, src)) = &p.icon {
                g.image_rr(br, *src, Rc::new(area.cx() - 20.0, area.y + area.h / 2.0 - 28.0, 40.0, 40.0), 0.0, 0.9);
            }
            g.text("Ridotta a icona", 11.5, 500, Rc::new(area.x, area.y + area.h / 2.0 + 16.0, area.w, 18.0), Al::C, crate::theme::fg().a(0.55));
        } else {
            let _ = c.thumb_rc;
        }
    }
    let _ = g.end_snap(false);
    unsafe {
        let s = p.scale;
        let rad = (28.0 * s) as i32;
        let rgn = CreateRoundRectRgn((b.x * s) as i32, (b.y * s) as i32, ((b.x + b.w) * s) as i32 + 1, ((b.y + b.h) * s) as i32 + 1, rad, rad);
        SetWindowRgn(p.hwnd, rgn, false);
    }
}

fn close_rect(c: &Card) -> Rc {
    Rc::new(c.rect.x + c.rect.w - 32.0, c.rect.y + 6.0, 24.0, 22.0)
}

fn hit(p: &Pv, x: f32, y: f32) -> Option<(usize, bool)> {
    p.cards.iter().position(|c| c.rect.contains(x, y)).map(|i| (i, close_rect(&p.cards[i]).contains(x, y)))
}

fn activate(h: isize) {
    unsafe {
        let hw = HWND(h as *mut c_void);
        if IsIconic(hw).as_bool() {
            let _ = ShowWindow(hw, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hw);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
        _ => {}
    }
    let pt = |p: &Pv| ((lp.0 & 0xFFFF) as u16 as i16 as f32 / p.scale, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / p.scale);
    let mut after: Option<(isize, bool)> = None;
    let handled = PV.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return false };
        let Some(p) = slot.as_mut() else { return false };
        match msg {
            WM_MOUSEMOVE => {
                if !p.tracking {
                    p.tracking = true;
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                    let _ = TrackMouseEvent(&mut t);
                }
                let _ = KillTimer(hwnd, T_CLOSE);
                let (x, y) = pt(p);
                let h = hit(p, x, y);
                if h != p.hot {
                    p.hot = h;
                    render(p);
                }
                true
            }
            0x02A3 => {
                // WM_MOUSELEAVE: si chiude se il mouse non torna sulla barra
                p.tracking = false;
                p.hot = None;
                render(p);
                SetTimer(hwnd, T_CLOSE, 300, None);
                true
            }
            WM_TIMER if wp.0 == T_CLOSE => {
                let mut c = POINT::default();
                let _ = GetCursorPos(&mut c);
                let under = WindowFromPoint(c);
                let mut cls = [0u16; 64];
                let n = GetClassNameW(under, &mut cls);
                let on_dock = String::from_utf16_lossy(&cls[..n.max(0) as usize]) == "ClaylandUIDock";
                if !on_dock && under != hwnd {
                    let _ = KillTimer(hwnd, T_CLOSE);
                    after = Some((0, false));
                }
                true
            }
            WM_LBUTTONUP | WM_MBUTTONUP => {
                let (x, y) = pt(p);
                if let Some((i, close)) = hit(p, x, y) {
                    let h = p.cards[i].hwnd;
                    after = Some((h, close || msg == WM_MBUTTONUP));
                }
                true
            }
            _ => false,
        }
    });
    match after {
        Some((0, _)) => hide(),
        Some((h, true)) => {
            let _ = PostMessageW(HWND(h as *mut c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
            hide();
        }
        Some((h, false)) => {
            hide();
            activate(h);
        }
        None => {}
    }
    if handled {
        LRESULT(0)
    } else {
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}
