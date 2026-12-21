//! Stato dell'isola, animazioni, disegno e interazione.
//! Lo stile nasce dal widget per Seelen UI (index.css).

use crate::theme::{bg, card, fg, ink, muted};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anim::{ease, Fade, Glide, Spring};
use crate::audio::{Audio, Device};
use crate::bt::{Bt, Dev};
use crate::gfx::*;
use crate::media::{MediaState, ART_PX};
use crate::net::NetState;
use crate::svg::Ic;
use crate::sys::{self, Clock};
use crate::{job, Ev, Job, WM_APP_FRAME};

pub const WIN_W: f32 = 540.0;
pub const WIN_H: f32 = 720.0;
/// altezza massima dell'isola aperta: oltre si scorre
const MAX_H: f32 = WIN_H - TOP - 8.0;
const TOP: f32 = 8.0;

const WM_MOUSELEAVE: u32 = 0x02A3;
const T_CLOCK: usize = 1;
const T_POLL: usize = 2;
const T_REVEAL: usize = 3;
const T_LEAVE: usize = 4;
const T_OSD: usize = 5;
const T_PROGRESS: usize = 6;
const T_NET: usize = 7;
const T_LANG: usize = 8;
const T_BUSY: usize = 9;
const T_TIMER: usize = 10;
const T_HOLD: usize = 11;
const T_COPIED: usize = 12;
const T_TR: usize = 13;
const T_WIFI: usize = 14;
const T_WIFICHK: usize = 15;
const T_CARET: usize = 16;
const T_SOUNDERR: usize = 17;
/// rilettura dei Bluetooth associati dopo un collegamento/scollegamento
const T_BTREF: usize = 18;
/// secondo passaggio del vetro (luminosità da rileggere)
const T_GLASS: usize = 19;
/// nome del controllo sotto il mouse (compare dopo un attimo, sparisce poco dopo)
const T_TIP: usize = 20;
const T_BENCH: usize = 98;
/// durata dello scorrimento del pannello per ogni scatto della rotellina
const SCROLL_DUR: f32 = 0.2;
thread_local!(static BENCH_END: std::cell::Cell<f32> = const { std::cell::Cell::new(0.0) });
const W_BTQ: f32 = 400.0;
const T_SELFTEST: usize = 99;
/// solo per le prove: apre e chiude l'isola di continuo
const T_CYCLE: usize = 96;
/// contatori per le prove di fluidità (fotogrammi, microsecondi, riposizionamenti della finestra)
pub static PERF: [std::sync::atomic::AtomicU64; 10] = [const { std::sync::atomic::AtomicU64::new(0) }; 10];
thread_local!(static LAST_FRAME_T: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) });
pub fn perf_max(i: usize, v: u64) {
    PERF[i].fetch_max(v, std::sync::atomic::Ordering::Relaxed);
}
pub fn perf_add(i: usize, v: u64) {
    PERF[i].fetch_add(v, std::sync::atomic::Ordering::Relaxed);
}

// Colori del widget Seelen (--di-bg, --di-text, --di-muted, --di-card)
const GREEN: Col = Col(0.29, 0.87, 0.5, 1.0);
const RED: Col = Col(0.97, 0.44, 0.44, 1.0);

