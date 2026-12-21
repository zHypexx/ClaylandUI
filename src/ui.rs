//! Piccolo kit grafico per le finestre normali (installazione e Impostazioni): finestra scura
//! con sfondo Mica su Windows 11, controlli disegnati a mano nello stile dell'isola.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::time::Instant;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::gfx::*;
use crate::svg::Ic;

pub const FG: Col = Col(0.961, 0.961, 0.969, 1.0);
pub const MUTED: Col = Col(0.961, 0.961, 0.969, 0.6);
pub const CARD: Col = Col(1.0, 1.0, 1.0, 0.05);
pub const LINE: Col = Col(1.0, 1.0, 1.0, 0.07);

const T_ANIM: usize = 1;
const T_TICK: usize = 2;
/// prove: istantanea dopo il tempo scelto
const T_SNAP: usize = 3;

/// Contenuto di una finestra: disegna e risponde ai clic sugli id dei controlli.
pub trait Screen {
    fn size(&self) -> (f32, f32);
    fn title(&self) -> String;
    /// Misura minima, se la finestra si può ridimensionare (None: misura fissa).
    fn min_size(&self) -> Option<(f32, f32)> {
        None
    }
    fn draw(&mut self, u: &mut Ui);
    fn click(&mut self, id: u32, u: &mut Ui);
    fn wheel(&mut self, _delta: f32, _u: &mut Ui) {}
    /// Ogni mezzo secondo (lavori in corso, stato dell'isola…).
    fn tick(&mut self, _u: &mut Ui) {}
    /// Trascinamento su un controllo: fase 0 pressione, 1 movimento, 2 rilascio.
    /// true = gestito (al rilascio: niente clic).
    fn drag(&mut self, _id: u32, _phase: u8, _u: &mut Ui) -> bool {
        false
    }
    /// Un carattere scritto con la tastiera; true se usato.
    fn char(&mut self, _c: char, _u: &mut Ui) -> bool {
        false
    }
    /// Un tasto premuto (anche con Alt); true se usato, e allora non diventa un carattere.
    fn key(&mut self, _vk: u32, _u: &mut Ui) -> bool {
        false
    }
}

pub struct Ui {
    pub hwnd: HWND,
    pub g: Option<Gfx>,
    pub scale: f32,
    pub w: f32,
    pub h: f32,
    pub mouse: (f32, f32),
    pub hot: Option<u32>,
    pub down: Option<u32>,
    zones: Vec<(Rc, u32)>,
    anim: HashMap<u32, f32>,
    animating: bool,
    last: Instant,
    pub mica: bool,
    pub accent: Col,
    pub t: f32,
    /// durata dell'ultimo fotogramma, in secondi
    pub dt: f32,
    /// orologio di Windows al millisecondo, solo mentre qualcosa si muove
    hires: bool,
    snap_path: Option<String>,
    snap_now: bool,
}

thread_local! {
    static WIN: RefCell<Option<(Ui, Box<dyn Screen>)>> = const { RefCell::new(None) };
}

pub fn accent() -> Col {
    let (r, g, b) = crate::sys::accent();
    Col(r, g, b, 1.0)
}

/// Testo leggibile sopra il colore d'accento.
pub fn on_accent(c: Col) -> Col {
    let l = 0.299 * c.0 + 0.587 * c.1 + 0.114 * c.2;
    if l > 0.6 {
        Col(0.05, 0.05, 0.06, 1.0)
    } else {
        Col::WHITE
    }
}

impl Ui {
    /// Rifà tutto il disegno da capo (scheda video persa, scala dello schermo cambiata).
    fn remake(&mut self) {
        // prima si lascia il vecchio: una finestra può avere un solo strato alla volta
        self.g = None;
        self.g = Gfx::new(self.hwnd, (self.w * self.scale).round().max(1.0) as u32, (self.h * self.scale).round().max(1.0) as u32, self.scale).ok();
    }

