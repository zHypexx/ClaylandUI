//! Disegno su schermo: un velo trasparente sopra il monitor dove si scrive col mouse o la penna.
//! I tratti finiti diventano geometrie Direct2D (una per tratto): ridisegnarli costa pochissimo.
//! Esc o X chiude e libera tutto; Ctrl+Z annulla l'ultimo tratto.

use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::*;
use crate::svg::Ic;

const COLORS: [Col; 6] = [
    Col(1.0, 1.0, 1.0, 1.0),
    Col(1.0, 0.27, 0.23, 1.0),
    Col(1.0, 0.84, 0.04, 1.0),
    Col(0.19, 0.82, 0.35, 1.0),
    Col(0.04, 0.52, 1.0, 1.0),
    Col(0.75, 0.35, 0.95, 1.0),
];
const SIZES: [f32; 3] = [3.0, 6.0, 12.0];
const BAR_H: f32 = 48.0;
const FG: Col = Col(0.961, 0.961, 0.969, 1.0);

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Pen,
    Marker,
    Eraser,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Btn {
    Color(usize),
    Size(usize),
    Tool(u8),
    Undo,
    Clear,
    Close,
}

struct Stroke {
    col: Col,
    width: f32,
    pts: Vec<(f32, f32)>,
    geo: Option<ID2D1PathGeometry1>,
}

struct Pad {
    hwnd: HWND,
    g: Option<Gfx>,
    style: Option<ID2D1StrokeStyle>,
    scale: f32,
    w: f32,
    strokes: Vec<Stroke>,
    cur: Option<Stroke>,
    color: usize,
    size: usize,
    tool: Tool,
    zones: Vec<(Rc, Btn)>,
    hot: Option<Btn>,
    mouse: (f32, f32),
    erasing: bool,
}

thread_local! {
    static PAD: RefCell<Option<Pad>> = const { RefCell::new(None) };
}

/// Apre il disegno sul monitor dove si trova il mouse (o lo chiude se è già aperto).
pub fn toggle() {
    if PAD.with(|p| p.borrow().is_some()) {
        close();
        return;
    }
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: w!("ClaylandUIDraw"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let r = mi.rcMonitor;
        let (pw, ph) = (r.right - r.left, r.bottom - r.top);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            w!("ClaylandUIDraw"),
            w!("Disegno su schermo"),
            WS_POPUP,
            r.left,
            r.top,
            pw,
            ph,
            None,
            None,
            hinst,
            None,
        ) else {
            return;
        };
        let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
        let g = Gfx::new(hwnd, pw as u32, ph as u32, scale).ok();
        let style = g.as_ref().and_then(|g| {
            let p = D2D1_STROKE_STYLE_PROPERTIES1 {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
                transformType: D2D1_STROKE_TRANSFORM_TYPE_NORMAL,
            };
            g.d2d.CreateStrokeStyle(&p, None).ok().and_then(|s| s.cast::<ID2D1StrokeStyle>().ok())
        });
        let pad = Pad {
            hwnd,
            g,
            style,
            scale,
            w: pw as f32 / scale,
            strokes: Vec::new(),
            cur: None,
            color: 1,
            size: 1,
            tool: Tool::Pen,
            zones: Vec::new(),
            hot: None,
            mouse: (-1.0, -1.0),
            erasing: false,
        };
        PAD.with(|p| *p.borrow_mut() = Some(pad));
        PAD.with(|p| {
            if let Some(p) = p.borrow_mut().as_mut() {
                render(p);
            }
        });
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn close() {
    let p = PAD.with(|p| p.borrow_mut().take());
    if let Some(mut p) = p {
        p.strokes.clear();
        drop(p.g.take());
        unsafe {
            let _ = DestroyWindow(p.hwnd);
        }
    }
}

fn pen_width(p: &Pad) -> f32 {
    SIZES[p.size] * if p.tool == Tool::Marker { 3.0 } else { 1.0 }
}

fn pen_color(p: &Pad) -> Col {
    let c = COLORS[p.color];
    if p.tool == Tool::Marker {
        c.a(0.38)
    } else {
        c
    }
}

/// Linea morbida: curve che passano per i punti medi tra un punto e l'altro.
fn build_geo(g: &Gfx, pts: &[(f32, f32)]) -> Option<ID2D1PathGeometry1> {
    unsafe {
        let geo = g.d2d.CreatePathGeometry().ok()?;
        let sink = geo.Open().ok()?;
        let p = |x: (f32, f32)| D2D_POINT_2F { x: x.0, y: x.1 };
        sink.BeginFigure(p(pts[0]), D2D1_FIGURE_BEGIN_HOLLOW);
        if pts.len() == 1 {
            sink.AddLine(p((pts[0].0 + 0.01, pts[0].1)));
        } else if pts.len() == 2 {
            sink.AddLine(p(pts[1]));
        } else {
            for i in 1..pts.len() - 1 {
                let m = ((pts[i].0 + pts[i + 1].0) / 2.0, (pts[i].1 + pts[i + 1].1) / 2.0);
                sink.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: p(pts[i]), point2: p(m) });
            }
            sink.AddLine(p(pts[pts.len() - 1]));
        }
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().ok()?;
        Some(geo)
    }
}