const H_COMPACT: f32 = 36.0;
/// larghezza dell'isola a riposo sui bordi laterali (colonna)
const V_W: f32 = 44.0;
/// spazio in più verso l'interno quando l'isola sta dentro la barra
const MERGE_X: f32 = 88.0;
use crate::cfg::{EDGE_BOTTOM, EDGE_LEFT, EDGE_RIGHT, EDGE_TOP};
fn iedge() -> u8 {
    crate::cfg::get().island_edge
}
/// isola su un bordo laterale
fn iside() -> bool {
    crate::cfg::edge_vertical(iedge())
}
const H_QUICK: f32 = 44.0;
/// velo dietro i controlli rapidi spenti
const QBG: f32 = 0.09;
const W_EXP: f32 = 500.0;
const PAD_X: f32 = 18.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Compact,
    Quick,
    Expanded,
    Osd,
    /// volume rapido (tenendo premuto il pulsante del volume)
    Vol,
    /// vista rapida di un elemento (indice di cfg::ITEMS), con la freccia per tornare indietro
    Sub(u8),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Panel {
    None,
    Net,
    Bt,
    DevOut,
    DevIn,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Act {
    Play,
    Next,
    Prev,
    Mute,
    VolSlider,
    Open(Panel),
    PickDev(usize),
    LangNext,
    BtRadio,
    BtConnect(String, u64),
    BtDisconnect(String, u64),
    BtPair(String),
    Settings(&'static str),
    Tray(u64),
    MediaSource(usize),
    TimerStart(u32),
    TimerWatch,
    TimerToggle,
    TimerStop,
    TimerAdd,
    AppSettings,
    Draw,
    Focus(Live),
    /// torna ai controlli rapidi
    Back,
    Sub(u8),
    WifiPick(usize),
    WifiConnect,
    WifiCancel,
    WifiDisconnect,
    WifiScan,
    WifiOn,
    WifiField,
    VoiceToggle,
    VoicePick(usize),
    TrField,
    TrSwap,
    TrPick(u8),
    TrLang(u8, usize),
    TrCopy,
    TrPaste,
    TrClear,
    PickDevQ(bool, usize),
    CopyIp,
    Ping,
    Shuffle,
    Repeat,
    Seek,
    SoundPlay(usize),
    SoundStop,
    ClipSave,
    ClipToggle,
    ClipFolder,
}

/// Contesto di disegno: coordinate locali al contenuto. Con `g = None` misura soltanto.
struct Dr<'a> {
    g: Option<&'a Gfx>,
    m: Option<&'a Gfx>,
    ox: f32,
    oy: f32,
    zones: Option<&'a mut Vec<(Rc, Act)>>,
    mouse: Option<(f32, f32)>,
    pressed: bool,
}

impl<'a> Dr<'a> {
    fn measure(m: Option<&'a Gfx>) -> Dr<'a> {
        Dr { g: None, m, ox: 0.0, oy: 0.0, zones: None, mouse: None, pressed: false }
    }
    fn r(&self, x: f32, y: f32, w: f32, h: f32) -> Rc {
        Rc::new(self.ox + x, self.oy + y, w, h)
    }
    fn hot(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        match (self.mouse, &self.zones) {
            (Some((mx, my)), Some(_)) => self.r(x, y, w, h).contains(mx, my),
            _ => false,
        }
    }
    fn zone(&mut self, x: f32, y: f32, w: f32, h: f32, a: Act) {
        let r = self.r(x, y, w, h);
        if let Some(z) = self.zones.as_mut() {
            z.push((r, a));
        }
    }
    fn fill(&self, x: f32, y: f32, w: f32, h: f32, rad: f32, c: Col) {
        if let (Some(g), true) = (self.g, w > 0.0 && h > 0.0) {
            g.fill_rr(self.r(x, y, w, h), rad.min(w / 2.0).min(h / 2.0), c);
        }
    }
    fn circle(&self, cx: f32, cy: f32, rad: f32, c: Col) {
        if let Some(g) = self.g {
            g.circle(self.ox + cx, self.oy + cy, rad, c);
        }
    }
    fn text(&self, s: &str, size: f32, weight: i32, x: f32, y: f32, w: f32, h: f32, al: Al, c: Col) {
        if let Some(g) = self.g {
            g.text(s, size, weight, self.r(x, y, w, h), al, c);
        }
    }
    /// Larghezza di un testo (misurata davvero quando c'è la grafica).
    fn tw(&self, s: &str, size: f32, weight: i32) -> f32 {
        match self.m.or(self.g) {
            Some(g) => g.measure(s, size, weight).ceil(),
            None => s.chars().count() as f32 * size * 0.56,
        }
    }
    fn ic(&self, i: Ic, size: f32, x: f32, y: f32, w: f32, h: f32, c: Col) {
        if let Some(g) = self.g {
            g.svg(i, size, self.r(x, y, w, h), c, false);
        }
    }
    fn ic_flip(&self, i: Ic, size: f32, x: f32, y: f32, w: f32, h: f32, c: Col) {
        if let Some(g) = self.g {
            g.svg(i, size, self.r(x, y, w, h), c, true);
        }
    }
    fn image(&self, b: &ID2D1BitmapBrush1, x: f32, y: f32, s: f32, rad: f32) {
        self.image_src(b, ART_PX as f32, x, y, s, rad);
    }
    fn image_src(&self, b: &ID2D1BitmapBrush1, src: f32, x: f32, y: f32, s: f32, rad: f32) {
        if let Some(g) = self.g {
            g.image_rr(b, src, self.r(x, y, s, s), rad, 1.0);
        }
    }
    /// Testo a capo automatico. Restituisce l'altezza (anche solo misurando).
    fn wrap(&self, s: &str, size: f32, weight: i32, x: f32, y: f32, w: f32, c: Col, draw: bool) -> f32 {
        match (self.g, self.m) {
            (Some(g), _) => g.wrap(s, size, weight, self.ox + x, self.oy + y, w, c, draw),
            (None, Some(m)) => m.wrap(s, size, weight, 0.0, 0.0, w, c, false),
            _ => size * 1.4,
        }
    }
    fn caret_pos(&self, s: &str, size: f32, weight: i32, w: f32) -> (f32, f32) {
        match self.g.or(self.m) {
            Some(g) => g.caret(s, size, weight, w),
            None => (0.0, 0.0),
        }
    }
    /// Separatore verticale della pillola (.c-sep).
    fn sep(&self, x: f32, cy: f32) {
        self.fill(x, cy - 7.0, 1.0, 14.0, 0.0, ink().a(0.18));
    }
    /// Pulsante rotondo (.qbtn / .round): sfondo al passaggio del mouse, rimpicciolisce quando premuto.
    fn round(&mut self, i: Ic, x: f32, y: f32, s: f32, icon: f32, a: Act, enabled: bool, bg: f32) {
        let hot = enabled && self.hot(x, y, s, s);
        let alpha = if hot { (bg + 0.08).max(0.14) } else { bg };
        let k = if hot && self.pressed { 0.9 } else { 1.0 };
        if alpha > 0.0 {
            self.circle(x + s / 2.0, y + s / 2.0, s / 2.0 * k, ink().a(alpha));
        }
        self.ic(i, icon * k, x, y, s, s, if enabled { fg() } else { fg().a(0.35) });
        if enabled {
            self.zone(x, y, s, s, a);
        }
    }
    /// Pulsante dei controlli rapidi: un tondo leggero, pieno di colore quando la funzione è accesa.
    fn qbtn(&mut self, i: Ic, x: f32, y: f32, icon: f32, a: Act, on: Option<Col>) {
        let hot = self.hot(x, y, 32.0, 32.0);
        let k = if hot && self.pressed { 0.9 } else { 1.0 };
        let r = if hot { 15.0 } else { 14.0 } * k;
        let (bg, fgc) = match on {
            Some(c) => (if hot { crate::ui::mix(c, Col::WHITE, 0.14) } else { c }, crate::ui::on_accent(c)),
            None => (ink().a(if hot { QBG + 0.11 } else { QBG }), fg()),
        };
        self.circle(x + 16.0, y + 16.0, r, bg);
        self.ic(i, icon * k, x, y, 32.0, 32.0, fgc);
        self.zone(x, y, 32.0, 32.0, a);
    }
    /// Pulsante a pillola con testo (.bt-act / .net-settings). Restituisce la larghezza.
    /// Pillola larga `w`, testo centrato; `sel` la colora con l'accento.
    fn pill_w(&mut self, label: &str, x: f32, y: f32, w: f32, h: f32, size: f32, a: Option<Act>, sel: Option<Col>) {
        let hot = a.is_some() && self.hot(x, y, w, h);
        let fade = if a.is_some() { 1.0 } else { 0.6 };
        match sel {
            Some(acc) => {
                self.fill(x, y, w, h, h / 2.0, acc);
                self.text(label, size, 600, x + 8.0, y, w - 16.0, h, Al::C, crate::ui::on_accent(acc));
            }
            None => {
                self.fill(x, y, w, h, h / 2.0, ink().a(if hot { 0.18 } else { 0.1 } * fade));
                self.text(label, size, 600, x + 8.0, y, w - 16.0, h, Al::C, fg().a(fade));
            }
        }
        if let Some(a) = a {
            self.zone(x, y, w, h, a);
        }
    }

    /// Pillole tutte uguali che riempiono la riga (`cols` per riga, l'ultima riga centrata).
    /// Restituisce l'altezza occupata.
    fn pill_grid(&mut self, items: &[(String, Option<Act>, bool)], x: f32, y: f32, w: f32, cols: usize, h: f32, acc: Col) -> f32 {
        const GAP: f32 = 6.0;
        let cols = cols.max(1);
        let cw = (w - GAP * (cols as f32 - 1.0)) / cols as f32;
        let rows = items.len().div_ceil(cols);
        for (i, (l, a, sel)) in items.iter().enumerate() {
            let (r, c) = (i / cols, i % cols);
            let in_row = (items.len() - r * cols).min(cols) as f32;
            let row_w = in_row * cw + (in_row - 1.0) * GAP;
            let px = x + (w - row_w) / 2.0 + c as f32 * (cw + GAP);
            let py = y + r as f32 * (h + GAP);
            self.pill_w(l, px, py, cw, h, 12.5, a.clone(), sel.then_some(acc));
        }
        rows as f32 * (h + GAP) - GAP
    }

    fn pill(&mut self, label: &str, x: f32, y: f32, h: f32, size: f32, a: Option<Act>, measure_only: bool) -> f32 {
        let w = self.tw(label, size, 600) + if size >= 12.0 { 28.0 } else { 22.0 };
        if measure_only {
            return w;
        }
        let hot = a.is_some() && self.hot(x, y, w, h);
        let fade = if a.is_some() { 1.0 } else { 0.6 };
        self.fill(x, y, w, h, h / 2.0, ink().a(if hot { 0.18 } else { 0.1 } * fade));
        self.text(label, size, 600, x, y, w, h, Al::C, fg().a(fade));
        if let Some(a) = a {
            self.zone(x, y, w, h, a);
        }
        w
    }
}

fn vol_ic(muted: bool) -> Ic {
    if muted {
        Ic::Muted
    } else {
        Ic::Volume
    }
}

fn dev_ic(d: &Dev) -> Ic {
    match d.major {
        1 => Ic::Computer,
        2 => Ic::Phone,
        4 => Ic::Headphones,
        5 => Ic::Mouse,
        _ => Ic::Bluetooth,
    }
}

fn col3(c: (f32, f32, f32)) -> Col {
    Col(c.0, c.1, c.2, 1.0)
}

fn now_s(t0: &Instant) -> f64 {
    t0.elapsed().as_secs_f64()
}

pub struct App {
    hwnd: HWND,
    g: Option<Gfx>,
    scale: f32,
    mon: HMONITOR,
    mon_rect: RECT,
    /// identità del monitor dell'isola (vedi `sys::Mon::key`)
    mon_key: String,
    /// isola del monitor principale (icona, tasti rapidi, avvisi di sistema)
    main: bool,
    /// spenta su questo monitor dalle Impostazioni
    off: bool,
    t0: Instant,

    mode: Mode,
    panel: Panel,
    w: Spring,
    h: Spring,
    y: Spring,
    /// comparsa per le animazioni "sfuma" e "zoom": 0 nascosta, 1 visibile
    appear: Spring,
    /// analisi antivirus in corso
    scanning: bool,
    /// animazione usata l'ultima volta: se cambia nelle Impostazioni la si fa vedere subito
    last_anim: u8,
    cur_a: Fade,
    old: Option<(Mode, Panel)>,
    old_a: Fade,
    // sezione aperta dentro il pannello (rete, Bluetooth, elenco dispositivi): altezza animata
    sec: Spring,
    /// scorrimento del pannello e delle viste rapide più alte dello schermo
    scroll: Glide,
    scroll_max: f32,
    sec_panel: Panel,
    sec_a: Fade,
    cw: Cell<[f32; 6]>,
    eq_x: Cell<f32>,
    /// altezza dell'isola a riposo in colonna (bordi laterali)
    ch_v: Cell<f32>,
    /// distanza dell'isola dal bordo dello schermo (DIP): si muove quando entra o esce dalla barra
    lift: Spring,
    /// centro dell'isola lungo il bordo, nella finestra (DIP)
    anchor: f32,
    /// barra unita: inizio e spessore della barra dal bordo (DIP dell'isola), e se si vede
    bar_depth: Option<(f32, f32)>,
    /// misure della finestra in pixel (per rifare il disegno se cambiano)
    win_px: (i32, i32),
    /// ultima posizione data alla finestra (x, y, larghezza, altezza): si rimette solo se cambia
    win_pos: (i32, i32, i32, i32),
    place_scale: f32,
    place_key: (u32, Option<(u32, u32)>),
    /// con isola e barra unite, il pannello si sta richiudendo verso la barra: finché non arriva
    /// ha il suo sfondo e la barra non si allarga
    back_from_pop: bool,
    accent_c: Col,
    last_t: f64,
    animating: bool,
    frame_pending: bool,
    window_shown: bool,

    hovered: bool,
    mouse: (f32, f32),
    hover_zone: Option<usize>,
    /// etichetta col nome del controllo rapido: accesa? e dove è stata disegnata
    tip_on: bool,
    tip_rc: Option<Rc>,
    pressed: Option<Act>,
    dragging: Option<Rc>,
    zones: Vec<(Rc, Act)>,
    covered: bool,
    /// a schermo intero c'è un gioco: l'isola non compare da sola
    game: bool,
    revealed: bool,
    /// decimi di secondo col mouse fermo sul bordo (a schermo intero si apre solo se ci resti)
    edge_n: u8,

    media: MediaState,
    art: Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    art_ptr: usize,
    audio: Option<Audio>,
    vol: f32,
    muted: bool,
    out_dev: Device,
    in_dev: Device,
    dev_list: Vec<Device>,
    net: NetState,
    net_ready: bool,
    bt: Bt,
    bt_list: Vec<Dev>,
    bt_known: HashMap<String, bool>,
    bt_quiet_until: f64,
    bt_busy: Option<String>,
    /// avvisi passivi di collegamento Bluetooth (eventi HCI) e riletture ancora da fare
    bt_hci: Option<crate::bt::Hci>,
    bt_ref_n: u8,
    /// forme e parametri del vetro dell'ultimo disegno; il disegno era sopra il vetro?
    gl: Option<(Vec<crate::glass::Shape>, crate::glass::Params)>,
    gl_used: bool,
    radio: Option<bool>,
    layouts: Vec<HKL>,
    layout: HKL,
    lang: String,
    battery: Option<(u8, bool)>,
    osd: (Ic, String, Option<f32>),
    tray: Vec<crate::tray::Icon>,
    tray_bmp: HashMap<u64, (u64, Option<(ID2D1Bitmap1, ID2D1BitmapBrush1)>)>,
    tray_hold: f64,
    weather: Option<crate::weather::Weather>,
    sysmon: crate::sysmon::SysMon,
    timer: Tmr,
    timer_last: String,
    poll_n: u32,
    primary_pref: Option<Live>,
    src_art: HashMap<usize, (ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    copied_at: f64,
    /// None = misura in corso, Some(None) = nessuna risposta, Some(Some(ms))
    ping: Option<Option<u32>>,
    ping_busy: bool,
    /// cambia voce: (attivo su un microfono, regolazioni, voci salvate)
    voice: (bool, crate::voice::Set),
    vsaved: Vec<(String, crate::voice::Set)>,
    /// suoni della soundboard
    sounds: Vec<crate::soundboard::Sound>,
    /// clip: impostazioni (lette quando cambiano) e tasto già segnalato come occupato
    clip: crate::clip::Opts,
    clip_key_warned: (u32, u32),
    /// reti Wi-Fi: elenco, scheda presente, rete con la password aperta, password, messaggio,
    /// tentativo in corso (rete, profilo creato da noi)
    wifi: Vec<crate::net::Wifi>,
    has_wifi: bool,
    /// la posizione di Windows è spenta: l'elenco delle reti non è disponibile
    wifi_err: Option<crate::net::WifiErr>,
    wifi_open: Option<String>,
    wifi_pass: String,
    wifi_msg: String,
    wifi_try: Option<(crate::net::Wifi, bool)>,
    /// dispositivi audio per la vista rapida (uscita, entrata)
    devs_q: (Vec<Device>, Vec<Device>),
    tr: Tr,
    /// campo di testo con la tastiera
    focus: Option<Field>,
    bub_a: Fade,
    tray_pid: u32,
    clock: Clock,
    eq: Eq,
    selftest: Option<String>,
    snap: Option<(u32, u32, Vec<u8>)>,
    snap_req: bool,
    /// prove: tempi dei fotogrammi (ora, ms di disegno, scorrimento)
    bench: Vec<(f64, f32, f32)>,
}

impl App {
    pub fn new(hwnd: HWND, mon_key: String, main: bool, share: Option<&App>) -> App {
        let (mon, mon_rect) = if main { sys::primary_monitor() } else { sys::monitor_by_key(&mon_key).unwrap_or_else(sys::primary_monitor) };
        let audio = if main { Audio::new() } else { Audio::new_quiet() };
        let (vol, muted) = audio.as_ref().map(|a| a.get()).unwrap_or((0.0, false));
        let out_dev = audio.as_ref().map(|a| a.default_device(false)).unwrap_or_default();
        let in_dev = audio.as_ref().map(|a| a.default_device(true)).unwrap_or_default();
        let layouts = sys::layouts();
        let layout = sys::current_layout();
        let lang = sys::layout_label(layout, &layouts);
        let mut app = App {
            hwnd,
            g: None,
            scale: 1.0,
            mon,
            mon_rect,
            mon_key,
            main,
            off: false,
            t0: Instant::now(),
            mode: Mode::Compact,
            panel: Panel::None,
            w: Spring::new(200.0, 260.0, 0.16),
            h: Spring::new(H_COMPACT, 260.0, 0.16),
            y: Spring::new(-60.0, 220.0, 0.0),
            appear: Spring::new(1.0, 200.0, 0.0),
            scanning: false,
            last_anim: crate::cfg::get().island_anim,
            cur_a: Fade::new(1.0, 1.0 / 0.2),
            old: None,
            old_a: Fade::new(0.0, 1.0 / 0.1),
            sec: Spring::new(0.0, 260.0, 0.16),
            scroll: Glide::new(0.0, SCROLL_DUR),
            scroll_max: 0.0,
            sec_panel: Panel::None,
            sec_a: Fade::new(1.0, 1.0 / 0.22),
            cw: Cell::new([200.0, 320.0, 220.0, W_EXP, 0.0, W_BTQ]),
            eq_x: Cell::new(0.0),
            ch_v: Cell::new(160.0),
            lift: Spring::new(TOP, 260.0, 0.12),
            anchor: WIN_W / 2.0,
            bar_depth: None,
            win_px: (0, 0),
            win_pos: (0, 0, 0, 0),
            place_scale: 1.0,
            place_key: (0, None),
            back_from_pop: false,
            accent_c: col3(sys::accent()),
            last_t: 0.0,
            animating: false,
            frame_pending: false,
            window_shown: false,
            hovered: false,
            mouse: (-1.0, -1.0),
            hover_zone: None,
            tip_on: false,
            tip_rc: None,
            pressed: None,
            dragging: None,
            zones: Vec::new(),
            covered: false,
            game: false,
            revealed: false,
            edge_n: 0,
            media: MediaState::default(),
            art: None,
            art_ptr: 0,
            audio,
            vol,
            muted,
            out_dev,
            in_dev,
            dev_list: Vec::new(),
            net: crate::net::query(),
            net_ready: true,
            bt: share.map(|a| a.bt.share()).unwrap_or_else(Bt::new),
            bt_list: Vec::new(),
            bt_known: HashMap::new(),
            bt_quiet_until: 4.0,
            bt_busy: None,
            bt_hci: None,
            bt_ref_n: 0,
            gl: None,
            gl_used: false,
            radio: None,
            layouts,
            layout,
            lang,
            battery: sys::battery(),
            osd: (Ic::Volume, String::new(), None),
            tray: Vec::new(),
            tray_bmp: HashMap::new(),
            tray_hold: 0.0,
            weather: None,
            sysmon: Default::default(),
            timer: Tmr::Off,
            timer_last: String::new(),
            poll_n: 0,
            primary_pref: None,
            src_art: HashMap::new(),
            copied_at: -10.0,
            ping: None,
            ping_busy: false,
            voice: (crate::voice::installed_any(), crate::voice::get()),
            vsaved: crate::voice::saved(),
            sounds: crate::soundboard::load(),
            clip: crate::clip::opts(),
            clip_key_warned: (0, 0),
            wifi: Vec::new(),
            has_wifi: false,
            wifi_err: None,
            wifi_open: None,
            wifi_pass: String::new(),
            wifi_msg: String::new(),
            wifi_try: None,
            devs_q: (Vec::new(), Vec::new()),
            tr: Tr::new(),
            focus: None,
            bub_a: Fade::new(1.0, 1.0 / 0.18),
            tray_pid: 0,
            clock: sys::clock(),
            eq: Eq::new(),
            selftest: std::env::args().skip_while(|a| a != "--selftest").nth(1),
            snap: None,
            snap_req: false,
            bench: Vec::new(),
        };
        if let Some(a) = share {
            // dati già letti dall'isola principale: si parte da quelli
            app.media = a.media.clone();
            app.art_ptr = 0;
            app.weather = a.weather.clone();
            app.bt_list = a.bt_list.clone();
            app.wifi = a.wifi.clone();
            app.tray = a.tray.clone();
            app.radio = a.radio;
            app.has_wifi = a.has_wifi;
            app.net = a.net.clone();
            app.ping = a.ping;
            app.bt_known = a.bt_known.clone();
        }
        app.reposition();
        app
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
    pub fn is_main(&self) -> bool {
        self.main
    }
    pub fn mon_key(&self) -> &str {
        &self.mon_key
    }
    pub fn hmon(&self) -> HMONITOR {
        self.mon
    }

    /// Il monitor principale è cambiato: l'isola principale prende le sue impostazioni.
    pub fn set_mon_key(&mut self, key: &str) {
        if self.mon_key != key {
            self.mon_key = key.to_string();
            self.reposition();
            self.request_frame();
        }
    }

    /// Isola spenta (o riaccesa) su questo monitor dalle Impostazioni.
    pub fn set_off(&mut self, off: bool) {
        if self.off != off {
            self.off = off;
            self.update_visibility();
            self.request_frame();
        }
    }

    /// L'isola di un monitor che non c'è più: si fermano i suoi timer e il vetro.
    pub fn shutdown(&mut self) {
        unsafe {
            for t in 1..64 {
                let _ = KillTimer(self.hwnd, t);
            }
        }
        crate::glass::untrack(self.hwnd);
        self.g = None;
    }

    pub fn start(&mut self) {
        unsafe {
            SetTimer(self.hwnd, T_CLOCK, self.clock.secs_to_next_minute * 1000 + 30, None);
            SetTimer(self.hwnd, T_POLL, 1000, None);
            if self.main {
                self.bt_hci = crate::bt::Hci::register(self.hwnd);
            }
            if self.selftest.is_some() {
                SetTimer(self.hwnd, T_SELFTEST, std::env::var("DI_WAIT").ok().and_then(|v| v.parse().ok()).unwrap_or(14000), None);
            }
        }
        if self.main {
            crate::net::watch();
            crate::weather::start();
        }
        self.weather = crate::weather::get();
        self.sysmon.sample();
        if self.selftest.is_some() {
            if std::env::var("DI_FAKE_MEDIA").is_ok() {
                self.media.present = true;
                self.media.playing = true;
                self.media.title = "Canzone di prova".into();
                self.media.artist = "Artista".into();
                self.media.sources = vec![("Spotify".into(), "Canzone di prova".into(), true, true, None), ("Brave".into(), "Video".into(), false, false, None)];
                self.media.can_shuffle = true;
                self.media.can_repeat = true;
                self.media.shuffle = true;
                self.media.dur = 200.0;
                self.media.pos = 70.0;
                self.media.at = sys::unix_now();
                if std::env::var("DI_FAKE_MEDIA").as_deref() == Ok("3") {
                    self.media.sources.push(("SoundCloud".into(), "Mix".into(), true, false, None));
                }
                self.primary_pref = Some(Live::Media);
            }
            if std::env::var("DI_FAKE_VOICE").is_ok() {
                self.voice.0 = true;
            }
            if let Ok(t) = std::env::var("DI_TIMER") {
                self.timer_act(&Act::TimerStart(t.parse().unwrap_or(300)));
            }
        }
        self.check_cover();
        self.targets();
        self.update_visibility();
        // solo per le prove: apre una modalità precisa senza usare il mouse
        if self.selftest.is_some() && std::env::var("DI_BENCH").is_ok() {
            unsafe {
                SetTimer(self.hwnd, T_BENCH, 500, None);
            }
        }
        if self.selftest.is_some() && std::env::var("DI_CYCLE").is_ok() {
            unsafe {
                SetTimer(self.hwnd, T_CYCLE, 700, None);
            }
        }
        if self.selftest.is_some() {
            if let Ok(m) = std::env::var("DI_FORCE") {
                match m.as_str() {
                    "quick" => {
                        self.set_mode(Mode::Quick);
                        // DI_TIP=x,y: come se il mouse fosse lì (px della finestra)
                        let at = std::env::var("DI_TIP").ok().and_then(|v| v.split_once(',').and_then(|(x, y)| Some((x.parse::<f32>().ok()?, y.parse::<f32>().ok()?))));
                        if let Some(at) = at {
                            self.mouse = at;
                            self.hovered = true;
                            self.tip_on = true;
                        }
                    }
                    "expanded" => self.set_mode(Mode::Expanded),
                    "net" => self.act(Act::Open(Panel::Net)),
                    "vol" => self.set_mode(Mode::Vol),
                    "btq" => self.set_mode(Mode::Sub(crate::cfg::IT_BT)),
                    "netq" => self.set_mode(Mode::Sub(crate::cfg::IT_NET)),
                    "voiceq" => self.set_mode(Mode::Sub(crate::cfg::IT_VOICE)),
                    "trq" => {
                        self.set_mode(Mode::Sub(crate::cfg::IT_TRANSLATE));
                        if let Ok(t) = std::env::var("DI_TR") {
                            self.tr.text = t;
                            self.tr_start();
                        }
                    }
                    "devq" => self.set_mode(Mode::Sub(crate::cfg::IT_DEVS)),
                    "trayq" => self.set_mode(Mode::Sub(crate::cfg::IT_TRAY)),
                    "timerq" => self.set_mode(Mode::Sub(crate::cfg::IT_TIMER)),
                    "bt" => self.act(Act::Open(Panel::Bt)),
                    "out" => self.act(Act::Open(Panel::DevOut)),
                    "osd" => self.show_osd(Ic::Volume, "Volume".into(), Some(0.63)),
                    "osdtext" => self.show_osd(Ic::Headphones, "EDIFIER M60 connesso".into(), None),
                    _ => {}
                }
            }
        }
    }

    // ---------- finestra e geometria ----------

    /// Misure della finestra (DIP): più profonda quando l'isola sta dentro la barra.
    fn win_dims(&self) -> (f32, f32) {
        let x = if crate::dock::merged() { MERGE_X } else { 0.0 };
        if iside() {
            (WIN_W + x, WIN_H)
        } else {
            (WIN_W, WIN_H + x)
        }
    }

    pub fn reposition(&mut self) {
        let changed = self.place();
        let (pw, ph) = (self.win_pos.2, self.win_pos.3);
        let scale = self.place_scale;
        let resized = self.win_px != (pw, ph);
        self.win_px = (pw, ph);
        if self.g.is_none() || resized || (scale - self.scale).abs() > 0.01 {
            self.scale = scale;
            self.eq.update_none(self.g.as_ref());
            self.eq = Eq::new();
            self.g = Gfx::new(self.hwnd, pw as u32, ph as u32, scale).ok();
            // la copertina appartiene al vecchio dispositivo grafico: va ricreata
            self.art = match (&self.media.art, &self.g) {
                (Some(a), Some(g)) => g.bitmap_from_pbgra(ART_PX, ART_PX, &a.px),
                _ => None,
            };
            self.tray_bmp.clear();
            self.sync_tray_bmps();
            self.request_frame();
        } else if changed {
            self.request_frame();
        }
    }

    /// Posizione della finestra, ancora lungo il bordo e posto nella barra. La finestra si sposta
    /// solo se serve davvero. Vero se è cambiato qualcosa.
    fn place(&mut self) -> bool {
        let (mon, rect) = if self.main { sys::primary_monitor() } else { sys::monitor_by_key(&self.mon_key).unwrap_or((self.mon, self.mon_rect)) };
        self.mon = mon;
        self.mon_rect = rect;
        let dpi = unsafe { GetDpiForWindow(self.hwnd) }.max(96);
        let scale = dpi as f32 / 96.0 * crate::cfg::island_scale();
        let (ww, wh) = self.win_dims();
        let pw = (ww * scale).round() as i32;
        let ph = (wh * scale).round() as i32;
        let e = iedge();
        let side = iside();
        // senza la nostra barra, in basso e sui lati si resta fuori dalla barra di Windows
        let area = if e != EDGE_TOP && !crate::cfg::get().dock { sys::work_area(mon).unwrap_or(rect) } else { rect };
        let slot = if crate::dock::merged() { crate::dock::slot_for(self.mon) } else { None };
        // centro lungo il bordo (pixel schermo): il posto nella barra, o il centro dello schermo
        let ac = match slot {
            Some(sl) if side => (sl.rect.top + sl.rect.bottom) / 2,
            Some(sl) => (sl.rect.left + sl.rect.right) / 2,
            None if side => (area.top + area.bottom) / 2,
            None => (area.left + area.right) / 2,
        };
        let cl = |v: i32, lo: i32, hi: i32| v.max(lo).min(hi.max(lo));
        // isola sopra la barra, allineata all'inizio o alla fine della barra: la finestra parte
        // (o finisce) dal bordo della barra e l'isola si stringe da quel lato
        let align = match slot {
            Some(_) if crate::dock::style() == 0 => crate::cfg::get().island_bar_pos,
            _ => 1,
        };
        let len = if side { ph } else { pw };
        let start = match (slot, align) {
            (Some(sl), 0) => (if side { sl.bar.top } else { sl.bar.left }) - (4.0 * scale) as i32,
            (Some(sl), 2) => (if side { sl.bar.bottom } else { sl.bar.right }) + (4.0 * scale) as i32 - len,
            _ => ac - len / 2,
        };
        let (x, y) = match e {
            EDGE_BOTTOM => (cl(start, area.left, area.right - pw), area.bottom - ph),
            EDGE_LEFT => (area.left, cl(start, area.top, area.bottom - ph)),
            EDGE_RIGHT => (area.right - pw, cl(start, area.top, area.bottom - ph)),
            _ => (cl(start, area.left, area.right - pw), area.top),
        };
        self.anchor = match align {
            0 => 0.0,
            2 => 1.0e5,
            _ => (ac - if side { y } else { x }) as f32 / scale,
        };
        // la barra: da dove comincia e quanto è spessa, misurato dal bordo dello schermo
        self.bar_depth = slot.filter(|sl| sl.visible).map(|sl| {
            let b = sl.bar;
            let (st, th) = match e {
                EDGE_BOTTOM => (area.bottom - b.bottom, b.bottom - b.top),
                EDGE_LEFT => (b.left - area.left, b.right - b.left),
                EDGE_RIGHT => (area.right - b.right, b.right - b.left),
                _ => (b.top - area.top, b.bottom - b.top),
            };
            (st as f32 / scale, th as f32 / scale)
        });
        let pos = (x, y, pw, ph);
        let moved = pos != self.win_pos;
        if moved {
            unsafe {
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, x, y, pw, ph, SWP_NOACTIVATE);
            }
            perf_add(4, 1);
            self.win_pos = pos;
        }
        self.place_scale = scale;
        let key = (self.anchor.to_bits(), self.bar_depth.map(|(a, b)| (a.to_bits(), b.to_bits())));
        let changed = moved || key != self.place_key;
        if key.1 != self.place_key.1 {
            // la barra è cambiata (comparsa, spessore): l'isola va rimessa alla distanza giusta
            // anche quando la chiamata arriva dal disegno, che non rifà gli altri obiettivi
            self.lift.target = self.lift_target();
        }
        self.place_key = key;
        changed
    }

    /// Bitmap delle icone in background: rifatte solo per le icone cambiate.
    fn sync_tray_bmps(&mut self) {
        let Some(g) = self.g.as_ref() else { return };
        let keys: std::collections::HashSet<u64> = self.tray.iter().map(|i| i.key).collect();
        self.tray_bmp.retain(|k, _| keys.contains(k));
        for ic in &self.tray {
            if self.tray_bmp.get(&ic.key).map(|(r, _)| *r) != Some(ic.rev) {
                let b = ic.px.as_ref().and_then(|p| g.bitmap_from_pbgra(p.w, p.h, &p.px));
                self.tray_bmp.insert(ic.key, (ic.rev, b));
            }
        }
    }

    fn island(&self) -> Rc {
        // distanza dal bordo: in vista (lift) più lo scorrimento quando si nasconde (y < 0)
        self.edge_rect(self.w.pos.max(20.0), self.h.pos.max(20.0), self.lift.pos + self.y.pos)
    }

    /// Rettangolo w×h a distanza `off` dal bordo dello schermo, centrato lungo il bordo sull'ancora
    /// (senza uscire dalla finestra).
    fn edge_rect(&self, w: f32, h: f32, off: f32) -> Rc {
        let (ww, wh) = self.win_dims();
        let cx = self.anchor.clamp(w / 2.0 + 4.0, (ww - w / 2.0 - 4.0).max(w / 2.0 + 4.0));
        let cy = self.anchor.clamp(h / 2.0 + 4.0, (wh - h / 2.0 - 4.0).max(h / 2.0 + 4.0));
        match iedge() {
            EDGE_BOTTOM => Rc::new(cx - w / 2.0, wh - off - h, w, h),
            EDGE_LEFT => Rc::new(off, cy - h / 2.0, w, h),
            EDGE_RIGHT => Rc::new(ww - off - w, cy - h / 2.0, w, h),
            _ => Rc::new(cx - w / 2.0, off, w, h),
        }
    }

    /// Con isola e barra unite, questa modalità sta dentro la barra (la barra le fa spazio)?
    /// Le pillole basse sì (in alto e in basso); i pannelli, e sui lati tutto tranne la colonna,
    /// si aprono fuori dalla barra senza coprirla.
    fn fits_bar(m: Mode) -> bool {
        m == Mode::Compact || (!iside() && matches!(m, Mode::Quick | Mode::Vol | Mode::Osd))
    }

    /// Il pannello è aperto fuori dalla barra: nella barra resta l'isola a riposo.
    fn pops(&self) -> bool {
        self.in_bar() && !Self::fits_bar(self.mode)
    }

    /// Dove sta l'isola a riposo dentro la barra, mentre un pannello è aperto fuori.
    fn slot_rect(&self) -> Option<Rc> {
        let (st, th) = self.bar_depth?;
        let (w, h) = if iside() { (V_W, self.ch_v.get()) } else { (self.width_of(Mode::Compact), H_COMPACT) };
        let cross = if iside() { w } else { h };
        Some(self.edge_rect(w, h, st + (th - cross) / 2.0))
    }

    /// Punto dell'isola sul lato del bordo dello schermo (centro dello zoom quando compare).
    fn edge_point(r: Rc) -> (f32, f32) {
        match iedge() {
            EDGE_BOTTOM => (r.cx(), r.y + r.h),
            EDGE_LEFT => (r.x, r.cy()),
            EDGE_RIGHT => (r.x + r.w, r.cy()),
            _ => (r.cx(), r.y),
        }
    }

    /// L'isola sta dentro la barra (unite, barra in vista).
    fn in_bar(&self) -> bool {
        self.bar_depth.is_some() && crate::dock::style() != 0
    }

    /// Dentro la barra: niente sfondo suo, il fondo (e il vetro) è quello della barra.
    fn bare(&self) -> bool {
        self.in_bar() && Self::fits_bar(self.mode) && !self.back_from_pop
    }

    /// Distanza dal bordo per la modalità attuale: in centro alla barra se ci sta, altrimenti dal
    /// bordo della barra in fuori (il pannello esce dalla barra). TOP se non sono unite.
    fn lift_target(&self) -> f32 {
        // isola sopra la barra: appoggiata appena sopra, in tutte le modalità
        if let (Some((st, th)), 0) = (self.bar_depth, crate::dock::style()) {
            return st + th + 8.0;
        }
        match self.bar_depth {
            Some((st, th)) if Self::fits_bar(self.mode) => {
                let cross = if iside() { self.w.target } else { self.h.target };
                st + ((th - cross) / 2.0).max(0.0)
            }
            // fuori dalla barra, accanto
            Some((st, th)) => st + th + 6.0,
            None => TOP,
        }
    }

    /// Pillola finché è bassa (o stretta), angoli da 28 px quando diventa il pannello (come nel widget).
    fn radius(r: Rc) -> f32 {
        (r.h.min(r.w) / 2.0).min(28.0)
    }

    fn width_of(&self, m: Mode) -> f32 {
        if m == Mode::Compact && iside() {
            return V_W;
        }
        let i = match m {
            Mode::Compact => 0,
            Mode::Quick => 1,
            Mode::Osd => 2,
            Mode::Expanded => 3,
            Mode::Vol => 4,
            Mode::Sub(_) => 5,
        };
        self.cw.get()[i]
    }

    /// La pillola si adatta al contenuto: misura le larghezze delle modalità compatte.
    fn measure_widths(&self, g: Option<&Gfx>) {
        let mut d = Dr::measure(g);
        let c = self.draw_compact(&mut d);
        let q = self.draw_quick(&mut d);
        let o = self.draw_osd(&mut d);
        let v = self.draw_volq(&mut d);
        self.cw.set([c.round(), q.round(), o.round(), W_EXP, v.round(), W_BTQ]);
        if iside() {
            let h = self.draw_compact_v(&mut d);
            self.ch_v.set(h.round());
        }
    }

    fn height_of(&self, m: Mode, p: Panel) -> f32 {
        match m {
            Mode::Compact if iside() => self.ch_v.get(),
            Mode::Compact | Mode::Osd => H_COMPACT,
            Mode::Quick | Mode::Vol => H_QUICK,
            Mode::Sub(_) | Mode::Expanded => self.natural_h(m, p).min(MAX_H),
        }
    }

    /// Altezza di tutto il contenuto, anche quella che non sta sullo schermo.
    fn natural_h(&self, m: Mode, p: Panel) -> f32 {
        let mut d = Dr::measure(self.g.as_ref());
        match m {
            Mode::Sub(it) => self.draw_sub(&mut d, it),
            Mode::Expanded => self.draw_expanded(&mut d, p),
            _ => self.height_of(m, p),
        }
    }

    fn sec_natural(&self, p: Panel, m: Option<&Gfx>) -> f32 {
        let mut d = Dr::measure(m);
        let w = W_EXP - 2.0 * PAD_X;
        match p {
            Panel::None => 0.0,
            Panel::Net => self.sec_net(&mut d, 0.0, 0.0, w),
            Panel::Bt => self.sec_bt(&mut d, 0.0, 0.0, w),
            Panel::DevOut => self.sec_devs(&mut d, 0.0, 0.0, w, false),
            Panel::DevIn => self.sec_devs(&mut d, 0.0, 0.0, w, true),
        }
    }

    fn targets(&mut self) {
        self.measure_widths(self.g.as_ref());
        self.w.target = self.width_of(self.mode);
        if matches!(self.mode, Mode::Sub(_) | Mode::Expanded) {
            let nat = self.natural_h(self.mode, self.panel);
            self.h.target = nat.min(MAX_H);
            self.scroll_max = (nat - MAX_H).max(0.0);
        } else {
            self.h.target = self.height_of(self.mode, self.panel);
            self.scroll_max = 0.0;
        }
        if self.scroll.target > self.scroll_max {
            self.scroll.target = self.scroll_max;
        }
        if self.mode == Mode::Expanded {
            self.sec.target = self.sec_natural(self.panel, self.g.as_ref());
        } else {
            self.sec = Spring::new(0.0, 260.0, 0.16);
        }
        let vis = self.visible_wanted();
        match crate::cfg::get().island_anim {
            // sfuma e zoom: resta al suo posto e cambia trasparenza (e grandezza)
            2 | 3 => {
                self.y.target = 0.0;
                self.appear.target = if vis { 1.0 } else { 0.0 };
            }
            _ => {
                let depth = if iside() { self.w.target } else { self.h.target };
                self.y.target = if vis { 0.0 } else { -(depth + self.lift_target() + 12.0) };
                self.appear.target = 1.0;
            }
        }
        self.lift.target = self.lift_target();
        let bt = if matches!(self.mode, Mode::Compact | Mode::Quick) { 1.0 } else { 0.0 };
        if self.bub_a.target != bt {
            self.bub_a.go(bt, if bt > 0.0 { 0.12 } else { 0.0 });
        }
        self.animate();
    }

    fn visible_wanted(&self) -> bool {
        if self.off {
            return false;
        }
        if self.covered && self.game {
            // nel gioco niente isola (nemmeno volume o avvisi): ruberebbe il mouse
            return false;
        }
        !self.covered || self.revealed || self.hovered || self.dragging.is_some() || self.mode == Mode::Osd
    }

    /// Mette l'isola nel punto di partenza dell'animazione scelta (fuori dallo schermo, trasparente…).
    fn prep_appear(&mut self) {
        let anim = crate::cfg::get().island_anim;
        self.last_anim = anim;
        match anim {
            2 | 3 => {
                self.y.pos = 0.0;
                self.appear.pos = 0.0;
                self.appear.tune(if anim == 3 { 260.0 } else { 160.0 }, if anim == 3 { 0.25 } else { 0.0 });
            }
            4 => {
                self.y.pos = 0.0;
                self.appear.pos = 1.0;
            }
            _ => {
                self.y.pos = -(self.h.pos + TOP + 12.0);
                self.appear.pos = 1.0;
                // rimbalzo: molla più viva che supera un po' il punto d'arrivo
                self.y.tune(if anim == 1 { 260.0 } else { 220.0 }, if anim == 1 { 0.32 } else { 0.0 });
            }
        }
        self.y.vel = 0.0;
        self.appear.vel = 0.0;
    }

    fn update_visibility(&mut self) {
        let want = self.visible_wanted();
        unsafe {
            if want && !self.window_shown {
                self.prep_appear();
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(self.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                self.window_shown = true;
            }
            if self.covered && !want {
                self.edge_n = 0;
                SetTimer(self.hwnd, T_REVEAL, 100, None);
            } else {
                let _ = KillTimer(self.hwnd, T_REVEAL);
            }
        }
        self.targets();
        if crate::cfg::get().island_anim == 4 {
            // nessuna animazione: compare e sparisce di colpo (la più leggera sopra i giochi)
            self.y.snap();
            self.appear.snap();
        }
    }

    fn set_mode(&mut self, m: Mode) {
        if m == self.mode {
            return;
        }
        let bt_sub = Mode::Sub(crate::cfg::IT_BT);
        if self.panel == Panel::Bt || (self.mode == bt_sub && m != bt_sub) {
            self.bt.set_scanning(false);
        }
        if self.focus.is_some() {
            self.blur();
        }
        self.wifi_open = None;
        match m {
            Mode::Sub(crate::cfg::IT_BT) => {
                self.bt.set_scanning(true);
                self.bt_list = self.bt.snapshot();
            }
            Mode::Sub(crate::cfg::IT_NET) => self.open_net(),
            Mode::Sub(crate::cfg::IT_VOICE) => self.refresh_voice(),
            Mode::Sub(crate::cfg::IT_DEVS) => {
                if let Some(a) = &self.audio {
                    self.devs_q = (a.devices(false), a.devices(true));
                }
            }
            Mode::Sub(crate::cfg::IT_SYS) => {
                self.sysmon.sample();
            }
            _ => {}
        }
        if m != Mode::Sub(crate::cfg::IT_NET) && !(m == Mode::Expanded && self.panel == Panel::Net) {
            unsafe {
                let _ = KillTimer(self.hwnd, T_WIFI);
            }
        }
        self.crossfade();
        self.scroll = Glide::new(0.0, SCROLL_DUR);
        self.panel = Panel::None;
        self.sec_panel = Panel::None;
        // dal pannello aperto fuori dalla barra si torna dentro: prima si richiude, poi entra
        self.back_from_pop = self.in_bar() && Self::fits_bar(m) && (!Self::fits_bar(self.mode) || self.back_from_pop);
        self.mode = m;
        self.tip_on = false;
        self.update_progress_timer();
        self.targets();
    }

    /// Apre (o richiude, se è già aperta) una sezione del pannello, come i chip del widget.
    fn open_panel(&mut self, p: Panel) {
        let p = if p == self.panel { Panel::None } else { p };
        if self.panel == Panel::Bt && p != Panel::Bt {
            self.bt.set_scanning(false);
        }
        match p {
            Panel::Bt => {
                self.bt.set_scanning(true);
                self.bt_list = self.bt.snapshot();
            }
            Panel::DevOut | Panel::DevIn => {
                self.dev_list = self.audio.as_ref().map(|a| a.devices(p == Panel::DevIn)).unwrap_or_default();
            }
            Panel::Net => self.open_net(),
            Panel::None => {}
        }
        if p != Panel::None {
            let slot = |q: Panel| match q {
                Panel::Net | Panel::Bt => 1,
                Panel::DevOut => 2,
                Panel::DevIn => 3,
                Panel::None => 0,
            };
            if slot(self.sec_panel) != slot(p) {
                self.sec = Spring::new(0.0, 260.0, 0.16);
            }
            if self.sec_panel != p {
                self.sec_a = Fade::new(0.0, 1.0 / 0.22);
                self.sec_a.go(1.0, 0.04);
            }
            self.sec_panel = p;
        }
        self.panel = p;
        self.hover_zone = None;
        self.update_progress_timer();
        self.targets();
    }

    fn crossfade(&mut self) {
        self.old = Some((self.mode, self.panel));
        self.old_a = Fade::new(1.0, 1.0 / 0.1);
        self.old_a.go(0.0, 0.0);
        self.cur_a = Fade::new(0.0, 1.0 / 0.25);
        self.cur_a.go(1.0, 0.05);
        self.hover_zone = None;
    }

    fn animate(&mut self) {
        if !self.animating {
            self.animating = true;
            self.last_t = now_s(&self.t0);
        }
        self.request_frame();
    }

    fn request_frame(&mut self) {
        if !self.frame_pending {
            self.frame_pending = true;
            unsafe {
                let _ = PostMessageW(self.hwnd, WM_APP_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn on_frame(&mut self) {
        self.frame_pending = false;
        let t = now_s(&self.t0);
        let bench_t0 = std::time::Instant::now();
        if self.animating {
            let dt = (t - self.last_t) as f32;
            // fotogrammi in ritardo durante le animazioni (scatti che si vedono)
            if dt > 0.025 && t > 2.0 {
                perf_add(8, 1);
                if PERF[8].load(std::sync::atomic::Ordering::Relaxed) <= 6 {
                    crate::trace(&format!("scatto[dt={:.0}ms ultimo_fotogramma={:.0}ms modo={:?} t={:.2}]", dt * 1000.0, (t - LAST_FRAME_T.with(|l| l.get())) * 1000.0, self.mode, t));
                }
            }
            if t > 2.0 {
                perf_max(9, (dt * 1e6) as u64);
            }
            self.last_t = t;
            // nascosta (schermo intero, barra coperta…): niente animazioni che nessuno vede,
            // si salta subito al punto d'arrivo
            let parked = !self.window_shown && !self.visible_wanted();
            if parked {
                self.lift.snap();
                self.w.snap();
                self.h.snap();
                self.y.snap();
                self.appear.snap();
                self.sec.snap();
                self.scroll.snap();
                for f in [&mut self.cur_a, &mut self.old_a, &mut self.sec_a, &mut self.bub_a] {
                    f.step(100.0);
                    f.step(100.0);
                }
            }
            self.w.step(dt);
            self.h.step(dt);
            self.y.step(dt);
            self.appear.step(dt);
            self.sec.step(dt);
            self.scroll.step(dt);
            self.cur_a.step(dt);
            self.old_a.step(dt);
            self.sec_a.step(dt);
            self.bub_a.step(dt);
            self.lift.step(dt);
            let done = self.lift.settled() && self.w.settled() && self.h.settled() && self.y.settled() && self.appear.settled() && self.sec.settled() && self.scroll.settled() && self.cur_a.settled() && self.old_a.settled() && self.sec_a.settled() && self.bub_a.settled();
            if done {
                self.lift.snap();
                self.w.snap();
                self.h.snap();
                self.y.snap();
                self.appear.snap();
                self.sec.snap();
                self.scroll.snap();
                self.old = None;
                self.animating = false;
                if self.back_from_pop {
                    self.back_from_pop = false;
                    // arrivato nella barra: da qui il fondo è quello della barra
                    self.request_frame();
                }
                if self.panel == Panel::None {
                    self.sec_panel = Panel::None;
                }
            }
        }
        self.render();
        self.update_region();
        if PERF[0].load(std::sync::atomic::Ordering::Relaxed) == 0 {
            crate::trace("primo_fotogramma_isola");
        }
        perf_add(0, 1);
        LAST_FRAME_T.with(|l| l.set(t));
        perf_add(1, bench_t0.elapsed().as_micros() as u64);
        perf_max(5, bench_t0.elapsed().as_micros() as u64);
        if !self.bench.is_empty() || (self.selftest.is_some() && std::env::var("DI_BENCH").is_ok() && self.scroll.target > 0.0) {
            let _ = BENCH_END.with(|b| b.get());
            self.bench.push((t, bench_t0.elapsed().as_secs_f32() * 1000.0, self.scroll.pos));
        }
        if self.animating && !self.window_shown && !self.visible_wanted() {
            // nascosta: nessun fotogramma (riparte quando ricompare)
            self.animating = false;
        } else if self.animating {
            crate::gfx::pace();
            self.request_frame();
        } else if !self.visible_wanted() && self.window_shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.window_shown = false;
        }
        self.update_eq();
    }

    fn update_region(&self) {
        // stessa forma del fotogramma prima: niente da rifare (SetWindowRgn costa e fa scattare)
        // (una memoria per finestra: con più isole una cancellerebbe quella dell'altra)
        thread_local!(static LAST: std::cell::RefCell<Vec<(isize, Vec<i32>)>> = const { std::cell::RefCell::new(Vec::new()) });
        let key = self.region_key();
        let h = self.hwnd.0 as isize;
        let same = LAST.with(|l| {
            let mut l = l.borrow_mut();
            match l.iter_mut().find(|e| e.0 == h) {
                Some(e) if e.1 == key => true,
                Some(e) => {
                    e.1 = key;
                    false
                }
                None => {
                    l.push((h, key));
                    false
                }
            }
        });
        if same {
            return;
        }
        let r = self.island();
        let s = self.scale;
        // col vetro serve posto anche per la sua ombra
        let m = if crate::cfg::get().glass { (4.0 * s).round() as i32 } else { 2 };
        // un po' più larga della forma: la sagoma della finestra è a scalini e taglierebbe
        // la sfumatura del bordo (riflesso del vetro "pixellato")
        let rad = (Self::radius(r) * s * 2.0).round() as i32 + 2 + 2 * m;
        unsafe {
            let rgn = CreateRoundRectRgn(
                (r.x * s).floor() as i32 - m,
                (r.y * s).floor() as i32 - m,
                ((r.x + r.w) * s).ceil() as i32 + m + 1,
                ((r.y + r.h) * s).ceil() as i32 + m + 1,
                rad,
                rad,
            );
            if let (true, Some(sr)) = (self.pops(), self.slot_rect()) {
                // l'isola a riposo nella barra resta sua (il mouse lì non la fa chiudere)
                let br = CreateRoundRectRgn((sr.x * s) as i32 - 2, (sr.y * s) as i32 - 2, ((sr.x + sr.w) * s) as i32 + 3, ((sr.y + sr.h) * s) as i32 + 3, (Self::radius(sr) * s * 2.0) as i32 + 6, (Self::radius(sr) * s * 2.0) as i32 + 6);
                let _ = CombineRgn(rgn, rgn, br, RGN_OR);
                let _ = DeleteObject(br);
            }
            if self.bub_a.v > 0.01 {
                for (b, _) in self.bubbles() {
                    let br = CreateRoundRectRgn(
                        (b.x * s).floor() as i32 - m,
                        (b.y * s).floor() as i32 - m,
                        ((b.x + b.w) * s).ceil() as i32 + m + 1,
                        ((b.y + b.h) * s).ceil() as i32 + m + 1,
                        (BUB * s) as i32 + 2 * m,
                        (BUB * s) as i32 + 2 * m,
                    );
                    let _ = CombineRgn(rgn, rgn, br, RGN_OR);
                    let _ = DeleteObject(br);
                }
            }
            if let Some(t) = self.tip_rc {
                let br = CreateRoundRectRgn((t.x * s) as i32 - 1, (t.y * s) as i32 - 1, ((t.x + t.w) * s) as i32 + 2, ((t.y + t.h) * s) as i32 + 2, (t.h * s) as i32 + 2, (t.h * s) as i32 + 2);
                let _ = CombineRgn(rgn, rgn, br, RGN_OR);
                let _ = DeleteObject(br);
            }
            SetWindowRgn(self.hwnd, rgn, false);
        }
    }

    /// Chiave della forma della finestra: i numeri usati per costruirla.
    fn region_key(&self) -> Vec<i32> {
        let s = self.scale;
        let mut k = Vec::with_capacity(16);
        k.push(crate::cfg::get().glass as i32);
        let mut push = |r: Rc, rad: f32| {
            k.extend_from_slice(&[(r.x * s).floor() as i32, (r.y * s).floor() as i32, ((r.x + r.w) * s).ceil() as i32, ((r.y + r.h) * s).ceil() as i32, rad.round() as i32]);
        };
        let r = self.island();
        push(r, Self::radius(r) * s * 2.0);
        if let (true, Some(sr)) = (self.pops(), self.slot_rect()) {
            push(sr, 1.0);
        }
        if self.bub_a.v > 0.01 {
            for (b, _) in self.bubbles() {
                push(b, BUB * s);
            }
        }
        if let Some(t) = self.tip_rc {
            push(t, -1.0);
        }
        k
    }

    /// Forme del vetro (isola e bolle) in pixel, e come disegnarlo.
    fn glass_shapes(&self, fade: bool, ap: f32) -> (Vec<crate::glass::Shape>, crate::glass::Params) {
        let s = self.scale;
        let isl = self.island();
        // con l'animazione "zoom" le forme si rimpiccioliscono attorno al bordo in alto
        let (zk, zx, zy) = if fade && crate::cfg::get().island_anim == 3 {
            let (px, py) = Self::edge_point(isl);
            ((0.55 + 0.45 * ap).max(0.05), px, py)
        } else {
            (1.0, 0.0, 0.0)
        };
        let shape = |r: Rc, rad: f32| crate::glass::Shape { x: (zx + (r.x - zx) * zk) * s, y: (zy + (r.y - zy) * zk) * s, w: r.w * zk * s, h: r.h * zk * s, r: rad * zk * s };
        let mut shapes = vec![shape(isl, Self::radius(isl))];
        let ba = ease(self.bub_a.v);
        if ba > 0.01 {
            // le bolle escono dall'isola come gocce: crescono dal centro
            for (b, _) in self.bubbles() {
                let k = 0.35 + 0.65 * ba;
                let r = Rc::new(b.cx() - b.w * k / 2.0, b.y + b.h * (1.0 - k) / 2.0, b.w * k, b.h * k);
                shapes.push(shape(r, BUB * k / 2.0));
            }
        }
        let light = if self.hovered { Some((self.mouse.0 * s, self.mouse.1 * s)) } else { None };
        let motion = if self.animating { (self.w.vel.abs() + self.h.vel.abs()).min(1500.0) / 1500.0 } else { 0.0 };
        let p = crate::glass::Params { scale: s, light, press: if self.pressed.is_some() { 1.0 } else { 0.0 }, motion, opacity: if fade { ap.clamp(0.0, 1.0) } else { 1.0 } };
        (shapes, p)
    }

    /// Disegna solo il vetro (strato sotto): dopo ogni disegno e quando cambia lo sfondo dietro.
    fn render_glass(&mut self) {
        let Some(g) = self.g.as_ref() else { return };
        let drawn = match self.gl.as_ref() {
            Some((shapes, p)) => crate::glass::draw(g, self.hwnd, shapes, p),
            None => None,
        };
        match drawn {
            Some(out) => {
                if let Some(ms) = out.retry {
                    unsafe {
                        SetTimer(self.hwnd, T_GLASS, ms, None);
                    }
                }
                // testo da cambiare, o primo vetro pronto sotto un disegno ancora a sfondo pieno
                if out.dark_changed || !self.gl_used {
                    self.request_frame();
                }
            }
            None => {
                if g.has_glass_layer() {
                    g.glass_clear();
                }
            }
        }
    }

    /// Il vetro segue l'isola solo mentre si vede (mai nei giochi): altrimenti la cattura si ferma.
    fn glass_sync(&mut self) {
        // dentro la barra il vetro è quello della barra: l'isola non ne usa
        let want = crate::cfg::get().glass && self.window_shown && !self.game && !self.bare() && unsafe { IsWindowVisible(self.hwnd).as_bool() };
        if !want {
            crate::glass::untrack(self.hwnd);
        } else if let Some(g) = self.g.as_ref() {
            crate::glass::track(self.hwnd, g);
        }
    }

    /// Le barre animate dal compositore compaiono solo con l'isola ferma in modalità compatta.
    fn update_eq(&mut self) {
        let Some(g) = self.g.as_ref() else { return };
        let show = !self.animating && self.window_shown && self.mode == Mode::Compact && !iside() && self.pill_media() && self.media.playing && crate::cfg::get().show_eq;
        let at = if show {
            let isl = self.island();
            Some((isl.cx() - self.width_of(Mode::Compact) / 2.0 + self.eq_x.get(), isl.y + (H_COMPACT - EQ_H) / 2.0))
        } else {
            None
        };
        if at.is_some() || self.eq.shown {
            self.eq.update(g, at, self.accent_c);
        }
    }

    // ---------- disegno ----------

    fn render(&mut self) {
        if self.g.is_none() {
            self.reposition();
            if self.g.is_none() {
                return;
            }
        }
        // il contenuto della pillola può cambiare larghezza (ora, lingua, musica…)
        self.measure_widths(self.g.as_ref());
        if self.mode != Mode::Expanded {
            let w = self.width_of(self.mode);
            let h = if self.mode == Mode::Compact && iside() { self.ch_v.get() } else { self.h.target };
            if (w - self.w.target).abs() > 0.5 || (h - self.h.target).abs() > 0.5 {
                self.w.target = w;
                self.h.target = h;
                self.lift.target = self.lift_target();
                if !self.animating {
                    self.animating = true;
                    self.last_t = now_s(&self.t0);
                }
            }
        }
        // quanto spazio chiede l'isola nella barra (DIP della barra, senza la grandezza dell'isola)
        if crate::dock::merged() && crate::dock::style() != 0 {
            // dentro la barra la barra fa spazio a tutta l'isola (anche mentre si allarga)
            let len = if iside() {
                self.ch_v.get()
            } else if self.bare() {
                self.w.pos.max(self.width_of(Mode::Compact).min(self.w.target))
            } else {
                self.width_of(Mode::Compact)
            };
            // la barra si rifà subito (stesso fotogramma) e l'isola si rimette al suo posto: niente
            // scatti tra le due
            if crate::dock::set_island_len(self.mon, len * crate::cfg::island_scale()) {
                self.place();
            }
        }
        let g = self.g.take().unwrap();
        let mut zones = std::mem::take(&mut self.zones);
        zones.clear();
        // animazioni "sfuma" e "zoom": tutto il disegno più trasparente (e più piccolo)
        let ap = self.appear.pos;
        let fade = ap < 0.999 || ap > 1.001;
        // vetro liquido (strato suo, sotto): qui si decidono solo le forme, il disegno è in render_glass
        // dentro la barra a riposo il vetro (e lo sfondo) è quello della barra
        let bare = self.bare();
        let glass_on = self.window_shown && crate::cfg::get().glass;
        let glassed = glass_on && !bare && {
            crate::glass::track(self.hwnd, &g);
            crate::glass::ready(self.hwnd)
        };
        self.gl = if glass_on && !bare { Some(self.glass_shapes(fade, ap)) } else { None };
        self.gl_used = glassed;
        let bar_dark = if (bare || self.pops()) && glass_on { crate::dock::slot_for(self.mon).and_then(|sl| crate::glass::dark_text(HWND(sl.hwnd as *mut _))) } else { None };
        crate::theme::set_glass(if glassed { crate::glass::dark_text(self.hwnd) } else { bar_dark });
        g.begin();
        if self.window_shown && fade {
            let isl = self.island();
            if crate::cfg::get().island_anim == 3 {
                let (zx, zy) = Self::edge_point(isl);
                g.set_zoom((0.55 + 0.45 * ap).max(0.05), zx, zy);
            }
            g.push_clip(Rc::new(-5000.0, -5000.0, 10000.0, 10000.0), 0.0, ap.clamp(0.0, 1.0));
        }
        if self.window_shown {
            let isl = self.island();
            let rad = Self::radius(isl);
            if !glassed && !bare {
                g.fill_rr(isl, rad, bg());
                g.stroke_rr(isl.inset(0.5, 0.5), (rad - 0.5).max(0.0), ink().a(0.07), 1.0);
            }
            if let Some((m, p)) = self.old {
                let a = ease(self.old_a.v);
                if a > 0.01 && g.push_clip(isl, rad, a) {
                    let cw = self.width_of(m);
                    let mut d = Dr { g: Some(&g), m: Some(&g), ox: isl.cx() - cw / 2.0, oy: isl.y, zones: None, mouse: None, pressed: false };
                    self.draw_mode(&mut d, m, p);
                    g.pop_clip();
                }
            }
            let a = ease(self.cur_a.v);
            if a > 0.01 && g.push_clip(isl, rad, a) {
                let cw = self.width_of(self.mode);
                let mouse = if self.hovered || self.dragging.is_some() { Some(self.mouse) } else { None };
                let sy = if self.scroll_max > 0.0 { self.scroll.pos.clamp(0.0, self.scroll_max) } else { 0.0 };
                // a pixel interi: il testo si aggancia ai pixel, e se il resto si muovesse di mezzi
                // pixel le scritte andrebbero a scatti rispetto alle schede
                let sy = (sy * self.scale).round() / self.scale;
                let mut d = Dr { g: Some(&g), m: Some(&g), ox: ((isl.cx() - cw / 2.0) * self.scale).round() / self.scale, oy: ((isl.y - sy) * self.scale).round() / self.scale, zones: Some(&mut zones), mouse, pressed: self.pressed.is_some() };
                self.draw_mode(&mut d, self.mode, self.panel);
                // ciò che è scrollato fuori non si clicca
                zones.retain_mut(|(r, _)| {
                    let top = r.y.max(isl.y);
                    let bot = (r.y + r.h).min(isl.y + isl.h);
                    r.h = bot - top;
                    r.y = top;
                    r.h > 0.5
                });
                // barretta di scorrimento, sottile sul bordo destro
                if self.scroll_max > 0.0 {
                    let track = isl.h - 56.0;
                    let thumb = (track * isl.h / (isl.h + self.scroll_max)).max(28.0);
                    let ty = ((isl.y + 28.0 + (track - thumb) * sy / self.scroll_max) * self.scale).round() / self.scale;
                    g.fill_rr(Rc::new(isl.x + isl.w - 7.0, ty, 3.0, thumb), 1.5, ink().a(0.22));
                }
                g.pop_clip();
            }
            if let (true, Some(sr)) = (self.pops(), self.slot_rect()) {
                // nella barra resta l'isola a riposo, sul fondo della barra
                crate::theme::set_glass(bar_dark);
                let mut d = Dr { g: Some(&g), m: Some(&g), ox: sr.x, oy: sr.y, zones: None, mouse: None, pressed: false };
                self.draw_mode(&mut d, Mode::Compact, Panel::None);
                crate::theme::set_glass(if glassed { crate::glass::dark_text(self.hwnd) } else { bar_dark });
            }
            let ba = ease(self.bub_a.v);
            if ba > 0.01 {
                let clickable = matches!(self.mode, Mode::Compact | Mode::Quick);
                let mouse = if self.hovered { Some(self.mouse) } else { None };
                let mut d = Dr { g: Some(&g), m: Some(&g), ox: 0.0, oy: 0.0, zones: Some(&mut zones), mouse, pressed: self.pressed.is_some() };
                self.draw_bubbles(&mut d, &g, ba, clickable, glassed);
            }
        }
        let tip = if self.window_shown { self.draw_tip(&g, &zones) } else { None };
        let tip_changed = tip != self.tip_rc;
        self.tip_rc = tip;
        if self.window_shown && fade {
            g.pop_clip();
            g.set_zoom(1.0, 0.0, 0.0);
        }
        if tip_changed {
            self.update_region();
        }
        let t_end = std::time::Instant::now();
        crate::theme::set_glass(None);
        let res = g.end_snap(self.snap_req);
        BENCH_END.with(|b| b.set(t_end.elapsed().as_secs_f32() * 1000.0));
        if let Ok(Some(shot)) = &res {
            self.snap = Some(shot.clone());
        }
        let ok = res.is_ok();
        self.zones = zones;
        if ok {
            self.g = Some(g);
            crate::glass::note_present(self.hwnd);
            self.render_glass();
        } else {
            // scheda video persa (driver aggiornato, ecc.): si ricrea tutto al prossimo frame
            drop(g);
            self.eq = Eq::new();
            self.request_frame();
        }
    }

    fn draw_mode(&self, d: &mut Dr, m: Mode, p: Panel) {
        match m {
            Mode::Compact => {
                if iside() {
                    self.draw_compact_v(d);
                } else {
                    self.draw_compact(d);
                }
            }
            Mode::Quick => {
                self.draw_quick(d);
            }
            Mode::Osd => {
                self.draw_osd(d);
            }
            Mode::Expanded => {
                self.draw_expanded(d, p);
            }
            Mode::Vol => {
                self.draw_volq(d);
            }
            Mode::Sub(it) => {
                self.draw_sub(d, it);
            }
        }
    }

    /// Modalità privacy: niente dati personali sullo schermo.
    fn private(&self) -> bool {
        crate::cfg::get().privacy
    }

    fn art_or_placeholder(&self, d: &Dr, x: f32, y: f32, s: f32, rad: f32) {
        match self.art.as_ref().filter(|_| !self.private()) {
            Some((_, b)) => d.image(b, x, y, s, rad),
            None => {
                d.fill(x, y, s, s, rad, card());
                d.ic(Ic::Music, s * 0.45, x, y, s, s, muted());
            }
        }
    }

    fn net_ic(&self) -> Ic {
        match self.net.main() {
            Some(a) if self.net.internet => {
                if a.wifi {
                    Ic::Wifi
                } else {
                    Ic::Ethernet
                }
            }
            _ => Ic::Offline,
        }
    }

    fn net_label(&self) -> &'static str {
        match self.net.main() {
            Some(a) if a.wifi => "Wi-Fi",
            Some(_) => "Ethernet",
            None => "Nessuna rete",
        }
    }

    /// Collegamento o scollegamento Bluetooth: rilettura degli associati tra poco (due volte).
    fn bt_refresh_soon(&mut self) {
        self.bt_ref_n = 2;
        unsafe {
            SetTimer(self.hwnd, T_BTREF, 1200, None);
        }
    }

    fn bt_connected(&self) -> Vec<&Dev> {
        self.bt_list.iter().filter(|d| d.connected).collect()
    }

    /// Pillola a riposo: copertina, ora, equalizzatore | rete, Bluetooth, lingua. Restituisce la larghezza.
    fn draw_compact(&self, d: &mut Dr) -> f32 {
        let h = H_COMPACT;
        let cy = h / 2.0;
        let has = self.pill_media();
        let cf = crate::cfg::get();
        let mut x = 14.0;
        if has {
            self.art_or_placeholder(d, x - 6.0, cy - 11.0, 22.0, 7.0);
            x += 16.0 + 8.0;
        }
        let timer_main = if self.pill_timer_main() { self.timer_text() } else { None };
        if let Some((txt, _, running)) = timer_main {
            // il timer al posto dell'ora (l'ora resta nel pannello e al passaggio del mouse)
            d.ic(Ic::Timer, 15.0, x - 2.0, 0.0, 15.0, h, self.accent_c);
            x += 15.0 + 4.0;
            let tw2 = d.tw(&txt, 14.0, 650) + 4.0;
            d.text(&txt, 14.0, 650, x, 0.0, tw2, h, Al::L, if running { self.accent_c } else { muted() });
            x += tw2 + 8.0;
        } else {
            let tw = d.tw(&self.clock.hm, 14.0, 600) + 4.0;
            d.text(&self.clock.hm, 14.0, 600, x, 0.0, tw + 2.0, h, Al::C, fg());
            x += tw + 8.0;
        }
        if has && cf.show_eq {
            self.eq_x.set(x);
            // da fermo le barre le anima il compositore; durante le animazioni (o in pausa) sono disegnate qui
            let live = self.media.playing && self.eq.shown && !self.animating && d.zones.is_some();
            if !live {
                let ks: [f32; 4] = if self.media.playing { [0.55, 0.95, 0.7, 0.8] } else { [0.3; 4] };
                for (i, k) in ks.iter().enumerate() {
                    let bh = EQ_H * k;
                    d.fill(x + i as f32 * (EQ_W + EQ_GAP), cy + EQ_H / 2.0 - bh, EQ_W, bh, 1.5, self.accent_c);
                }
            }
            x += EQ_N as f32 * EQ_W + (EQ_N - 1) as f32 * EQ_GAP + 8.0;
        }
        if let (Some((txt, _, running)), false) = (self.timer_text(), cf.side_bubbles) {
            d.ic(Ic::Timer, 14.0, x, 0.0, 14.0, h, self.accent_c);
            x += 14.0 + 5.0;
            let tw2 = d.tw(&txt, 13.0, 650) + 2.0;
            d.text(&txt, 13.0, 650, x, 0.0, tw2, h, Al::L, if running { self.accent_c } else { muted() });
            x += tw2 + 8.0;
        }
        let wx = if cf.pill_weather { self.weather.as_ref() } else { None };
        let shown = |it: u8| -> bool {
            cf.pill_on(it)
                && match it {
                    0 => wx.is_some(),
                    3 => self.radio.is_some(),
                    4 => self.battery.is_some(),
                    _ => true,
                }
        };
        if !cf.pill_order.iter().any(|&it| shown(it)) {
            return x + 6.0;
        }
        d.sep(x + 2.0, cy);
        x += 5.0 + 8.0;
        for &it in cf.pill_order.iter().filter(|&&it| shown(it)) {
            match it {
                0 => {
                    if let Some(wx) = wx {
                        d.ic(crate::weather::icon(wx.code, wx.day), 16.0, x, 0.0, 16.0, h, fg().a(0.9));
                        x += 16.0 + 4.0;
                        let t = format!("{:.0}°", wx.temp);
                        let tw2 = d.tw(&t, 12.5, 600) + 2.0;
                        d.text(&t, 12.5, 600, x, 0.0, tw2, h, Al::L, fg().a(0.9));
                        x += tw2 + 8.0;
                    }
                }
                1 => {
                    // larghezza fissa: la pillola non "balla" quando cambiano i numeri
                    let fw = d.tw("100%", 11.5, 600);
                    d.text("CPU", 10.0, 700, x, 0.0, 24.0, h, Al::L, muted());
                    x += 24.0;
                    d.text(&format!("{:.0}%", self.sysmon.cpu), 11.5, 600, x, 0.0, fw, h, Al::L, fg().a(0.9));
                    x += fw + 4.0;
                    d.text("RAM", 10.0, 700, x, 0.0, 26.0, h, Al::L, muted());
                    x += 26.0;
                    d.text(&format!("{:.0}%", self.sysmon.ram), 11.5, 600, x, 0.0, fw, h, Al::L, fg().a(0.9));
                    x += fw + 8.0;
                }
                2 => {
                    d.ic(self.net_ic(), 16.0, x, 0.0, 16.0, h, if self.net.internet { fg().a(0.9) } else { RED });
                    x += 16.0 + 8.0;
                }
                3 => {
                    let on = self.radio == Some(true);
                    let c = if !self.bt_connected().is_empty() { self.accent_c } else if on { fg().a(0.9) } else { fg().a(0.35) };
                    d.ic(Ic::Bluetooth, 15.0, x, 0.0, 15.0, h, c);
                    x += 15.0 + 8.0;
                }
                4 => {
                    if let Some((pct, ch)) = self.battery {
                        d.ic(if ch { Ic::Charging } else { Ic::Battery }, 16.0, x, 0.0, 16.0, h, if pct <= 15 && !ch { RED } else { fg().a(0.9) });
                        x += 16.0 + 8.0;
                    }
                }
                _ => {
                    let lw = d.tw(&self.lang, 12.0, 700);
                    d.text(&self.lang, 12.0, 700, x, 0.0, lw + 2.0, h, Al::L, fg().a(0.85));
                    x += lw + 10.0;
                }
            }
        }
        x + 6.0
    }

    /// Isola a riposo in colonna (bordi laterali): copertina, ora su due righe | meteo, rete,
    /// Bluetooth, batteria, lingua uno sotto l'altro. Restituisce l'altezza.
    fn draw_compact_v(&self, d: &mut Dr) -> f32 {
        let w = V_W;
        let cf = crate::cfg::get();
        let has = self.pill_media();
        let mut y = 12.0;
        if has {
            self.art_or_placeholder(d, (w - 26.0) / 2.0, y, 26.0, 8.0);
            y += 26.0 + 8.0;
        }
        let timer_main = if self.pill_timer_main() { self.timer_text() } else { None };
        if let Some((txt, _, running)) = timer_main {
            d.ic(Ic::Timer, 15.0, 0.0, y, w, 16.0, self.accent_c);
            y += 18.0;
            d.text(&txt, 11.5, 650, 0.0, y, w, 16.0, Al::C, if running { self.accent_c } else { muted() });
            y += 16.0 + 8.0;
        } else {
            // ora e minuti uno sotto l'altro
            let (hh, mm) = self.clock.hm.split_once(':').unwrap_or((self.clock.hm.as_str(), ""));
            d.text(hh, 15.0, 650, 0.0, y, w, 18.0, Al::C, fg());
            y += 18.0;
            d.text(mm, 15.0, 650, 0.0, y, w, 18.0, Al::C, fg().a(0.75));
            y += 18.0 + 8.0;
        }
        if has && cf.show_eq {
            let ks: [f32; 4] = if self.media.playing { [0.55, 0.95, 0.7, 0.8] } else { [0.3; 4] };
            let tw = EQ_N as f32 * EQ_W + (EQ_N - 1) as f32 * EQ_GAP;
            for (i, k) in ks.iter().enumerate() {
                let bh = EQ_H * k;
                d.fill((w - tw) / 2.0 + i as f32 * (EQ_W + EQ_GAP), y + EQ_H - bh, EQ_W, bh, 1.5, self.accent_c);
            }
            y += EQ_H + 8.0;
        }
        if let (Some((txt, _, running)), false) = (self.timer_text(), cf.side_bubbles) {
            d.ic(Ic::Timer, 14.0, 0.0, y, w, 15.0, self.accent_c);
            y += 17.0;
            d.text(&txt, 10.5, 650, 0.0, y, w, 14.0, Al::C, if running { self.accent_c } else { muted() });
            y += 14.0 + 8.0;
        }
        let wx = if cf.pill_weather { self.weather.as_ref() } else { None };
        let shown = |it: u8| -> bool {
            cf.pill_on(it)
                && match it {
                    0 => wx.is_some(),
                    3 => self.radio.is_some(),
                    4 => self.battery.is_some(),
                    _ => true,
                }
        };
        if !cf.pill_order.iter().any(|&it| shown(it)) {
            return y + 4.0;
        }
        d.fill((w - 14.0) / 2.0, y, 14.0, 1.0, 0.0, ink().a(0.18));
        y += 1.0 + 10.0;
        for &it in cf.pill_order.iter().filter(|&&it| shown(it)) {
            match it {
                0 => {
                    if let Some(wx) = wx {
                        d.ic(crate::weather::icon(wx.code, wx.day), 16.0, 0.0, y, w, 16.0, fg().a(0.9));
                        y += 18.0;
                        d.text(&format!("{:.0}°", wx.temp), 11.5, 600, 0.0, y, w, 15.0, Al::C, fg().a(0.9));
                        y += 15.0 + 10.0;
                    }
                }
                1 => {
                    for (lab, v) in [("CPU", self.sysmon.cpu), ("RAM", self.sysmon.ram)] {
                        d.text(lab, 9.0, 700, 0.0, y, w, 11.0, Al::C, muted());
                        y += 11.0;
                        d.text(&format!("{:.0}%", v), 11.0, 600, 0.0, y, w, 14.0, Al::C, fg().a(0.9));
                        y += 14.0 + 6.0;
                    }
                    y += 4.0;
                }
                2 => {
                    d.ic(self.net_ic(), 16.0, 0.0, y, w, 16.0, if self.net.internet { fg().a(0.9) } else { RED });
                    y += 16.0 + 10.0;
                }
                3 => {
                    let on = self.radio == Some(true);
                    let c = if !self.bt_connected().is_empty() { self.accent_c } else if on { fg().a(0.9) } else { fg().a(0.35) };
                    d.ic(Ic::Bluetooth, 15.0, 0.0, y, w, 16.0, c);
                    y += 16.0 + 10.0;
                }
                4 => {
                    if let Some((pct, ch)) = self.battery {
                        d.ic(if ch { Ic::Charging } else { Ic::Battery }, 16.0, 0.0, y, w, 16.0, if pct <= 15 && !ch { RED } else { fg().a(0.9) });
                        y += 16.0 + 10.0;
                    }
                }
                _ => {
                    d.text(&self.lang, 11.5, 700, 0.0, y, w, 15.0, Al::C, fg().a(0.85));
                    y += 15.0 + 10.0;
                }
            }
        }
        y + 2.0
    }

    /// Pillola al passaggio del mouse: ora | precedente, play, successivo | muto, lingua, apri.
    fn draw_quick(&self, d: &mut Dr) -> f32 {
        let h = H_QUICK;
        let cy = h / 2.0;
        let has = self.pill_media();
        let mut x = 12.0;
        if has {
            self.art_or_placeholder(d, x - 4.0, cy - 14.0, 28.0, 8.0);
            d.zone(x - 4.0, cy - 14.0, 28.0, 28.0, Act::Open(Panel::None));
            x += 24.0 + 4.0 + 4.0;
        }
        let timer_main = if self.pill_timer_main() { self.timer_text() } else { None };
        if let Some((txt, _, running)) = &timer_main {
            // il timer resta al posto dell'ora anche qui: niente doppio orologio
            d.ic(Ic::Timer, 16.0, x, 0.0, 16.0, h, self.accent_c);
            x += 16.0 + 5.0;
            let tw = d.tw(txt, 15.0, 650) + 4.0;
            d.text(txt, 15.0, 650, x, 0.0, tw, h, Al::L, if *running { self.accent_c } else { muted() });
            d.zone(x - 21.0, cy - 14.0, tw + 21.0, 28.0, Act::Open(Panel::None));
            x += tw + 4.0;
        } else {
            let tw = d.tw(&self.clock.hm, 15.0, 600) + 4.0;
            d.text(&self.clock.hm, 15.0, 600, x, 0.0, tw + 2.0, h, Al::C, fg());
            d.zone(x, cy - 14.0, tw, 28.0, Act::Open(Panel::None));
            x += tw + 4.0 + 4.0;
        }
        let m = &self.media;
        let y = cy - 16.0;
        let cf = crate::cfg::get();
        if let Some((_, _, running)) = timer_main {
            d.round(if running { Ic::Pause } else { Ic::Play }, x, y, 32.0, 16.0, Act::TimerToggle, true, 0.0);
            x += 36.0;
            d.round(Ic::Stop, x, y, 32.0, 13.0, Act::TimerStop, true, 0.0);
            x += 36.0;
        }
        // gruppi: musica | altri controlli; una lineetta quando si cambia gruppo
        for &it in cf.quick_order.iter().filter(|&&it| cf.quick_on(it)) {
            use crate::cfg::*;
            let shown = match it {
                IT_MUSIC => has,
                IT_BT => self.radio.is_some(),
                IT_VOICE => self.voice.0,
                IT_TRAY => !self.tray.is_empty(),
                IT_DEVS | IT_VOL => self.audio.is_some(),
                _ => true,
            };
            if !shown {
                continue;
            }
            match it {
                IT_MUSIC => {
                    // i tre comandi in una capsula sola; attorno a play l'avanzamento del brano
                    d.fill(x, cy - 14.0, 104.0, 28.0, 14.0, ink().a(QBG));
                    d.round(Ic::Prev, x, y, 32.0, 15.0, Act::Prev, true, 0.0);
                    d.round(if m.playing { Ic::Pause } else { Ic::Play }, x + 36.0, y, 32.0, 15.0, Act::Play, true, 0.0);
                    if m.dur > 0.0 {
                        let (px, py) = (d.ox + x + 52.0, d.oy + cy);
                        if let Some(g) = d.g {
                            g.arc(px, py, 14.0, 1.0, ink().a(0.14), 2.0);
                            g.arc(px, py, 14.0, (m.position_now() / m.dur) as f32, fg(), 2.0);
                        }
                    }
                    d.round(Ic::Next, x + 72.0, y, 32.0, 15.0, Act::Next, true, 0.0);
                    x += 104.0 + 6.0;
                }
                IT_VOL => {
                    // clic = muto, tenendo premuto = volume rapido
                    d.qbtn(vol_ic(self.muted), x, y, 15.0, Act::Mute, if self.muted { Some(RED) } else { None });
                    x += 36.0;
                }
                IT_LANG => {
                    let lw = (d.tw(&self.lang, 12.0, 700) + 16.0).max(32.0);
                    let hot = d.hot(x, y, lw, 32.0);
                    d.fill(x + 2.0, cy - 14.0, lw - 4.0, 28.0, 14.0, ink().a(if hot { QBG + 0.11 } else { QBG }));
                    d.text(&self.lang, 12.0, 700, x, 0.0, lw, h, Al::C, fg());
                    d.zone(x, y, lw, 32.0, Act::LangNext);
                    x += lw + 4.0;
                }
                IT_DRAW => {
                    d.qbtn(Ic::Pen, x, y, 14.0, Act::Draw, None);
                    x += 36.0;
                }
                _ => {
                    let ic = match it {
                        IT_NET => self.net_ic(),
                        IT_BT => Ic::Bluetooth,
                        IT_VOICE => Ic::Mic,
                        IT_TRAY => Ic::Apps,
                        IT_DEVS => Ic::Headphones,
                        IT_WEATHER => self.weather.as_ref().map(|w| crate::weather::icon(w.code, w.day)).unwrap_or(Ic::PartlyCloudy),
                        IT_SYS => Ic::Cpu,
                        IT_TIMER => Ic::Timer,
                        IT_SOUND => Ic::Pad,
                        IT_CLIP => Ic::Clip,
                        _ => Ic::Translate,
                    };
                    // acceso = pieno di colore, come un interruttore: si capisce a colpo d'occhio
                    let on = match it {
                        IT_NET if !self.net.internet => Some(RED),
                        IT_BT if self.radio == Some(true) && !self.bt_connected().is_empty() => Some(self.accent_c),
                        IT_VOICE if self.voice.1.on => Some(self.accent_c),
                        IT_TIMER if !matches!(self.timer, Tmr::Off) => Some(self.accent_c),
                        IT_SOUND if crate::soundboard::playing() > 0 => Some(self.accent_c),
                        IT_CLIP if self.clip.on && crate::clip::state() == 2 => Some(RED),
                        _ => None,
                    };
                    d.qbtn(ic, x, y, 14.0, Act::Sub(it), on);
                    x += 36.0;
                }
            }
        }
        d.round(Ic::Chevron, x, y, 32.0, 16.0, Act::Open(Panel::None), true, 0.0);
        x + 32.0 + 6.0
    }

    /// Nome (e stato) di un controllo rapido, per l'etichetta che compare passandoci sopra.
    fn tip_text(&self, a: &Act) -> Option<String> {
        use crate::cfg::*;
        let t = |s: &str| crate::i18n::tr(s).into_owned();
        let with = |s: &str, x: String| if x.is_empty() { t(s) } else { format!("{} · {}", t(s), x) };
        Some(match a {
            Act::Prev => t("Precedente"),
            Act::Next => t("Successivo"),
            Act::Play => with(if self.media.playing { "Pausa" } else { "Riproduci" }, if self.private() { String::new() } else { self.media.title.clone() }),
            Act::Mute if self.muted => t("Audio disattivato"),
            Act::Mute => format!("{} {}%", t("Volume"), (self.vol * 100.0).round() as i32),
            Act::LangNext => t("Cambio lingua"),
            Act::Draw => t("Disegno"),
            Act::TimerToggle => t(if self.timer_text().is_some_and(|x| x.2) { "Pausa" } else { "Riprendi" }),
            Act::TimerStop => t("Ferma"),
            Act::Sub(it) => {
                let extra = match *it {
                    IT_NET if !self.net.internet => t("non connessa"),
                    IT_NET => t(self.net_label()),
                    IT_BT if self.radio != Some(true) => t("spento"),
                    IT_BT if self.private() => String::new(),
                    IT_BT => self.bt_connected().iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "),
                    IT_VOICE => t(if self.voice.1.on { "acceso" } else { "spento" }),
                    IT_WEATHER => self.weather.as_ref().map(|w| t(crate::weather::describe(w.code))).unwrap_or_default(),
                    IT_TIMER => self.timer_text().map(|x| x.0).unwrap_or_default(),
                    IT_CLIP => t(if self.clip.on && crate::clip::state() == 2 { "in registrazione" } else { "spente" }),
                    _ => String::new(),
                };
                with(ITEMS.get(*it as usize)?, extra)
            }
            _ => return None,
        })
    }

    /// Il mouse è passato su un altro controllo: l'etichetta lo segue se c'è già, altrimenti
    /// compare dopo un attimo (passando di fretta non deve lampeggiare niente).
    fn tip_hover(&mut self) {
        unsafe {
            if self.mode != Mode::Quick {
                self.tip_on = false;
                let _ = KillTimer(self.hwnd, T_TIP);
                return;
            }
            let has = self.hover_zone.and_then(|i| self.zones.get(i)).is_some_and(|z| self.tip_text(&z.1).is_some());
            if has == self.tip_on {
                let _ = KillTimer(self.hwnd, T_TIP);
            } else {
                SetTimer(self.hwnd, T_TIP, if has { 350 } else { 200 }, None);
            }
        }
    }

    /// Etichetta accanto alla pillola, dal lato dello schermo. Restituisce dove l'ha messa.
    fn draw_tip(&self, g: &Gfx, zones: &[(Rc, Act)]) -> Option<Rc> {
        if !self.tip_on || self.mode != Mode::Quick || !self.hovered || self.pressed.is_some() {
            return None;
        }
        let (zr, a) = zones.iter().rev().find(|z| z.0.contains(self.mouse.0, self.mouse.1))?;
        let text = self.tip_text(a)?;
        let text = if text.chars().count() > 48 { text.chars().take(46).collect::<String>() + "…" } else { text };
        let isl = self.island();
        let (ww, wh) = self.win_dims();
        let w = (g.measure(&text, 12.0, 600).ceil() + 22.0).min(ww - 8.0);
        const TH: f32 = 26.0;
        let x = (zr.cx() - w / 2.0).clamp(4.0, (ww - w - 4.0).max(4.0));
        // dentro la barra l'etichetta va oltre la barra, non sopra le sue icone
        let out = match self.bar_depth {
            Some((st, th)) if self.bare() => (st + th - self.lift.pos - isl.h).max(0.0),
            _ => 0.0,
        } + 7.0;
        let y = if iedge() == EDGE_BOTTOM { isl.y - out - TH } else { isl.y + isl.h + out };
        if y < 0.0 || y + TH > wh {
            return None;
        }
        let r = Rc::new(((x * self.scale).round()) / self.scale, ((y * self.scale).round()) / self.scale, w, TH);
        // sempre scura e piena: si legge su qualsiasi sfondo
        g.fill_rr(r, TH / 2.0, Col(0.07, 0.07, 0.08, 0.96));
        g.stroke_rr(r.inset(0.5, 0.5), TH / 2.0 - 0.5, Col(1.0, 1.0, 1.0, 0.12), 1.0);
        g.text(&text, 12.0, 600, r, Al::C, Col(0.97, 0.97, 0.98, 1.0));
        Some(r)
    }

    /// Avviso al volo (volume, rete, Bluetooth).
    fn draw_osd(&self, d: &mut Dr) -> f32 {
        let h = H_COMPACT;
        let (i, t, v) = &self.osd;
        let mut x = 14.0;
        d.ic(*i, 17.0, x, 0.0, 17.0, h, fg());
        x += 17.0 + 10.0;
        match v {
            Some(v) => {
                let v = v.clamp(0.0, 1.0);
                d.fill(x, h / 2.0 - 2.5, 130.0, 5.0, 2.5, ink().a(0.18));
                d.fill(x, h / 2.0 - 2.5, 130.0 * v, 5.0, 2.5, if self.muted { fg().a(0.4) } else { fg() });
                x += 130.0 + 10.0;
                let val = format!("{}", (v * 100.0).round() as i32);
                let vw = d.tw(&val, 12.0, 600).max(22.0);
                d.text(&val, 12.0, 600, x, 0.0, vw, h, Al::R, muted());
                x += vw;
            }
            None => {
                let tw = d.tw(t, 13.0, 600).min(300.0);
                d.text(t, 13.0, 600, x, 0.0, tw + 2.0, h, Al::L, fg());
                x += tw;
            }
        }
        x + 16.0
    }

    /// Pannello completo. Restituisce l'altezza.
    fn draw_expanded(&self, d: &mut Dr, p: Panel) -> f32 {
        let x0 = PAD_X;
        let iw = W_EXP - 2.0 * PAD_X;
        let mut y = 16.0;

        // intestazione: ora grande e data, chip a destra
        d.text(&self.clock.hm, 30.0, 650, x0, y - 4.0, 200.0, 38.0, Al::L, fg());
        d.text(&self.clock.date, 13.0, 400, x0, y + 33.0, 220.0, 18.0, Al::L, muted());
        self.draw_chips(d, x0 + iw, y + 10.5);
        y += 51.0;

        // sezione aperta: in prova misura quella richiesta, a schermo usa l'altezza animata
        let (sp, sh) = if d.g.is_none() { (p, self.sec_natural(p, d.m)) } else { (self.sec_panel, self.sec.pos.max(0.0)) };
        if matches!(sp, Panel::Net | Panel::Bt) && sh > 0.5 {
            self.draw_section(d, sp, x0, y, iw, sh);
            y += sh;
        }

        // blocchi nell'ordine scelto (meteo e CPU vicini stanno sulla stessa riga)
        let items = self.panel_items();
        let body: Vec<u8> = items.iter().copied().filter(|it| !matches!(*it, crate::cfg::IT_NET | crate::cfg::IT_BT | crate::cfg::IT_LANG | crate::cfg::IT_DRAW)).collect();
        let mut i = 0;
        while i < body.len() {
            use crate::cfg::*;
            let it = body[i];
            y += 14.0;
            match it {
                IT_WEATHER | IT_SYS => {
                    let pair = body.get(i + 1).copied().filter(|n| matches!(*n, IT_WEATHER | IT_SYS) && *n != it);
                    match pair {
                        Some(other) => {
                            let tw = (iw - 10.0) / 2.0;
                            for (k, t) in [it, other].into_iter().enumerate() {
                                let tx = x0 + k as f32 * (tw + 10.0);
                                if t == IT_WEATHER {
                                    self.draw_weather_tile(d, tx, y, tw, false);
                                } else {
                                    self.draw_sys_tile(d, tx, y, tw);
                                }
                            }
                            i += 1;
                        }
                        None if it == IT_WEATHER => self.draw_weather_tile(d, x0, y, iw, true),
                        None => self.draw_sys_tile(d, x0, y, iw),
                    }
                    y += 76.0;
                }
                IT_TIMER => {
                    self.draw_timer_row(d, x0, y, iw);
                    y += 44.0;
                }
                IT_MUSIC => {
                    self.draw_media_card(d, x0, y, iw);
                    y += 84.0;
                    let sh2 = self.draw_sources(d, x0, y + 8.0, iw);
                    if sh2 > 0.0 {
                        y += 8.0 + sh2;
                    }
                }
                IT_VOL => {
                    self.draw_volume(d, x0, y, iw);
                    y += 28.0;
                }
                IT_DEVS => {
                    for (capture, panel) in [(false, Panel::DevOut), (true, Panel::DevIn)] {
                        let open_h = if sp == panel { sh } else { 0.0 };
                        self.draw_dev_card(d, x0, y, iw, capture, panel, open_h);
                        y += 36.0 + open_h + 6.0;
                    }
                    y -= 6.0;
                }
                IT_VOICE => {
                    y += self.draw_voice_body(d, x0, y, iw);
                }
                IT_SOUND => {
                    y += self.draw_sound_body(d, x0, y, iw);
                }
                IT_CLIP => {
                    y += self.draw_clip_body(d, x0, y, iw);
                }
                IT_TRANSLATE => {
                    y += self.draw_translate(d, x0, y, iw);
                }
                IT_TRAY => {
                    y += self.draw_tray(d, x0, y, iw);
                }
                _ => y -= 14.0,
            }
            i += 1;
        }
        y + 16.0
    }

    /// Riga "In background": icone dell'area di notifica, centrate come nel widget.
    fn draw_tray(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        const CELL: f32 = 34.0;
        const GAP: f32 = 6.0;
        let per_row = (((w + GAP) / (CELL + GAP)).floor() as usize).max(1);
        let n = self.tray.len();
        let rows = n.div_ceil(per_row);
        let top = y + 15.0 + 8.0;
        let total = 15.0 + 8.0 + rows as f32 * CELL + (rows as f32 - 1.0) * GAP;
        if d.g.is_none() {
            return total;
        }
        let mut hovered: Option<&str> = None;
        for (i, ic) in self.tray.iter().enumerate() {
            let (r, c) = (i / per_row, i % per_row);
            let in_row = (n - r * per_row).min(per_row) as f32;
            let row_w = in_row * CELL + (in_row - 1.0) * GAP;
            let cx = x + (w - row_w) / 2.0 + c as f32 * (CELL + GAP);
            let cy = top + r as f32 * (CELL + GAP);
            let hot = d.hot(cx, cy, CELL, CELL);
            let lift = if hot { -2.0 } else { 0.0 };
            let k = if hot && d.pressed { 0.92 } else { 1.0 };
            if hot {
                hovered = Some(ic.tip.as_str());
            }
            d.fill(cx, cy + lift, CELL, CELL, 11.0, ink().a(if hot { 0.18 } else { 0.08 }));
            match self.tray_bmp.get(&ic.key).and_then(|(_, b)| b.as_ref()) {
                Some((_, b)) => {
                    // dimensione vera dell'icona (nitida), al massimo 20 come nel widget
                    let src = ic.px.as_ref().map(|p| p.w as f32).unwrap_or(32.0);
                    let s = (src / self.scale).clamp(16.0, 20.0) * k;
                    d.image_src(b, src, (cx + (CELL - s) / 2.0).round(), (cy + lift + (CELL - s) / 2.0).round(), s, 0.0);
                }
                None => {
                    let l: String = ic.tip.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
                    d.text(&l, 13.0, 700, cx, cy + lift, CELL, CELL, Al::C, fg());
                }
            }
            d.zone(cx, cy, CELL, CELL, Act::Tray(ic.key));
        }
        // sopra le icone: il nome dell'app sotto il mouse, altrimenti l'etichetta
        match hovered.map(|t| t.lines().next().unwrap_or("").trim()).filter(|t| !t.is_empty()) {
            Some(t) => d.text(t, 11.5, 600, x, y, w, 15.0, Al::C, fg()),
            None => d.text("IN BACKGROUND", 11.0, 700, x, y, w, 15.0, Al::C, muted()),
        }
        total
    }

    fn draw_chips(&self, d: &mut Dr, right: f32, y: f32) {
        // (icona, testo, pallino, opacità, azione, sezione collegata)
        let mut chips: Vec<(Ic, String, Option<Col>, f32, Act, Panel)> = Vec::new();
        let items = self.panel_items();
        let order: Vec<u8> = items.iter().copied().filter(|it| matches!(*it, crate::cfg::IT_NET | crate::cfg::IT_BT | crate::cfg::IT_LANG)).collect();
        let mut tmp: Vec<(u8, (Ic, String, Option<Col>, f32, Act, Panel))> = Vec::new();
        tmp.push((crate::cfg::IT_NET, (self.net_ic(), self.net_label().to_string(), Some(if self.net.internet { GREEN } else { RED }), 1.0, Act::Open(Panel::Net), Panel::Net)));
        if let Some(on) = self.radio {
            let conn = self.bt_connected();
            let label = if !on {
                "Off".to_string()
            } else if conn.len() == 1 {
                conn[0].name.clone()
            } else if conn.len() > 1 {
                format!("{} dispositivi", conn.len())
            } else {
                "Bluetooth".to_string()
            };
            tmp.push((crate::cfg::IT_BT, (Ic::Bluetooth, label, None, if on { 1.0 } else { 0.6 }, Act::Open(Panel::Bt), Panel::Bt)));
        }
        tmp.push((crate::cfg::IT_LANG, (Ic::Keyboard, self.lang.clone(), None, 1.0, Act::LangNext, Panel::None)));
        for it in order {
            if let Some(pos) = tmp.iter().position(|t| t.0 == it) {
                chips.push(tmp.remove(pos).1);
            }
        }
        if let Some((pct, ch)) = self.battery {
            chips.push((if ch { Ic::Charging } else { Ic::Battery }, format!("{pct}%"), None, 1.0, Act::Settings("ms-settings:batterysaver"), Panel::None));
        }
        let widths: Vec<f32> = chips
            .iter()
            .map(|(_, t, dot, _, _, _)| 11.0 + 15.0 + 6.0 + d.tw(t, 12.5, 600).min(120.0) + if dot.is_some() { 13.0 } else { 0.0 } + 11.0)
            .collect();
        let total: f32 = widths.iter().sum::<f32>() + 6.0 * (chips.len() as f32 - 1.0);
        let mut x = right - total;
        // matita: disegno su schermo
        if items.contains(&crate::cfg::IT_DRAW) {
            d.round(Ic::Pen, x - 36.0, y, 30.0, 15.0, Act::Draw, true, 0.08);
        }
        for ((ic, label, dot, op, act, panel), w) in chips.into_iter().zip(widths) {
            let h = 30.0;
            let hot = d.hot(x, y, w, h);
            let open = panel != Panel::None && self.panel == panel;
            d.fill(x, y, w, h, h / 2.0, ink().a(if hot || open { 0.16 } else { 0.08 }));
            let k = if hot && d.pressed { 0.92 } else { 1.0 };
            d.ic(ic, 15.0 * k, x + 11.0, y, 15.0, h, fg().a(op));
            let lw = w - 11.0 - 15.0 - 6.0 - 11.0 - if dot.is_some() { 13.0 } else { 0.0 };
            d.text(&label, 12.5, 600, x + 32.0, y, lw + 1.0, h, Al::L, fg().a(op));
            if let Some(c) = dot {
                d.circle(x + w - 11.0 - 3.5, y + h / 2.0, 3.5, c);
            }
            d.zone(x, y, w, h, act);
            x += w + 6.0;
        }
    }

    /// Disegna una sezione ritagliata alla sua altezza animata, con dissolvenza in entrata.
    fn draw_section(&self, d: &mut Dr, p: Panel, x: f32, y: f32, w: f32, h: f32) {
        let Some(g) = d.g else { return };
        let a = if d.zones.is_some() { ease(self.sec_a.v) } else { 1.0 };
        if a <= 0.01 || !g.push_clip(d.r(x - 1.0, y, w + 2.0, h), 0.0, a) {
            return;
        }
        match p {
            Panel::Net => {
                self.sec_net(d, x, y, w);
            }
            Panel::Bt => {
                self.sec_bt(d, x, y, w);
            }
            Panel::DevOut => {
                self.sec_devs(d, x, y, w, false);
            }
            Panel::DevIn => {
                self.sec_devs(d, x, y, w, true);
            }
            Panel::None => {}
        }
        g.pop_clip();
    }

    fn draw_media_card(&self, d: &mut Dr, x: f32, y: f32, w: f32) {
        let m = &self.media;
        d.fill(x, y, w, 84.0, 20.0, card());
        self.art_or_placeholder(d, x + 10.0, y + 10.0, 64.0, 14.0);
        let bx = x + w - 10.0 - 118.0;
        let extra = m.can_shuffle || m.can_repeat;
        // con casuale/ripeti i tasti salgono e sotto compare una riga piccola
        let up = if extra { 11.0 } else { 0.0 };
        d.round(Ic::Prev, bx, y + 25.0 - up, 34.0, 18.0, Act::Prev, m.can_prev || !extra, 0.0);
        d.round(if m.playing { Ic::Pause } else { Ic::Play }, bx + 38.0, y + 21.0 - up, 42.0, 22.0, Act::Play, true, 0.14);
        d.round(Ic::Next, bx + 84.0, y + 25.0 - up, 34.0, 18.0, Act::Next, m.can_next || !extra, 0.0);
        if extra {
            let ry = y + 52.0;
            if m.can_shuffle {
                let c = if m.shuffle { self.accent_c } else { fg().a(0.5) };
                let hot = d.hot(bx + 4.0, ry, 26.0, 26.0);
                if hot {
                    d.circle(bx + 17.0, ry + 13.0, 13.0, ink().a(0.1));
                }
                d.ic(Ic::Shuffle, 14.0, bx + 4.0, ry, 26.0, 26.0, c);
                if m.shuffle {
                    d.circle(bx + 17.0, ry + 25.0, 1.6, self.accent_c);
                }
                d.zone(bx + 4.0, ry, 26.0, 26.0, Act::Shuffle);
            }
            if m.can_repeat {
                let rx = bx + 88.0;
                let c = if m.repeat > 0 { self.accent_c } else { fg().a(0.5) };
                if d.hot(rx, ry, 26.0, 26.0) {
                    d.circle(rx + 13.0, ry + 13.0, 13.0, ink().a(0.1));
                }
                d.ic(if m.repeat == 1 { Ic::RepeatOne } else { Ic::Repeat }, 14.0, rx, ry, 26.0, 26.0, c);
                if m.repeat > 0 {
                    d.circle(rx + 13.0, ry + 25.0, 1.6, self.accent_c);
                }
                d.zone(rx, ry, 26.0, 26.0, Act::Repeat);
            }
        }
        let ix = x + 10.0 + 64.0 + 14.0;
        let iw = bx - 14.0 - ix;
        let (title, artist) = if self.private() { ("In riproduzione", "Modalità privacy") } else { (m.title.as_str(), m.artist.as_str()) };
        if m.dur > 0.0 {
            let top = y + 7.0;
            d.text(title, 14.5, 650, ix, top, iw, 20.0, Al::L, fg());
            d.text(artist, 12.5, 400, ix, top + 22.0, iw, 17.0, Al::L, muted());
            let pos = m.position_now().clamp(0.0, m.dur);
            let hot = m.can_seek && d.hot(ix - 2.0, top + 40.0, iw + 4.0, 20.0);
            let bh = if hot { 6.0 } else { 4.0 };
            d.fill(ix, top + 50.0 - bh / 2.0, iw, bh, bh / 2.0, ink().a(0.16));
            d.fill(ix, top + 50.0 - bh / 2.0, iw * (pos / m.dur) as f32, bh, bh / 2.0, fg());
            if hot {
                d.circle(ix + iw * (pos / m.dur) as f32, top + 50.0, 6.0, Col::WHITE);
            }
            if m.can_seek {
                // clic sulla barra: salta a quel punto
                d.zone(ix, top + 40.0, iw, 20.0, Act::Seek);
            }
            d.text(&sys::fmt_time(pos), 10.5, 400, ix, top + 55.0, 60.0, 14.0, Al::L, muted());
            d.text(&sys::fmt_time(m.dur), 10.5, 400, ix + iw - 60.0, top + 55.0, 60.0, 14.0, Al::R, muted());
        } else {
            d.text(title, 14.5, 650, ix, y + 21.0, iw, 20.0, Al::L, fg());
            d.text(artist, 12.5, 400, ix, y + 43.0, iw, 17.0, Al::L, muted());
        }
    }

    fn draw_volume(&self, d: &mut Dr, x: f32, y: f32, w: f32) {
        d.round(vol_ic(self.muted), x, y, 28.0, 16.0, Act::Mute, true, 0.0);
        let sx = x + 28.0 + 10.0;
        let vw = 28.0;
        let sw = w - 38.0 - 10.0 - vw;
        let v = self.vol.clamp(0.0, 1.0);
        let cy = y + 14.0;
        d.fill(sx, cy - 3.0, sw, 6.0, 3.0, ink().a(0.18));
        d.fill(sx, cy - 3.0, sw * v, 6.0, 3.0, if self.muted { fg().a(0.4) } else { fg() });
        let k = if self.dragging.is_some() { 1.1 } else { 1.0 };
        d.circle(sx + sw * v, cy, 8.0 * k, Col::WHITE);
        d.zone(sx - 8.0, y, sw + 16.0, 28.0, Act::VolSlider);
        d.text(&format!("{}", (v * 100.0).round() as i32), 12.0, 400, x + w - vw, y, vw, 28.0, Al::R, muted());
    }

    fn draw_dev_card(&self, d: &mut Dr, x: f32, y: f32, w: f32, capture: bool, panel: Panel, open_h: f32) {
        d.fill(x, y, w, 36.0 + open_h, 16.0, card());
        if d.hot(x, y, w, 36.0) {
            d.fill(x, y, w, 36.0, 16.0, ink().a(0.06));
        }
        d.ic(if capture { Ic::Mic } else { Ic::Volume }, 16.0, x + 12.0, y, 16.0, 36.0, fg());
        let lx = x + 12.0 + 16.0 + 10.0;
        d.text(if capture { "Entrata" } else { "Uscita" }, 12.5, 600, lx, y, 52.0, 36.0, Al::L, muted());
        let dev = if capture { &self.in_dev } else { &self.out_dev };
        let name = if dev.name.is_empty() { "Nessun dispositivo" } else { &dev.name };
        let nx = lx + 52.0 + 10.0;
        d.text(name, 12.5, 600, nx, y, x + w - 12.0 - 16.0 - 10.0 - nx, 36.0, Al::L, fg());
        let open = self.panel == panel;
        let cx = x + w - 12.0 - 16.0;
        if open {
            d.ic_flip(Ic::Chevron, 16.0, cx, y, 16.0, 36.0, fg().a(0.6));
        } else {
            d.ic(Ic::Chevron, 16.0, cx, y, 16.0, 36.0, fg().a(0.6));
        }
        d.zone(x, y, w, 36.0, Act::Open(panel));
        if open_h > 0.5 {
            self.draw_section(d, panel, x, y + 36.0, w, open_h);
        }
    }

    /// Riquadro della rete: connessione attuale con azioni al volo, poi le reti Wi-Fi da
    /// scegliere (con la password per quelle nuove). Restituisce l'altezza, spazio sopra compreso.
    fn sec_net(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        let list: Vec<_> = self.net.adapters.iter().take(3).collect();
        const ROW: f32 = 46.0;
        let rows = list.len().max(1) as f32;
        let ch = 6.0 + rows * ROW + 8.0 + 30.0 + 12.0;
        let mut total = 14.0 + ch;
        let wifi_rows: Vec<(usize, &crate::net::Wifi)> = self.wifi.iter().enumerate().take(7).collect();
        let open_h = 52.0;
        let msg_h = if self.wifi_msg.is_empty() { 0.0 } else { 26.0 };
        let wifi_h = if self.has_wifi {
            let n = if self.private() { 1.0 } else if self.wifi_err.is_some() { 2.0 } else { wifi_rows.len().max(1) as f32 };
            let extra = if wifi_rows.iter().any(|(_, n)| self.wifi_open.as_deref() == Some(n.ssid.as_str())) { open_h } else { 0.0 };
            12.0 + 24.0 + 6.0 + n * 40.0 + extra + 8.0 + msg_h
        } else {
            0.0
        };
        total += wifi_h;
        if d.g.is_none() {
            return total;
        }
        // --- connessione attuale
        let top = y + 14.0;
        d.fill(x, top, w, ch, 18.0, card());
        let mut ry = top + 6.0;
        if list.is_empty() {
            d.ic(Ic::Offline, 18.0, x + 16.0, ry, 20.0, ROW, muted());
            d.text("Non sei connesso", 13.0, 600, x + 46.0, ry, w - 60.0, ROW, Al::L, fg());
            ry += ROW;
        }
        for (i, a) in list.iter().enumerate() {
            let rx = x + 16.0;
            d.ic(if a.wifi { Ic::Wifi } else { Ic::Ethernet }, 18.0, rx, ry, 20.0, ROW, fg());
            let private = self.private();
            let title = if a.wifi && private { "Wi-Fi".to_string() } else if a.wifi { a.name.clone() } else if a.alias.is_empty() || private { "Cavo di rete".to_string() } else { format!("Cavo di rete · {}", a.alias) };
            let mut sub: Vec<String> = Vec::new();
            if !a.ip.is_empty() {
                sub.push(if private { "IP nascosto".to_string() } else { a.ip.clone() });
            }
            if a.wifi {
                if let Some(q) = self.net.signal {
                    sub.push(format!("segnale {q}%"));
                }
            }
            let tx = rx + 20.0 + 10.0;
            let mut tw = x + w - 16.0 - tx;
            if i == 0 {
                let (tag, c) = if self.net.internet { ("Online", GREEN) } else if self.net.local { ("Senza Internet", RED) } else { ("Offline", RED) };
                let pw = d.tw(tag, 11.0, 700) + 16.0;
                let px = x + w - 14.0 - pw;
                d.fill(px, ry + 12.0, pw, 22.0, 11.0, c.a(0.16));
                d.text(tag, 11.0, 700, px, ry + 12.0, pw, 22.0, Al::C, c);
                tw = px - 10.0 - tx;
            }
            d.text(&title, 13.0, 600, tx, ry + 6.0, tw, 18.0, Al::L, fg());
            d.text(&sub.join(" · "), 11.5, 400, tx, ry + 24.0, tw, 16.0, Al::L, muted());
            ry += ROW;
        }
        // azioni al volo
        let copied = now_s(&self.t0) - self.copied_at < 1.4;
        let ping_label = match (self.ping_busy, self.ping) {
            (true, _) | (false, None) => "Ping…".to_string(),
            (false, Some(Some(ms))) => format!("Ping {ms} ms"),
            (false, Some(None)) => "Nessuna risposta".to_string(),
        };
        let mut acts: Vec<(String, Option<Act>)> = vec![
            (if copied { "Copiato ✓".into() } else { "Copia IP".into() }, self.net.main().filter(|a| !a.ip.is_empty()).map(|_| Act::CopyIp)),
            (ping_label, (!self.ping_busy).then_some(Act::Ping)),
        ];
        if self.wifi.iter().any(|n| n.connected) {
            acts.push(("Disconnetti Wi-Fi".into(), Some(Act::WifiDisconnect)));
        }
        acts.push(("Risolvi problemi".into(), Some(Act::Settings("ms-settings:troubleshoot"))));
        let items: Vec<(String, Option<Act>, bool)> = acts.into_iter().map(|(l, a)| (l, a, false)).collect();
        d.pill_grid(&items, x + 14.0, ry + 8.0, w - 28.0, items.len(), 30.0, self.accent_c);
        if !self.has_wifi {
            return total;
        }
        // --- reti Wi-Fi
        let mut wy = top + ch + 12.0;
        d.text("RETI WI-FI", 11.0, 700, x + 4.0, wy, 200.0, 24.0, Al::L, muted());
        d.round(Ic::Refresh, x + w - 28.0, wy - 2.0, 28.0, 14.0, Act::WifiScan, true, 0.0);
        wy += 24.0 + 6.0;
        let list_h = wifi_h - 12.0 - 24.0 - 6.0 - msg_h;
        d.fill(x, wy, w, list_h, 18.0, card());
        let mut iy = wy + 4.0;
        if self.private() {
            // i nomi delle reti vicine dicono dove sei
            d.text("Reti nascoste in modalità privacy", 12.5, 500, x + 16.0, iy, w - 32.0, 40.0, Al::C, muted());
            return total;
        }
        match self.wifi_err {
            Some(crate::net::WifiErr::Off) => {
                d.text("Il Wi-Fi è spento", 12.5, 500, x + 16.0, iy + 4.0, w - 32.0, 32.0, Al::C, fg());
                let pw = d.pill("Accendi il Wi-Fi", 0.0, 0.0, 30.0, 12.0, None, true).max(160.0);
                d.pill_w("Accendi il Wi-Fi", x + (w - pw) / 2.0, iy + 40.0, pw, 30.0, 12.0, Some(Act::WifiOn), Some(self.accent_c));
                return total;
            }
            Some(crate::net::WifiErr::Denied) => {
                // da Windows 11 24H2 l'elenco delle reti richiede la posizione accesa
                d.text("Windows mostra le reti alle app solo con la posizione attiva", 12.5, 500, x + 16.0, iy + 4.0, w - 32.0, 32.0, Al::C, fg());
                let items = vec![
                    ("Reti di Windows".to_string(), Some(Act::Settings("ms-availablenetworks:")), false),
                    ("Attiva la posizione".to_string(), Some(Act::Settings("ms-settings:privacy-location")), false),
                ];
                d.pill_grid(&items, x + 16.0, iy + 40.0, w - 32.0, 2, 30.0, self.accent_c);
                return total;
            }
            None => {}
        }
        if wifi_rows.is_empty() {
            d.text("Cerco le reti…", 12.5, 400, x + 46.0, iy, w - 60.0, 40.0, Al::L, muted());
        }
        for (i, n) in wifi_rows {
            let ix = x + 6.0;
            let iw = w - 12.0;
            let open = self.wifi_open.as_deref() == Some(n.ssid.as_str());
            let busy = self.wifi_try.as_ref().is_some_and(|t| t.0.ssid == n.ssid);
            let hot = d.hot(ix, iy, iw, 40.0);
            if hot || open {
                d.fill(ix, iy, iw, 40.0 + if open { open_h } else { 0.0 }, 12.0, ink().a(if open { 0.06 } else { 0.08 }));
            }
            // l'icona è più chiara quando il segnale è debole
            let sa = 0.45 + 0.55 * (n.signal as f32 / 100.0);
            d.ic(Ic::Wifi, 16.0, ix + 10.0, iy, 20.0, 40.0, if n.connected { self.accent_c } else { fg().a(sa) });
            let nx = ix + 40.0;
            let (tag, tc) = if busy {
                ("Mi collego…", muted())
            } else if n.connected {
                ("Connessa", self.accent_c)
            } else if n.saved {
                ("Salvata", muted())
            } else {
                ("", muted())
            };
            let tgw = if tag.is_empty() { 0.0 } else { d.tw(tag, 11.5, 600) + 6.0 };
            let lock = if n.secure { 18.0 } else { 0.0 };
            let nw = (iw - 40.0 - 12.0 - tgw - lock - 6.0).max(40.0);
            let name_w = d.tw(&n.ssid, 12.5, 600).min(nw);
            d.text(&n.ssid, 12.5, if n.connected { 650 } else { 500 }, nx, iy, nw, 40.0, Al::L, fg());
            if n.secure {
                d.ic(Ic::Lock, 11.0, nx + name_w + 4.0, iy, 14.0, 40.0, muted());
            }
            if !tag.is_empty() {
                d.text(tag, 11.5, 600, ix + iw - 12.0 - tgw, iy, tgw, 40.0, Al::R, tc);
            }
            if !open {
                d.zone(ix, iy, iw, 40.0, Act::WifiPick(i));
            }
            iy += 40.0;
            if open {
                // password per una rete nuova
                let fx = nx;
                let bw = d.pill("Connetti", 0.0, 0.0, 30.0, 12.0, None, true);
                let cw2 = 30.0;
                let fw = ix + iw - 10.0 - bw - 6.0 - cw2 - 6.0 - fx;
                let focused = self.focus == Some(Field::WifiPass);
                d.fill(fx, iy + 6.0, fw, 32.0, 10.0, ink().a(if focused { 0.14 } else { 0.08 }));
                if focused {
                    d.fill(fx, iy + 6.0, fw, 32.0, 10.0, self.accent_c.a(0.12));
                }
                let shown: String = "•".repeat(self.wifi_pass.chars().count());
                if shown.is_empty() {
                    d.text(if focused { "" } else { "Password" }, 12.5, 400, fx + 12.0, iy + 6.0, fw - 20.0, 32.0, Al::L, muted());
                } else {
                    d.text(&shown, 12.5, 600, fx + 12.0, iy + 6.0, fw - 20.0, 32.0, Al::L, fg());
                }
                if focused && self.caret_on() {
                    let cx = fx + 12.0 + if shown.is_empty() { 0.0 } else { d.tw(&shown, 12.5, 600) + 1.0 };
                    d.fill(cx.min(fx + fw - 8.0), iy + 14.0, 1.5, 16.0, 0.0, fg());
                }
                d.zone(fx, iy + 6.0, fw, 32.0, Act::WifiField);
                d.pill("Connetti", fx + fw + 6.0, iy + 7.0, 30.0, 12.0, (self.wifi_pass.chars().count() >= 8).then_some(Act::WifiConnect), false);
                d.round(Ic::Close, ix + iw - 10.0 - cw2, iy + 7.0, cw2, 11.0, Act::WifiCancel, true, 0.0);
                iy += open_h;
            }
        }
        if !self.wifi_msg.is_empty() {
            d.text(&self.wifi_msg, 12.0, 500, x + 4.0, wy + list_h + 2.0, w - 8.0, 24.0, Al::L, self.accent_c);
        }
        total
    }

    /// Riquadro Bluetooth: interruttore e dispositivi connessi, associati, disponibili.
    fn sec_bt(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        let on = self.radio == Some(true);
        let connected: Vec<&Dev> = self.bt_list.iter().filter(|d| d.paired && d.connected).take(4).collect();
        let paired: Vec<&Dev> = self.bt_list.iter().filter(|d| d.paired && !d.connected).take(5).collect();
        let avail: Vec<&Dev> = self.bt_list.iter().filter(|d| !d.paired && !d.name.trim().is_empty()).take(5).collect();
        const TITLE: f32 = 24.0;
        const ROW: f32 = 44.0;
        const HINT: f32 = 26.0;
        let list_h = if !on {
            HINT
        } else {
            let mut h = 0.0;
            for l in [&connected, &paired] {
                if !l.is_empty() {
                    h += TITLE + l.len() as f32 * ROW;
                }
            }
            h + TITLE + if avail.is_empty() { HINT } else { avail.len() as f32 * ROW }
        };
        let ch = 8.0 + 32.0 + 4.0 + list_h + 4.0 + 4.0 + 28.0 + 8.0;
        let total = 14.0 + ch;
        if d.g.is_none() {
            return total;
        }
        let top = y + 14.0;
        d.fill(x, top, w, ch, 18.0, card());
        // intestazione con interruttore (.switch)
        d.text("Bluetooth", 12.5, 600, x + 16.0, top + 12.0, 200.0, 22.0, Al::L, fg());
        let (sx, sy) = (x + w - 16.0 - 38.0, top + 12.0);
        d.fill(sx, sy, 38.0, 22.0, 11.0, if on { self.accent_c } else { ink().a(0.2) });
        d.circle(if on { sx + 27.0 } else { sx + 11.0 }, sy + 11.0, 8.0, Col::WHITE);
        if self.radio.is_some() {
            d.zone(sx - 6.0, sy - 6.0, 50.0, 34.0, Act::BtRadio);
        }
        let mut ly = top + 8.0 + 32.0 + 4.0;
        if !on {
            let hint = if self.radio.is_none() { "Bluetooth non disponibile" } else { "Bluetooth disattivato" };
            d.text(hint, 11.5, 400, x + 16.0, ly, w - 32.0, HINT, Al::L, muted());
            ly += HINT;
        } else {
            let sections: [(&str, &Vec<&Dev>, u8); 3] = [("CONNESSI", &connected, 0), ("ASSOCIATI", &paired, 1), ("DISPONIBILI", &avail, 2)];
            for (title, list, kind) in sections {
                if list.is_empty() && kind != 2 {
                    continue;
                }
                let tw = d.tw(title, 10.5, 700);
                d.text(title, 10.5, 700, x + 16.0, ly + 8.0, tw + 2.0, 16.0, Al::L, muted());
                if kind == 2 {
                    d.circle(x + 16.0 + tw + 9.0, ly + 16.0, 3.0, self.accent_c);
                }
                ly += TITLE;
                if list.is_empty() {
                    d.text("Ricerca dispositivi nelle vicinanze…", 11.5, 400, x + 16.0, ly, w - 32.0, HINT, Al::L, muted());
                    ly += HINT;
                }
                for dev in list.iter() {
                    let rx = x + 16.0;
                    d.ic(dev_ic(dev), 18.0, rx, ly, 18.0, ROW, if dev.connected { self.accent_c } else { fg() });
                    let busy = self.bt_busy.as_deref() == Some(dev.id.as_str());
                    let (label, act) = match kind {
                        0 => ("Disconnetti", (!dev.le && dev.addr != 0).then(|| Act::BtDisconnect(dev.id.clone(), dev.addr))),
                        1 => ("Connetti", (!dev.le && dev.addr != 0).then(|| Act::BtConnect(dev.id.clone(), dev.addr))),
                        _ => ("Associa", Some(Act::BtPair(dev.id.clone()))),
                    };
                    let (label, act) = if busy { ("Attendi…", None) } else { (label, act) };
                    let pw = d.pill(label, 0.0, 0.0, 25.0, 11.5, None, true);
                    let px = x + w - 16.0 - pw;
                    let show_pill = busy || act.is_some();
                    if show_pill {
                        d.pill(label, px, ly + 9.5, 25.0, 11.5, act, false);
                    }
                    let tx = rx + 18.0 + 10.0;
                    let tw = if show_pill { px - 10.0 - tx } else { x + w - 16.0 - tx };
                    let sub = match kind {
                        0 => "Connesso",
                        1 => "Associato",
                        _ => "Nuovo dispositivo",
                    };
                    d.text(&dev.name, 12.5, 600, tx, ly + 5.0, tw, 18.0, Al::L, fg());
                    d.text(sub, 11.5, 400, tx, ly + 23.0, tw, 16.0, Al::L, muted());
                    ly += ROW;
                }
            }
        }
        let label = "Impostazioni Bluetooth";
        let pw = d.pill(label, 0.0, 0.0, 28.0, 12.0, None, true);
        d.pill(label, x + (w - pw) / 2.0, ly + 8.0, 28.0, 12.0, Some(Act::Settings("ms-settings:bluetooth")), false);
        total
    }

    /// Elenco dei dispositivi audio sotto la riga Uscita / Entrata.
    fn sec_devs(&self, d: &mut Dr, x: f32, y: f32, w: f32, capture: bool) -> f32 {
        const ITEM: f32 = 33.0;
        let n = self.dev_list.len().min(8).max(1) as f32;
        let total = n * ITEM + 6.0;
        if d.g.is_none() {
            return total;
        }
        let cur = if capture { &self.in_dev.id } else { &self.out_dev.id };
        if self.dev_list.is_empty() {
            d.text("Nessun dispositivo", 12.5, 400, x + 46.0, y, w - 58.0, ITEM, Al::L, muted());
        }
        let mut iy = y;
        for (i, dev) in self.dev_list.iter().enumerate().take(8) {
            let ix = x + 6.0;
            let iw = w - 12.0;
            let hot = d.hot(ix, iy, iw, ITEM);
            if hot {
                d.fill(ix, iy, iw, ITEM, 10.0, ink().a(0.08));
            }
            let sel = &dev.id == cur;
            if sel {
                d.circle(ix + 18.0 + 3.5, iy + ITEM / 2.0, 3.5, self.accent_c);
            }
            d.text(&dev.name, 12.5, if sel { 600 } else { 400 }, ix + 40.0, iy, iw - 52.0, ITEM, Al::L, if sel || hot { fg() } else { muted() });
            d.zone(ix, iy, iw, ITEM, Act::PickDev(i));
            iy += ITEM;
        }
        total
    }

    // ---------- eventi ----------

    pub fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_APP_FRAME => self.on_frame(),
            crate::WM_APP_CHECK => {
                self.check_cover();
                self.check_lang();
            }
            WM_TIMER => self.on_timer(wp.0),
            WM_CHAR => {
                if let Some(c) = char::from_u32(wp.0 as u32) {
                    self.on_char(c);
                }
            }
            WM_ACTIVATE => {
                if wp.0 & 0xFFFF == 0 && self.focus.is_some() {
                    // clic altrove: la tastiera torna alle altre app
                    self.blur();
                    if !self.hovered {
                        unsafe {
                            SetTimer(self.hwnd, T_LEAVE, 350, None);
                        }
                    }
                }
            }
            WM_MOUSEMOVE => self.on_mouse_move(lp),
            WM_MOUSELEAVE => self.on_mouse_leave(),
            WM_LBUTTONDOWN => self.on_down(lp),
            WM_LBUTTONUP => self.on_up(lp),
            WM_MOUSEWHEEL => {
                let delta = ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as f32 / 120.0;
                self.on_wheel(delta);
            }
            WM_RBUTTONUP => {
                self.mouse = self.pt(lp);
                match self.zone_at(self.mouse).map(|i| self.zones[i].1.clone()) {
                    Some(Act::Tray(k)) => self.tray_click(k, 1),
                    _ => unsafe {
                        let _ = PostMessageW(self.hwnd, crate::WM_APP_MENU, WPARAM(0), LPARAM(0));
                    },
                }
            }
            WM_MBUTTONUP => {
                self.mouse = self.pt(lp);
                if let Some(Act::Tray(k)) = self.zone_at(self.mouse).map(|i| self.zones[i].1.clone()) {
                    self.tray_click(k, 2);
                }
            }
            WM_SETCURSOR => {
                if (lp.0 & 0xFFFF) as u32 == HTCLIENT {
                    let hand = self.hover_zone.is_some();
                    unsafe {
                        if let Ok(c) = LoadCursorW(None, if hand { IDC_HAND } else { IDC_ARROW }) {
                            SetCursor(c);
                        }
                    }
                    return Some(LRESULT(1));
                }
                return None;
            }
            WM_POWERBROADCAST => {
                let b = sys::battery();
                if b != self.battery {
                    self.battery = b;
                    self.request_frame();
                }
                return Some(LRESULT(1));
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED => self.reposition(),
            WM_DEVICECHANGE => {
                const DBT_DEVNODES_CHANGED: usize = 7;
                if !self.main {
                    return Some(LRESULT(1));
                }
                if wp.0 == DBT_DEVNODES_CHANGED {
                    // chiavetta Bluetooth (ri)attaccata: ci si iscrive di nuovo agli avvisi
                    if self.bt_hci.is_none() {
                        self.bt_hci = crate::bt::Hci::register(self.hwnd);
                        if self.bt_hci.is_some() {
                            self.bt.refresh();
                        }
                    }
                } else {
                    match crate::bt::hci_msg(wp, lp) {
                        crate::bt::HciMsg::Link => self.bt_refresh_soon(),
                        crate::bt::HciMsg::Gone => self.bt_hci = None,
                        crate::bt::HciMsg::Other => {}
                    }
                }
                return Some(LRESULT(1));
            }
            WM_HOTKEY => {
                let id = wp.0 as i32 - crate::soundboard::HOTKEY_BASE;
                if (0..crate::soundboard::MAX_SOUNDS as i32).contains(&id) {
                    self.play_sound(id as usize, true);
                }
                if wp.0 as i32 == crate::clip::HOTKEY_ID {
                    crate::clip::save();
                }
            }
            m if m == crate::glass::msg() => {
                // è cambiato qualcosa dietro il vetro
                if crate::glass::pump(self.hwnd) {
                    self.render_glass();
                }
            }
            m if m == crate::clip::msg() => {
                // clip salvata o problema
                if let Some(t) = crate::clip::take_note() {
                    self.show_note(Ic::Clip, t, if wp.0 == 1 { 2500 } else { 5000 });
                }
                self.request_frame();
            }
            m if m == crate::soundboard::msg() => {
                // dalle Impostazioni (prova di un suono)
                if wp.0 == usize::MAX {
                    crate::soundboard::stop();
                } else {
                    self.sounds = crate::soundboard::load();
                    self.play_sound(wp.0, false);
                }
            }
            crate::dock::WM_ISLAND_REVEAL => {
                // la barra unita è comparsa dal bordo: compare anche l'isola (del suo monitor)
                if wp.0 != 0 && wp.0 as isize != self.mon.0 as isize {
                    return Some(LRESULT(0));
                }
                if self.covered && !self.revealed && !(self.game) && !sys::in_game() {
                    self.edge_n = 0;
                    self.revealed = true;
                    self.update_visibility();
                    unsafe {
                        SetTimer(self.hwnd, T_LEAVE, 1500, None);
                    }
                }
                return Some(LRESULT(0));
            }
            crate::dock::WM_ISLAND_SLOT => {
                // la barra unita è cambiata (lunghezza, comparsa): l'isola si rimette al suo posto
                if self.place() {
                    self.targets();
                }
                return Some(LRESULT(0));
            }
            m if m == crate::cfg_msg() => {
                // la finestra Impostazioni ha cambiato qualcosa
                crate::cfg::reload();
                crate::gfx::set_text_family(&crate::cfg::font());
                self.refresh_voice();
                crate::weather::refresh();
                self.accent_c = col3(sys::accent());
                self.reposition();
                self.check_cover();
                // suoni e tasti della soundboard
                self.sounds = crate::soundboard::load();
                crate::soundboard::register_hotkeys(self.hwnd);
                self.clip_apply();
                if crate::cfg::get().island_anim != self.last_anim && self.window_shown {
                    // anteprima: l'isola rifà la comparsa con l'animazione appena scelta
                    self.prep_appear();
                }
                self.targets();
                self.request_frame();
                crate::dock::apply();
                sys::capture_affinity_all();
                crate::glass::resnap();
                self.glass_sync();
            }
            WM_SETTINGCHANGE => {
                // colore d'accento di Windows cambiato
                let a = col3(sys::accent());
                if a != self.accent_c {
                    self.accent_c = a;
                    self.request_frame();
                }
                if wp.0 as u32 == SPI_SETWORKAREA.0 {
                    self.reposition();
                }
                return None;
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    pub fn on_event(&mut self, ev: Ev) {
        match ev {
            Ev::Media(_) if self.selftest.is_some() && std::env::var("DI_FAKE_MEDIA").is_ok() => {}
            Ev::Media(m) => {
                let visible_change = !self.media.same_visible(&m);
                let compact_change = (self.media.present && self.media.playing) != (m.present && m.playing);
                let new_ptr = m.art.as_ref().map(|a| Arc::as_ptr(a) as usize).unwrap_or(0);
                if new_ptr != self.art_ptr {
                    self.art_ptr = new_ptr;
                    self.art = match (&m.art, &self.g) {
                        (Some(a), Some(g)) => g.bitmap_from_pbgra(ART_PX, ART_PX, &a.px),
                        _ => None,
                    };
                }
                if !self.media.present && m.present {
                    self.primary_pref = Some(Live::Media);
                }
                let src_change = self.media.sources.len() != m.sources.len();
                let keep: std::collections::HashSet<usize> = m.sources.iter().filter_map(|x| x.4.as_ref().map(|a| Arc::as_ptr(a) as usize)).collect();
                self.src_art.retain(|k, _| keep.contains(k));
                if let Some(g) = &self.g {
                    for x in &m.sources {
                        if let Some(a) = &x.4 {
                            let k = Arc::as_ptr(a) as usize;
                            if !self.src_art.contains_key(&k) {
                                if let Some(b) = g.bitmap_from_pbgra(ART_PX, ART_PX, &a.px) {
                                    self.src_art.insert(k, b);
                                }
                            }
                        }
                    }
                }
                self.media = m;
                self.update_progress_timer();
                if src_change {
                    self.targets();
                }
                if compact_change || (visible_change && self.mode == Mode::Expanded) {
                    self.targets();
                } else if visible_change || self.mode == Mode::Expanded {
                    self.request_frame();
                }
                if compact_change && self.mode == Mode::Compact {
                    self.crossfade();
                }
            }
            Ev::Volume { vol, muted, external } => {
                let changed = (vol - self.vol).abs() > 0.004 || muted != self.muted;
                self.vol = vol;
                self.muted = muted;
                if !changed {
                    return;
                }
                let interacting = self.hovered && matches!(self.mode, Mode::Quick | Mode::Expanded);
                if external && !interacting && self.dragging.is_none() {
                    self.show_osd(vol_ic(muted), if muted { "Muto" } else { "Volume" }.to_string(), Some(vol));
                } else {
                    self.request_frame();
                }
            }
            Ev::AudioDevices => {
                if let Some(a) = self.audio.as_mut() {
                    a.bind();
                    let (v, m) = a.get();
                    self.vol = v;
                    self.muted = m;
                    self.out_dev = a.default_device(false);
                    self.in_dev = a.default_device(true);
                    if matches!(self.panel, Panel::DevOut | Panel::DevIn) {
                        self.dev_list = a.devices(self.panel == Panel::DevIn);
                    }
                }
                self.targets();
            }
            Ev::Net => unsafe {
                SetTimer(self.hwnd, T_NET, 400, None);
            },
            Ev::Bt => {
                let list = self.bt.snapshot();
                let t = now_s(&self.t0);
                let mut osd = None;
                for dev in list.iter().filter(|d| d.paired) {
                    let was = self.bt_known.insert(dev.id.clone(), dev.connected);
                    if let Some(was) = was {
                        if was != dev.connected {
                            if self.bt_busy.as_deref() == Some(dev.id.as_str()) {
                                self.bt_busy = None;
                            }
                            if t > self.bt_quiet_until {
                                osd = Some((dev_ic(dev), format!("{} {}", dev.name, if dev.connected { "connesso" } else { "disconnesso" })));
                            }
                        }
                    }
                }
                let changed = list != self.bt_list;
                self.bt_list = list;
                if let Some((g, s)) = osd {
                    self.show_osd(g, s, None);
                } else if changed {
                    if self.panel == Panel::Bt || self.mode == Mode::Sub(crate::cfg::IT_BT) {
                        self.targets();
                    } else {
                        self.request_frame();
                    }
                }
            }
            Ev::BtPaired(ok) => {
                self.bt_busy = None;
                if !ok {
                    self.show_osd(Ic::Bluetooth, "Associazione non riuscita".to_string(), None);
                }
                self.request_frame();
            }
            Ev::Wifi(list) => {
                let err = list.as_ref().err().copied();
                let list = list.unwrap_or_default();
                if err != self.wifi_err {
                    self.wifi_err = err;
                    self.targets();
                    self.request_frame();
                }
                if let Some((n, _)) = &self.wifi_try {
                    if list.iter().any(|w| w.ssid == n.ssid && w.connected) {
                        self.wifi_try = None;
                        self.wifi_msg.clear();
                        self.net = crate::net::query();
                    }
                }
                if list != self.wifi {
                    self.wifi = list;
                    self.targets();
                    self.request_frame();
                }
            }
            Ev::Scan(e) => self.on_scan(e),
            Ev::Translated(seq, r, det) => {
                if seq == self.tr.seq {
                    self.tr.busy = false;
                    self.tr.detected = det;
                    match r {
                        Ok(t) => {
                            self.tr.out = t;
                            self.tr.err.clear();
                        }
                        Err(e) => self.tr.err = e,
                    }
                    self.targets();
                    self.request_frame();
                }
            }
            Ev::Ping(r) => {
                self.ping = Some(r);
                self.ping_busy = false;
                self.request_frame();
            }
            Ev::Weather => {
                self.weather = crate::weather::get();
                self.targets();
                self.request_frame();
            }
            Ev::Tray => {
                self.tray = crate::tray::snapshot();
                self.sync_tray_bmps();
                if self.mode == Mode::Expanded {
                    self.targets();
                }
            }
            Ev::Radio(r) => {
                let had = self.radio;
                self.radio = r;
                if had != r {
                    if self.main && r.is_some() && self.bt_hci.is_none() {
                        self.bt_hci = crate::bt::Hci::register(self.hwnd);
                    }
                    if had.is_some() {
                        self.bt_refresh_soon();
                    }
                }
                if had.is_some() && r.is_some() && had != r {
                    let on = r == Some(true);
                    self.show_osd(Ic::Bluetooth, if on { "Bluetooth attivato" } else { "Bluetooth disattivato" }.to_string(), None);
                } else {
                    self.targets();
                }
            }
        }
    }

    /// Avviso sull'isola che non dipende dalle impostazioni degli avvisi (es. antivirus).
    /// `ms` = 0: resta finché non arriva il prossimo.
    fn show_note(&mut self, glyph: Ic, text: String, ms: u32) {
        self.osd = (glyph, text, None);
        self.check_cover();
        unsafe {
            if ms > 0 {
                SetTimer(self.hwnd, T_OSD, ms, None);
            } else {
                let _ = KillTimer(self.hwnd, T_OSD);
            }
        }
        if self.mode == Mode::Osd {
            self.targets();
            self.request_frame();
        } else {
            self.set_mode(Mode::Osd);
            self.update_visibility();
        }
    }

    fn on_scan(&mut self, e: crate::scan::ScanEv) {
        use crate::scan::ScanEv;
        match e {
            ScanEv::Hover(true) => {
                if !self.scanning {
                    self.show_note(Ic::Shield, "Rilascia per l'analisi antivirus".into(), 0);
                }
            }
            ScanEv::Hover(false) => {
                if !self.scanning && self.mode == Mode::Osd {
                    self.set_mode(if self.hovered { Mode::Quick } else { Mode::Compact });
                    self.update_visibility();
                }
            }
            ScanEv::Started(name) => {
                self.scanning = true;
                self.show_note(Ic::Shield, format!("Analisi antivirus: {name}…"), 0);
            }
            ScanEv::Busy => self.show_note(Ic::Shield, "C'è già un'analisi in corso".into(), 2500),
            ScanEv::Done(name, threats) => {
                self.scanning = false;
                if threats.is_empty() {
                    self.show_note(Ic::Check, format!("Nessuna minaccia: {name}"), 4000);
                } else {
                    let what = if threats.len() == 1 { threats[0].clone() } else { format!("{} minacce", threats.len()) };
                    self.show_note(Ic::Shield, format!("Trovato {what} in {name}"), 9000);
                    // i dettagli (e la quarantena) sono nella cronologia di Sicurezza di Windows
                    sys::open_uri("windowsdefender://threat/");
                }
            }
            ScanEv::Failed(e) => {
                self.scanning = false;
                self.show_note(Ic::Shield, format!("Analisi non riuscita: {e}"), 5000);
            }
        }
    }

    fn show_osd(&mut self, glyph: Ic, text: String, value: Option<f32>) {
        let cf = crate::cfg::get();
        let allowed = if value.is_some() { cf.osd_volume } else { cf.osd_conn };
        if !allowed && self.selftest.is_none() {
            return;
        }
        self.osd = (glyph, text, value);
        // il gioco potrebbe essere partito da meno di un secondo
        self.check_cover();
        if self.hovered && matches!(self.mode, Mode::Quick | Mode::Expanded | Mode::Vol | Mode::Sub(_)) {
            self.request_frame();
            return;
        }
        unsafe {
            SetTimer(self.hwnd, T_OSD, 1600, None);
        }
        if self.mode == Mode::Osd {
            self.request_frame();
        } else {
            self.set_mode(Mode::Osd);
            self.update_visibility();
        }
    }

    fn update_progress_timer(&self) {
        let need = matches!(self.mode, Mode::Expanded | Mode::Quick) && self.media.present && self.media.playing && self.media.dur > 0.0;
        unsafe {
            if need {
                SetTimer(self.hwnd, T_PROGRESS, 1000, None);
            } else {
                let _ = KillTimer(self.hwnd, T_PROGRESS);
            }
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            T_CLOCK => {
                self.clock = sys::clock();
                unsafe {
                    SetTimer(self.hwnd, T_CLOCK, self.clock.secs_to_next_minute * 1000 + 30, None);
                }
                if self.window_shown {
                    self.request_frame();
                }
            }
            T_POLL => {
                self.check_cover();
                self.check_lang();
                self.glass_sync();
                self.poll_n = self.poll_n.wrapping_add(1);
                if self.poll_n % 2 == 0 && self.sys_needed() && self.sysmon.sample() {
                    self.request_frame();
                }
            }
            T_BENCH => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_BENCH);
                }
                // come la rotellina: 6 scatti a 70 ms l'uno dall'altro
                let h = self.hwnd.0 as isize;
                std::thread::spawn(move || {
                    for _ in 0..6 {
                        unsafe {
                            let _ = PostMessageW(HWND(h as *mut _), WM_MOUSEWHEEL, WPARAM(((-120i16 as u16 as usize) << 16) as usize), LPARAM(0));
                        }
                        std::thread::sleep(std::time::Duration::from_millis(70));
                    }
                });
                self.bench.push((now_s(&self.t0), 0.0, 0.0));
            }
            T_TIMER => self.on_timer_tick(),
            T_GLASS => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_GLASS);
                }
                // luminosità dietro il vetro: si ridisegna solo se il testo cambia colore
                match crate::glass::poll(self.hwnd) {
                    (None, _) => unsafe {
                        SetTimer(self.hwnd, T_GLASS, 20, None);
                    },
                    (Some(changed), copy) => {
                        if changed || copy {
                            self.render_glass();
                        }
                        if changed {
                            self.request_frame();
                        }
                    }
                }
            }
            T_BTREF => {
                self.bt.refresh();
                self.bt_ref_n = self.bt_ref_n.saturating_sub(1);
                unsafe {
                    if self.bt_ref_n > 0 {
                        // seconda lettura: i profili (A2DP…) si sistemano qualche secondo dopo
                        SetTimer(self.hwnd, T_BTREF, 3500, None);
                    } else {
                        let _ = KillTimer(self.hwnd, T_BTREF);
                    }
                }
            }
            T_SOUNDERR => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_SOUNDERR);
                }
                if let Some(e) = crate::soundboard::take_error() {
                    self.show_note(Ic::Pad, e, 4000);
                }
                // il pallino e "Ferma" seguono il suono finché suona
                if crate::soundboard::playing() > 0 {
                    unsafe {
                        SetTimer(self.hwnd, T_SOUNDERR, 500, None);
                    }
                }
                self.request_frame();
            }
            T_CARET => {
                if self.focus.is_none() {
                    unsafe {
                        let _ = KillTimer(self.hwnd, T_CARET);
                    }
                }
                self.request_frame();
            }
            T_TR => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_TR);
                }
                self.tr_start();
            }
            T_WIFI => {
                // l'elenco delle reti resta aggiornato mentre è aperto
                if self.mode == Mode::Sub(crate::cfg::IT_NET) || (self.mode == Mode::Expanded && self.panel == Panel::Net) {
                    self.load_wifi(false);
                } else {
                    unsafe {
                        let _ = KillTimer(self.hwnd, T_WIFI);
                    }
                }
            }
            T_WIFICHK => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_WIFICHK);
                }
                if let Some((n, created)) = self.wifi_try.take() {
                    let ok = crate::net::wifi_list().unwrap_or_default().iter().any(|w| w.ssid == n.ssid && w.connected);
                    if !ok {
                        if created {
                            // profilo nuovo che non funziona: probabilmente la password è sbagliata
                            crate::net::wifi_forget(&n);
                            self.wifi_msg = format!("Non riesco a collegarmi a {}: la password è giusta?", n.ssid);
                        } else {
                            self.wifi_msg = format!("Non riesco a collegarmi a {}", n.ssid);
                        }
                    }
                    self.load_wifi(false);
                    self.targets();
                    self.request_frame();
                }
            }
            T_COPIED => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_COPIED);
                }
                self.request_frame();
            }
            T_TIP => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_TIP);
                }
                let on = self.mode == Mode::Quick && self.hover_zone.and_then(|i| self.zones.get(i)).is_some_and(|z| self.tip_text(&z.1).is_some());
                if on != self.tip_on {
                    self.tip_on = on;
                    self.request_frame();
                }
            }
            T_HOLD => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_HOLD);
                }
                if self.pressed == Some(Act::Mute) && self.mode == Mode::Quick {
                    // tenuto premuto: niente muto, si apre il volume rapido
                    self.pressed = None;
                    self.set_mode(Mode::Vol);
                }
            }
            T_REVEAL => {
                let mut pt = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut pt);
                }
                let mut wr = RECT::default();
                unsafe {
                    let _ = GetWindowRect(self.hwnd, &mut wr);
                }
                let isl = self.island();
                let cx = wr.left + (isl.cx() * self.scale) as i32;
                let cy = wr.top + (isl.cy() * self.scale) as i32;
                let half = (170.0 * self.scale) as i32;
                let m = self.mon_rect;
                // unita alla barra: compare con lei, da tutto il bordo dello schermo
                let half = if crate::dock::merged() { i32::MAX / 4 } else { half };
                let in_x = pt.x >= m.left && pt.x < m.right;
                let in_y = pt.y >= m.top && pt.y < m.bottom;
                let at_edge = match iedge() {
                    EDGE_BOTTOM => in_x && pt.y >= m.bottom - 2 && (pt.x - cx).abs() <= half,
                    EDGE_LEFT => in_y && pt.x <= m.left + 1 && (pt.y - cy).abs() <= half,
                    EDGE_RIGHT => in_y && pt.x >= m.right - 2 && (pt.y - cy).abs() <= half,
                    _ => in_x && pt.y <= m.top + 1 && (pt.x - cx).abs() <= half,
                };
                self.edge_n = if at_edge { self.edge_n.saturating_add(1) } else { 0 };
                // mezzo secondo sul bordo: passarci per caso (nella lobby di un gioco) non la apre
                let need = [1u8, 3, 5, 10][crate::cfg::get().island_trigger.min(3) as usize];
                if self.edge_n >= need && !sys::in_game() {
                    self.edge_n = 0;
                    self.revealed = true;
                    self.update_visibility();
                    unsafe {
                        SetTimer(self.hwnd, T_LEAVE, 1500, None);
                    }
                    if crate::dock::merged() {
                        // unite: compare anche la barra
                        crate::dock::reveal_with_island(self.mon);
                    }
                }
            }
            T_LEAVE => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_LEAVE);
                }
                // dopo un clic su un'app in background resta aperta finché il suo menu è aperto
                if !self.hovered && now_s(&self.t0) < self.tray_hold && self.tray_menu_open() {
                    unsafe {
                        SetTimer(self.hwnd, T_LEAVE, 400, None);
                    }
                    return;
                }
                if !self.hovered && self.focus.is_some() {
                    // si sta scrivendo: l'isola resta aperta finché ha la tastiera
                    return;
                }
                if !self.hovered && crate::dock::merged() && crate::dock::cursor_near(self.mon) {
                    // unita alla barra: resta finché il cursore è sulla barra o sul bordo
                    unsafe {
                        SetTimer(self.hwnd, T_LEAVE, 500, None);
                    }
                    return;
                }
                if !self.hovered && self.dragging.is_none() {
                    self.revealed = false;
                    if self.mode != Mode::Osd {
                        self.set_mode(Mode::Compact);
                    }
                    self.update_visibility();
                }
            }
            T_OSD => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_OSD);
                }
                if self.mode == Mode::Osd {
                    self.set_mode(if self.hovered { Mode::Quick } else { Mode::Compact });
                    self.update_visibility();
                }
            }
            T_PROGRESS => {
                if self.window_shown {
                    self.request_frame();
                }
            }
            T_NET => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_NET);
                }
                let n = crate::net::query();
                if n != self.net {
                    let lost = self.net.internet && !n.internet;
                    let back = !self.net.internet && n.internet;
                    self.net = n;
                    if self.net_ready && lost {
                        self.show_osd(Ic::Offline, "Connessione a Internet persa".to_string(), None);
                    } else if self.net_ready && back {
                        let name = self.net.main().map(|a| a.name.clone()).unwrap_or_default();
                        self.show_osd(self.net_ic(), format!("Connesso · {name}"), None);
                    } else {
                        self.targets();
                    }
                }
            }
            T_LANG => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_LANG);
                }
                self.check_lang();
            }
            T_BUSY => {
                unsafe {
                    let _ = KillTimer(self.hwnd, T_BUSY);
                }
                self.bt_busy = None;
                self.request_frame();
            }
            T_SELFTEST => self.write_selftest(),
            T_CYCLE => {
                let m = if self.mode == Mode::Compact { if std::env::var("DI_CYCLE").ok().as_deref() == Some("exp") { Mode::Expanded } else { Mode::Quick } } else { Mode::Compact };
                let t = std::time::Instant::now();
                self.set_mode(m);
                perf_max(6, t.elapsed().as_micros() as u64);
            }
            _ => {}
        }
    }

    /// Diagnostica per lo sviluppo (`--selftest file`): scrive lo stato e chiude.
    fn write_selftest(&mut self) {
        let mut o = String::new();
        {
            let g = |i: usize| PERF[i].load(std::sync::atomic::Ordering::Relaxed);
            o += &format!("avvio {}\n", crate::TRACE.lock().map(|t| t.clone()).unwrap_or_default());
            o += &format!("perf isola_fotogrammi={} isola_ms={:.1} barra_fotogrammi={} barra_ms={:.1} riposizionamenti={} max_fotogramma_ms={:.1} max_apertura_ms={:.1} max_barra_ms={:.1} scatti={} max_pausa_ms={:.1}\n", g(0), g(1) as f64 / 1000.0, g(2), g(3) as f64 / 1000.0, g(4), g(5) as f64 / 1000.0, g(6) as f64 / 1000.0, g(7) as f64 / 1000.0, g(8), g(9) as f64 / 1000.0);
        }
        unsafe {
            let mut r = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut r);
            o += &format!("gfx={} scale={} window_shown={} visible={} rect={},{},{},{}\n", self.g.is_some(), self.scale, self.window_shown, IsWindowVisible(self.hwnd).as_bool(), r.left, r.top, r.right, r.bottom);
            let isl = self.island();
            let inside = POINT { x: r.left + (isl.cx() * self.scale) as i32, y: r.top + ((isl.y + 10.0) * self.scale) as i32 };
            let outside = POINT { x: r.left + 4, y: r.top + (300.0 * self.scale) as i32 };
            o += &format!("island={:?} mode={:?} covered={}\n", isl, self.mode, self.covered);
            o += &format!("hit_inside_is_us={} hit_outside_is_us={}\n", WindowFromPoint(inside) == self.hwnd, WindowFromPoint(outside) == self.hwnd);
        }
        o += &format!("media present={} playing={} title={:?} artist={:?} art={} dur={:.0}\n", self.media.present, self.media.playing, self.media.title, self.media.artist, self.art.is_some(), self.media.dur);
        o += &format!("audio={} vol={:.2} muted={} out={:?} in={:?}\n", self.audio.is_some(), self.vol, self.muted, self.out_dev.name, self.in_dev.name);
        o += &format!("net internet={} adapters={:?} signal={:?}\n", self.net.internet, self.net.adapters.iter().map(|a| format!("{} [{}] {} gw {}", a.name, a.alias, a.ip, a.gw)).collect::<Vec<_>>(), self.net.signal);
        o += &format!("radio={:?} hci={} watch={} bt={:?}\n", self.radio, self.bt_hci.is_some(), self.bt.watching(), self.bt_list.iter().map(|d| format!("{} paired={} conn={} major={} le={} addr={:x}", d.name, d.paired, d.connected, d.major, d.le, d.addr)).collect::<Vec<_>>());
        o += &format!("lang={} layouts={} battery={:?} clock={} {}\n", self.lang, self.layouts.len(), self.battery, self.clock.hm, self.clock.date);
        o += &format!("tray {}\n", crate::tray::debug());
        o += &format!("glass {}\n", crate::glass::debug());
        {
            let isl = self.island();
            o += &format!("edge isola={} barra={} unite={} anchor={:.0} lift={:.1} bar={:?} isola=({:.0},{:.0},{:.0},{:.0}) win={:?}\n", iedge(), crate::cfg::get().dock_edge, crate::dock::merged(), self.anchor, self.lift.pos, self.bar_depth, isl.x, isl.y, isl.w, isl.h, self.win_px);
            let mut wr = RECT::default();
            unsafe {
                let _ = GetWindowRect(self.hwnd, &mut wr);
            }
            let d = crate::dock::first_rect().unwrap_or_default();
            o += &format!("wins isola={},{},{},{} barra={},{},{},{}\n", wr.left, wr.top, wr.right, wr.bottom, d.left, d.top, d.right, d.bottom);
        }
        o += &format!("dock {}\n", crate::dock::debug());
        if !self.bench.is_empty() {
            let mut prev = self.bench[0].0;
            for (t, ms, pos) in &self.bench {
                o += &format!("frame dt={:.1}ms render={:.2}ms pos={:.2}\n", (t - prev) * 1000.0, ms, pos);
                prev = *t;
            }
        }
        if let Some(v) = std::env::var("DI_ISCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
            self.scroll = Glide::new(v.min(self.scroll_max), SCROLL_DUR);
        }
        self.snap_req = true;
        self.render();
        self.snap_req = false;
        if let Some(p) = &self.selftest {
            let _ = std::fs::write(p, o);
            if let Some((w, h, px)) = &self.snap {
                let mut b = Vec::with_capacity(px.len() + 8);
                b.extend_from_slice(&w.to_le_bytes());
                b.extend_from_slice(&h.to_le_bytes());
                b.extend_from_slice(px);
                let _ = std::fs::write(format!("{p}.bgra"), b);
            }
            if let Some((w, h, px)) = crate::dock::snapshot() {
                let mut b = Vec::with_capacity(px.len() + 8);
                b.extend_from_slice(&w.to_le_bytes());
                b.extend_from_slice(&h.to_le_bytes());
                b.extend_from_slice(&px);
                let _ = std::fs::write(format!("{p}.dock.bgra"), b);
            }
            let glass = [(self.g.as_ref().and_then(|g| g.glass_pixels()), "glass"), (crate::dock::glass_snapshot(), "dock.glass")];
            for (shot, name) in glass {
                if let Some((w, h, px)) = shot {
                    let mut b = Vec::with_capacity(px.len() + 8);
                    b.extend_from_slice(&w.to_le_bytes());
                    b.extend_from_slice(&h.to_le_bytes());
                    b.extend_from_slice(&px);
                    let _ = std::fs::write(format!("{p}.{name}.bgra"), b);
                }
            }
        }
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }

    fn check_cover(&mut self) {
        let c = self.selftest.is_none() && crate::cfg::get().hide_fullscreen && sys::covered(self.hwnd, self.mon, &self.mon_rect);
        let g = c && sys::in_game();
        if g != self.game {
            self.game = g;
            if g {
                self.revealed = false;
                self.hovered = false;
                self.set_mode(Mode::Compact);
            }
            self.update_visibility();
        }
        if c != self.covered {
            self.covered = c;
            if !c {
                self.revealed = false;
            } else if self.hovered {
                self.revealed = true;
            }
            self.update_visibility();
        }
    }

    fn check_lang(&mut self) {
        let l = sys::current_layout();
        let list = sys::layouts();
        if l != self.layout || list != self.layouts {
            self.layout = l;
            self.layouts = list;
            self.lang = sys::layout_label(l, &self.layouts);
            if self.window_shown {
                self.request_frame();
            }
        }
    }

    // ---------- mouse ----------

    fn pt(&self, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
        (x / self.scale, y / self.scale)
    }

    fn zone_at(&self, p: (f32, f32)) -> Option<usize> {
        self.zones.iter().rposition(|(r, _)| r.contains(p.0, p.1))
    }

    fn on_mouse_move(&mut self, lp: LPARAM) {
        self.mouse = self.pt(lp);
        if !self.hovered {
            self.hovered = true;
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
                let _ = KillTimer(self.hwnd, T_LEAVE);
            }
            if self.covered {
                self.revealed = true;
            }
        }
        // sui cerchi ai lati l'isola resta com'è
        if matches!(self.mode, Mode::Compact | Mode::Osd) && self.island().contains(self.mouse.0, self.mouse.1) {
            unsafe {
                let _ = KillTimer(self.hwnd, T_OSD);
            }
            self.set_mode(Mode::Quick);
        }
        if let Some(r) = self.dragging {
            self.set_vol_from(r);
        }
        let hz = self.zone_at(self.mouse);
        if hz != self.hover_zone || hz.map(|i| self.zones[i].1 == Act::VolSlider).unwrap_or(false) {
            self.hover_zone = hz;
            self.tip_hover();
            self.request_frame();
        }
    }

    fn on_mouse_leave(&mut self) {
        self.hovered = false;
        self.hover_zone = None;
        self.tip_on = false;
        unsafe {
            let _ = KillTimer(self.hwnd, T_TIP);
        }
        self.request_frame();
        if self.dragging.is_none() {
            unsafe {
                SetTimer(self.hwnd, T_LEAVE, 350, None);
            }
        }
    }

    fn on_down(&mut self, lp: LPARAM) {
        self.mouse = self.pt(lp);
        self.pressed = None;
        if let Some(i) = self.zone_at(self.mouse) {
            let (r, a) = self.zones[i].clone();
            if a == Act::VolSlider {
                self.dragging = Some(r);
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.set_vol_from(r);
                return;
            }
            if a == Act::Seek {
                self.seek_from(r);
                return;
            }
            if a == Act::Mute && self.mode == Mode::Quick {
                unsafe {
                    SetTimer(self.hwnd, T_HOLD, 380, None);
                }
            }
            self.pressed = Some(a);
            self.request_frame();
        }
    }

    fn on_up(&mut self, lp: LPARAM) {
        self.mouse = self.pt(lp);
        unsafe {
            let _ = KillTimer(self.hwnd, T_HOLD);
        }
        if self.dragging.take().is_some() {
            unsafe {
                let _ = ReleaseCapture();
            }
            let isl = self.island();
            if !isl.contains(self.mouse.0, self.mouse.1) {
                self.on_mouse_leave();
            }
            self.request_frame();
            return;
        }
        let pressed = self.pressed.take();
        let here = self.zone_at(self.mouse).map(|i| self.zones[i].1.clone());
        match (pressed, here) {
            (Some(p), Some(h)) if p == h => self.act(p),
            (None, None) => {
                if self.mode != Mode::Expanded && self.island().contains(self.mouse.0, self.mouse.1) {
                    self.set_mode(Mode::Expanded);
                }
            }
            _ => self.request_frame(),
        }
    }

    fn on_wheel(&mut self, delta: f32) {
        if matches!(self.mode, Mode::Expanded | Mode::Sub(_)) {
            // nel pannello la rotellina scorre; il volume solo sopra la sua barra
            let on_vol = matches!(self.zone_at(self.mouse).map(|i| &self.zones[i].1), Some(Act::VolSlider));
            if !on_vol {
                if self.scroll_max > 0.0 {
                    self.scroll.target = (self.scroll.target - delta * 80.0).clamp(0.0, self.scroll_max);
                    self.animate();
                }
                return;
            }
        }
        if let Some(a) = &self.audio {
            // un punto per scatto della rotellina, sempre su un numero intero
            let v = ((self.vol * 100.0 + delta).round() / 100.0).clamp(0.0, 1.0);
            a.set(v);
            self.vol = v;
            if v > 0.0 {
                self.muted = false;
            }
            self.request_frame();
        }
    }

    fn set_vol_from(&mut self, r: Rc) {
        let inner_x = r.x + 8.0;
        let inner_w = (r.w - 16.0).max(1.0);
        let v = ((self.mouse.0 - inner_x) / inner_w).clamp(0.0, 1.0);
        if let Some(a) = &self.audio {
            a.set(v);
        }
        self.vol = v;
        if v > 0.0 {
            self.muted = false;
        }
        self.request_frame();
    }

    /// Clic su un'app in background: gli stessi messaggi che le manda la barra delle applicazioni.
    /// `button`: 0 sinistro, 1 destro (menu), 2 centrale.
    fn tray_click(&mut self, key: u64, button: u8) {
        let Some(ic) = self.tray.iter().find(|i| i.key == key).cloned() else { return };
        let hwnd = HWND(ic.hwnd as *mut _);
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if ic.callback == 0 {
                // icona di sistema registrata prima di noi, senza indirizzo per i clic: apriamo le sue impostazioni
                if button != 2 {
                    let exe = sys::process_name(pid).to_lowercase();
                    let tip = ic.tip.to_lowercase();
                    let uri = if exe.contains("securityhealth") {
                        Some("windowsdefender://")
                    } else if tip.contains("microfono") || tip.contains("microphone") {
                        Some("ms-settings:privacy-microphone")
                    } else if exe == "explorer.exe" {
                        Some("ms-settings:sound")
                    } else {
                        None
                    };
                    if let Some(u) = uri {
                        sys::open_uri(u);
                        self.set_mode(Mode::Compact);
                    }
                }
                return;
            }
            // l'app può portarsi in primo piano (serve per aprire il suo menu)
            let _ = AllowSetForegroundWindow(pid);
            let mut pt = POINT::default();
            let _ = GetCursorPos(&mut pt);
            let send = |m: u32| {
                let (wp, lp) = if ic.version >= 4 {
                    (WPARAM((((pt.y as u16) as usize) << 16) | (pt.x as u16) as usize), LPARAM(((((ic.uid & 0xFFFF) << 16) | (m & 0xFFFF)) as i32) as isize))
                } else {
                    (WPARAM(ic.uid as usize), LPARAM(m as isize))
                };
                let _ = PostMessageW(hwnd, ic.callback, wp, lp);
            };
            send(WM_MOUSEMOVE);
            match button {
                0 => {
                    send(WM_LBUTTONDOWN);
                    send(WM_LBUTTONUP);
                    if ic.version >= 4 {
                        send(WM_USER); // NIN_SELECT
                    }
                }
                1 => {
                    send(WM_RBUTTONDOWN);
                    send(WM_RBUTTONUP);
                    if ic.version >= 4 {
                        send(WM_CONTEXTMENU);
                    }
                }
                _ => {
                    send(WM_MBUTTONDOWN);
                    send(WM_MBUTTONUP);
                }
            }
            self.tray_pid = pid;
        }
        self.tray_hold = now_s(&self.t0) + 20.0;
    }

    /// C'è un menu aperto (classico o una finestrella a comparsa dell'app cliccata)?
    fn tray_menu_open(&self) -> bool {
        unsafe {
            if let Ok(m) = FindWindowW(w!("#32768"), PCWSTR::null()) {
                if !m.0.is_null() && IsWindowVisible(m).as_bool() {
                    return true;
                }
            }
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return false;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            let style = GetWindowLongW(fg, GWL_STYLE) as u32;
            pid == self.tray_pid && style & WS_POPUP.0 != 0 && style & WS_CAPTION.0 != WS_CAPTION.0
        }
    }

    fn act(&mut self, a: Act) {
        match a {
            Act::TimerStart(_) | Act::TimerWatch | Act::TimerToggle | Act::TimerStop | Act::TimerAdd => {
                self.timer_act(&a);
                return;
            }
            Act::MediaSource(i) => {
                job(Job::MediaSelect(i));
                return;
            }
            Act::AppSettings => {
                let _ = std::process::Command::new(sys::exe_path()).arg("--settings").spawn();
                return;
            }
            Act::SoundPlay(i) => {
                self.play_sound(i, false);
                return;
            }
            Act::SoundStop => {
                crate::soundboard::stop();
                self.request_frame();
                return;
            }
            Act::ClipSave => {
                crate::clip::save();
                return;
            }
            Act::ClipToggle => {
                let mut o = crate::clip::opts();
                o.on = !o.on;
                crate::clip::save_opts(&o);
                self.clip_apply();
                self.request_frame();
                return;
            }
            Act::ClipFolder => {
                crate::clip::open_folder();
                return;
            }
            Act::Draw => {
                self.set_mode(Mode::Compact);
                crate::draw::toggle();
                return;
            }
            Act::Focus(l) => {
                self.focus_live(l);
                return;
            }
            Act::Back => {
                self.set_mode(Mode::Quick);
                return;
            }
            Act::Sub(it) => {
                self.set_mode(Mode::Sub(it));
                return;
            }
            Act::WifiPick(_) | Act::WifiConnect | Act::WifiCancel | Act::WifiDisconnect | Act::WifiScan | Act::WifiOn | Act::WifiField => {
                self.wifi_act(a);
                return;
            }
            Act::VoiceToggle | Act::VoicePick(_) => {
                self.voice_act(a);
                return;
            }
            Act::TrField | Act::TrSwap | Act::TrPick(_) | Act::TrLang(..) | Act::TrCopy | Act::TrPaste | Act::TrClear => {
                self.tr_act(a);
                return;
            }
            Act::PickDevQ(capture, i) => {
                let list = if capture { &self.devs_q.1 } else { &self.devs_q.0 };
                if let (Some(au), Some(dev)) = (&self.audio, list.get(i)) {
                    au.set_default(&dev.id);
                    if capture {
                        self.in_dev = dev.clone();
                    } else {
                        self.out_dev = dev.clone();
                    }
                }
                self.targets();
                self.request_frame();
                return;
            }
            Act::CopyIp => {
                if let Some(a) = self.net.main() {
                    sys::set_clipboard_text(&a.ip);
                    self.copied_at = now_s(&self.t0);
                    unsafe {
                        SetTimer(self.hwnd, T_COPIED, 1500, None);
                    }
                }
                self.request_frame();
                return;
            }
            Act::Ping => {
                self.start_ping();
                return;
            }
            Act::Shuffle => {
                self.media.shuffle = !self.media.shuffle;
                job(Job::MediaCmd(3));
                self.request_frame();
                return;
            }
            Act::Repeat => {
                self.media.repeat = (self.media.repeat + 1) % 3;
                job(Job::MediaCmd(4));
                self.request_frame();
                return;
            }
            _ => {}
        }
        match a {
            Act::Play => job(Job::MediaCmd(0)),
            Act::Next => job(Job::MediaCmd(1)),
            Act::Prev => job(Job::MediaCmd(2)),
            Act::Mute => {
                if let Some(au) = &self.audio {
                    au.toggle_mute();
                    self.muted = !self.muted;
                }
            }
            Act::VolSlider => {}
            Act::Open(p) => {
                if self.mode != Mode::Expanded {
                    self.set_mode(Mode::Expanded);
                }
                self.open_panel(p);
            }
            Act::PickDev(i) => {
                if let (Some(au), Some(dev)) = (&self.audio, self.dev_list.get(i)) {
                    au.set_default(&dev.id);
                    let capture = self.panel == Panel::DevIn;
                    if capture {
                        self.in_dev = dev.clone();
                    } else {
                        self.out_dev = dev.clone();
                    }
                }
                self.open_panel(Panel::None);
            }
            Act::LangNext => {
                if !self.layouts.is_empty() {
                    let i = self.layouts.iter().position(|&h| h == self.layout).map(|i| (i + 1) % self.layouts.len()).unwrap_or(0);
                    let next = self.layouts[i];
                    sys::switch_layout(next);
                    self.layout = next;
                    self.lang = sys::layout_label(next, &self.layouts);
                    unsafe {
                        SetTimer(self.hwnd, T_LANG, 250, None);
                    }
                }
            }
            Act::BtRadio => {
                if let Some(on) = self.radio {
                    job(Job::Radio(!on));
                }
            }
            Act::BtConnect(id, addr) => {
                self.bt_busy = Some(id);
                job(Job::BtConnect(addr));
                unsafe {
                    SetTimer(self.hwnd, T_BUSY, 12000, None);
                }
            }
            Act::BtDisconnect(id, addr) => {
                self.bt_busy = Some(id);
                job(Job::BtDisconnect(addr));
                unsafe {
                    SetTimer(self.hwnd, T_BUSY, 12000, None);
                }
            }
            Act::BtPair(id) => {
                self.bt_busy = Some(id.clone());
                job(Job::BtPair(id));
                unsafe {
                    SetTimer(self.hwnd, T_BUSY, 60000, None);
                }
            }
            Act::Tray(k) => self.tray_click(k, 0),
            Act::MediaSource(_) | Act::TimerStart(_) | Act::TimerWatch | Act::TimerToggle | Act::TimerStop | Act::TimerAdd | Act::AppSettings | Act::Draw | Act::Focus(_) | Act::Back | Act::Sub(_) | Act::WifiPick(_) | Act::WifiConnect | Act::WifiCancel | Act::WifiDisconnect | Act::WifiScan | Act::WifiOn | Act::WifiField | Act::VoiceToggle | Act::VoicePick(_) | Act::TrField | Act::TrSwap | Act::TrPick(_) | Act::TrLang(..) | Act::TrCopy | Act::TrPaste | Act::TrClear | Act::PickDevQ(..) | Act::CopyIp | Act::Ping | Act::Shuffle | Act::Repeat | Act::Seek | Act::SoundPlay(_) | Act::SoundStop | Act::ClipSave | Act::ClipToggle | Act::ClipFolder => {}
            Act::Settings(uri) => {
                sys::open_uri(uri);
                self.set_mode(Mode::Compact);
            }
        }
        self.request_frame();
    }
}