    pub fn redraw(&mut self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn zone(&mut self, r: Rc, id: u32) {
        self.zones.push((r, id));
    }

    fn step(&mut self, id: u32, target: f32, speed: f32) -> f32 {
        let dt = if self.dt > 0.0 { self.dt.clamp(0.004, 0.05) } else { 1.0 / 60.0 };
        let v = self.anim.entry(id).or_insert(target);
        let d = target - *v;
        if d.abs() > 0.002 {
            *v += d.signum() * (speed * dt).min(d.abs());
            self.animating = true;
        } else {
            *v = target;
        }
        *v
    }

    /// Avvicinamento animato (0..1) dello stato "mouse sopra" di un controllo.
    pub fn hover(&mut self, id: u32) -> f32 {
        let on = self.hot == Some(id);
        self.step(id | 0x8000_0000, if on { 1.0 } else { 0.0 }, 8.0)
    }

    /// Avvicinamento morbido a un valore: veloce all'inizio, dolce alla fine.
    pub fn ease(&mut self, id: u32, target: f32) -> f32 {
        let dt = self.dt.clamp(0.0, 0.05);
        let v = self.anim.entry(id | 0x0800_0000).or_insert(target);
        *v += (target - *v) * (1.0 - (-dt * 18.0).exp());
        if (target - *v).abs() < 0.002 {
            *v = target;
        } else {
            self.animating = true;
        }
        *v
    }

    pub fn keep_animating(&mut self) {
        self.animating = true;
    }

    pub fn g(&self) -> &Gfx {
        self.g.as_ref().expect("gfx")
    }

    pub fn text(&self, s: &str, size: f32, weight: i32, x: f32, y: f32, w: f32, h: f32, al: Al, c: Col) {
        self.g().text(s, size, weight, Rc::new(x, y, w, h), al, c);
    }

    pub fn wrap(&self, s: &str, size: f32, weight: i32, x: f32, y: f32, w: f32, c: Col) -> f32 {
        self.g().wrap(s, size, weight, x, y, w, c, true)
    }

    pub fn wrap_h(&self, s: &str, size: f32, weight: i32, w: f32) -> f32 {
        self.g().wrap(s, size, weight, 0.0, 0.0, w, Col::WHITE, false)
    }

    pub fn measure(&self, s: &str, size: f32, weight: i32) -> f32 {
        self.g().measure(s, size, weight)
    }

    pub fn icon(&self, ic: Ic, size: f32, r: Rc, c: Col) {
        self.g().svg(ic, size, r, c, false);
    }

    pub fn card(&self, r: Rc) {
        self.g().fill_rr(r, 12.0, CARD);
        self.g().stroke_rr(r.inset(0.5, 0.5), 11.5, LINE, 1.0);
    }

    /// Interruttore 40×20, centrato verticalmente in `cy`, con il bordo destro in `right`.
    pub fn toggle(&mut self, id: u32, right: f32, cy: f32, on: bool) {
        let r = Rc::new(right - 40.0, cy - 10.0, 40.0, 20.0);
        let t = self.step(id, if on { 1.0 } else { 0.0 }, 7.0);
        let hv = self.hover(id);
        let a = self.accent;
        let off_track = Col(1.0, 1.0, 1.0, 0.0);
        let g = self.g();
        g.fill_rr(r, 10.0, mix(off_track, a, t));
        g.stroke_rr(r.inset(0.5, 0.5), 9.5, Col(1.0, 1.0, 1.0, (0.45 + 0.2 * hv) * (1.0 - t)), 1.0);
        let k = 6.0 + 1.0 * hv + 1.0 * t;
        let kx = r.x + 10.0 + t * 20.0;
        g.circle(kx, cy, k, mix(Col(1.0, 1.0, 1.0, 0.8), on_accent(a), t));
        self.zone(Rc::new(r.x - 6.0, r.y - 6.0, r.w + 12.0, r.h + 12.0), id);
    }

    pub fn button(&mut self, id: u32, r: Rc, label: &str, primary: bool, enabled: bool) {
        let hv = if enabled { self.hover(id) } else { 0.0 };
        let press = enabled && self.down == Some(id) && self.hot == Some(id);
        let a = self.accent;
        let g = self.g();
        let rr = if press { r.inset(1.0, 1.0) } else { r };
        if primary {
            let c = if enabled { mix(a, Col::WHITE, 0.12 * hv) } else { Col(1.0, 1.0, 1.0, 0.12) };
            g.fill_rr(rr, rr.h / 2.0, c);
            g.text(label, 14.0, 600, rr, Al::C, if enabled { on_accent(a) } else { MUTED });
        } else {
            g.fill_rr(rr, rr.h / 2.0, Col(1.0, 1.0, 1.0, 0.07 + 0.06 * hv));
            g.stroke_rr(rr.inset(0.5, 0.5), rr.h / 2.0 - 0.5, LINE, 1.0);
            g.text(label, 14.0, 500, rr, Al::C, if enabled { FG } else { MUTED });
        }
        if enabled {
            self.zone(r, id);
        }
    }

    /// Scelta fra più opzioni affiancate; gli id sono base, base+1, …
    pub fn segmented(&mut self, base: u32, r: Rc, opts: &[&str], sel: usize) {
        let n = opts.len().max(1) as f32;
        let sw = (r.w - 4.0) / n;
        let pos = self.step(base | 0x2000_0000, sel as f32, 9.0);
        let a = self.accent;
        {
            let g = self.g();
            g.fill_rr(r, r.h / 2.0, Col(1.0, 1.0, 1.0, 0.06));
            g.stroke_rr(r.inset(0.5, 0.5), r.h / 2.0 - 0.5, LINE, 1.0);
            let kr = Rc::new(r.x + 2.0 + pos * sw, r.y + 2.0, sw, r.h - 4.0);
            g.fill_rr(kr, kr.h / 2.0, a);
        }
        for (i, o) in opts.iter().enumerate() {
            let cell = Rc::new(r.x + 2.0 + i as f32 * sw, r.y, sw, r.h);
            let id = base + i as u32;
            let hv = self.hover(id);
            let on = (pos - i as f32).abs() < 0.5;
            let c = if on { on_accent(a) } else { Col(FG.0, FG.1, FG.2, 0.7 + 0.3 * hv) };
            self.g().text(o, 13.0, if on { 600 } else { 500 }, cell, Al::C, c);
            self.zone(cell, id);
        }
    }

    /// Scheda selezionabile con icona, titolo e descrizione (es. "Solo per me").
    pub fn choice_card(&mut self, id: u32, r: Rc, ic: Ic, title: &str, desc: &str, selected: bool) {
        let hv = self.hover(id);
        let t = self.step(id | 0x1000_0000, if selected { 1.0 } else { 0.0 }, 8.0);
        let a = self.accent;
        let g = self.g();
        g.fill_rr(r, 12.0, Col(1.0, 1.0, 1.0, 0.04 + 0.03 * hv + 0.03 * t));
        g.stroke_rr(r.inset(0.75, 0.75), 11.25, mix(Col(1.0, 1.0, 1.0, 0.09), a, t), 1.5);
        let ib = Rc::new(r.x + 16.0, r.y + 16.0, 36.0, 36.0);
        g.fill_rr(ib, 10.0, mix(Col(1.0, 1.0, 1.0, 0.08), Col(a.0, a.1, a.2, 0.22), t));
        g.svg(ic, 20.0, ib, mix(FG, a, t), false);
        let tx = r.x + 64.0;
        let tw = r.w - 64.0 - 40.0;
        g.text(title, 14.5, 600, Rc::new(tx, r.y + 14.0, tw, 20.0), Al::L, FG);
        g.wrap(desc, 12.5, 400, tx, r.y + 36.0, tw, MUTED, true);
        // pallino di selezione
        let (cx, cy) = (r.x + r.w - 24.0, r.y + 24.0);
        g.circle(cx, cy, 9.0, mix(Col(1.0, 1.0, 1.0, 0.25), a, t));
        g.circle(cx, cy, 7.5, Col(0.08, 0.08, 0.09, 1.0));
        if t > 0.01 {
            g.circle(cx, cy, 4.5 * t, a);
        }
        self.zone(r, id);
    }

    pub fn swatch(&mut self, id: u32, cx: f32, cy: f32, c: Col, selected: bool, label: Option<&str>) {
        let hv = self.hover(id);
        let t = self.step(id | 0x1000_0000, if selected { 1.0 } else { 0.0 }, 8.0);
        let g = self.g();
        let r = 13.0 + 1.5 * hv;
        if t > 0.01 {
            g.circle(cx, cy, r + 4.0, Col(1.0, 1.0, 1.0, 0.9 * t));
            g.circle(cx, cy, r + 2.0, Col(0.08, 0.08, 0.09, 1.0));
        }
        g.circle(cx, cy, r, c);
        if let Some(l) = label {
            g.text(l, 10.0, 700, Rc::new(cx - r, cy - r, 2.0 * r, 2.0 * r), Al::C, on_accent(c));
        } else if t > 0.5 {
            g.svg(Ic::Check, 14.0, Rc::new(cx - 8.0, cy - 8.0, 16.0, 16.0), on_accent(c), false);
        }
        self.zone(Rc::new(cx - 17.0, cy - 17.0, 34.0, 34.0), id);
    }

    /// Icona bianca su un quadratino colorato: distingue le pagine a colpo d'occhio.
    pub fn badge(&self, ic: Ic, r: Rc, c: Col) {
        let g = self.g();
        g.grad_rr(r, r.w * 0.28, mix(c, Col::WHITE, 0.18), mix(c, Col(0.0, 0.0, 0.0, 1.0), 0.12));
        g.svg(ic, r.w * 0.6, r, Col::WHITE, false);
    }

    /// Voce di menu laterale (l'evidenza della pagina scelta la disegna chi chiama: scorre).
    pub fn nav(&mut self, id: u32, r: Rc, ic: Ic, label: &str, selected: bool, c: Col) {
        let hv = self.hover(id);
        if hv > 0.01 && !selected {
            self.g().fill_rr(r, 9.0, Col(1.0, 1.0, 1.0, 0.05 * hv));
        }
        self.badge(ic, Rc::new(r.x + 9.0, r.y + (r.h - 24.0) / 2.0, 24.0, 24.0), c);
        self.g().text(label, 13.5, if selected { 600 } else { 400 }, Rc::new(r.x + 43.0, r.y, r.w - 46.0, r.h), Al::L, FG);
        self.zone(r, id);
    }

    /// L'isola in miniatura (ora, equalizzatore animato, icone): logo delle finestre.
    pub fn island_logo(&mut self, cx: f32, y: f32, scale: f32) {
        let t = self.t;
        let a = self.accent;
        let g = self.g();
        let w = 190.0 * scale;
        let h = 40.0 * scale;
        let r = Rc::new(cx - w / 2.0, y, w, h);
        g.fill_rr(Rc::new(r.x - 3.0, r.y + 6.0, r.w + 6.0, r.h), h / 2.0, Col(0.0, 0.0, 0.0, 0.25));
        g.fill_rr(r, h / 2.0, Col(0.0, 0.0, 0.0, 1.0));
        g.stroke_rr(r.inset(0.5, 0.5), h / 2.0 - 0.5, Col(1.0, 1.0, 1.0, 0.08), 1.0);
        let s = scale;
        let art = Rc::new(r.x + 9.0 * s, r.y + 8.0 * s, 24.0 * s, 24.0 * s);
        g.fill_rr(art, 7.0 * s, Col(a.0, a.1, a.2, 0.9));
        g.svg(Ic::Music, 14.0 * s, art, on_accent(a), false);
        g.text("12:30", 15.0 * s, 600, Rc::new(r.x + 40.0 * s, r.y, 46.0 * s, h), Al::C, FG);
        for i in 0..4 {
            let ph = [0.0, 0.3, 0.6, 0.15][i];
            let k = 0.35 + 0.65 * (0.5 + 0.5 * ((t / 0.9 + ph) * std::f32::consts::TAU).cos());
            let bh = 14.0 * s * k;
            g.fill_rr(Rc::new(r.x + (92.0 + i as f32 * 5.0) * s, r.y + h / 2.0 + 7.0 * s - bh, 3.0 * s, bh), 1.5, a);
        }
        g.fill_rr(Rc::new(r.x + 120.0 * s, r.y + h / 2.0 - 7.0 * s, 1.0, 14.0 * s), 0.0, Col(1.0, 1.0, 1.0, 0.25));
        g.svg(Ic::Wifi, 15.0 * s, Rc::new(r.x + 128.0 * s, r.y, 16.0 * s, h), FG.a(0.9), false);
        g.svg(Ic::Bluetooth, 14.0 * s, Rc::new(r.x + 148.0 * s, r.y, 15.0 * s, h), a, false);
        g.text("IT", 11.0 * s, 700, Rc::new(r.x + 166.0 * s, r.y, 18.0 * s, h), Al::L, FG.a(0.85));
        self.animating = true;
    }
}

pub fn mix(a: Col, b: Col, t: f32) -> Col {
    let t = t.clamp(0.0, 1.0);
    Col(a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t, a.3 + (b.3 - a.3) * t)
}

fn render(u: &mut Ui, s: &mut Box<dyn Screen>) {
    if u.g.is_none() {
        return;
    }
    u.zones.clear();
    u.animating = false;
    let dt = u.last.elapsed().as_secs_f32().min(0.1);
    u.last = Instant::now();
    u.t += dt;
    u.dt = dt;
    u.accent = accent();
    u.g().begin();
    let bg = if u.mica { Col(0.05, 0.05, 0.06, 0.55) } else { Col(0.075, 0.075, 0.085, 1.0) };
    u.g().fill_rr(Rc::new(-2.0, -2.0, u.w + 4.0, u.h + 4.0), 0.0, bg);
    s.draw(u);
    let snap = u.snap_now && u.snap_path.is_some();
    match u.g().end_snap(snap) {
        Ok(Some((w, h, px))) => {
            if let Some(p) = u.snap_path.take() {
                let mut b = Vec::with_capacity(px.len() + 8);
                b.extend_from_slice(&w.to_le_bytes());
                b.extend_from_slice(&h.to_le_bytes());
                b.extend_from_slice(&px);
                let _ = std::fs::write(p, b);
                unsafe {
                    let _ = PostMessageW(u.hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
        }
        Ok(None) => {}
        Err(_) => u.remake(),
    }
    unsafe {
        // con l'orologio normale (15,6 ms) i fotogrammi arrivano irregolari e lo scorrimento scatta:
        // mentre qualcosa si muove si chiede il millisecondo e si va al ritmo dello schermo (DwmFlush)
        if u.animating != u.hires {
            u.hires = u.animating;
            if u.hires {
                let _ = windows::Win32::Media::timeBeginPeriod(1);
            } else {
                let _ = windows::Win32::Media::timeEndPeriod(1);
            }
        }
        if u.animating {
            SetTimer(u.hwnd, T_ANIM, 4, None);
        } else {
            let _ = KillTimer(u.hwnd, T_ANIM);
        }
    }
}

/// Apre la finestra e ne gestisce i messaggi finché non viene chiusa.
pub fn run(class: PCWSTR, screen: Box<dyn Screen>) {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let icon = LoadIconW(hinst, PCWSTR(1 as *const u16)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hIcon: icon,
            hIconSm: icon,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let (w, h) = screen.size();
        let title = HSTRING::from(screen.title());
        let mut style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        if screen.min_size().is_some() {
            style |= WS_THICKFRAME | WS_MAXIMIZEBOX;
        }
        let Ok(hwnd) = CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP, class, &title, style, CW_USEDEFAULT, CW_USEDEFAULT, 400, 300, None, None, hinst, None) else {
            return;
        };
        let dpi = GetDpiForWindow(hwnd).max(96);
        let scale = dpi as f32 / 96.0;
        let mut rc = RECT { left: 0, top: 0, right: (w * scale).round() as i32, bottom: (h * scale).round() as i32 };
        let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WS_EX_NOREDIRECTIONBITMAP, dpi);
        let (ow, oh) = (rc.right - rc.left, rc.bottom - rc.top);
        let mut wa = RECT::default();
        let _ = SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut wa as *mut RECT as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        // su schermi piccoli si apre grande quanto ci sta
        let (ow, oh) = if screen.min_size().is_some() { (ow.min(wa.right - wa.left), oh.min(wa.bottom - wa.top)) } else { (ow, oh) };
        let x = wa.left + ((wa.right - wa.left) - ow) / 2;
        let y = wa.top + ((wa.bottom - wa.top) - oh) / 2;
        let _ = SetWindowPos(hwnd, None, x, y.max(wa.top), ow, oh, SWP_NOZORDER | SWP_NOACTIVATE);

        // barra del titolo scura e, su Windows 11, sfondo Mica
        let dark: u32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const u32 as *const c_void, 4);
        let backdrop: u32 = 2; // DWMSBT_MAINWINDOW
        let mica = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const u32 as *const c_void, 4).is_ok();
        if mica {
            let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
            let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
        }
        let mut cr = RECT::default();
        let _ = GetClientRect(hwnd, &mut cr);
        let g = Gfx::new(hwnd, cr.right.max(1) as u32, cr.bottom.max(1) as u32, scale).ok();
        let ui = Ui {
            hwnd,
            g,
            scale,
            w: cr.right as f32 / scale,
            h: cr.bottom as f32 / scale,
            mouse: (-1.0, -1.0),
            hot: None,
            down: None,
            zones: Vec::new(),
            anim: HashMap::new(),
            animating: false,
            last: Instant::now(),
            mica,
            accent: accent(),
            t: 0.0,
            dt: 0.0,
            hires: false,
            snap_path: std::env::var("DI_UI_SNAP").ok(),
            snap_now: false,
        };
        WIN.with(|c| *c.borrow_mut() = Some((ui, screen)));
        SetTimer(hwnd, T_TICK, 500, None);
        if std::env::var("DI_UI_SNAP").is_ok() {
            // prove: fuori dallo schermo, senza rubare il primo piano
            let _ = SetWindowPos(hwnd, None, -30000, -30000, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetTimer(hwnd, T_SNAP, std::env::var("DI_SNAP_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(400), None);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        WIN.with(|c| *c.borrow_mut() = None);
    }
}

/// Esegue `f` con la finestra aperta (se libera).
fn with<R>(f: impl FnOnce(&mut Ui, &mut Box<dyn Screen>) -> R) -> Option<R> {
    WIN.with(|c| {
        let mut b = c.try_borrow_mut().ok()?;
        let (u, s) = b.as_mut()?;
        Some(f(u, s))
    })
}

fn pt(lp: LPARAM, scale: f32) -> (f32, f32) {
    let x = (lp.0 & 0xFFFF) as u16 as i16 as f32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
    (x / scale, y / scale)
}

fn hit(u: &Ui) -> Option<u32> {
    u.zones.iter().rev().find(|(r, _)| r.contains(u.mouse.0, u.mouse.1)).map(|(_, id)| *id)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let _ = EndPaint(hwnd, &ps);
            with(|u, s| render(u, s));
            LRESULT(0)
        }
        WM_TIMER => {
            if wp.0 == T_SNAP {
                with(|u, s| {
                    u.snap_now = true;
                    render(u, s);
                });
            } else if wp.0 == T_ANIM {
                crate::gfx::pace();
                with(|u, s| render(u, s));
            } else if wp.0 == T_TICK {
                with(|u, s| {
                    s.tick(u);
                });
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            with(|u, s| {
                u.mouse = pt(lp, u.scale);
                if let Some(id) = u.down {
                    if s.drag(id, 1, u) {
                        render(u, s);
                        return;
                    }
                }
                let h = hit(u);
                let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: u.hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut t);
                if h != u.hot {
                    u.hot = h;
                    render(u, s);
                }
                SetCursor(LoadCursorW(None, if h.is_some() { IDC_HAND } else { IDC_ARROW }).unwrap_or_default());
            });
            LRESULT(0)
        }
        0x02A3 => {
            // WM_MOUSELEAVE
            with(|u, s| {
                u.hot = None;
                u.mouse = (-1.0, -1.0);
                render(u, s);
            });
            LRESULT(0)
        }
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u32 == HTCLIENT => LRESULT(1),
        WM_LBUTTONDOWN => {
            SetCapture(hwnd);
            with(|u, s| {
                u.mouse = pt(lp, u.scale);
                u.down = hit(u);
                if let Some(id) = u.down {
                    s.drag(id, 0, u);
                }
                render(u, s);
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let _ = ReleaseCapture();
            // il clic va eseguito fuori dal prestito: può aprire finestre di dialogo
            let clicked = with(|u, s| {
                u.mouse = pt(lp, u.scale);
                let h = hit(u);
                let d = u.down.take();
                if let Some(id) = d {
                    if s.drag(id, 2, u) {
                        return None;
                    }
                }
                if h.is_some() && h == d {
                    h
                } else {
                    None
                }
            })
            .flatten();
            if let Some(id) = clicked {
                with(|u, s| {
                    s.click(id, u);
                });
            }
            with(|u, s| render(u, s));
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let d = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
            with(|u, s| {
                s.wheel(d, u);
                u.hot = hit(u);
                render(u, s);
            });
            LRESULT(0)
        }
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            let used = with(|u, s| {
                let used = s.key(wp.0 as u32, u);
                if used {
                    render(u, s);
                }
                used
            })
            .unwrap_or(false);
            if used {
                // niente carattere né menu dopo un tasto già usato
                let mut m = MSG::default();
                let _ = PeekMessageW(&mut m, hwnd, WM_CHAR, WM_SYSCHAR, PM_REMOVE);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_CHAR => {
            let c = char::from_u32(wp.0 as u32).unwrap_or('\0');
            let used = with(|u, s| {
                let used = s.char(c, u);
                if used {
                    render(u, s);
                }
                used
            })
            .unwrap_or(false);
            if !used && c == '\u{1b}' {
                let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            // colore d'accento di Windows cambiato
            with(|u, s| render(u, s));
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_SIZE if wp.0 as u32 != SIZE_MINIMIZED => {
            let (w, h) = ((lp.0 & 0xFFFF) as u32, ((lp.0 >> 16) & 0xFFFF) as u32);
            with(|u, s| {
                u.w = w as f32 / u.scale;
                u.h = h as f32 / u.scale;
                if u.g.as_mut().is_some_and(|g| g.resize(w, h).is_err()) {
                    u.remake();
                }
                render(u, s);
            });
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            if let Some((w, h, k)) = with(|u, s| s.min_size().map(|m| (m.0, m.1, u.scale))).flatten() {
                let mut rc = RECT { left: 0, top: 0, right: (w * k) as i32, bottom: (h * k) as i32 };
                let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
                let _ = AdjustWindowRectExForDpi(&mut rc, style, false, WS_EX_NOREDIRECTIONBITMAP, (k * 96.0) as u32);
                let mm = &mut *(lp.0 as *mut MINMAXINFO);
                mm.ptMinTrackSize = POINT { x: rc.right - rc.left, y: rc.bottom - rc.top };
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_DPICHANGED => {
            // spostata su un monitor con un'altra scala
            with(|u, _| {
                u.scale = ((wp.0 & 0xFFFF) as f32 / 96.0).max(1.0);
                u.remake();
            });
            let r = *(lp.0 as *const RECT);
            let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => {
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}