fn draw_stroke(g: &Gfx, style: Option<&ID2D1StrokeStyle>, s: &Stroke) {
    let tmp;
    let geo = match &s.geo {
        Some(x) => x,
        None => match build_geo(g, &s.pts) {
            Some(x) => {
                tmp = x;
                &tmp
            }
            None => return,
        },
    };
    unsafe {
        let b = g.dc.CreateSolidColorBrush(&D2D1_COLOR_F { r: s.col.0, g: s.col.1, b: s.col.2, a: s.col.3 }, None).ok();
        if let Some(b) = b {
            g.dc.DrawGeometry(geo, &b, s.width, style);
        }
    }
}

fn render(p: &mut Pad) {
    let zones = render_inner(p);
    if let Some(z) = zones {
        p.zones = z;
    }
}

fn render_inner(p: &Pad) -> Option<Vec<(Rc, Btn)>> {
    let g = p.g.as_ref()?;
    g.begin();
    // velo quasi invisibile: serve a ricevere il mouse su tutto lo schermo
    g.fill_rr(Rc::new(0.0, 0.0, p.w, 10000.0), 0.0, Col(0.0, 0.0, 0.0, 0.012));
    for s in &p.strokes {
        draw_stroke(g, p.style.as_ref(), s);
    }
    if let Some(s) = &p.cur {
        draw_stroke(g, p.style.as_ref(), s);
    }
    // bordo sottile per ricordare che si sta disegnando
    g.stroke_rr(Rc::new(1.0, 1.0, p.w - 2.0, 10000.0), 0.0, COLORS[p.color].a(0.5), 2.0);
    let zones = toolbar(p, g);
    if p.tool == Tool::Eraser && p.mouse.1 > BAR_H + 24.0 {
        g.circle(p.mouse.0, p.mouse.1, 14.0, Col(1.0, 1.0, 1.0, 0.18));
    }
    let _ = g.end_snap(false);
    Some(zones)
}

fn toolbar(p: &Pad, g: &Gfx) -> Vec<(Rc, Btn)> {
    let n_items = 6.0 + 3.0 + 3.0 + 3.0;
    let bw = 12.0 + n_items * 36.0 + 3.0 * 13.0 + 8.0;
    let bar = Rc::new((p.w - bw) / 2.0, 12.0, bw, BAR_H);
    g.fill_rr(bar, BAR_H / 2.0, Col(0.07, 0.07, 0.08, 0.96));
    g.stroke_rr(bar.inset(0.5, 0.5), BAR_H / 2.0 - 0.5, Col(1.0, 1.0, 1.0, 0.1), 1.0);
    let mut x = bar.x + 10.0;
    let y = bar.y + 6.0;
    let mut zones = Vec::new();
    let hot = p.hot;
    let cell = |x: f32, b: Btn, sel: bool, zones: &mut Vec<(Rc, Btn)>| {
        let r = Rc::new(x, y, 36.0, 36.0);
        if sel || hot == Some(b) {
            g.fill_rr(r, 18.0, Col(1.0, 1.0, 1.0, if sel { 0.16 } else { 0.09 }));
        }
        zones.push((r, b));
        r
    };
    for (i, c) in COLORS.iter().enumerate() {
        let r = cell(x, Btn::Color(i), false, &mut zones);
        if i == p.color {
            g.circle(r.cx(), r.y + 18.0, 13.0, Col(1.0, 1.0, 1.0, 0.9));
            g.circle(r.cx(), r.y + 18.0, 11.0, Col(0.07, 0.07, 0.08, 1.0));
        }
        g.circle(r.cx(), r.y + 18.0, 9.0, *c);
        x += 36.0;
    }
    let sep = |x: f32| g.fill_rr(Rc::new(x + 6.0, y + 8.0, 1.0, 20.0), 0.0, Col(1.0, 1.0, 1.0, 0.18));
    sep(x);
    x += 13.0;
    for (i, s) in SIZES.iter().enumerate() {
        let r = cell(x, Btn::Size(i), i == p.size, &mut zones);
        g.circle(r.cx(), r.y + 18.0, (s / 2.0 + 1.0).min(8.0), FG);
        x += 36.0;
    }
    sep(x);
    x += 13.0;
    for (i, ic) in [Ic::Pen, Ic::Marker, Ic::Eraser].iter().enumerate() {
        let t = [Tool::Pen, Tool::Marker, Tool::Eraser][i];
        let r = cell(x, Btn::Tool(i as u8), p.tool == t, &mut zones);
        let col = if i < 2 && p.tool == t { COLORS[p.color] } else { FG };
        g.svg(*ic, 18.0, r, col, false);
        x += 36.0;
    }
    sep(x);
    x += 13.0;
    for (b, ic) in [(Btn::Undo, Ic::Undo), (Btn::Clear, Ic::Trash), (Btn::Close, Ic::Close)] {
        let r = cell(x, b, false, &mut zones);
        let en = b == Btn::Close || !p.strokes.is_empty();
        g.svg(ic, 18.0, r, if en { FG } else { FG.a(0.35) }, false);
        x += 36.0;
    }
    zones
}