impl Eq {
    fn update_none(&mut self, g: Option<&Gfx>) {
        if let Some(g) = g {
            if self.shown {
                self.update(g, None, Col::WHITE);
            }
        }
    }
}

// ---------- widget: meteo, sistema, timer, fonti audio ----------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tmr {
    Off,
    Count { end: f64, total: f64 },
    Paused { left: f64, total: f64 },
    Watch { start: f64, acc: f64, running: bool },
}

fn mmss(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

impl App {
    /// Testo del timer/cronometro, avanzamento (0..1) e se sta andando.
    fn timer_text(&self) -> Option<(String, f32, bool)> {
        let now = sys::unix_now();
        match self.timer {
            Tmr::Off => None,
            Tmr::Count { end, total } => Some((mmss((end - now).ceil()), (1.0 - (end - now) / total).clamp(0.0, 1.0) as f32, true)),
            Tmr::Paused { left, total } => Some((mmss(left.ceil()), (1.0 - left / total).clamp(0.0, 1.0) as f32, false)),
            Tmr::Watch { start, acc, running } => Some((mmss(acc + if running { now - start } else { 0.0 }), 0.0, running)),
        }
    }

    fn timer_act(&mut self, a: &Act) {
        let now = sys::unix_now();
        if matches!(a, Act::TimerStart(_) | Act::TimerWatch) {
            self.primary_pref = Some(Live::Timer);
        }
        self.timer = match (a, self.timer) {
            (Act::TimerStart(s), _) => Tmr::Count { end: now + *s as f64, total: *s as f64 },
            (Act::TimerWatch, _) => Tmr::Watch { start: now, acc: 0.0, running: true },
            (Act::TimerStop, _) => Tmr::Off,
            (Act::TimerAdd, Tmr::Count { end, total }) => Tmr::Count { end: end + 60.0, total: total + 60.0 },
            (Act::TimerAdd, Tmr::Paused { left, total }) => Tmr::Paused { left: left + 60.0, total: total + 60.0 },
            (Act::TimerToggle, Tmr::Count { end, total }) => Tmr::Paused { left: end - now, total },
            (Act::TimerToggle, Tmr::Paused { left, total }) => Tmr::Count { end: now + left, total },
            (Act::TimerToggle, Tmr::Watch { start, acc, running: true }) => Tmr::Watch { start, acc: acc + now - start, running: false },
            (Act::TimerToggle, Tmr::Watch { acc, running: false, .. }) => Tmr::Watch { start: now, acc, running: true },
            (_, t) => t,
        };
        self.timer_ticks();
        self.targets();
        self.request_frame();
    }

    /// Il timer serve solo mentre qualcosa scorre.
    fn timer_ticks(&mut self) {
        let running = matches!(self.timer, Tmr::Count { .. } | Tmr::Watch { running: true, .. });
        unsafe {
            if running {
                SetTimer(self.hwnd, T_TIMER, 250, None);
            } else {
                let _ = KillTimer(self.hwnd, T_TIMER);
            }
        }
    }

    fn on_timer_tick(&mut self) {
        if let Tmr::Count { end, .. } = self.timer {
            if sys::unix_now() >= end {
                self.timer = Tmr::Off;
                self.timer_ticks();
                unsafe {
                    use windows::Win32::Media::Audio::*;
                    let _ = PlaySoundW(w!("SystemAsterisk"), None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT);
                }
                self.show_osd(Ic::Timer, "Timer finito".to_string(), None);
                unsafe {
                    SetTimer(self.hwnd, T_OSD, 6000, None);
                }
                self.targets();
                return;
            }
        }
        let t = self.timer_text().map(|t| t.0).unwrap_or_default();
        if t != self.timer_last {
            let grew = t.len() != self.timer_last.len();
            self.timer_last = t;
            if grew {
                self.targets();
            }
            if self.window_shown {
                self.request_frame();
            }
        }
    }

    fn sys_needed(&self) -> bool {
        let c = crate::cfg::get();
        self.window_shown && (c.pill_sys || (c.panel_on(crate::cfg::IT_SYS) && self.mode == Mode::Expanded) || self.mode == Mode::Sub(crate::cfg::IT_SYS))
    }

    fn draw_weather_tile(&self, d: &mut Dr, x: f32, y: f32, w: f32, wide: bool) {
        let hot = d.hot(x, y, w, 76.0);
        d.fill(x, y, w, 76.0, 18.0, ink().a(if hot { 0.11 } else { 0.08 }));
        let Some(wx) = &self.weather else {
            d.ic(Ic::PartlyCloudy, 26.0, x + 14.0, y, 30.0, 76.0, fg().a(0.6));
            let (t, s) = if crate::weather::city().is_none() {
                ("Meteo", "Scegli la città nelle Impostazioni")
            } else if crate::weather::failed() {
                ("Meteo", "Servizio non raggiungibile, riprovo fra poco")
            } else {
                ("Meteo", "Caricamento…")
            };
            d.text(t, 13.5, 650, x + 54.0, y + 18.0, w - 64.0, 20.0, Al::L, fg());
            d.text(s, 12.0, 400, x + 54.0, y + 38.0, w - 64.0, 18.0, Al::L, muted());
            d.zone(x, y, w, 76.0, Act::AppSettings);
            return;
        };
        d.ic(crate::weather::icon(wx.code, wx.day), 30.0, x + 12.0, y, 34.0, 76.0, self.accent_c);
        let temp = format!("{:.0}°", wx.temp);
        let tw = d.tw(&temp, 26.0, 650);
        d.text(&temp, 26.0, 650, x + 52.0, y, tw + 4.0, 76.0, Al::L, fg());
        let cx = x + 52.0 + tw + 12.0;
        let colw = if wide { 150.0 } else { (x + w - 10.0 - cx).max(40.0) };
        d.text(crate::weather::describe(wx.code), 12.5, 600, cx, y + 13.0, colw, 18.0, Al::L, fg());
        d.text(if self.private() { "Meteo" } else { &wx.city }, 12.0, 400, cx, y + 30.0, colw, 17.0, Al::L, muted());
        d.text(&format!("Max {:.0}°  Min {:.0}°", wx.max, wx.min), 11.5, 500, cx, y + 47.0, colw, 17.0, Al::L, muted());
        if wide {
            // previsioni dei prossimi giorni
            let n = wx.days.len().min(4);
            let cw = 52.0;
            let mut dx = x + w - 12.0 - n as f32 * cw;
            for (name, code, mx, mn) in wx.days.iter().take(n) {
                d.text(name, 11.0, 600, dx, y + 9.0, cw, 15.0, Al::C, muted());
                d.ic(crate::weather::icon(*code, true), 17.0, dx, y + 25.0, cw, 22.0, fg().a(0.9));
                d.text(&format!("{:.0}° {:.0}°", mx, mn), 11.0, 500, dx, y + 50.0, cw, 15.0, Al::C, fg().a(0.85));
                dx += cw;
            }
        }
        d.zone(x, y, w, 76.0, Act::AppSettings);
    }

    fn draw_sys_tile(&self, d: &mut Dr, x: f32, y: f32, w: f32) {
        let hot = d.hot(x, y, w, 76.0);
        d.fill(x, y, w, 76.0, 18.0, ink().a(if hot { 0.11 } else { 0.08 }));
        let s = &self.sysmon;
        let rows = [("CPU", s.cpu, format!("{:.0}%", s.cpu)), ("RAM", s.ram, format!("{:.0}%  {:.1}/{:.0} GB", s.ram, s.ram_used_gb, s.ram_total_gb))];
        for (i, (label, v, txt)) in rows.iter().enumerate() {
            let ry = y + 14.0 + i as f32 * 26.0;
            d.text(label, 11.0, 700, x + 14.0, ry, 34.0, 20.0, Al::L, muted());
            let bx = x + 50.0;
            let vw = d.tw(txt, 11.5, 600) + 6.0;
            let bw = (w - 50.0 - 14.0 - vw - 8.0).max(20.0);
            d.fill(bx, ry + 7.0, bw, 6.0, 3.0, ink().a(0.12));
            let col = if *v > 85.0 { RED } else { self.accent_c };
            d.fill(bx, ry + 7.0, (bw * v / 100.0).max(6.0), 6.0, 3.0, col);
            d.text(txt, 11.5, 600, x + w - 14.0 - vw, ry, vw, 20.0, Al::R, fg().a(0.9));
        }
        d.zone(x, y, w, 76.0, Act::Settings("taskmgr.exe"));
    }

    fn draw_timer_row(&self, d: &mut Dr, x: f32, y: f32, w: f32) {
        d.fill(x, y, w, 44.0, 22.0, ink().a(0.08));
        match self.timer_text() {
            None => {
                d.ic(Ic::Timer, 17.0, x + 12.0, y, 20.0, 44.0, fg().a(0.85));
                d.text("Timer", 13.0, 650, x + 38.0, y, 60.0, 44.0, Al::L, fg());
                let opts: [(&str, Act); 5] = [("1 min", Act::TimerStart(60)), ("5 min", Act::TimerStart(300)), ("10 min", Act::TimerStart(600)), ("25 min", Act::TimerStart(1500)), ("Cronometro", Act::TimerWatch)];
                let widths: Vec<f32> = opts.iter().map(|(l, _)| d.pill(l, 0.0, 0.0, 28.0, 12.0, None, true)).collect();
                let total: f32 = widths.iter().sum::<f32>() + 6.0 * (opts.len() as f32 - 1.0);
                let mut px = x + w - 8.0 - total;
                for ((l, a), pw) in opts.into_iter().zip(widths) {
                    d.pill(l, px, y + 8.0, 28.0, 12.0, Some(a), false);
                    px += pw + 6.0;
                }
            }
            Some((txt, prog, running)) => {
                let watch = matches!(self.timer, Tmr::Watch { .. });
                d.ic(Ic::Timer, 17.0, x + 12.0, y, 20.0, 44.0, self.accent_c);
                let tw = d.tw(&txt, 17.0, 650) + 4.0;
                d.text(&txt, 17.0, 650, x + 38.0, y, tw, 44.0, Al::L, if running { fg() } else { muted() });
                let mut bx = x + w - 8.0 - 32.0;
                d.round(Ic::Stop, bx, y + 6.0, 32.0, 14.0, Act::TimerStop, true, 0.1);
                bx -= 36.0;
                d.round(if running { Ic::Pause } else { Ic::Play }, bx, y + 6.0, 32.0, 16.0, Act::TimerToggle, true, 0.1);
                if !watch {
                    let pw = d.pill("+1 min", 0.0, 0.0, 28.0, 12.0, None, true);
                    bx -= pw + 6.0;
                    d.pill("+1 min", bx, y + 8.0, 28.0, 12.0, Some(Act::TimerAdd), false);
                    let px = x + 38.0 + tw + 10.0;
                    let pw2 = (bx - 12.0 - px).max(0.0);
                    if pw2 > 10.0 {
                        d.fill(px, y + 19.0, pw2, 6.0, 3.0, ink().a(0.12));
                        d.fill(px, y + 19.0, (pw2 * prog).max(6.0), 6.0, 3.0, self.accent_c);
                    }
                } else {
                    d.text("Cronometro", 12.0, 500, x + 38.0 + tw + 8.0, y, 100.0, 44.0, Al::L, muted());
                }
            }
        }
    }

    /// Fonti audio (YouTube nel browser, Spotify…): si sceglie quale controllare.
    fn draw_sources(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        let src = &self.media.sources;
        if src.len() < 2 {
            return 0.0;
        }
        // tutte uguali, da bordo a bordo (al massimo 3 per riga)
        let n = src.len().min(3);
        let lw = (w - 6.0 * (n as f32 - 1.0)) / n as f32;
        let mut cx = x;
        for (i, (name, title, playing, sel, _)) in src.iter().enumerate().take(3) {
            let label = if title.is_empty() || self.private() { name.clone() } else { format!("{name} · {title}") };
            let hot = d.hot(cx, y, lw, 28.0);
            let bg = if *sel { Col(self.accent_c.0, self.accent_c.1, self.accent_c.2, 0.28) } else { ink().a(if hot { 0.16 } else { 0.08 }) };
            d.fill(cx, y, lw, 28.0, 14.0, bg);
            d.circle(cx + 14.0, y + 14.0, 3.5, if *playing { GREEN } else { ink().a(0.35) });
            d.text(&label, 12.0, 600, cx + 24.0, y, lw - 32.0, 28.0, Al::L, if *sel { fg() } else { fg().a(0.85) });
            d.zone(cx, y, lw, 28.0, Act::MediaSource(i));
            cx += lw + 6.0;
        }
        28.0
    }
}

// ---------- attività ai lati dell'isola ----------

/// Un'attività in corso: la musica (fonte scelta), le altre fonti audio, il timer/cronometro.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Live {
    Media,
    Source(usize),
    Timer,
}

const BUB: f32 = 36.0;
const BUB_GAP: f32 = 8.0;
const STACK: f32 = 20.0;

fn name_col(name: &str) -> Col {
    let l = name.to_lowercase();
    if l.contains("spotify") {
        return Col(0.12, 0.84, 0.38, 1.0);
    }
    if l.contains("youtube") {
        return Col(1.0, 0.2, 0.2, 1.0);
    }
    if l.contains("soundcloud") {
        return Col(1.0, 0.45, 0.1, 1.0);
    }
    let h = name.bytes().fold(7u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
    let pal = [Col(0.35, 0.55, 1.0, 1.0), Col(0.75, 0.4, 0.95, 1.0), Col(0.95, 0.6, 0.2, 1.0), Col(0.2, 0.75, 0.75, 1.0), Col(0.95, 0.35, 0.55, 1.0)];
    pal[(h % pal.len() as u32) as usize]
}

impl App {
    fn bubbles_on(&self) -> bool {
        crate::cfg::get().side_bubbles
    }

    fn lives(&self) -> Vec<Live> {
        let mut v = Vec::new();
        if self.media.present {
            v.push(Live::Media);
            for (i, s) in self.media.sources.iter().enumerate() {
                if !s.3 {
                    v.push(Live::Source(i));
                }
            }
        }
        if self.timer != Tmr::Off {
            v.push(Live::Timer);
        }
        v
    }

    /// L'attività mostrata nell'isola: quella scelta, altrimenti la musica, altrimenti il timer.
    fn primary(&self) -> Option<Live> {
        let l = self.lives();
        match self.primary_pref {
            Some(p) if l.contains(&p) => Some(p),
            _ => l.first().copied(),
        }
    }

    fn secondaries(&self) -> Vec<Live> {
        if !self.bubbles_on() {
            return Vec::new();
        }
        let p = self.primary();
        self.lives().into_iter().filter(|l| Some(*l) != p).collect()
    }

    /// La musica va nella pillola (se le attività ai lati sono spente ci va sempre).
    fn pill_media(&self) -> bool {
        self.media.present && (!self.bubbles_on() || self.primary() == Some(Live::Media))
    }

    /// Il timer prende il posto dell'ora nella pillola.
    fn pill_timer_main(&self) -> bool {
        self.bubbles_on() && self.timer != Tmr::Off && self.primary() == Some(Live::Timer)
    }

    /// Cerchi ai lati: a destra la prima attività, a sinistra le altre impilate.
    fn bubbles(&self) -> Vec<(Rc, Vec<Live>)> {
        let sec = self.secondaries();
        if sec.is_empty() {
            return Vec::new();
        }
        if self.in_bar() {
            // dentro la barra ci sono le app ai lati: niente bolle
            return Vec::new();
        }
        let isl = self.island();
        let mut out = Vec::new();
        let (ww, wh) = self.win_dims();
        if iside() {
            // lungo il bordo: la prima sotto, le altre impilate sopra
            let cw = isl.w.min(V_W);
            let x = if iedge() == EDGE_LEFT { isl.x + (cw - BUB) / 2.0 } else { isl.x + isl.w - (cw + BUB) / 2.0 };
            let below = wh - (isl.y + isl.h) - BUB_GAP - 2.0;
            let above = isl.y - BUB_GAP - 2.0;
            if below >= BUB {
                out.push((Rc::new(x, isl.y + isl.h + BUB_GAP, BUB, BUB), vec![sec[0]]));
            }
            if sec.len() > 1 && above >= BUB {
                let rest = sec[1..].to_vec();
                let h = (BUB + (rest.len() - 1) as f32 * STACK).min(above);
                out.push((Rc::new(x, isl.y - BUB_GAP - h, BUB, h), rest));
            }
            return out;
        }
        let y = if iedge() == EDGE_BOTTOM { isl.y + isl.h - isl.h.min(H_QUICK) + (isl.h.min(H_QUICK) - BUB) / 2.0 } else { isl.y + (isl.h.min(H_QUICK) - BUB) / 2.0 };
        let _ = wh;
        let avail = ((ww - isl.w) / 2.0).min(isl.x).min(ww - isl.x - isl.w) - BUB_GAP - 2.0;
        if avail >= BUB {
            out.push((Rc::new(isl.x + isl.w + BUB_GAP, y, BUB, BUB), vec![sec[0]]));
            if sec.len() > 1 {
                let rest = sec[1..].to_vec();
                let w = (BUB + (rest.len() - 1) as f32 * STACK).min(avail);
                out.push((Rc::new(isl.x - BUB_GAP - w, y, w, BUB), rest));
            }
        }
        out
    }

    fn draw_bubbles(&self, d: &mut Dr, g: &Gfx, alpha: f32, clickable: bool, glassed: bool) {
        for (r, items) in self.bubbles() {
            if !g.push_clip(r.inset(-1.0, -1.0), BUB / 2.0 + 1.0, alpha) {
                continue;
            }
            let hot = d.hot(r.x, r.y, r.w, r.h);
            if glassed {
                // la bolla è già vetro: solo un velo quando c'è sopra il mouse
                if hot {
                    g.fill_rr(r, BUB / 2.0, ink().a(0.10));
                }
            } else {
                g.fill_rr(r, BUB / 2.0, if hot { crate::gfx::Col(bg().0 * 0.85 + ink().0 * 0.15, bg().1 * 0.85 + ink().1 * 0.15, bg().2 * 0.85 + ink().2 * 0.15, 1.0) } else { bg() });
                g.stroke_rr(r.inset(0.5, 0.5), BUB / 2.0 - 0.5, ink().a(0.07), 1.0);
            }
            let n = items.len();
            // impilate lungo il lato lungo della bolla (in orizzontale, o in verticale sui lati)
            let tall = r.h > r.w + 0.5;
            let step = if n > 1 { ((if tall { r.h } else { r.w }) - BUB) / (n - 1) as f32 } else { 0.0 };
            // dall'ultima alla prima: la prima resta sopra
            for (i, l) in items.iter().enumerate().rev() {
                let (cx, cy) = if tall { (r.x + BUB / 2.0, r.y + BUB / 2.0 + i as f32 * step) } else { (r.x + BUB / 2.0 + i as f32 * step, r.y + BUB / 2.0) };
                if n > 1 && !glassed {
                    g.circle(cx, cy, 15.5, bg());
                }
                self.draw_live_icon(d, g, *l, cx, cy);
                if clickable {
                    let zl = if i + 1 == n { BUB } else { step.max(1.0) };
                    if tall {
                        d.zone(r.x, cy - BUB / 2.0, BUB, zl, Act::Focus(*l));
                    } else {
                        d.zone(cx - BUB / 2.0, r.y, zl, BUB, Act::Focus(*l));
                    }
                }
            }
            g.pop_clip();
        }
    }

    fn draw_live_icon(&self, d: &Dr, g: &Gfx, l: Live, cx: f32, cy: f32) {
        match l {
            Live::Media => {
                match self.art.as_ref().filter(|_| !self.private()) {
                    Some((_, b)) => d.image(b, cx - 12.0, cy - 12.0, 24.0, 12.0),
                    None => {
                        g.circle(cx, cy, 12.0, card());
                        g.svg(Ic::Music, 13.0, Rc::new(cx - 12.0, cy - 12.0, 24.0, 24.0), fg().a(0.85), false);
                    }
                }
                if self.media.playing {
                    g.arc(cx, cy, 14.5, 1.0, self.accent_c, 1.6);
                }
            }
            Live::Source(i) => {
                let Some((name, _, playing, _, art)) = self.media.sources.get(i) else { return };
                let c = name_col(name);
                match art.as_ref().filter(|_| !self.private()).and_then(|a| self.src_art.get(&(Arc::as_ptr(a) as usize))) {
                    Some((_, b)) => d.image(b, cx - 12.0, cy - 12.0, 24.0, 12.0),
                    None => {
                        g.circle(cx, cy, 12.0, c.a(0.28));
                        let ini: String = name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                        g.text(&ini, 12.5, 700, Rc::new(cx - 12.0, cy - 12.0, 24.0, 24.0), Al::C, c);
                    }
                }
                if *playing {
                    g.arc(cx, cy, 14.5, 1.0, GREEN.a(0.9), 1.6);
                }
            }
            Live::Timer => {
                let Some((_, prog, running)) = self.timer_text() else { return };
                let watch = matches!(self.timer, Tmr::Watch { .. });
                let col = if running { self.accent_c } else { muted() };
                g.arc(cx, cy, 13.5, 1.0, ink().a(0.14), 2.2);
                if watch {
                    // cronometro: un segmento che gira con i secondi
                    let secs = if let Tmr::Watch { start, acc, running } = self.timer { acc + if running { sys::unix_now() - start } else { 0.0 } } else { 0.0 };
                    g.arc(cx, cy, 13.5, ((secs % 60.0) / 60.0) as f32, col, 2.2);
                } else {
                    g.arc(cx, cy, 13.5, 1.0 - prog, col, 2.2);
                }
                g.svg(Ic::Timer, 13.0, Rc::new(cx - 12.0, cy - 12.0, 24.0, 24.0), col, false);
            }
        }
    }

    fn focus_live(&mut self, l: Live) {
        match l {
            Live::Source(i) => {
                job(Job::MediaSelect(i));
                self.primary_pref = Some(Live::Media);
            }
            other => self.primary_pref = Some(other),
        }
        self.crossfade();
        self.targets();
    }
}


// ---------- volume rapido, Bluetooth rapido, posizione del brano ----------

impl App {
    /// Pillola del volume: muto | barra | percentuale | uscita audio.
    fn draw_volq(&self, d: &mut Dr) -> f32 {
        let h = H_QUICK;
        let cy = h / 2.0;
        let w = 396.0;
        d.round(Ic::Back, 8.0, cy - 16.0, 32.0, 15.0, Act::Back, true, 0.0);
        let x = 8.0 + 36.0;
        d.round(vol_ic(self.muted), x, cy - 16.0, 32.0, 17.0, Act::Mute, self.audio.is_some(), 0.0);
        let sx = x + 32.0 + 12.0;
        let pw = 38.0;
        let sw = w - sx - 10.0 - pw - 4.0 - 32.0 - 8.0;
        let v = self.vol.clamp(0.0, 1.0);
        d.fill(sx, cy - 4.0, sw, 8.0, 4.0, ink().a(0.16));
        d.fill(sx, cy - 4.0, (sw * v).max(8.0), 8.0, 4.0, if self.muted { fg().a(0.4) } else { self.accent_c });
        let k = if self.dragging.is_some() { 1.12 } else { 1.0 };
        d.circle(sx + sw * v, cy, 9.0 * k, Col::WHITE);
        d.zone(sx - 8.0, cy - 16.0, sw + 16.0, 32.0, Act::VolSlider);
        d.text(&format!("{}%", (v * 100.0).round() as i32), 13.0, 650, sx + sw + 10.0, 0.0, pw, h, Al::C, fg().a(0.9));
        d.round(Ic::Headphones, w - 8.0 - 32.0, cy - 16.0, 32.0, 15.0, Act::Open(Panel::DevOut), true, 0.0);
        w
    }

    fn seek_from(&mut self, r: Rc) {
        if self.media.dur <= 0.0 {
            return;
        }
        let f = ((self.mouse.0 - r.x) / r.w.max(1.0)).clamp(0.0, 1.0) as f64;
        let pos = f * self.media.dur;
        self.media.pos = pos;
        self.media.at = sys::unix_now();
        job(Job::MediaSeek(pos));
        self.request_frame();
    }
}


// ---------- rete rapida ----------

impl App {
    /// Un ping a 1.1.1.1 in un thread a parte: dice se Internet risponde e quanto è veloce.
    fn start_ping(&mut self) {
        if self.ping_busy {
            return;
        }
        self.ping_busy = true;
        std::thread::spawn(|| {
            let r = crate::net::ping([1, 1, 1, 1], 1500);
            crate::post(Ev::Ping(r));
        });
        self.request_frame();
    }
}




// ---------- viste rapide (freccia indietro, un elemento alla volta) ----------

/// Campo di testo che riceve la tastiera.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Tr,
    WifiPass,
}