fn hit(p: &Pad, x: f32, y: f32) -> Option<Btn> {
    p.zones.iter().find(|(r, _)| r.contains(x, y)).map(|z| z.1)
}

fn erase_at(p: &mut Pad, x: f32, y: f32) -> bool {
    let before = p.strokes.len();
    p.strokes.retain(|s| !s.pts.iter().any(|q| (q.0 - x).powi(2) + (q.1 - y).powi(2) < (14.0 + s.width / 2.0).powi(2)));
    p.strokes.len() != before
}

fn press(p: &mut Pad, b: Btn) {
    match b {
        Btn::Color(i) => {
            p.color = i;
            if p.tool == Tool::Eraser {
                p.tool = Tool::Pen;
            }
        }
        Btn::Size(i) => p.size = i,
        Btn::Tool(i) => p.tool = [Tool::Pen, Tool::Marker, Tool::Eraser][i as usize],
        Btn::Undo => {
            p.strokes.pop();
        }
        Btn::Clear => p.strokes.clear(),
        Btn::Close => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pt = |s: f32| ((lp.0 & 0xFFFF) as u16 as i16 as f32 / s, ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / s);
    let mut do_close = false;
    let handled = PAD.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return false };
        let Some(p) = slot.as_mut() else { return false };
        match msg {
            WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => {
                let over_bar = hit(p, p.mouse.0, p.mouse.1).is_some();
                let c = if over_bar { IDC_HAND } else if p.tool == Tool::Eraser { IDC_ARROW } else { IDC_CROSS };
                SetCursor(LoadCursorW(None, c).unwrap_or_default());
                true
            }
            WM_LBUTTONDOWN => {
                let (x, y) = pt(p.scale);
                p.mouse = (x, y);
                if let Some(b) = hit(p, x, y) {
                    if b == Btn::Close {
                        do_close = true;
                    } else {
                        press(p, b);
                        render(p);
                    }
                    return true;
                }
                SetCapture(hwnd);
                if p.tool == Tool::Eraser {
                    p.erasing = true;
                    erase_at(p, x, y);
                } else {
                    p.cur = Some(Stroke { col: pen_color(p), width: pen_width(p), pts: vec![(x, y)], geo: None });
                }
                render(p);
                true
            }
            WM_MOUSEMOVE => {
                let (x, y) = pt(p.scale);
                p.mouse = (x, y);
                if let Some(s) = p.cur.as_mut() {
                    let l = *s.pts.last().unwrap();
                    if (l.0 - x).abs() + (l.1 - y).abs() >= 1.5 {
                        s.pts.push((x, y));
                        render(p);
                    }
                } else if p.erasing {
                    erase_at(p, x, y);
                    render(p);
                } else {
                    let h = hit(p, x, y);
                    if h != p.hot || p.tool == Tool::Eraser {
                        p.hot = h;
                        render(p);
                    }
                }
                true
            }
            WM_LBUTTONUP => {
                let _ = ReleaseCapture();
                p.erasing = false;
                if let Some(mut s) = p.cur.take() {
                    if let Some(g) = p.g.as_ref() {
                        s.geo = build_geo(g, &s.pts);
                    }
                    p.strokes.push(s);
                    render(p);
                }
                true
            }
            WM_RBUTTONUP => {
                // tasto destro: annulla l'ultimo tratto
                p.strokes.pop();
                render(p);
                true
            }
            WM_KEYDOWN => {
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                match VIRTUAL_KEY(wp.0 as u16) {
                    VK_ESCAPE => do_close = true,
                    VK_Z if ctrl => press(p, Btn::Undo),
                    VK_DELETE | VK_BACK => press(p, Btn::Clear),
                    VK_E => press(p, Btn::Tool(2)),
                    VK_P => press(p, Btn::Tool(0)),
                    VK_H => press(p, Btn::Tool(1)),
                    k if (0x31..=0x36).contains(&k.0) => press(p, Btn::Color((k.0 - 0x31) as usize)),
                    _ => return false,
                }
                if !do_close {
                    render(p);
                }
                true
            }
            _ => false,
        }
    });
    if do_close {
        close();
        return LRESULT(0);
    }
    if handled {
        return LRESULT(0);
    }
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_CLOSE => {
            close();
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