/// Stato del traduttore.
pub struct Tr {
    text: String,
    out: String,
    /// None = riconosce da solo
    from: Option<&'static str>,
    to: &'static str,
    detected: Option<&'static str>,
    busy: bool,
    seq: u64,
    err: String,
    /// scelta della lingua aperta: 0 nessuna, 1 di partenza, 2 di arrivo
    pick: u8,
    copied_at: f64,
}

impl Tr {
    fn new() -> Tr {
        let to = sys::setting("TraduciIn").and_then(|c| crate::translate::LANGS.iter().find(|l| l.0 == c).map(|l| l.0)).unwrap_or("en");
        Tr { text: String::new(), out: String::new(), from: None, to, detected: None, busy: false, seq: 0, err: String::new(), pick: 0, copied_at: -10.0 }
    }
}

impl App {
    fn caret_on(&self) -> bool {
        (now_s(&self.t0) * 2.0) as i64 % 2 == 0
    }

    /// Elementi del pannello da mostrare, nell'ordine scelto.
    fn panel_items(&self) -> Vec<u8> {
        use crate::cfg::*;
        let c = get();
        c.panel_order
            .iter()
            .copied()
            .filter(|&it| c.panel_on(it))
            .filter(|&it| match it {
                IT_MUSIC => self.media.present,
                IT_VOL | IT_DEVS => self.audio.is_some(),
                IT_TRAY => !self.tray.is_empty(),
                IT_VOICE => self.voice.0,
                IT_BT => self.radio.is_some(),
                _ => true,
            })
            .collect()
    }

    /// Vista rapida di un elemento: freccia indietro, titolo, contenuto. Restituisce l'altezza.
    fn draw_sub(&self, d: &mut Dr, it: u8) -> f32 {
        use crate::cfg::*;
        let x = 12.0;
        let w = W_BTQ - 24.0;
        d.round(Ic::Back, 8.0, 8.0, 32.0, 15.0, Act::Back, true, 0.0);
        let title = match it {
            IT_NET => "Rete",
            IT_DEVS => "Audio",
            _ => ITEMS[it as usize],
        };
        d.text(title, 14.0, 650, 46.0, 8.0, w - 80.0, 32.0, Al::L, fg());
        let y = 8.0 + 32.0 + 4.0;
        // le sezioni del pannello lasciano 14 px sopra di sé
        let sy = y - 14.0;
        let end = match it {
            IT_NET => sy + self.sec_net(d, x, sy, w),
            IT_BT => sy + self.sec_bt(d, x, sy, w),
            IT_VOICE => y + self.draw_voice_body(d, x, y, w),
            IT_SOUND => y + self.draw_sound_body(d, x, y, w),
            IT_CLIP => y + self.draw_clip_body(d, x, y, w),
            IT_TRANSLATE => y + self.draw_translate(d, x, y, w),
            IT_TRAY => y + 4.0 + self.draw_tray(d, x, y + 4.0, w),
            IT_WEATHER => {
                self.draw_weather_tile(d, x, y, w, true);
                y + 76.0
            }
            IT_SYS => {
                self.draw_sys_tile(d, x, y, w);
                y + 76.0
            }
            IT_TIMER => {
                self.draw_timer_row(d, x, y, w);
                y + 44.0
            }
            IT_DEVS => y + self.draw_devs_q(d, x, y, w),
            IT_MUSIC if self.media.present => {
                self.draw_media_card(d, x, y, w);
                y + 84.0 + 8.0 + self.draw_sources(d, x, y + 92.0, w)
            }
            _ => y,
        };
        end + 12.0
    }

    /// Uscita e entrata audio, una sotto l'altra.
    fn draw_devs_q(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        const ITEM: f32 = 34.0;
        let mut cy = y;
        for (capture, list) in [(false, &self.devs_q.0), (true, &self.devs_q.1)] {
            let n = list.len().clamp(1, 6) as f32;
            let h = 30.0 + n * ITEM + 6.0;
            d.fill(x, cy, w, h, 16.0, card());
            d.ic(if capture { Ic::Mic } else { Ic::Volume }, 14.0, x + 14.0, cy + 4.0, 16.0, 26.0, muted());
            d.text(if capture { "MICROFONO" } else { "CASSE E CUFFIE" }, 11.0, 700, x + 38.0, cy + 4.0, w - 50.0, 26.0, Al::L, muted());
            let cur = if capture { &self.in_dev.id } else { &self.out_dev.id };
            let mut iy = cy + 30.0;
            if list.is_empty() {
                d.text("Nessun dispositivo", 12.5, 400, x + 38.0, iy, w - 50.0, ITEM, Al::L, muted());
            }
            for (i, dev) in list.iter().enumerate().take(6) {
                let ix = x + 6.0;
                let iw = w - 12.0;
                let hot = d.hot(ix, iy, iw, ITEM);
                if hot {
                    d.fill(ix, iy, iw, ITEM, 10.0, ink().a(0.08));
                }
                let sel = &dev.id == cur;
                if sel {
                    d.circle(ix + 18.0, iy + ITEM / 2.0, 3.5, self.accent_c);
                }
                d.text(&dev.name, 12.5, if sel { 600 } else { 400 }, ix + 32.0, iy, iw - 44.0, ITEM, Al::L, if sel || hot { fg() } else { muted() });
                d.zone(ix, iy, iw, ITEM, Act::PickDevQ(capture, i));
                iy += ITEM;
            }
            cy += h + 8.0;
        }
        cy - y - 8.0
    }

    // ---------- rete ----------

    fn open_net(&mut self) {
        self.net = crate::net::query();
        self.has_wifi = crate::net::has_wifi();
        self.wifi_msg.clear();
        self.start_ping();
        if self.has_wifi {
            self.load_wifi(true);
            unsafe {
                SetTimer(self.hwnd, T_WIFI, 4000, None);
            }
        }
    }

    /// Elenco delle reti in un thread a parte (la scheda può metterci un attimo).
    fn load_wifi(&mut self, scan: bool) {
        std::thread::spawn(move || {
            if scan {
                crate::net::wifi_scan();
            }
            crate::post(Ev::Wifi(crate::net::wifi_list()));
        });
    }

    fn wifi_act(&mut self, a: Act) {
        match a {
            Act::WifiOn => {
                self.wifi_msg = "Accendo il Wi-Fi…".into();
                std::thread::spawn(|| {
                    crate::net::wifi_radio(true);
                    std::thread::sleep(std::time::Duration::from_millis(1500));
                    crate::net::wifi_scan();
                    std::thread::sleep(std::time::Duration::from_millis(2500));
                    crate::post(Ev::Wifi(crate::net::wifi_list()));
                });
            }
            Act::WifiScan => {
                self.wifi_msg.clear();
                self.load_wifi(true);
            }
            Act::WifiDisconnect => {
                crate::net::wifi_disconnect();
                self.wifi_msg = "Wi-Fi disconnesso".into();
                self.load_wifi(false);
            }
            Act::WifiCancel => {
                self.wifi_open = None;
                self.wifi_pass.clear();
                self.blur();
            }
            Act::WifiField => self.focus_field(Field::WifiPass),
            Act::WifiPick(i) => {
                let Some(n) = self.wifi.get(i).cloned() else { return };
                if n.connected {
                    return;
                }
                if n.secure && !n.saved {
                    self.wifi_open = Some(n.ssid.clone());
                    self.wifi_pass.clear();
                    self.wifi_msg.clear();
                    self.focus_field(Field::WifiPass);
                } else {
                    self.wifi_connect(n, None);
                }
            }
            Act::WifiConnect => {
                let Some(n) = self.wifi_open.as_ref().and_then(|s| self.wifi.iter().find(|w| &w.ssid == s)).cloned() else { return };
                let pass = std::mem::take(&mut self.wifi_pass);
                self.wifi_open = None;
                self.blur();
                self.wifi_connect(n, Some(pass));
            }
            _ => {}
        }
        self.targets();
        self.request_frame();
    }

    fn wifi_connect(&mut self, n: crate::net::Wifi, pass: Option<String>) {
        let created = !n.saved;
        match crate::net::wifi_connect(&n, pass.as_deref()) {
            Ok(()) => {
                self.wifi_msg.clear();
                self.wifi_try = Some((n, created));
                unsafe {
                    SetTimer(self.hwnd, T_WIFICHK, 9000, None);
                }
            }
            Err(e) => self.wifi_msg = e,
        }
    }

    // ---------- cambia voce ----------

    fn refresh_voice(&mut self) {
        self.voice = (crate::voice::installed_any(), crate::voice::get());
        self.vsaved = crate::voice::saved();
    }

    fn voice_act(&mut self, a: Act) {
        let mut v = self.voice.1;
        match a {
            Act::VoiceToggle => v.on = !v.on,
            Act::VoicePick(i) => {
                let n = crate::voice::PRESETS.len();
                v = if i < n { crate::voice::PRESETS[i].1 } else { self.vsaved.get(i - n).map(|p| p.1).unwrap_or(v) };
                v.on = true;
            }
            _ => {}
        }
        crate::voice::set(&v);
        self.voice.1 = v;
        self.request_frame();
    }

    /// Interruttore e voci (pronte e salvate). Restituisce l'altezza.
    /// Fa partire un suono; da tasto rapido un piccolo avviso col nome (non sopra i giochi).
    fn play_sound(&mut self, i: usize, note: bool) {
        crate::soundboard::play(i);
        if note {
            if let Some(s) = self.sounds.get(i) {
                let name = s.name.clone();
                self.show_note(Ic::Pad, name, 1300);
            }
        }
        self.request_frame();
        // dopo un attimo: avviso se il file non si apre o l'effetto non è attivo
        unsafe {
            SetTimer(self.hwnd, T_SOUNDERR, 400, None);
        }
    }

    /// Clip: rilegge le impostazioni, accende/spegne la registrazione e il tasto.
    fn clip_apply(&mut self) {
        self.clip = crate::clip::opts();
        crate::clip::apply();
        let ok = crate::clip::register_hotkey(self.hwnd);
        let key = (self.clip.mods, self.clip.vk);
        if !ok && self.clip_key_warned != key {
            // una volta sola per tasto: un'altra app (es. l'overlay della scheda video) lo usa già
            self.clip_key_warned = key;
            let name = crate::soundboard::key_name(key.0, key.1);
            self.show_note(Ic::Clip, format!("Tasto delle clip già usato da un'altra app, scegline un altro: {name}"), 5000);
        }
    }

    /// Clip: interruttore, stato, "Salva clip" e cartella.
    fn draw_clip_body(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        let h = 14.0 + 30.0 + 4.0 + 20.0 + 10.0 + 30.0 + 14.0;
        if d.g.is_none() {
            return h;
        }
        let o = self.clip;
        let st = crate::clip::state();
        d.fill(x, y, w, h, 18.0, card());
        d.ic(Ic::Clip, 15.0, x + 14.0, y + 14.0, 18.0, 30.0, if o.on && st == 2 { RED } else { fg() });
        d.text("Clip", 13.0, 650, x + 40.0, y + 14.0, w - 120.0, 30.0, Al::L, fg());
        let (sx, sy, sw, sh) = (x + w - 14.0 - 44.0, y + 17.0, 44.0, 24.0);
        d.fill(sx, sy, sw, sh, 12.0, if o.on { self.accent_c } else { ink().a(0.2) });
        d.circle(if o.on { sx + sw - 12.0 } else { sx + 12.0 }, sy + 12.0, 9.0, Col::WHITE);
        d.zone(sx - 4.0, sy - 4.0, sw + 8.0, sh + 8.0, Act::ClipToggle);
        let key = crate::soundboard::key_name(o.mods, o.vk);
        let status = match (o.on, st) {
            (false, _) => "Spente: accendile per salvare gli ultimi secondi".to_string(),
            (true, 3) => "Non funzionano: controlla le impostazioni".to_string(),
            (true, 2) if !key.is_empty() => format!("Pronte: gli ultimi {} · {}", crate::clip::dur_label(o.secs), key),
            (true, 2) => format!("Pronte: gli ultimi {}", crate::clip::dur_label(o.secs)),
            _ => "Si preparano…".to_string(),
        };
        d.text(&status, 12.0, 500, x + 16.0, y + 48.0, w - 32.0, 20.0, Al::L, fg().a(0.7));
        let py = y + 48.0 + 20.0 + 10.0;
        let pw = d.pill("Salva clip", x + 14.0, py, 30.0, 12.0, if o.on { Some(Act::ClipSave) } else { None }, false);
        d.pill("Apri cartella", x + 14.0 + pw + 8.0, py, 30.0, 12.0, Some(Act::ClipFolder), false);
        h
    }

    /// Soundboard: un tasto per suono, più "Ferma" mentre qualcosa suona.
    fn draw_sound_body(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        if self.sounds.is_empty() {
            let h = 84.0;
            if d.g.is_none() {
                return h;
            }
            d.fill(x, y, w, h, 18.0, card());
            d.text("Aggiungi i suoni nelle impostazioni", 12.5, 500, x + 16.0, y + 10.0, w - 32.0, 22.0, Al::C, fg());
            let pw = d.pill("Apri le impostazioni", 0.0, 0.0, 30.0, 12.0, None, true);
            d.pill("Apri le impostazioni", x + (w - pw) / 2.0, y + 42.0, 30.0, 12.0, Some(Act::AppSettings), false);
            return h;
        }
        const COLS: usize = 3;
        let rows = self.sounds.len().div_ceil(COLS);
        let h = 14.0 + 30.0 + 10.0 + rows as f32 * 36.0 + 8.0;
        if d.g.is_none() {
            return h;
        }
        let playing = crate::soundboard::playing() > 0;
        let last = crate::soundboard::last_played();
        d.fill(x, y, w, h, 18.0, card());
        d.ic(Ic::Pad, 15.0, x + 14.0, y + 14.0, 18.0, 30.0, if playing { self.accent_c } else { fg() });
        d.text("Soundboard", 13.0, 650, x + 40.0, y + 14.0, w - 140.0, 30.0, Al::L, fg());
        if playing {
            let pw = d.pill("Ferma", 0.0, 0.0, 28.0, 12.0, None, true);
            d.pill("Ferma", x + w - 14.0 - pw, y + 15.0, 28.0, 12.0, Some(Act::SoundStop), false);
        }
        let items: Vec<(String, Option<Act>, bool)> = self.sounds.iter().enumerate().map(|(i, s)| (s.name.clone(), Some(Act::SoundPlay(i)), playing && last == Some(i))).collect();
        d.pill_grid(&items, x + 14.0, y + 14.0 + 30.0 + 10.0, w - 28.0, COLS, 30.0, self.accent_c);
        h
    }

    fn draw_voice_body(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        let v = self.voice.1;
        if !self.voice.0 {
            d.fill(x, y, w, 84.0, 18.0, card());
            d.text("Il cambia voce non è attivo su nessun microfono", 12.5, 500, x + 16.0, y + 10.0, w - 32.0, 22.0, Al::C, fg());
            let pw = d.pill("Attivalo nelle impostazioni", 0.0, 0.0, 30.0, 12.0, None, true);
            d.pill("Attivalo nelle impostazioni", x + (w - pw) / 2.0, y + 42.0, 30.0, 12.0, Some(Act::AppSettings), false);
            return 84.0;
        }
        // nomi delle voci, su più righe
        let mut names: Vec<(String, bool)> = crate::voice::PRESETS.iter().map(|(n, p)| (n.to_string(), p.same(&v))).collect();
        names.extend(self.vsaved.iter().map(|(n, p)| (n.clone(), p.same(&v))));
        const COLS: usize = 4;
        let rows = names.len().div_ceil(COLS);
        let h = 14.0 + 30.0 + 10.0 + rows as f32 * 36.0 + 8.0;
        if d.g.is_none() {
            return h;
        }
        d.fill(x, y, w, h, 18.0, card());
        d.ic(Ic::Mic, 16.0, x + 14.0, y + 14.0, 18.0, 30.0, if v.on { self.accent_c } else { fg() });
        d.text("Cambio voce", 13.0, 650, x + 40.0, y + 14.0, w - 120.0, 30.0, Al::L, fg());
        // interruttore
        let (sx, sy, sw, sh) = (x + w - 14.0 - 44.0, y + 17.0, 44.0, 24.0);
        d.fill(sx, sy, sw, sh, 12.0, if v.on { self.accent_c } else { ink().a(0.2) });
        d.circle(if v.on { sx + sw - 12.0 } else { sx + 12.0 }, sy + 12.0, 9.0, Col::WHITE);
        d.zone(sx - 4.0, sy - 4.0, sw + 8.0, sh + 8.0, Act::VoiceToggle);
        let items: Vec<(String, Option<Act>, bool)> = names.iter().enumerate().map(|(i, (n, sel))| (n.clone(), Some(Act::VoicePick(i)), *sel && v.on)).collect();
        d.pill_grid(&items, x + 14.0, y + 14.0 + 30.0 + 10.0, w - 28.0, COLS, 30.0, self.accent_c);
        h
    }

    // ---------- traduttore ----------

    fn draw_translate(&self, d: &mut Dr, x: f32, y: f32, w: f32) -> f32 {
        use crate::translate::{name, LANGS};
        let t = &self.tr;
        let iw = w - 28.0;
        let focused = self.focus == Some(Field::Tr);
        let in_h = if t.text.is_empty() { 22.0 } else { d.wrap(&t.text, 13.5, 400, 0.0, 0.0, iw - 44.0, fg(), false).max(22.0) }.min(110.0);
        let shown = if t.err.is_empty() { &t.out } else { &t.err };
        let out_h = if shown.is_empty() { 0.0 } else { d.wrap(shown, 13.5, 500, 0.0, 0.0, iw - 40.0, fg(), false).clamp(20.0, 150.0) + 22.0 };
        let n_opts = LANGS.len() + if t.pick == 1 { 1 } else { 0 };
        let pick_h = if t.pick == 0 { 0.0 } else { (n_opts as f32 / 4.0).ceil() * 34.0 + 6.0 };
        let h = 12.0 + 32.0 + 8.0 + pick_h + in_h + 20.0 + 8.0 + out_h + 12.0;
        if d.g.is_none() {
            return h;
        }
        d.fill(x, y, w, h, 18.0, card());
        // lingue: da → a
        let from_label = match (t.from, t.detected) {
            (Some(c), _) => name(c).to_string(),
            (None, Some(c)) => format!("{} (riconosciuto)", name(c)),
            (None, None) => "Riconosci lingua".to_string(),
        };
        let ly = y + 12.0;
        let half = (iw - 32.0 - 12.0) / 2.0;
        let acc = self.accent_c.a(0.28);
        d.pill_w(&from_label, x + 14.0, ly, half, 32.0, 12.5, Some(Act::TrPick(1)), (t.pick == 1).then_some(acc));
        d.round(Ic::Swap, x + 14.0 + half + 6.0, ly, 32.0, 15.0, Act::TrSwap, true, 0.0);
        d.pill_w(name(t.to), x + 14.0 + half + 44.0, ly, half, 32.0, 12.5, Some(Act::TrPick(2)), (t.pick == 2).then_some(acc));
        let mut cy = ly + 32.0 + 8.0;
        if t.pick != 0 {
            // griglia delle lingue
            let cw = (iw - 18.0) / 4.0;
            let mut opts: Vec<(usize, &str)> = Vec::new();
            if t.pick == 1 {
                opts.push((0, "Riconosci"));
            }
            opts.extend(LANGS.iter().enumerate().map(|(i, l)| (i + 1, l.1)));
            for (k, (i, n)) in opts.iter().enumerate() {
                let in_row = (opts.len() - (k / 4) * 4).min(4) as f32;
                let cx = x + 14.0 + (iw - in_row * cw - (in_row - 1.0) * 6.0) / 2.0 + (k % 4) as f32 * (cw + 6.0);
                let ry = cy + (k / 4) as f32 * 34.0;
                let code = if *i == 0 { None } else { Some(LANGS[i - 1].0) };
                let sel = if t.pick == 1 { t.from == code } else { code == Some(t.to) };
                let hot = d.hot(cx, ry, cw, 30.0);
                d.fill(cx, ry, cw, 30.0, 15.0, if sel { self.accent_c } else { ink().a(if hot { 0.16 } else { 0.08 }) });
                d.text(n, 12.0, 600, cx, ry, cw, 30.0, Al::C, if sel { crate::ui::on_accent(self.accent_c) } else { fg() });
                d.zone(cx, ry, cw, 30.0, Act::TrLang(t.pick, *i));
            }
            cy += pick_h;
        }
        // testo da tradurre
        let bx = x + 14.0;
        let bh = in_h + 20.0;
        d.fill(bx, cy, iw, bh, 12.0, ink().a(if focused { 0.12 } else { 0.07 }));
        if focused {
            d.fill(bx, cy, iw, bh, 12.0, self.accent_c.a(0.08));
        }
        if t.text.is_empty() {
            d.text(if focused { "" } else { "Scrivi o incolla il testo" }, 13.5, 400, bx + 12.0, cy + 10.0, iw - 24.0, 22.0, Al::L, muted());
            if !focused {
                let pw = d.pill("Incolla", 0.0, 0.0, 26.0, 11.5, None, true);
                d.zone(bx, cy, iw - pw - 12.0, bh, Act::TrField);
                d.pill("Incolla", bx + iw - pw - 8.0, cy + (bh - 26.0) / 2.0, 26.0, 11.5, Some(Act::TrPaste), false);
            } else {
                d.zone(bx, cy, iw, bh, Act::TrField);
            }
        } else {
            d.wrap(&t.text, 13.5, 400, bx + 12.0, cy + 10.0, iw - 44.0, fg(), true);
            d.zone(bx, cy, iw - 30.0, bh, Act::TrField);
            d.round(Ic::Close, bx + iw - 30.0, cy + 6.0, 26.0, 10.0, Act::TrClear, true, 0.0);
        }
        if focused && self.caret_on() {
            // cursore dopo l'ultimo carattere
            let (cx, cyy) = d.caret_pos(&t.text, 13.5, 400, iw - 44.0);
            d.fill(bx + 12.0 + cx, cy + 10.0 + cyy + 2.0, 1.5, 17.0, 0.0, fg());
        }
        cy += bh + 8.0;
        // traduzione
        if out_h > 0.0 {
            let col = if !t.err.is_empty() { RED } else if t.busy { muted() } else { fg() };
            let head = if t.err.is_empty() { name(t.to).to_uppercase() } else { String::new() };
            d.text(&head, 10.5, 700, bx + 2.0, cy, iw, 16.0, Al::L, muted());
            d.wrap(shown, 13.5, 500, bx + 2.0, cy + 20.0, iw - 40.0, col, true);
            if t.err.is_empty() && !t.busy {
                let copied = now_s(&self.t0) - t.copied_at < 1.4;
                d.round(if copied { Ic::Check } else { Ic::Copy }, bx + iw - 30.0, cy + 14.0, 30.0, 13.0, Act::TrCopy, true, 0.0);
            }
        }
        h
    }

    fn tr_act(&mut self, a: Act) {
        use crate::translate::LANGS;
        match a {
            Act::TrField => self.focus_field(Field::Tr),
            Act::TrPaste => {
                self.tr.text = sys::clipboard_text().unwrap_or_default().chars().take(480).collect();
                self.focus_field(Field::Tr);
                self.tr_soon(10);
            }
            Act::TrClear => {
                self.tr.text.clear();
                self.tr.out.clear();
                self.tr.err.clear();
                self.tr.detected = None;
                self.focus_field(Field::Tr);
            }
            Act::TrCopy => {
                sys::set_clipboard_text(&self.tr.out);
                self.tr.copied_at = now_s(&self.t0);
                unsafe {
                    SetTimer(self.hwnd, T_COPIED, 1500, None);
                }
            }
            Act::TrSwap => {
                let from = self.tr.from.or(self.tr.detected).unwrap_or("it");
                self.tr.from = Some(self.tr.to);
                self.tr.to = from;
                if !self.tr.out.is_empty() && self.tr.err.is_empty() {
                    self.tr.text = std::mem::take(&mut self.tr.out);
                }
                sys::set_setting("TraduciIn", self.tr.to);
                self.tr_soon(10);
            }
            Act::TrPick(k) => self.tr.pick = if self.tr.pick == k { 0 } else { k },
            Act::TrLang(slot, i) => {
                if slot == 1 {
                    self.tr.from = if i == 0 { None } else { Some(LANGS[i - 1].0) };
                } else if i > 0 {
                    self.tr.to = LANGS[i - 1].0;
                    sys::set_setting("TraduciIn", self.tr.to);
                }
                self.tr.pick = 0;
                self.tr_soon(10);
            }
            _ => {}
        }
        self.targets();
        self.request_frame();
    }

    /// Traduce fra poco (mentre si scrive aspetta una pausa).
    fn tr_soon(&mut self, ms: u32) {
        unsafe {
            SetTimer(self.hwnd, T_TR, ms, None);
        }
    }

    fn tr_start(&mut self) {
        let text = self.tr.text.trim().to_string();
        if text.is_empty() {
            self.tr.out.clear();
            self.tr.err.clear();
            self.tr.busy = false;
            self.targets();
            self.request_frame();
            return;
        }
        // numero unico fra tutte le isole: la risposta arriva a tutte, la prende solo questa
        static TR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        self.tr.seq = TR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.tr.busy = true;
        self.tr.err.clear();
        let (seq, from, to) = (self.tr.seq, self.tr.from, self.tr.to);
        std::thread::spawn(move || {
            let det = if from.is_none() { crate::translate::detect(&text) } else { None };
            let src = from.or(det).unwrap_or(if to == "it" { "en" } else { "it" });
            // testo già nella lingua di arrivo: si traduce verso l'italiano (o l'inglese)
            let dst = if src == to { if to == "it" { "en" } else { "it" } } else { to };
            let r = crate::translate::translate(&text, src, dst);
            crate::post(Ev::Translated(seq, r, det));
        });
        self.request_frame();
    }

    // ---------- tastiera ----------

    fn focus_field(&mut self, f: Field) {
        self.focus = Some(f);
        unsafe {
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(self.hwnd);
            SetTimer(self.hwnd, T_CARET, 500, None);
        }
        self.request_frame();
    }

    fn blur(&mut self) {
        self.focus = None;
        unsafe {
            let _ = KillTimer(self.hwnd, T_CARET);
        }
        self.request_frame();
    }

    fn on_char(&mut self, c: char) {
        let Some(f) = self.focus else { return };
        let paste = || sys::clipboard_text().unwrap_or_default();
        match f {
            Field::Tr => {
                let t = &mut self.tr.text;
                match c {
                    '\u{8}' => {
                        t.pop();
                    }
                    '\u{1b}' => {
                        self.blur();
                        return;
                    }
                    '\r' => {
                        self.tr_soon(10);
                        return;
                    }
                    '\u{16}' => *t += &paste(),
                    '\u{1}' => t.clear(),
                    c if !c.is_control() => t.push(c),
                    _ => return,
                }
                if t.chars().count() > 480 {
                    *t = t.chars().take(480).collect();
                }
                self.tr_soon(700);
            }
            Field::WifiPass => {
                let t = &mut self.wifi_pass;
                match c {
                    '\u{8}' => {
                        t.pop();
                    }
                    '\u{1b}' => {
                        self.wifi_act(Act::WifiCancel);
                        return;
                    }
                    '\r' => {
                        if t.chars().count() >= 8 {
                            self.wifi_act(Act::WifiConnect);
                        }
                        return;
                    }
                    '\u{16}' => *t += paste().trim_end_matches(['\r', '\n']),
                    c if !c.is_control() && t.chars().count() < 63 => t.push(c),
                    _ => return,
                }
            }
        }
        self.targets();
        self.request_frame();
    }
}
