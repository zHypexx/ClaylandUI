//! Barra delle applicazioni ("dock") nello stile di Seelen UI: Start e Mostra desktop a sinistra,
//! app aggiunte e aperte al centro, Cestino a destra. Mentre è attiva, la barra di Windows è nascosta.
//! Una dock per ogni schermo; si nasconde quando una finestra la copre e riappare col mouse in basso.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::Storage::Packaging::Appx::GetApplicationUserModelId;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::anim::Spring;
use crate::gfx::*;
use crate::svg::Ic;
use crate::sys;
use crate::tray::Px;

// misure della dock di Seelen (size 40, padding 8, spazio 8, margine 8)
const PAD: f32 = 8.0;
const GAP: f32 = 8.0;
const MARGIN: f32 = 8.0;
const TIP_H: f32 = 44.0;
// la dimensione delle icone si sceglie nelle Impostazioni (32 / 40 / 48)
thread_local! {
    /// rimpicciolimento delle icone quando la barra non ci sta sullo schermo (1 = normali)
    static SHRINK: std::cell::Cell<f32> = const { std::cell::Cell::new(1.0) };
}
fn item() -> f32 {
    crate::cfg::dock_item() * SHRINK.with(|k| k.get())
}
/// spessore massimo della barra (icone grandi): le finestre si fanno di questa misura
const BAR_MAX: f32 = 48.0 + 2.0 * PAD;
fn bar_h() -> f32 {
    item() + 2.0 * PAD
}
fn win_h() -> f32 {
    TIP_H + BAR_MAX + MARGIN
}
/// barra verticale: spazio accanto per l'etichetta col nome
const TIP_W: f32 = 420.0;
fn win_w_v() -> f32 {
    TIP_W + BAR_MAX + MARGIN
}
fn edge() -> u8 {
    crate::cfg::get().dock_edge
}
fn vertical() -> bool {
    crate::cfg::edge_vertical(edge())
}
use crate::cfg::{EDGE_LEFT, EDGE_RIGHT, EDGE_TOP};

/// Finestra della barra su questo monitor (pixel schermo): una striscia lungo il bordo scelto.
fn win_rect(mon: RECT, scale: f32) -> RECT {
    let d = |v: f32| (v * scale).round() as i32;
    match edge() {
        EDGE_TOP => RECT { left: mon.left, top: mon.top, right: mon.right, bottom: mon.top + d(win_h()) },
        EDGE_LEFT => RECT { left: mon.left, top: mon.top, right: mon.left + d(win_w_v()), bottom: mon.bottom },
        EDGE_RIGHT => RECT { left: mon.right - d(win_w_v()), top: mon.top, right: mon.right, bottom: mon.bottom },
        _ => RECT { left: mon.left, top: mon.bottom - d(win_h()), right: mon.right, bottom: mon.bottom },
    }
}

/// Posto dell'isola dentro la barra, quando stanno sullo stesso bordo (barra del monitor principale).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Slot {
    /// rettangolo del posto, pixel schermo, con la barra in vista
    pub rect: RECT,
    /// rettangolo di tutta la barra (pixel schermo)
    pub bar: RECT,
    /// la barra si vede (non è nascosta o in uscita)
    pub visible: bool,
    pub hwnd: isize,
    pub scale: f32,
}
/// posto dell'isola nella barra, per monitor (maniglia del monitor)
static SLOT: std::sync::Mutex<Vec<(isize, Slot)>> = std::sync::Mutex::new(Vec::new());
thread_local! {
    /// bordo e grandezza delle icone con cui sono state fatte le finestre della barra
    static LAYOUT: std::cell::Cell<Option<(u8, u32)>> = const { std::cell::Cell::new(None) };
}
/// lunghezza (DIP) che l'isola di ogni monitor chiede nella barra
static ISLAND_LEN: std::sync::Mutex<Vec<(isize, f32)>> = std::sync::Mutex::new(Vec::new());
/// messaggio all'isola: il suo posto nella barra è cambiato
pub const WM_ISLAND_SLOT: u32 = WM_APP + 43;
/// Alla finestra dell'isola: la barra unita è comparsa dal bordo, compare anche lei.
pub const WM_ISLAND_REVEAL: u32 = WM_APP + 44;
/// Alla barra: l'isola unita è comparsa dal bordo, compare anche lei.
const WM_DOCK_REVEAL: u32 = WM_APP + 45;

/// Il posto dell'isola nella barra del monitor `mon` (se isola e barra sono unite).
pub fn slot_for(mon: HMONITOR) -> Option<Slot> {
    SLOT.lock().unwrap().iter().find(|(m, _)| *m == mon.0 as isize).map(|(_, s)| *s)
}

fn set_slot(mon: isize, s: Option<Slot>) {
    let changed = {
        let mut g = SLOT.lock().unwrap();
        let old = g.iter().position(|(m, _)| *m == mon);
        let ch = old.map(|i| g[i].1) != s;
        if let Some(i) = old {
            g.remove(i);
        }
        if let Some(s) = s {
            g.push((mon, s));
        }
        ch
    };
    if changed {
        unsafe {
            let _ = PostMessageW(crate::main_hwnd(), WM_ISLAND_SLOT, WPARAM(mon as usize), LPARAM(0));
        }
    }
}

fn clear_slots() {
    let mons: Vec<isize> = SLOT.lock().unwrap().iter().map(|(m, _)| *m).collect();
    for m in mons {
        set_slot(m, None);
    }
}

/// Isola e barra sullo stesso bordo: un'unica barra. Dall'isola: con le impostazioni del suo
/// monitor (vedi `cfg::with_mon`).
pub fn merged() -> bool {
    let c = crate::cfg::get();
    (c.dock || std::env::var("DI_DOCK").is_ok()) && c.island_edge == c.dock_edge
}

/// L'isola del monitor `mon` dice quanto spazio le serve nella barra (lungo la barra, DIP).
/// Si chiama dal disegno dell'isola (stesso thread): se cambia, la barra si ridisegna subito, così
/// isola e barra si muovono nello stesso fotogramma. Vero se la barra è cambiata.
pub fn set_island_len(mon: HMONITOR, l: f32) -> bool {
    let m = mon.0 as isize;
    {
        let mut g = ISLAND_LEN.lock().unwrap();
        match g.iter_mut().find(|(k, _)| *k == m) {
            Some((_, old)) if (*old - l).abs() <= 0.25 => return false,
            Some((_, old)) => *old = l,
            None => g.push((m, l)),
        }
    }
    let mut done = false;
    // la barra si disegna con le sue impostazioni, non con quelle del monitor dell'isola
    crate::cfg::with_mon(None, || {
        DOCK.with(|d| {
            if let Ok(mut d) = d.try_borrow_mut() {
                if let Some(d) = d.as_mut() {
                    if let Some(i) = d.views.iter().position(|v| v.hmon == m) {
                        d.render(i, false);
                        done = true;
                    }
                }
            }
        })
    });
    if !done {
        let h = FIRST_HWND.load(Ordering::Relaxed);
        if h != 0 {
            unsafe {
                let _ = PostMessageW(HWND(h as *mut c_void), WM_DOCK_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }
    true
}

/// Stile di isola e barra sullo stesso bordo: 0 isola sopra, 1 affiancate, 2 isola nella barra.
pub fn style() -> u8 {
    crate::cfg::get().merge_style
}

/// Spazio tra i pezzi della barra con lo stile "affiancate".
const SPLIT: f32 = 10.0;

/// Spazio dell'isola nella barra del monitor `hmon`.
fn island_len_on(hmon: isize) -> f32 {
    ISLAND_LEN.lock().unwrap().iter().find(|(k, _)| *k == hmon).map(|(_, l)| l.max(0.0)).unwrap_or(0.0)
}
/// Angoli della barra, come scelti nelle Impostazioni (pillola: metà dello spessore).
fn radius() -> f32 {
    match crate::cfg::get().dock_round {
        0 => 6.0,
        2 => 20.0,
        3 => bar_h() / 2.0,
        _ => 14.0,
    }
}
const ICON_PX: i32 = 64;

const DOT: Col = Col(0.63, 0.63, 0.67, 1.0);
const BADGE_BG: Col = Col(0.32, 0.32, 0.36, 1.0);
const SEP: Col = Col(0.44, 0.44, 0.48, 0.8);

const WM_DOCK_CHECK: u32 = WM_APP + 40;
const WM_DOCK_FRAME: u32 = WM_APP + 41;
const WM_DOCK_MENU: u32 = WM_APP + 42;
const T_REFRESH: usize = 1;
const T_POLL: usize = 2;
const T_REVEAL: usize = 3;
const T_LEAVE: usize = 4;
const T_REBUILD: usize = 5;
const T_PREVIEW: usize = 6;
const T_PVCLOSE: usize = 7;
/// secondo passaggio del vetro (luminosità da rileggere)
const T_GLASS: usize = 8;

const PKEY_AUMID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 5 };
const RECYCLE_BIN: &str = "::{645FF040-5081-101B-9F08-00AA002F954E}";

static FIRST_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static DOCK: RefCell<Option<Dock>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Start,
    Desktop,
    App,
    Trash,
}

#[derive(Clone)]
struct Item {
    kind: Kind,
    key: String,
    name: String,
    pin: Option<String>,
    aumid: Option<String>,
    exe: String,
    icon_src: String,
    wins: Vec<isize>,
    titles: Vec<String>,
}

impl Item {
    /// Oggetto finto per il menu generale (clic destro su una zona vuota della barra).
    fn default_general() -> Item {
        Item { kind: Kind::Start, key: String::new(), name: String::new(), pin: None, aumid: None, exe: String::new(), icon_src: String::new(), wins: Vec::new(), titles: Vec::new() }
    }
}

struct Pin {
    entry: String,
    name: String,
    aumid: Option<String>,
    exe: String,
}

struct WinInfo {
    hwnd: isize,
    exe: String,
    aumid: Option<String>,
    title: String,
}

struct View {
    hwnd: HWND,
    g: Option<Gfx>,
    scale: f32,
    mon: RECT,
    /// maniglia e identità del monitor (per l'isola di quel monitor e le sue impostazioni)
    hmon: isize,
    key: String,
    bmps: HashMap<String, (usize, ID2D1Bitmap1, ID2D1BitmapBrush1)>,
    y: Spring,
    shown: bool,
    covered: bool,
    revealed: bool,
    /// a schermo intero c'è un gioco
    game: bool,
    /// decimi di secondo col mouse sul bordo in basso
    edge_n: u8,
    hovered: bool,
    mouse: (f32, f32),
    hover: Option<usize>,
    pressed: Option<usize>,
    zones: Vec<(Rc, usize)>,
    bar: Rc,
    tip: Option<Rc>,
    animating: bool,
    last_t: f64,
    frame_pending: bool,
    snap: Option<(u32, u32, Vec<u8>)>,
    /// forme e parametri del vetro dell'ultimo disegno; il disegno era sopra il vetro?
    gl: Option<(Vec<crate::glass::Shape>, crate::glass::Params)>,
    gl_used: bool,
    /// sagoma della finestra dell'ultimo disegno (SetWindowRgn costa: solo se cambia)
    rgn_key: [i32; 9],
}

/// Un pezzo della barra.
#[derive(Clone, Copy, PartialEq)]
enum El {
    /// il posto dell'isola (unite)
    Slot,
    Sep,
    /// spazio vuoto tra due pezzi della barra (stile "affiancate")
    Gap,
    It(usize),
}

pub struct Dock {
    items: Vec<Item>,
    pins: Vec<Pin>,
    running_order: Vec<String>,
    names: HashMap<String, String>,
    icons: HashMap<String, Option<Arc<Px>>>,
    views: Vec<View>,
    fg: isize,
    trash_full: bool,
    t0: Instant,
    shell_msg: u32,
    testing: bool,
    pv_pending: Option<usize>,
    /// ultima lettura del Cestino (costa ~8 ms: al massimo ogni 30 s, o subito dopo averlo svuotato)
    trash_t: Option<Instant>,
    /// impronta di ciò che si vede (oggetti, finestre, titoli, primo piano): si ridisegna solo se cambia
    sig: u64,
}

// ---------- avvio / spegnimento ----------

pub fn enabled() -> bool {
    crate::cfg::get().dock
}

/// All'avvio dell'isola: crea la dock se è attiva, altrimenti si assicura che la barra di Windows si veda.
pub fn start() {
    // DI_REALDOCK: prova con la barra vera (nasconde quella di Windows come l'app installata)
    let testing = std::env::var("DI_DOCK").is_ok() && std::env::var("DI_REALDOCK").is_err();
    if !enabled() && !testing && std::env::var("DI_REALDOCK").is_err() {
        restore_taskbar();
        return;
    }
    create(testing);
}

/// Attiva o disattiva la dock (dal menu dell'isola).
pub fn set_enabled(on: bool) {
    let mut c = crate::cfg::get();
    c.dock = on;
    crate::cfg::save(&c);
    apply();
}

/// Applica le impostazioni attuali: accende, spegne o ridisegna la barra.
pub fn apply() {
    let on = crate::cfg::get().dock;
    let exists = DOCK.with(|d| d.borrow().is_some());
    if on && exists {
        // finestre da rifare solo se cambiano bordo o grandezza delle icone; altrimenti basta
        // ridisegnare (niente sfarfallio a ogni modifica nelle Impostazioni)
        let key = (edge(), crate::cfg::dock_item().to_bits());
        let same = LAYOUT.with(|l| l.replace(Some(key)) == Some(key));
        with_dock(|d, _| {
            if !same {
                d.drop_views();
                d.make_views();
            }
            d.sig = 0;
            d.refresh();
        });
        return;
    }
    if on {
        create(false);
    } else {
        destroy();
        restore_taskbar();
    }
}

/// All'uscita: la barra di Windows torna visibile (l'impostazione resta per il prossimo avvio).
pub fn shutdown() {
    let had = DOCK.with(|d| d.try_borrow().map(|d| d.as_ref().map(|d| !d.testing).unwrap_or(false)).unwrap_or(false));
    if had {
        restore_taskbar();
    }
}

/// Avvisa la dock di un cambio di finestra in primo piano (dagli agganci dell'isola).
pub fn check() {
    let h = FIRST_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut c_void), WM_DOCK_CHECK, WPARAM(0), LPARAM(0));
        }
    }
}

/// Elenco degli oggetti (solo per le prove).
/// Contatori per le prove: giri del controllo, barre di Windows trovate, nascoste, giri finiti.
static DIAG: [AtomicIsize; 5] = [AtomicIsize::new(0), AtomicIsize::new(0), AtomicIsize::new(0), AtomicIsize::new(0), AtomicIsize::new(0)];

pub fn debug() -> String {
    let dg: Vec<isize> = DIAG.iter().map(|a| a.load(Ordering::Relaxed)).collect();
    crate::trace(&format!("controllo giri={} trovate={} nascoste={} finiti={} timer_persi={}", dg[0], dg[1], dg[2], dg[3], dg[4]));
    DOCK.with(|d| {
        let Ok(d) = d.try_borrow() else { return "busy".into() };
        let Some(d) = d.as_ref() else { return "off".into() };
        let v: Vec<String> = d.items.iter().map(|it| format!("{:?} {:?} pin={} wins={} icon={} aumid={:?}", it.kind, it.name, it.pin.is_some(), it.wins.len(), d.icons.get(&it.icon_src).map(|p| p.is_some()).unwrap_or(false), it.aumid)).collect();
        let vv: Vec<String> = d.views.iter().map(|v| format!("g={} scale={} y={:.1}->{} shown={} covered={} anim={} bar={:?}", v.g.is_some(), v.scale, v.y.pos, v.y.target, v.shown, v.covered, v.animating, v.bar)).collect();
        let sl = d.views.first().and_then(|v| slot_for(HMONITOR(v.hmon as *mut _)));
        format!("{:?} views={} bar_w={} edge={} slot={:?} items:\n  {}", vv, d.views.len(), d.bar_len(0), edge(), sl, v.join("\n  "))
    })
}

/// Immagine della prima dock (solo per le prove).
/// Rettangolo della prima finestra della barra (solo per le prove).
pub fn first_rect() -> Option<RECT> {
    let h = FIRST_HWND.load(Ordering::Relaxed);
    if h == 0 {
        return None;
    }
    let mut r = RECT::default();
    unsafe { GetWindowRect(HWND(h as *mut c_void), &mut r).ok().map(|_| r) }
}

/// Pixel del vetro della barra (solo per le prove).
pub fn glass_snapshot() -> Option<(u32, u32, Vec<u8>)> {
    DOCK.with(|d| d.try_borrow().ok()?.as_ref()?.views.first()?.g.as_ref()?.glass_pixels())
}

pub fn snapshot() -> Option<(u32, u32, Vec<u8>)> {
    DOCK.with(|d| {
        let mut d = d.try_borrow_mut().ok()?;
        let dock = d.as_mut()?;
        dock.render(0, true);
        dock.views.first_mut()?.snap.take()
    })
}

fn create(testing: bool) {
    let exists = DOCK.with(|d| d.borrow().is_some());
    if exists {
        return;
    }
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("ClaylandUIDock"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    }
    let mut dock = Dock {
        items: Vec::new(),
        pins: Vec::new(),
        running_order: Vec::new(),
        names: HashMap::new(),
        icons: HashMap::new(),
        views: Vec::new(),
        fg: 0,
        trash_full: false,
        t0: Instant::now(),
        shell_msg: unsafe { RegisterWindowMessageW(w!("SHELLHOOK")) },
        testing,
        pv_pending: None,
        trash_t: None,
        sig: 0,
    };
    dock.pins = load_pins().into_iter().map(|e| resolve_pin(&e)).collect();
    LAYOUT.with(|l| l.set(Some((edge(), crate::cfg::dock_item().to_bits()))));
    dock.make_views();
    dock.refresh();
    if !testing {
        hide_taskbar();
        watch_taskbar(true);
    }
    DOCK.with(|d| *d.borrow_mut() = Some(dock));
}

/// Explorer rimette su la sua barra (mouse sul bordo in basso, tasto Windows): la si rinasconde
/// subito, non al giro successivo. Nei giochi la barra comparsa rubava il mouse.
static TRAY_HOOK: AtomicIsize = AtomicIsize::new(0);

fn watch_taskbar(on: bool) {
    use windows::Win32::UI::Accessibility::*;
    unsafe {
        let old = TRAY_HOOK.swap(0, Ordering::Relaxed);
        if old != 0 {
            let _ = UnhookWinEvent(HWINEVENTHOOK(old as *mut c_void));
        }
        if on {
            // il processo di Explorer dalle sue barre (0 = tutti, se non si trova)
            let shell = taskbars().first().map(|h| pid_of(*h)).unwrap_or(0);
            let h = SetWinEventHook(EVENT_OBJECT_SHOW, EVENT_OBJECT_SHOW, None, Some(on_tray_show), shell, 0, WINEVENT_OUTOFCONTEXT);
            TRAY_HOOK.store(h.0 as isize, Ordering::Relaxed);
        }
    }
}

unsafe extern "system" fn on_tray_show(_h: windows::Win32::UI::Accessibility::HWINEVENTHOOK, _e: u32, hwnd: HWND, obj: i32, _c: i32, _t: u32, _ms: u32) {
    if obj != OBJID_WINDOW.0 || hwnd.0.is_null() {
        return;
    }
    if matches!(class_of(hwnd).as_str(), "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") && pid_of(hwnd) != GetCurrentProcessId() {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

fn destroy() {
    watch_taskbar(false);
    let dock = DOCK.with(|d| d.borrow_mut().take());
    if let Some(mut dock) = dock {
        dock.drop_views();
    }
    FIRST_HWND.store(0, Ordering::Relaxed);
    clear_slots();
}

// ---------- barra di Windows ----------

unsafe fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    pid
}

unsafe fn class_of(h: HWND) -> String {
    let mut b = [0u16; 128];
    let n = GetClassNameW(h, &mut b);
    String::from_utf16_lossy(&b[..n.max(0) as usize])
}

/// Le barre di Windows (principale e degli altri schermi), di Explorer. Si cercano tra tutte le
/// finestre e si riconoscono dal programma (explorer.exe): la nostra icona di sistema usa anche
/// lei una finestra "Shell_TrayWnd", e la finestra del desktop non sempre porta a Explorer.
fn taskbars() -> Vec<HWND> {
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        let out = &mut *(lp.0 as *mut Vec<HWND>);
        let c = class_of(h);
        if (c == "Shell_TrayWnd" || c == "Shell_SecondaryTrayWnd") && pid_of(h) != GetCurrentProcessId() && sys::process_name(pid_of(h)).eq_ignore_ascii_case("explorer.exe") {
            out.push(h);
        }
        true.into()
    }
    let mut out: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut out as *mut Vec<HWND> as isize));
    }
    // la principale per prima (serve ai messaggi della barra)
    out.sort_by_key(|h| unsafe { class_of(*h) != "Shell_TrayWnd" });
    out
}

fn appbar_state(set: Option<u32>) -> u32 {
    unsafe {
        let mut d = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
        if let Some(t) = taskbars().first() {
            d.hWnd = *t;
        }
        match set {
            Some(s) => {
                d.lParam = LPARAM(s as isize);
                SHAppBarMessage(ABM_SETSTATE, &mut d) as u32
            }
            None => SHAppBarMessage(ABM_GETSTATE, &mut d) as u32,
        }
    }
}

/// Prova con la barra vera (DI_REALDOCK): non tocca i valori salvati dell'app installata.
fn real_test() -> bool {
    std::env::var("DI_REALDOCK").is_ok()
}

fn hide_taskbar() {
    if !real_test() && sys::setting("TaskbarHidden").as_deref() != Some("1") {
        // se c'è Seelen, è lui ad averla messa in "nascondi automaticamente": al ripristino torna normale.
        // Anche "nascondi automaticamente" già attivo di solito viene da un'altra barra (o da una
        // chiusura a metà): al ripristino la barra di Windows torna sempre visibile.
        let seelen = unsafe { FindWindowW(w!("Tauri Window"), w!("Dock/Taskbar")).map(|h| !h.0.is_null()).unwrap_or(false) };
        let now = appbar_state(None);
        let prev = if seelen || now & ABS_AUTOHIDE != 0 { ABS_ALWAYSONTOP } else { now };
        sys::set_setting("TaskbarPrevState", &prev.to_string());
        sys::set_setting("TaskbarHidden", "1");
    } else if !real_test() && sys::setting("TaskbarPrevState").and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v & ABS_AUTOHIDE != 0) {
        // salvato male dalle versioni prima della 1.6.6: al ripristino deve tornare visibile
        sys::set_setting("TaskbarPrevState", &ABS_ALWAYSONTOP.to_string());
    }
    // nascosta automaticamente: le finestre ingrandite usano tutto lo schermo
    appbar_state(Some(ABS_AUTOHIDE));
    for t in taskbars() {
        unsafe {
            let _ = ShowWindow(t, SW_HIDE);
        }
    }
}

/// Rimette la barra di Windows com'era (se l'avevamo nascosta noi).
pub fn restore_taskbar() {
    // prima si smette di rinasconderla, altrimenti tornerebbe subito via
    watch_taskbar(false);
    if real_test() || sys::setting("TaskbarHidden").as_deref() != Some("1") {
        return;
    }
    let prev = sys::setting("TaskbarPrevState").and_then(|s| s.parse().ok()).unwrap_or(ABS_ALWAYSONTOP);
    appbar_state(Some(prev));
    for t in taskbars() {
        unsafe {
            let _ = ShowWindow(t, SW_SHOWNA);
        }
    }
    sys::set_setting("TaskbarHidden", "0");
}

// ---------- app aggiunte ----------

fn seelen_pins() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let p = std::path::Path::new(&appdata).join("com.seelen.seelen-ui").join("data").join("seelen-weg").join("state.yml");
    let Ok(t) = std::fs::read_to_string(p) else { return Vec::new() };
    let mut out = Vec::new();
    let mut in_center = false;
    let (mut path, mut pinned) = (None::<String>, false);
    let flush = |path: &mut Option<String>, pinned: &mut bool, out: &mut Vec<String>| {
        if let (Some(p), true) = (path.take(), *pinned) {
            out.push(p);
        }
        *pinned = false;
    };
    for line in t.lines() {
        if !line.starts_with(' ') && !line.starts_with('-') {
            flush(&mut path, &mut pinned, &mut out);
            in_center = line.trim_end() == "center:";
            continue;
        }
        if !in_center {
            continue;
        }
        let l = line.trim();
        if l.starts_with("- ") {
            flush(&mut path, &mut pinned, &mut out);
        }
        let l = l.trim_start_matches("- ");
        if let Some(v) = l.strip_prefix("path: ") {
            path = Some(v.trim_matches(|c| c == '\'' || c == '"').to_string());
        } else if l == "pinned: true" {
            pinned = true;
        }
    }
    flush(&mut path, &mut pinned, &mut out);
    out
}

fn taskbar_folder_pins() -> Vec<String> {
    let Some(appdata) = std::env::var_os("APPDATA") else { return Vec::new() };
    let dir = std::path::Path::new(&appdata).join("Microsoft\\Internet Explorer\\Quick Launch\\User Pinned\\TaskBar");
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().map(|x| x.eq_ignore_ascii_case("lnk")).unwrap_or(false)).map(|p| p.display().to_string()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn load_pins() -> Vec<String> {
    if let Some(s) = sys::setting("DockPins") {
        return s.split('|').filter(|x| !x.is_empty()).map(String::from).collect();
    }
    // prima volta: le app aggiunte nella dock di Seelen, altrimenti quelle della barra di Windows
    let mut v = seelen_pins();
    if v.is_empty() {
        v = taskbar_folder_pins();
    }
    sys::set_setting("DockPins", &v.join("|"));
    v
}

fn save_pins(pins: &[Pin]) {
    sys::set_setting("DockPins", &pins.iter().map(|p| p.entry.as_str()).collect::<Vec<_>>().join("|"));
}

fn file_stem(p: &str) -> String {
    std::path::Path::new(p).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
}

unsafe fn prop_string(store: &IPropertyStore, key: &PROPERTYKEY) -> Option<String> {
    let v = store.GetValue(key).ok()?;
    let p = PropVariantToStringAlloc(&v).ok()?;
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as *const c_void));
    (!s.is_empty()).then_some(s)
}

fn resolve_pin(entry: &str) -> Pin {
    if let Some(a) = entry.strip_prefix("aumid:") {
        let name = apps_folder_name(a).unwrap_or_else(|| a.to_string());
        return Pin { entry: entry.to_string(), name, aumid: Some(a.to_string()), exe: String::new() };
    }
    if entry.to_lowercase().ends_with(".lnk") {
        unsafe {
            let mut exe = String::new();
            let mut aumid = None;
            if let Ok(sl) = CoCreateInstance::<_, IShellLinkW>(&ShellLink, None, CLSCTX_INPROC_SERVER) {
                if let Ok(pf) = sl.cast::<IPersistFile>() {
                    if pf.Load(&HSTRING::from(entry), STGM_READ).is_ok() {
                        let mut buf = [0u16; 520];
                        let mut fd = WIN32_FIND_DATAW::default();
                        if sl.GetPath(&mut buf, &mut fd, 0).is_ok() {
                            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
                            exe = String::from_utf16_lossy(&buf[..n]);
                        }
                        if let Ok(ps) = sl.cast::<IPropertyStore>() {
                            aumid = prop_string(&ps, &PKEY_AUMID);
                        }
                    }
                }
            }
            let name = display_name(entry).unwrap_or_else(|| file_stem(entry));
            return Pin { entry: entry.to_string(), name, aumid, exe };
        }
    }
    Pin { entry: entry.to_string(), name: file_stem(entry), aumid: None, exe: entry.to_string() }
}

fn display_name(path: &str) -> Option<String> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None).ok()?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s.map(|s| s.trim_end_matches(".lnk").to_string())
    }
}

fn apps_folder_item(aumid: &str) -> Option<IShellItem> {
    unsafe { SHCreateItemInKnownFolder(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, &HSTRING::from(aumid)).ok() }
}

pub fn apps_folder_name(aumid: &str) -> Option<String> {
    unsafe {
        let item = apps_folder_item(aumid)?;
        let p = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Icona di sistema (come in Esplora file) di un collegamento, un programma o un'app del menu Start.
fn shell_icon(src: &str) -> Option<Arc<Px>> {
    unsafe {
        let item: IShellItem = match src.strip_prefix("aumid:") {
            Some(a) => apps_folder_item(a)?,
            None => SHCreateItemFromParsingName(&HSTRING::from(src), None).ok()?,
        };
        let f: IShellItemImageFactory = item.cast().ok()?;
        let hb = f.GetImage(SIZE { cx: ICON_PX, cy: ICON_PX }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let out = bitmap_px(hb);
        let _ = DeleteObject(hb);
        out
    }
}

unsafe fn bitmap_px(hb: HBITMAP) -> Option<Arc<Px>> {
    let mut bm = BITMAP::default();
    if GetObjectW(hb, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut c_void)) == 0 {
        return None;
    }
    let (w, h) = (bm.bmWidth, bm.bmHeight.abs());
    if w <= 0 || h <= 0 || w > 512 || h > 512 {
        return None;
    }
    let mut bi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER { biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() },
        ..Default::default()
    };
    let mut px = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(None);
    let ok = GetDIBits(dc, hb, 0, h as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS) != 0;
    let _ = DeleteDC(dc);
    if !ok {
        return None;
    }
    // la shell a volte dà colori non premoltiplicati: si sistemano qui
    let straight = px.chunks_exact(4).any(|p| p[0] > p[3] || p[1] > p[3] || p[2] > p[3]);
    let no_alpha = !px.chunks_exact(4).any(|p| p[3] != 0);
    for p in px.chunks_exact_mut(4) {
        if no_alpha {
            p[3] = 255;
        } else if straight {
            let a = p[3] as u32;
            p[0] = (p[0] as u32 * a / 255) as u8;
            p[1] = (p[1] as u32 * a / 255) as u8;
            p[2] = (p[2] as u32 * a / 255) as u8;
        }
    }
    Some(Arc::new(Px { w: w as u32, h: h as u32, px }))
}

// ---------- finestre aperte ----------

fn process_exe(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 520];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = CloseHandle(h);
        if ok {
            String::from_utf16_lossy(&buf[..n as usize])
        } else {
            String::new()
        }
    }
}

fn process_aumid(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 260];
        let mut n = buf.len() as u32;
        let r = GetApplicationUserModelId(h, &mut n, PWSTR(buf.as_mut_ptr()));
        let _ = CloseHandle(h);
        if r.is_err() || n == 0 {
            return None;
        }
        Some(String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]))
    }
}

unsafe fn window_aumid(h: HWND) -> Option<String> {
    let store: IPropertyStore = SHGetPropertyStoreForWindow(h).ok()?;
    prop_string(&store, &PKEY_AUMID)
}

/// Le finestre che la barra di Windows mostrerebbe, dalla più recente.
fn taskbar_windows() -> Vec<WinInfo> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<HWND>);
        v.push(h);
        TRUE
    }
    let mut all: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut all as *mut Vec<HWND> as isize));
    }
    let me = unsafe { GetCurrentProcessId() };
    let mut out = Vec::new();
    for h in all {
        unsafe {
            if !IsWindowVisible(h).as_bool() {
                continue;
            }
            let ex = GetWindowLongW(h, GWL_EXSTYLE) as u32;
            let app = ex & WS_EX_APPWINDOW.0 != 0;
            if ex & WS_EX_NOACTIVATE.0 != 0 || (!app && ex & WS_EX_TOOLWINDOW.0 != 0) {
                continue;
            }
            if !app && GetWindow(h, GW_OWNER).map(|o| !o.0.is_null()).unwrap_or(false) {
                continue;
            }
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, &mut cloaked as *mut u32 as *mut c_void, 4);
            if cloaked != 0 {
                continue;
            }
            if GetWindowTextLengthW(h) == 0 {
                continue;
            }
            let pid = pid_of(h);
            if pid == me {
                continue;
            }
            let class = class_of(h);
            if matches!(class.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                continue;
            }
            let mut t = [0u16; 256];
            let n = GetWindowTextW(h, &mut t);
            let title = String::from_utf16_lossy(&t[..n.max(0) as usize]);
            let aumid = window_aumid(h).or_else(|| process_aumid(pid));
            out.push(WinInfo { hwnd: h.0 as isize, exe: process_exe(pid), aumid, title });
        }
    }
    out
}

/// Un'app aggiunta corrisponde al programma di una finestra: stesso file, oppure stesso nome nella
/// stessa cartella (es. Discord: il collegamento avvia Update.exe, la finestra è di app-1.0.x\\Discord.exe).
fn pin_matches_exe(p: &Pin, exe: &str) -> bool {
    if p.exe.is_empty() || exe.is_empty() {
        return false;
    }
    if p.exe.eq_ignore_ascii_case(exe) {
        return true;
    }
    let (pp, we) = (std::path::Path::new(&p.exe), std::path::Path::new(exe));
    let same_dir = pp.parent().map(|d| we.starts_with(d) && d.components().count() > 3).unwrap_or(false);
    let stem = file_stem(exe).to_lowercase();
    same_dir && (p.name.to_lowercase().contains(&stem) || stem.contains(&p.name.to_lowercase()))
}

fn same(a: &Option<String>, b: &Option<String>) -> bool {
    matches!((a, b), (Some(x), Some(y)) if x.eq_ignore_ascii_case(y))
}

// ---------- tasti ----------

unsafe fn send_keys(seq: &[(VIRTUAL_KEY, bool)]) {
    let inputs: Vec<INPUT> = seq
        .iter()
        .map(|&(vk, up)| INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: 0, dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) }, time: 0, dwExtraInfo: 0 } },
        })
        .collect();
    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

fn launch(target: &str) {
    let t = match target.strip_prefix("aumid:") {
        Some(a) => format!("shell:AppsFolder\\{a}"),
        None => target.to_string(),
    };
    sys::open_uri(&t);
}

fn now(t0: &Instant) -> f64 {
    t0.elapsed().as_secs_f64()
}

// ---------- la dock ----------

impl Dock {
    fn make_views(&mut self) {
        unsafe extern "system" fn cb(m: HMONITOR, _dc: HDC, _r: *mut RECT, lp: LPARAM) -> BOOL {
            let v = &mut *(lp.0 as *mut Vec<(RECT, bool)>);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(m, &mut mi).as_bool() {
                v.push((mi.rcMonitor, mi.dwFlags & MONITORINFOF_PRIMARY != 0));
            }
            TRUE
        }
        let mut mons: Vec<(RECT, bool)> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(HDC::default(), None, Some(cb), LPARAM(&mut mons as *mut _ as isize));
        }
        mons.sort_by_key(|(_, primary)| !*primary);
        if self.testing && std::env::var("DI_MULTI").is_err() {
            mons.truncate(1);
        }
        for (mon, _) in mons {
            unsafe {
                let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
                let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
                let Ok(hwnd) = CreateWindowExW(ex, w!("ClaylandUIDock"), w!("Dock"), WS_POPUP, mon.left, mon.bottom - 120, mon.right - mon.left, 120, None, None, hinst, None).inspect(|h| crate::sys::capture_affinity(*h)) else {
                    continue;
                };
                let scale = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                let wr = win_rect(mon, scale);
                let (pw, ph) = (wr.right - wr.left, wr.bottom - wr.top);
                let _ = SetWindowPos(hwnd, HWND_TOPMOST, wr.left, wr.top, pw, ph, SWP_NOACTIVATE);
                let g = Gfx::new(hwnd, pw as u32, ph as u32, scale).ok();
                if self.views.is_empty() {
                    FIRST_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
                    let _ = RegisterShellHookWindow(hwnd);
                    SetTimer(hwnd, T_POLL, 1000, None);
                }
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let hm = MonitorFromRect(&mon, MONITOR_DEFAULTTONEAREST);
                self.views.push(View {
                    hwnd,
                    g,
                    scale,
                    mon,
                    hmon: hm.0 as isize,
                    key: crate::sys::monitor_key(hm).unwrap_or_default(),
                    bmps: HashMap::new(),
                    y: Spring::new(bar_h() + MARGIN + 6.0, 300.0, 0.08),
                    shown: true,
                    covered: false,
                    revealed: false,
                    game: false,
                    edge_n: 0,
                    hovered: false,
                    mouse: (-1.0, -1.0),
                    hover: None,
                    pressed: None,
                    zones: Vec::new(),
                    bar: Rc::new(0.0, 0.0, 0.0, 0.0),
                    tip: None,
                    animating: false,
                    last_t: 0.0,
                    frame_pending: false,
                    snap: None,
                    gl: None,
                    gl_used: false,
                    rgn_key: [0; 9],
                });
            }
        }
        for i in 0..self.views.len() {
            self.update_visibility(i);
        }
    }

    fn drop_views(&mut self) {
        crate::preview::hide();
        clear_slots();
        for v in self.views.drain(..) {
            // altrimenti la cattura dello schermo per il vetro resterebbe accesa per sempre
            crate::glass::untrack(v.hwnd);
            unsafe {
                let _ = DeregisterShellHookWindow(v.hwnd);
                drop(v.g);
                let _ = DestroyWindow(v.hwnd);
            }
        }
    }

    fn view_of(&self, h: HWND) -> Option<usize> {
        self.views.iter().position(|v| v.hwnd == h)
    }

    /// Ricostruisce l'elenco: Start, Mostra desktop | app aggiunte e aperte | Cestino.
    fn refresh(&mut self) {
        let wins = taskbar_windows();
        self.fg = unsafe { GetForegroundWindow().0 as isize };
        let c = crate::cfg::get();
        let mut items = Vec::new();
        if c.dock_start {
            items.push(Item { kind: Kind::Start, key: "start".into(), name: "Start".into(), pin: None, aumid: None, exe: String::new(), icon_src: String::new(), wins: vec![], titles: vec![] });
        }
        if c.dock_desktop {
            items.push(Item { kind: Kind::Desktop, key: "desktop".into(), name: "Mostra desktop".into(), pin: None, aumid: None, exe: String::new(), icon_src: String::new(), wins: vec![], titles: vec![] });
        }
        let mut used = vec![false; wins.len()];
        for p in &self.pins {
            let mut it = Item {
                kind: Kind::App,
                key: format!("pin:{}", p.entry.to_lowercase()),
                name: p.name.clone(),
                pin: Some(p.entry.clone()),
                aumid: p.aumid.clone(),
                exe: p.exe.clone(),
                icon_src: p.entry.clone(),
                wins: vec![],
                titles: vec![],
            };
            for (i, w) in wins.iter().enumerate() {
                if used[i] {
                    continue;
                }
                let hit = same(&p.aumid, &w.aumid) || (w.aumid.is_none() && pin_matches_exe(p, &w.exe)) || (p.aumid.is_none() && !p.exe.is_empty() && p.exe.eq_ignore_ascii_case(&w.exe));
                if hit {
                    used[i] = true;
                    it.wins.push(w.hwnd);
                    it.titles.push(w.title.clone());
                }
            }
            items.push(it);
        }
        // app aperte non aggiunte, raggruppate per app, nell'ordine in cui sono comparse
        let mut groups: Vec<Item> = Vec::new();
        for (i, w) in wins.iter().enumerate() {
            if used[i] {
                continue;
            }
            let key = match &w.aumid {
                Some(a) => format!("aumid:{}", a.to_lowercase()),
                None => format!("exe:{}", w.exe.to_lowercase()),
            };
            if let Some(gi) = groups.iter_mut().find(|g| g.key == key) {
                gi.wins.push(w.hwnd);
                gi.titles.push(w.title.clone());
                continue;
            }
            let packaged = w.aumid.as_deref().map(|a| a.contains('!')).unwrap_or(false);
            let icon_src = match &w.aumid {
                Some(a) if packaged || apps_folder_item(a).is_some() => format!("aumid:{a}"),
                _ => w.exe.clone(),
            };
            let name = self
                .names
                .entry(key.clone())
                .or_insert_with(|| w.aumid.as_deref().and_then(apps_folder_name).unwrap_or_else(|| file_stem(&w.exe)))
                .clone();
            groups.push(Item { kind: Kind::App, key, name, pin: None, aumid: w.aumid.clone(), exe: w.exe.clone(), icon_src, wins: vec![w.hwnd], titles: vec![w.title.clone()] });
        }
        self.running_order.retain(|k| groups.iter().any(|g| &g.key == k));
        for g in &groups {
            if !self.running_order.contains(&g.key) {
                self.running_order.push(g.key.clone());
            }
        }
        for k in self.running_order.clone() {
            if let Some(g) = groups.iter().find(|g| g.key == k) {
                items.push(g.clone());
            }
        }
        // cestino: icona piena o vuota
        let stale = self.trash_t.map(|t| t.elapsed().as_secs() >= 30).unwrap_or(true);
        let full = if c.dock_trash && stale {
            self.trash_t = Some(Instant::now());
            unsafe {
                let mut q = SHQUERYRBINFO { cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
                SHQueryRecycleBinW(PCWSTR::null(), &mut q).is_ok() && q.i64NumItems > 0
            }
        } else {
            self.trash_full
        };
        if full != self.trash_full {
            self.trash_full = full;
            self.icons.remove(RECYCLE_BIN);
        }
        if c.dock_trash {
            items.push(Item { kind: Kind::Trash, key: "trash".into(), name: "Cestino".into(), pin: None, aumid: None, exe: String::new(), icon_src: RECYCLE_BIN.into(), wins: vec![], titles: vec![] });
        }

        for it in &items {
            if !it.icon_src.is_empty() && !self.icons.contains_key(&it.icon_src) {
                let px = shell_icon(&it.icon_src).or_else(|| if it.exe.is_empty() { None } else { shell_icon(&it.exe) });
                self.icons.insert(it.icon_src.clone(), px);
            }
        }
        // impronta: se niente di visibile è cambiato (es. solo il titolo di una finestra
        // che non si mostra) non si ridisegna
        let sig = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            self.fg.hash(&mut h);
            self.trash_full.hash(&mut h);
            for it in &items {
                it.key.hash(&mut h);
                it.name.hash(&mut h);
                it.wins.hash(&mut h);
                it.titles.hash(&mut h);
                self.icons.get(&it.icon_src).map(|p| p.as_ref().map(|a| Arc::as_ptr(a) as usize)).hash(&mut h);
            }
            h.finish()
        };
        let changed = sig != self.sig;
        self.sig = sig;
        self.items = items;
        for i in 0..self.views.len() {
            self.check_cover(i);
            if changed {
                self.request_frame(i);
            }
        }
        if let Some(k) = crate::preview::open_key() {
            let mut shown = false;
            for vi in 0..self.views.len() {
                if let Some(h) = self.views[vi].hover {
                    if self.items.get(h).map(|it| it.key == k && !it.wins.is_empty()).unwrap_or(false) {
                        self.open_preview(vi, h);
                        shown = true;
                    }
                }
            }
            if !shown && !self.items.iter().any(|it| it.key == k && !it.wins.is_empty()) {
                crate::preview::hide();
            }
        }
    }

    // ---------- coperta da una finestra ----------

    fn bar_screen_rect(&self, i: usize) -> RECT {
        let v = &self.views[i];
        let b = self.bar_rect(i, 0.0);
        let wr = win_rect(v.mon, v.scale);
        let s = v.scale;
        RECT { left: wr.left + (b.x * s).round() as i32, top: wr.top + (b.y * s).round() as i32, right: wr.left + ((b.x + b.w) * s).round() as i32, bottom: wr.top + ((b.y + b.h) * s).round() as i32 }
    }

    /// La barra nella sua finestra (DIP), spostata di `off` verso il bordo (0 = in vista).
    fn bar_rect(&self, i: usize, off: f32) -> Rc {
        let v = &self.views[i];
        let len = self.bar_len(i);
        let t = bar_h();
        let ww = (v.mon.right - v.mon.left) as f32 / v.scale;
        let wh = (v.mon.bottom - v.mon.top) as f32 / v.scale;
        let along = if vertical() { wh } else { ww };
        let l = self.island_len(i);
        // isola al centro: è lei a stare al centro dello schermo, la barra le cresce attorno
        let st = if l > 0.0 && self.vcfg(i).island_bar_pos == 1 {
            (along / 2.0 - self.slot_off(i) - l / 2.0).clamp(4.0, (along - len - 4.0).max(4.0)).round()
        } else {
            ((along - len) / 2.0).round()
        };
        match edge() {
            EDGE_TOP => Rc::new(st, MARGIN - off, len, t),
            EDGE_LEFT => Rc::new(MARGIN - off, st, t, len),
            EDGE_RIGHT => Rc::new(win_w_v() - MARGIN - t + off, st, t, len),
            _ => Rc::new(st, win_h() - MARGIN - t + off, len, t),
        }
    }

    /// Se la barra è più lunga dello schermo (tante app, barra in colonna su uno schermo basso)
    /// le icone si rimpiccioliscono quanto basta, fino a metà circa.
    fn fit(&self) {
        SHRINK.with(|k| k.set(1.0));
        let mut k = 1.0f32;
        for _ in 0..4 {
            let mut need = 1.0f32;
            for i in 0..self.views.len() {
                let v = &self.views[i];
                let side = if vertical() { v.mon.bottom - v.mon.top } else { v.mon.right - v.mon.left };
                let avail = side as f32 / v.scale - 2.0 * MARGIN - 8.0;
                let len = self.bar_len(i);
                if len > avail {
                    need = need.min(avail / len);
                }
            }
            if need >= 0.999 {
                break;
            }
            k = (k * need).max(0.4);
            SHRINK.with(|c| c.set(k));
        }
    }

    /// Windows a volte non avvisa che il mouse è uscito (passaggio veloce all'altro monitor, menu,
    /// un gioco che si prende il mouse): la barra crederebbe di averlo ancora sopra e sopra le app
    /// a schermo intero non si nasconderebbe più. Ogni secondo si controlla dov'è davvero.
    fn check_hover(&mut self, i: usize) {
        if !self.views[i].hovered {
            return;
        }
        let mut pt = POINT::default();
        let over = unsafe { GetCursorPos(&mut pt).is_ok() && WindowFromPoint(pt) == self.views[i].hwnd };
        if !over {
            self.on_mouse_leave(i);
        }
    }

    fn check_cover(&mut self, i: usize) {
        let r = self.bar_screen_rect(i);
        let covered = unsafe {
            let fg = GetForegroundWindow();
            if self.testing || fg.0.is_null() || pid_of(fg) == GetCurrentProcessId() || IsIconic(fg).as_bool() || !IsWindowVisible(fg).as_bool() {
                false
            } else if matches!(class_of(fg).as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd") {
                false
            } else {
                let mut wr = RECT::default();
                let mut ok = DwmGetWindowAttribute(fg, DWMWA_EXTENDED_FRAME_BOUNDS, &mut wr as *mut RECT as *mut c_void, std::mem::size_of::<RECT>() as u32).is_ok();
                if !ok {
                    ok = GetWindowRect(fg, &mut wr).is_ok();
                }
                ok && wr.left < r.right && wr.right > r.left && wr.top < r.bottom && wr.bottom > r.top
            }
        };
        let game = covered && crate::sys::in_game();
        let v = &mut self.views[i];
        if game != v.game {
            v.game = game;
            if game {
                v.revealed = false;
            }
            if covered == v.covered {
                self.update_visibility(i);
                return;
            }
        }
        let v = &mut self.views[i];
        if covered != v.covered {
            v.covered = covered;
            if !covered {
                v.revealed = false;
            }
            self.update_visibility(i);
        }
    }

    fn visible_wanted(&self, i: usize) -> bool {
        let v = &self.views[i];
        if v.covered && v.game {
            // nel gioco la barra non compare mai (ruberebbe il mouse)
            return false;
        }
        match crate::cfg::get().dock_hide {
            1 => true,
            2 => v.revealed || v.hovered,
            _ => !v.covered || v.revealed || v.hovered,
        }
    }

    fn update_visibility(&mut self, i: usize) {
        let want = self.visible_wanted(i);
        let merged = self.merged_view(i);
        let v = &mut self.views[i];
        unsafe {
            if want && !v.shown {
                let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
                let _ = SetWindowPos(v.hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                v.shown = true;
                if merged {
                    // l'isola sta sopra la barra (è nel suo posto)
                    if let Some(h) = crate::island_on_monitor(v.hmon) {
                        let _ = SetWindowPos(h, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
                    }
                }
            }
            if !want {
                v.edge_n = 0;
                SetTimer(v.hwnd, T_REVEAL, 100, None);
            } else {
                let _ = KillTimer(v.hwnd, T_REVEAL);
            }
        }
        v.y.target = if want { 0.0 } else { bar_h() + MARGIN + 6.0 };
        if v.covered {
            // sopra un'app a schermo intero: niente scorrimento, ogni fotogramma fa ricomporre lo schermo del gioco
            v.y.snap();
        }
        self.animate(i);
    }

    // ---------- disegno ----------

    fn sections(&self) -> [Vec<usize>; 3] {
        let mut s: [Vec<usize>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for (i, it) in self.items.iter().enumerate() {
            let k = match it.kind {
                Kind::Start | Kind::Desktop => 0,
                Kind::App => 1,
                Kind::Trash => 2,
            };
            s[k].push(i);
        }
        s
    }

    /// Cosa c'è nella barra, in ordine: oggetti, separatori e (se unite) il posto dell'isola,
    /// all'inizio, al centro o alla fine come scelto.
    fn seq(&self, i: usize) -> Vec<El> {
        let mut v = Vec::new();
        for s in self.sections().iter() {
            if s.is_empty() {
                continue;
            }
            if !v.is_empty() {
                v.push(El::Sep);
            }
            v.extend(s.iter().map(|&k| El::It(k)));
        }
        if self.island_len(i) > 0.0 {
            let n = v.iter().filter(|e| matches!(e, El::It(_))).count();
            let k = match self.vcfg(i).island_bar_pos {
                0 => 0,
                2 => n,
                _ => n.div_ceil(2),
            };
            // subito dopo il k-esimo oggetto
            let mut p = 0;
            let mut c = 0;
            if k > 0 {
                for (j, e) in v.iter().enumerate() {
                    if matches!(e, El::It(_)) {
                        c += 1;
                        if c == k {
                            p = j + 1;
                            break;
                        }
                    }
                }
            }
            // affiancate: l'isola è un pezzo a sé, staccato dalla barra; nella barra: senza righine
            let side = self.vcfg(i).merge_style == 1;
            if v.is_empty() {
                v.push(El::Slot);
            } else if p == 0 {
                v.splice(0..0, if side { vec![El::Slot, El::Gap] } else { vec![El::Slot] });
            } else if p >= v.len() {
                v.extend(if side { vec![El::Gap, El::Slot] } else { vec![El::Slot] });
            } else {
                // al confine tra due gruppi l'isola prende il posto della righina
                let end = if v[p] == El::Sep { p + 1 } else { p };
                v.splice(p..end, if side { vec![El::Gap, El::Slot, El::Gap] } else { vec![El::Slot] });
            }
        }
        v
    }

    fn el_len(e: El, isl: f32) -> f32 {
        match e {
            El::Slot => isl,
            El::Sep => 1.0,
            El::Gap => SPLIT,
            El::It(_) => item(),
        }
    }

    /// Impostazioni dell'isola del monitor di questa finestra.
    fn vcfg(&self, i: usize) -> crate::cfg::Cfg {
        match self.views.get(i) {
            Some(v) => crate::cfg::for_mon(&v.key),
            None => crate::cfg::get(),
        }
    }

    /// Isola e barra unite su questo monitor (l'isola c'è e sta sullo stesso bordo).
    fn merged_view(&self, i: usize) -> bool {
        let Some(v) = self.views.get(i) else { return false };
        let c = self.vcfg(i);
        let primary = i == 0;
        let exists = crate::cfg::island_on(&v.key) && (primary || !crate::testing_run() || std::env::var("DI_MULTI").is_ok());
        (c.dock || std::env::var("DI_DOCK").is_ok()) && c.island_edge == c.dock_edge && exists
    }

    /// Spazio dell'isola nella barra di questa finestra (isola sopra la barra: nessuno).
    fn island_len(&self, i: usize) -> f32 {
        if self.merged_view(i) && self.vcfg(i).merge_style != 0 {
            island_len_on(self.views[i].hmon)
        } else {
            0.0
        }
    }

    /// Lunghezza della barra di questa finestra: oggetti, più il posto dell'isola se sono unite.
    fn bar_len(&self, i: usize) -> f32 {
        let l = self.island_len(i);
        let q = self.seq(i);
        2.0 * PAD + q.iter().map(|&e| Self::el_len(e, l)).sum::<f32>() + (q.len() as f32 - 1.0).max(0.0) * GAP
    }

    /// Distanza dall'inizio della barra al posto dell'isola.
    fn slot_off(&self, i: usize) -> f32 {
        let l = self.island_len(i);
        let mut a = PAD;
        for e in self.seq(i) {
            if e == El::Slot {
                break;
            }
            a += Self::el_len(e, l) + GAP;
        }
        a
    }

    fn animate(&mut self, i: usize) {
        let t = now(&self.t0);
        let v = &mut self.views[i];
        if !v.animating {
            v.animating = true;
            v.last_t = t;
        }
        self.request_frame(i);
    }

    fn request_frame(&mut self, i: usize) {
        let v = &mut self.views[i];
        if !v.frame_pending {
            v.frame_pending = true;
            unsafe {
                let _ = PostMessageW(v.hwnd, WM_DOCK_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn on_frame(&mut self, i: usize) {
        let t = now(&self.t0);
        {
            let v = &mut self.views[i];
            v.frame_pending = false;
            if v.animating {
                let dt = (t - v.last_t) as f32;
                v.last_t = t;
                v.y.step(dt);
                if v.y.settled() {
                    v.y.snap();
                    v.animating = false;
                }
            }
        }
        let t0 = Instant::now();
        self.render(i, false);
        if crate::app::PERF[2].load(Ordering::Relaxed) == 0 {
            crate::trace("primo_fotogramma_barra");
        }
        crate::app::perf_add(2, 1);
        crate::app::perf_add(3, t0.elapsed().as_micros() as u64);
        crate::app::perf_max(7, t0.elapsed().as_micros() as u64);
        let want = self.visible_wanted(i);
        let v = &mut self.views[i];
        if v.animating {
            crate::gfx::pace();
            self.request_frame(i);
        } else if !want && v.shown {
            unsafe {
                let _ = ShowWindow(v.hwnd, SW_HIDE);
            }
            v.shown = false;
        }
    }

    fn render(&mut self, i: usize, snap: bool) {
        self.fit();
        let seq = self.seq(i);
        let bar = self.bar_rect(i, self.views[i].y.pos);
        let e = edge();
        let vert = vertical();
        let isl_len = self.island_len(i);
        // pezzi di sfondo: uno solo, o più se ci sono spazi vuoti (isola affiancata)
        let pieces: Vec<Rc> = {
            let seg = |a0: f32, a1: f32| if vert { Rc::new(bar.x, a0, bar.w, a1 - a0) } else { Rc::new(a0, bar.y, a1 - a0, bar.h) };
            let end = if vert { bar.y + bar.h } else { bar.x + bar.w };
            let mut out = Vec::new();
            let mut st = if vert { bar.y } else { bar.x };
            let mut a = st + PAD;
            for &e in &seq {
                if e == El::Gap {
                    out.push(seg(st, a - GAP + PAD));
                    st = a + SPLIT + GAP - PAD;
                }
                a += Self::el_len(e, isl_len) + GAP;
            }
            out.push(seg(st, end));
            out
        };
        // posto dell'isola (se unite): pixel schermo con la barra in vista
        {
            let slot = if isl_len > 0.0 || (self.merged_view(i) && self.vcfg(i).merge_style == 0) {
                let v = &self.views[i];
                let b0 = self.bar_rect(i, 0.0);
                let wr = win_rect(v.mon, v.scale);
                let s = v.scale;
                let px = |x: f32| (x * s).round() as i32;
                // isola sopra la barra: il "posto" è tutta la barra (l'isola si allinea a lei)
                let (sx, sy, sw, sh) = if isl_len <= 0.0 {
                    (b0.x, b0.y, b0.w, b0.h)
                } else {
                    let so = self.slot_off(i);
                    if vert { (b0.x, b0.y + so, b0.w, isl_len) } else { (b0.x + so, b0.y, isl_len, b0.h) }
                };
                Some(Slot {
                    rect: RECT { left: wr.left + px(sx), top: wr.top + px(sy), right: wr.left + px(sx + sw), bottom: wr.top + px(sy + sh) },
                    bar: RECT { left: wr.left + px(b0.x), top: wr.top + px(b0.y), right: wr.left + px(b0.x + b0.w), bottom: wr.top + px(b0.y + b0.h) },
                    visible: v.y.target == 0.0 && v.shown,
                    hwnd: v.hwnd.0 as isize,
                    scale: s,
                })
            } else {
                None
            };
            set_slot(self.views[i].hmon, slot);
        }
        let Dock { items, icons, views, fg, .. } = self;
        let v = &mut views[i];
        let Some(g) = v.g.as_ref() else { return };
        // bitmap delle icone per questa scheda video
        for it in items.iter() {
            if let Some(Some(px)) = icons.get(&it.icon_src) {
                let ptr = Arc::as_ptr(px) as usize;
                if v.bmps.get(&it.icon_src).map(|b| b.0) != Some(ptr) {
                    if let Some((b, br)) = g.bitmap_from_pbgra(px.w, px.h, &px.px) {
                        v.bmps.insert(it.icon_src.clone(), (ptr, b, br));
                    }
                }
            }
        }
        let ww = (v.mon.right - v.mon.left) as f32 / v.scale;
        let wh = (v.mon.bottom - v.mon.top) as f32 / v.scale;
        let (win_w, win_h_now) = if vert { (win_w_v(), wh) } else { (ww, win_h()) };
        v.bar = bar;
        v.zones.clear();
        // vetro liquido (strato suo, sotto): qui si decidono solo le forme, il disegno è in render_glass
        let glass_on = crate::cfg::get().glass;
        let glassed = glass_on && v.shown && {
            crate::glass::track(v.hwnd, g);
            crate::glass::ready(v.hwnd)
        };
        v.gl = if glass_on {
            let s = v.scale;
            let shapes = pieces.iter().map(|b| crate::glass::Shape { x: b.x * s, y: b.y * s, w: b.w * s, h: b.h * s, r: radius() * s }).collect();
            let light = if v.hovered { Some((v.mouse.0 * s, v.mouse.1 * s)) } else { None };
            let motion = if v.animating { 0.6 } else { 0.0 };
            Some((shapes, crate::glass::Params { scale: s, light, press: if v.pressed.is_some() { 1.0 } else { 0.0 }, motion, opacity: 1.0 }))
        } else {
            None
        };
        v.gl_used = glassed;
        crate::theme::set_glass(if glassed { crate::glass::dark_text(v.hwnd) } else { None });
        g.begin();
        if !glassed {
            for b in &pieces {
                g.fill_rr(*b, radius(), crate::theme::panel().a(crate::cfg::dock_bg_alpha()));
                g.stroke_rr(b.inset(0.5, 0.5), radius() - 0.5, crate::theme::ink().a(0.06), 1.0);
            }
        }
        let mouse = if v.hovered { Some(v.mouse) } else { None };
        // si avanza lungo la barra: x se è orizzontale, y se è verticale
        let mut a = if vert { bar.y } else { bar.x } + PAD;
        let cell = |a: f32| if vert { Rc::new(bar.x + PAD, a, item(), item()) } else { Rc::new(a, bar.y + PAD, item(), item()) };
        let sep = |g: &Gfx, a: f32| {
            let r = if vert { Rc::new(bar.x + PAD + 8.0, a - 0.5, item() - 16.0, 1.0) } else { Rc::new(a - 0.5, bar.y + PAD + 8.0, 1.0, item() - 16.0) };
            g.fill_rr(r, 0.0, SEP);
        };
        // spinta verso il bordo quando si preme
        let (nx, ny) = match e {
            EDGE_TOP => (0.0, -2.0),
            EDGE_LEFT => (-2.0, 0.0),
            EDGE_RIGHT => (2.0, 0.0),
            _ => (0.0, 2.0),
        };
        let mut tip: Option<(String, Rc)> = None;
        for el in seq.iter().copied() {
            let idx = match el {
                El::Sep => {
                    sep(g, a);
                    a += 1.0 + GAP;
                    continue;
                }
                El::Slot => {
                    // il posto dell'isola: il contenuto lo disegna l'isola, sopra
                    a += isl_len + GAP;
                    continue;
                }
                El::Gap => {
                    a += SPLIT + GAP;
                    continue;
                }
                El::It(idx) => idx,
            };
            {
                let it = &items[idx];
                let base = cell(a);
                let hot = mouse.map(|(mx, my)| base.contains(mx, my)).unwrap_or(false);
                let press = hot && v.pressed == Some(idx);
                let r = if press { Rc::new(base.x + nx, base.y + ny, item(), item()) } else { base };
                g.fill_rr(r, item() * 0.25, if hot { crate::theme::ink().a(0.14) } else { crate::theme::ink().a(0.07) });
                let inner = item() - 2.0 * item() * 0.15;
                let ir = Rc::new(r.x + (item() - inner) / 2.0, r.y + (item() - inner) / 2.0, inner, inner);
                match it.kind {
                    Kind::Start => g.svg(Ic::WinLogo, inner * 0.82, ir, Col(0.3, 0.68, 1.0, 1.0), false),
                    Kind::Desktop => g.svg(Ic::ShowDesktop, inner * 0.78, ir, crate::theme::fg(), false),
                    _ => match v.bmps.get(&it.icon_src) {
                        Some((_, _, br)) => {
                            let src = icons.get(&it.icon_src).and_then(|p| p.as_ref()).map(|p| p.w as f32).unwrap_or(ICON_PX as f32);
                            g.image_rr(br, src, ir, 0.0, 1.0);
                        }
                        None => {
                            let l: String = it.name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
                            g.text(&l, 16.0, 700, ir, Al::C, crate::theme::fg());
                        }
                    },
                }
                // segno "aperta" tra l'icona e il bordo dello schermo; più lungo e colorato per quella in primo piano
                if !it.wins.is_empty() {
                    let focused = it.wins.contains(fg);
                    let (cx, cy) = match e {
                        EDGE_TOP => (base.cx(), bar.y + PAD / 2.0),
                        EDGE_LEFT => (bar.x + PAD / 2.0, base.cy()),
                        EDGE_RIGHT => (bar.x + bar.w - PAD / 2.0, base.cy()),
                        _ => (base.cx(), bar.y + bar.h - PAD / 2.0),
                    };
                    if focused {
                        let ac = {
                            let (r, g2, b) = sys::accent();
                            Col(r, g2, b, 1.0)
                        };
                        let m = if vert { Rc::new(cx - 1.5, base.y + item() / 4.0, 3.0, item() / 2.0) } else { Rc::new(base.x + item() / 4.0, cy - 1.5, item() / 2.0, 3.0) };
                        g.fill_rr(m, 1.5, ac);
                    } else {
                        g.circle(cx, cy, 1.5, DOT);
                    }
                    if it.wins.len() > 1 && crate::cfg::get().dock_counter {
                        let (bx, by) = (base.x + item() - 4.0, base.y + item() - 12.0);
                        g.circle(bx, by, 8.0, BADGE_BG);
                        g.text(&it.wins.len().to_string(), 10.0, 600, Rc::new(bx - 8.0, by - 8.0, 16.0, 16.0), Al::C, crate::theme::fg());
                    }
                }
                if hot {
                    let name = if it.wins.len() == 1 && it.kind == Kind::App { it.titles[0].clone() } else { it.name.clone() };
                    tip = Some((name, base));
                }
                v.zones.push((base, idx));
                a += item() + GAP;
            }
        }
        // nome dell'app sotto il mouse, accanto alla barra dal lato dello schermo (stile isola)
        v.tip = None;
        if let Some((t, at)) = tip {
            let t: String = if t.chars().count() > 60 { t.chars().take(58).collect::<String>() + "…" } else { t };
            let tw = (g.measure(&t, 12.5, 600).ceil() + 24.0).min(TIP_W - 24.0);
            let cx = |w: f32| (at.cx() - w / 2.0).clamp(4.0, win_w - w - 4.0);
            let cy = (at.cy() - 15.0).clamp(4.0, win_h_now - 34.0);
            let tr = match e {
                EDGE_TOP => Rc::new(cx(tw), bar.y + bar.h + 8.0, tw, 30.0),
                EDGE_LEFT => Rc::new(bar.x + bar.w + 8.0, cy, tw, 30.0),
                EDGE_RIGHT => Rc::new(bar.x - 8.0 - tw, cy, tw, 30.0),
                _ => Rc::new(cx(tw), bar.y - 8.0 - 30.0, tw, 30.0),
            };
            g.fill_rr(tr, 15.0, Col(0.0, 0.0, 0.0, 1.0));
            g.stroke_rr(tr.inset(0.5, 0.5), 14.5, crate::theme::ink().a(0.07), 1.0);
            g.text(&t, 12.5, 600, tr, Al::C, if glassed { Col(0.97, 0.97, 0.98, 1.0) } else { crate::theme::fg() });
            v.tip = Some(tr);
        }
        crate::theme::set_glass(None);
        crate::glass::note_present(v.hwnd);
        match g.end_snap(snap) {
            Ok(Some(s)) => v.snap = Some(s),
            Ok(None) => {}
            Err(_) => {
                v.g = None;
                v.bmps.clear();
                let wr = win_rect(v.mon, v.scale);
                v.g = Gfx::new(v.hwnd, (wr.right - wr.left) as u32, (wr.bottom - wr.top) as u32, v.scale).ok();
            }
        }
        // zona cliccabile: solo la barra (e l'etichetta); il resto della finestra lascia passare i clic
        let s = v.scale;
        let key = {
            let t = v.tip.unwrap_or(Rc::new(0.0, 0.0, 0.0, 0.0));
            [(bar.x * s) as i32, (bar.y * s) as i32, ((bar.x + bar.w) * s) as i32, ((bar.y + bar.h) * s) as i32, (t.x * s) as i32, (t.y * s) as i32, (t.w * s) as i32, (t.h * s) as i32, glassed as i32]
        };
        if key != v.rgn_key {
            v.rgn_key = key;
            unsafe {
            // un po' più larga della barra: la sagoma della finestra è a scalini e taglierebbe la
            // sfumatura del bordo (riflesso del vetro "pixellato")
            // (col vetro anche la sua ombra)
            let m = if glassed { (4.0 * s).round() as i32 } else { 2 };
            let rad = (radius() * 2.0 * s).round() as i32 + 2 + 2 * m;
            let rgn = CreateRoundRectRgn((bar.x * s) as i32 - m, (bar.y * s) as i32 - m, ((bar.x + bar.w) * s) as i32 + m + 1, ((bar.y + bar.h) * s) as i32 + m + 1, rad, rad);
            if let Some(tr) = v.tip {
                let t = CreateRoundRectRgn((tr.x * s) as i32, (tr.y * s) as i32, ((tr.x + tr.w) * s) as i32 + 1, ((tr.y + tr.h) * s) as i32 + 1, (30.0 * s) as i32, (30.0 * s) as i32);
                CombineRgn(rgn, rgn, t, RGN_OR);
                let _ = DeleteObject(t);
            }
            SetWindowRgn(v.hwnd, rgn, false);
            }
        }
        self.render_glass(i);
    }

    /// Disegna solo il vetro della barra (strato sotto): dopo ogni disegno e quando cambia lo sfondo dietro.
    fn render_glass(&mut self, i: usize) {
        let v = &self.views[i];
        let Some(g) = v.g.as_ref() else { return };
        let drawn = match v.gl.as_ref() {
            Some((shapes, p)) => crate::glass::draw(g, v.hwnd, shapes, p),
            None => None,
        };
        match drawn {
            Some(out) => {
                if let Some(ms) = out.retry {
                    unsafe {
                        SetTimer(v.hwnd, T_GLASS, ms, None);
                    }
                }
                if out.dark_changed || !v.gl_used {
                    self.request_frame(i);
                }
            }
            None => {
                if g.has_glass_layer() {
                    g.glass_clear();
                }
            }
        }
    }

    // ---------- mouse ----------

    fn zone_at(&self, i: usize, p: (f32, f32)) -> Option<usize> {
        self.views[i].zones.iter().find(|(r, _)| r.contains(p.0, p.1)).map(|(_, idx)| *idx)
    }

    fn pt(&self, i: usize, lp: LPARAM) -> (f32, f32) {
        let x = (lp.0 & 0xFFFF) as u16 as i16 as f32;
        let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as f32;
        let s = self.views[i].scale;
        (x / s, y / s)
    }

    fn on_mouse_move(&mut self, i: usize, lp: LPARAM) {
        let p = self.pt(i, lp);
        let v = &mut self.views[i];
        v.mouse = p;
        if !v.hovered {
            v.hovered = true;
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: v.hwnd, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
                let _ = KillTimer(v.hwnd, T_LEAVE);
            }
            if v.covered {
                v.revealed = true;
            }
        }
        let h = self.zone_at(i, p);
        if h != self.views[i].hover {
            self.views[i].hover = h;
            self.request_frame(i);
            self.preview_hover(i, h);
        }
    }

    // ---------- anteprime delle finestre ----------

    fn preview_hover(&mut self, i: usize, h: Option<usize>) {
        let hwnd = self.views[i].hwnd;
        let app = h.filter(|&idx| self.items.get(idx).map(|it| it.kind == Kind::App && !it.wins.is_empty()).unwrap_or(false));
        unsafe {
            let _ = KillTimer(hwnd, T_PREVIEW);
        }
        match app {
            Some(idx) if crate::cfg::get().dock_previews => {
                if crate::preview::open_key().is_some() {
                    self.open_preview(i, idx);
                } else {
                    self.pv_pending = Some(idx);
                    unsafe {
                        SetTimer(hwnd, T_PREVIEW, 400, None);
                    }
                }
            }
            _ => {
                if crate::preview::open_key().is_some() {
                    unsafe {
                        SetTimer(hwnd, T_PVCLOSE, 250, None);
                    }
                }
            }
        }
    }

    fn open_preview(&mut self, i: usize, idx: usize) {
        let Some(it) = self.items.get(idx) else { return };
        let Some((z, _)) = self.views[i].zones.iter().find(|(_, k)| *k == idx) else { return };
        let v = &self.views[i];
        let mut wr = RECT::default();
        unsafe {
            let _ = GetWindowRect(v.hwnd, &mut wr);
        }
        let s = v.scale;
        // l'oggetto lungo la barra, tutto lo spessore della barra di traverso
        let r = if vertical() { Rc::new(v.bar.x, z.y, v.bar.w, z.h) } else { Rc::new(z.x, v.bar.y, z.w, v.bar.h) };
        let anchor = RECT { left: wr.left + (r.x * s) as i32, top: wr.top + (r.y * s) as i32, right: wr.left + ((r.x + r.w) * s) as i32, bottom: wr.top + ((r.y + r.h) * s) as i32 };
        let wins: Vec<(isize, String)> = it.wins.iter().copied().zip(it.titles.iter().cloned()).collect();
        let icon = self.icons.get(&it.icon_src).cloned().flatten();
        crate::preview::show(&it.key, anchor, v.mon, s, &wins, icon, edge());
    }

    fn on_mouse_leave(&mut self, i: usize) {
        unsafe {
            let _ = KillTimer(self.views[i].hwnd, T_PREVIEW);
            if crate::preview::open_key().is_some() {
                SetTimer(self.views[i].hwnd, T_PVCLOSE, 300, None);
            }
        }
        let v = &mut self.views[i];
        v.hovered = false;
        v.hover = None;
        v.pressed = None;
        unsafe {
            SetTimer(v.hwnd, T_LEAVE, 800, None);
        }
        self.request_frame(i);
    }

    fn click(&mut self, i: usize, idx: usize, button: u8) {
        crate::preview::hide();
        unsafe {
            let _ = KillTimer(self.views[i].hwnd, T_PREVIEW);
        }
        let Some(it) = self.items.get(idx).cloned() else { return };
        let hwnd = self.views[i].hwnd;
        match (it.kind, button) {
            (Kind::Start, 0) => unsafe { send_keys(&[(VK_LWIN, false), (VK_LWIN, true)]) },
            (Kind::Start, 1) => unsafe { send_keys(&[(VK_LWIN, false), (VK_X, false), (VK_X, true), (VK_LWIN, true)]) },
            (Kind::Desktop, 0) => unsafe { send_keys(&[(VK_LWIN, false), (VK_D, false), (VK_D, true), (VK_LWIN, true)]) },
            (Kind::Trash, 0) => sys::open_uri("shell:RecycleBinFolder"),
            (Kind::App, 0) => self.activate(&it),
            (Kind::App, 2) => self.new_instance(&it),
            (_, 1) => unsafe {
                let _ = PostMessageW(hwnd, WM_DOCK_MENU, WPARAM(idx), LPARAM(0));
            },
            _ => {}
        }
    }

    fn activate(&mut self, it: &Item) {
        unsafe {
            if it.wins.is_empty() {
                if let Some(p) = &it.pin {
                    launch(p);
                }
                return;
            }
            let fg = GetForegroundWindow().0 as isize;
            let target = match it.wins.iter().position(|&w| w == fg) {
                // già in primo piano: con una sola finestra la riduce, con più passa alla successiva
                Some(_) if it.wins.len() == 1 => {
                    let _ = PostMessageW(HWND(fg as *mut c_void), WM_SYSCOMMAND, WPARAM(SC_MINIMIZE as usize), LPARAM(0));
                    return;
                }
                Some(p) => it.wins[(p + 1) % it.wins.len()],
                None => it.wins[0],
            };
            let h = HWND(target as *mut c_void);
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            let _ = SetForegroundWindow(h);
        }
    }

    fn new_instance(&self, it: &Item) {
        if let Some(p) = &it.pin {
            launch(p);
        } else if let Some(a) = &it.aumid {
            if apps_folder_item(a).is_some() {
                launch(&format!("aumid:{a}"));
                return;
            }
            launch(&it.exe);
        } else if !it.exe.is_empty() {
            launch(&it.exe);
        }
    }

    fn toggle_pin(&mut self, it: &Item) {
        if let Some(p) = &it.pin {
            self.pins.retain(|x| &x.entry != p);
        } else {
            let entry = match &it.aumid {
                Some(a) if a.contains('!') || it.exe.is_empty() => format!("aumid:{a}"),
                _ => it.exe.clone(),
            };
            let mut pin = resolve_pin(&entry);
            if pin.aumid.is_none() {
                pin.aumid = it.aumid.clone();
            }
            pin.name = it.name.clone();
            self.pins.push(pin);
        }
        save_pins(&self.pins);
        self.refresh();
    }
}

/// Menu col tasto destro (fuori dal blocco della dock: il menu ha un suo ciclo di messaggi).
unsafe fn show_menu(hwnd: HWND, idx: usize) {
    let info = DOCK.with(|d| {
        let d = d.try_borrow().ok()?;
        let d = d.as_ref()?;
        let i = d.view_of(hwnd)?;
        let s = d.views[i].scale;
        let mut wr = RECT::default();
        let _ = GetWindowRect(hwnd, &mut wr);
        let b = d.views[i].bar;
        // zona vuota della barra (idx fuori elenco): menu generale, sotto il mouse lungo la barra
        let it = d.items.get(idx).cloned();
        let z = match &it {
            Some(_) => d.views[i].zones.iter().find(|(_, k)| *k == idx).map(|(r, _)| *r)?,
            None => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                Rc::new((pt.x - wr.left) as f32 / s, (pt.y - wr.top) as f32 / s, 0.0, 0.0)
            }
        };
        let (x, y, al) = match edge() {
            EDGE_TOP => (z.cx(), b.y + b.h + 4.0, TPM_CENTERALIGN | TPM_TOPALIGN),
            EDGE_LEFT => (b.x + b.w + 4.0, z.cy(), TPM_LEFTALIGN | TPM_VCENTERALIGN),
            EDGE_RIGHT => (b.x - 4.0, z.cy(), TPM_RIGHTALIGN | TPM_VCENTERALIGN),
            _ => (z.cx(), b.y - 4.0, TPM_CENTERALIGN | TPM_BOTTOMALIGN),
        };
        Some((it, wr.left + (x * s) as i32, wr.top + (y * s) as i32, al))
    });
    let Some((it, px, py, align)) = info else { return };
    let Ok(m) = CreatePopupMenu() else { return };
    let mut keep: Vec<HSTRING> = Vec::new();
    let empty = Item::default_general();
    let general = it.is_none();
    let it = it.unwrap_or(empty);
    match if general { Kind::Start } else { it.kind } {
        Kind::Trash => {
            let _ = AppendMenuW(m, MF_STRING, 10, &HSTRING::from(crate::i18n::tr("Apri il Cestino").as_ref()));
            let _ = AppendMenuW(m, MF_STRING, 11, &HSTRING::from(crate::i18n::tr("Svuota il Cestino").as_ref()));
        }
        Kind::App => {
            for (k, t) in it.titles.iter().enumerate().take(12) {
                let t: String = if t.chars().count() > 50 { t.chars().take(48).collect::<String>() + "…" } else { t.clone() };
                let h = HSTRING::from(t);
                let _ = AppendMenuW(m, MF_STRING, 100 + k, PCWSTR(h.as_ptr()));
                keep.push(h);
            }
            if !it.titles.is_empty() {
                let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
            }
            let _ = AppendMenuW(m, MF_STRING, 1, &HSTRING::from(crate::i18n::tr("Nuova finestra").as_ref()));
            let _ = AppendMenuW(m, MF_STRING, 2, &HSTRING::from(crate::i18n::tr(if it.pin.is_some() { "Rimuovi dalla barra" } else { "Aggiungi alla barra" }).as_ref()));
            if !it.wins.is_empty() {
                let _ = AppendMenuW(m, MF_STRING, 3, &HSTRING::from(crate::i18n::tr(if it.wins.len() > 1 { "Chiudi tutte le finestre" } else { "Chiudi finestra" }).as_ref()));
            }
        }
        _ => {
            let _ = AppendMenuW(m, MF_STRING, 20, &HSTRING::from(crate::i18n::tr("Gestione attività").as_ref()));
            let _ = AppendMenuW(m, MF_STRING, 21, &HSTRING::from(crate::i18n::tr("Impostazioni della barra delle applicazioni").as_ref()));
        }
    }
    let prev = GetForegroundWindow();
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY | align, px, py, 0, hwnd, None);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);
    drop(keep);
    let cmd = cmd.0 as usize;
    match cmd {
        0 => {
            if !prev.0.is_null() {
                let _ = SetForegroundWindow(prev);
            }
        }
        10 => sys::open_uri("shell:RecycleBinFolder"),
        11 => {
            let _ = SHEmptyRecycleBinW(hwnd, PCWSTR::null(), 0);
            with_dock(|d, _| {
                d.trash_t = None;
                d.refresh();
            });
        }
        20 => sys::open_uri("taskmgr.exe"),
        21 => sys::open_uri("ms-settings:taskbar"),
        1 => with_dock(|d, _| d.new_instance(&it)),
        2 => with_dock(|d, _| d.toggle_pin(&it)),
        3 => {
            for &w in &it.wins {
                let _ = PostMessageW(HWND(w as *mut c_void), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        k if k >= 100 => {
            if let Some(&w) = it.wins.get(k - 100) {
                let h = HWND(w as *mut c_void);
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
            }
        }
        _ => {}
    }
}

/// Il mouse è sopra l'isola (che, unita, sta sopra la barra).
/// L'isola unita è comparsa dal bordo: fa comparire anche la barra.
pub fn reveal_with_island(mon: HMONITOR) {
    let h = FIRST_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut c_void), WM_DOCK_REVEAL, WPARAM(mon.0 as usize), LPARAM(0));
        }
    }
}

/// Il cursore è sulla barra o sul bordo dello schermo dove sta la barra: isola e barra unite
/// restano aperte (scendere sul bordo per riprenderle non deve chiudere l'altra).
pub fn cursor_near(mon: HMONITOR) -> bool {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let m = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        if m != mon {
            return false;
        }
        let w = WindowFromPoint(pt);
        if !w.0.is_null() && pid_of(w) == GetCurrentProcessId() && class_of(GetAncestor(w, GA_ROOT)) == "ClaylandUIDock" {
            return true;
        }
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        if !GetMonitorInfoW(m, &mut mi).as_bool() {
            return false;
        }
        let r = mi.rcMonitor;
        match edge() {
            EDGE_TOP => pt.y <= r.top + 1,
            EDGE_LEFT => pt.x <= r.left + 1,
            EDGE_RIGHT => pt.x >= r.right - 2,
            _ => pt.y >= r.bottom - 2,
        }
    }
}

fn cursor_on_island() -> bool {
    unsafe {
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_err() {
            return false;
        }
        let w = WindowFromPoint(pt);
        !w.0.is_null() && pid_of(w) == GetCurrentProcessId() && matches!(class_of(GetAncestor(w, GA_ROOT)).as_str(), "ClaylandUI" | "ClaylandUIExtra")
    }
}

fn with_dock(f: impl FnOnce(&mut Dock, usize)) {
    DOCK.with(|d| {
        if let Ok(mut d) = d.try_borrow_mut() {
            if let Some(d) = d.as_mut() {
                f(d, 0);
            }
        }
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_DOCK_MENU => {
            show_menu(hwnd, wp.0);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
        _ => {}
    }
    let r = DOCK.with(|cell| {
        let Ok(mut slot) = cell.try_borrow_mut() else { return Err(()) };
        let Some(d) = slot.as_mut() else { return Ok(None) };
        let Some(i) = d.view_of(hwnd) else { return Ok(None) };
        Ok(d.handle(i, msg, wp, lp))
    });
    match r {
        Ok(Some(res)) => res,
        Ok(None) => DefWindowProcW(hwnd, msg, wp, lp),
        Err(()) => {
            if msg == WM_TIMER {
                DIAG[4].fetch_add(1, Ordering::Relaxed);
            }
            if msg == WM_DOCK_FRAME || msg == WM_DOCK_CHECK || msg == WM_TIMER || msg == WM_DOCK_REVEAL {
                let _ = PostMessageW(hwnd, msg, wp, lp);
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

impl Dock {
    fn handle(&mut self, i: usize, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        if msg == self.shell_msg && self.shell_msg != 0 {
            // finestra aperta, chiusa, attivata, titolo cambiato: si aggiorna tra un attimo
            unsafe {
                SetTimer(self.views[i].hwnd, T_REFRESH, 120, None);
            }
            return Some(LRESULT(0));
        }
        if msg == crate::glass::msg() {
            // è cambiato qualcosa dietro il vetro
            if crate::glass::pump(self.views[i].hwnd) {
                self.render_glass(i);
            }
            return Some(LRESULT(0));
        }
        match msg {
            WM_DOCK_FRAME => self.on_frame(i),
            WM_DOCK_REVEAL => {
                // l'isola unita è comparsa: la barra del suo monitor la segue (resta finché il cursore è lì)
                if let Some(k) = self.views.iter().position(|v| v.hmon == wp.0 as isize) {
                    if !self.views[k].game {
                        self.views[k].edge_n = 0;
                        self.views[k].revealed = true;
                        self.update_visibility(k);
                        unsafe {
                            SetTimer(self.views[k].hwnd, T_LEAVE, 1500, None);
                        }
                    }
                }
                return Some(LRESULT(0));
            }
            WM_DOCK_CHECK => {
                let fg = unsafe { GetForegroundWindow().0 as isize };
                if fg != self.fg {
                    unsafe {
                        SetTimer(self.views[i].hwnd, T_REFRESH, 60, None);
                    }
                }
                for k in 0..self.views.len() {
                    self.check_cover(k);
                }
            }
            WM_TIMER => match wp.0 {
                T_PREVIEW => {
                    unsafe {
                        let _ = KillTimer(self.views[i].hwnd, T_PREVIEW);
                    }
                    if let (Some(h), Some(p)) = (self.views[i].hover, self.pv_pending) {
                        if h == p && self.views[i].hovered {
                            self.open_preview(i, h);
                        }
                    }
                }
                T_PVCLOSE => {
                    unsafe {
                        let _ = KillTimer(self.views[i].hwnd, T_PVCLOSE);
                    }
                    let on_app = self.views[i].hover.and_then(|h| self.items.get(h)).map(|it| it.kind == Kind::App && !it.wins.is_empty()).unwrap_or(false);
                    if !crate::preview::contains_cursor() && !(on_app && self.views[i].hovered) {
                        crate::preview::hide();
                    }
                }
                T_REBUILD => {
                    self.drop_views();
                    self.make_views();
                    self.refresh();
                }
                T_REFRESH => {
                    unsafe {
                        let _ = KillTimer(self.views[i].hwnd, T_REFRESH);
                    }
                    self.refresh();
                }
                T_POLL => {
                    DIAG[0].fetch_add(1, Ordering::Relaxed);
                    for k in 0..self.views.len() {
                        self.check_hover(k);
                        self.check_cover(k);
                        // il vetro segue la barra solo mentre si vede (mai nei giochi)
                        let v = &self.views[k];
                        if !(crate::cfg::get().glass && v.shown && !(v.covered && v.game)) {
                            crate::glass::untrack(v.hwnd);
                        }
                    }
                    if !self.testing {
                        // altri programmi (es. Seelen alla chiusura) possono togliere "nascondi automaticamente":
                        // senza, le finestre ingrandite lasciano in basso lo spazio della barra di Windows
                        if appbar_state(None) & ABS_AUTOHIDE == 0 {
                            appbar_state(Some(ABS_AUTOHIDE));
                        }
                        // Explorer a volte rimette la sua barra: la si rinasconde
                        let tbs = taskbars();
                        DIAG[1].store(tbs.len() as isize, Ordering::Relaxed);
                        for t in tbs {
                            unsafe {
                                if IsWindowVisible(t).as_bool() {
                                    let _ = ShowWindow(t, SW_HIDE);
                                    DIAG[2].fetch_add(1, Ordering::Relaxed);
                                }
                            }
                        }
                        DIAG[3].fetch_add(1, Ordering::Relaxed);
                    }
                }
                T_REVEAL => {
                    let mut pt = POINT::default();
                    unsafe {
                        let _ = GetCursorPos(&mut pt);
                    }
                    // tutto il bordo dello schermo, come la barra di Windows nascosta: la barra
                    // (e l'isola sopra) è corta e cercarla col cursore sarebbe scomodo
                    let mon = self.views[i].mon;
                    let along_x = pt.x >= mon.left && pt.x < mon.right;
                    let along_y = pt.y >= mon.top && pt.y < mon.bottom;
                    let at_edge = match edge() {
                        EDGE_TOP => pt.y <= mon.top + 1 && along_x,
                        EDGE_LEFT => pt.x <= mon.left + 1 && along_y,
                        EDGE_RIGHT => pt.x >= mon.right - 2 && along_y,
                        _ => pt.y >= mon.bottom - 2 && along_x,
                    };
                    let need = [1u8, 3, 5, 10][self.vcfg(i).island_trigger.min(3) as usize];
                    let v = &mut self.views[i];
                    v.edge_n = if at_edge { v.edge_n.saturating_add(1) } else { 0 };
                    // mezzo secondo sul bordo: passarci per caso (nella lobby di un gioco) non la apre
                    // (solo sopra un'app a schermo intero; sul desktop compare subito come prima)
                    if v.edge_n >= if v.covered { need } else { 1 } && !crate::sys::in_game() {
                        self.views[i].edge_n = 0;
                        self.views[i].revealed = true;
                        self.update_visibility(i);
                        unsafe {
                            SetTimer(self.views[i].hwnd, T_LEAVE, 1500, None);
                            if self.merged_view(i) {
                                // unite: compare anche l'isola di questo monitor
                                let _ = PostMessageW(crate::main_hwnd(), WM_ISLAND_REVEAL, WPARAM(self.views[i].hmon as usize), LPARAM(0));
                            }
                        }
                    }
                }
                T_GLASS => {
                    let h = self.views[i].hwnd;
                    unsafe {
                        let _ = KillTimer(h, T_GLASS);
                    }
                    // luminosità dietro il vetro: si ridisegna solo se il testo cambia colore
                    match crate::glass::poll(h) {
                        (None, _) => unsafe {
                            SetTimer(h, T_GLASS, 20, None);
                        },
                        (Some(changed), copy) => {
                            if changed || copy {
                                self.render_glass(i);
                            }
                            if changed {
                                self.request_frame(i);
                            }
                        }
                    }
                }
                T_LEAVE => {
                    unsafe {
                        let _ = KillTimer(self.views[i].hwnd, T_LEAVE);
                    }
                    if crate::preview::contains_cursor() || (self.merged_view(i) && (cursor_on_island() || cursor_near(HMONITOR(self.views[i].hmon as *mut _)))) {
                        // il mouse è sulle anteprime (o sull'isola unita alla barra): la barra resta
                        unsafe {
                            SetTimer(self.views[i].hwnd, T_LEAVE, 500, None);
                        }
                    } else if !self.views[i].hovered {
                        self.views[i].revealed = false;
                        self.update_visibility(i);
                    }
                }
                _ => {}
            },
            WM_MOUSEMOVE => self.on_mouse_move(i, lp),
            0x02A3 => self.on_mouse_leave(i), // WM_MOUSELEAVE
            WM_LBUTTONDOWN => {
                let p = self.pt(i, lp);
                self.views[i].pressed = self.zone_at(i, p);
                self.request_frame(i);
            }
            WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
                let p = self.pt(i, lp);
                let at = self.zone_at(i, p);
                let pressed = self.views[i].pressed.take();
                let button = match msg {
                    WM_LBUTTONUP => 0,
                    WM_RBUTTONUP => 1,
                    _ => 2,
                };
                match at {
                    Some(idx) if button != 0 || pressed == Some(idx) => self.click(i, idx, button),
                    None if button == 1 => {
                        // tasto destro sulla barra vuota: menu generale
                        unsafe {
                            let _ = PostMessageW(self.views[i].hwnd, WM_DOCK_MENU, WPARAM(usize::MAX), LPARAM(0));
                        }
                    }
                    _ => {}
                }
                self.request_frame(i);
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE if msg != WM_SETTINGCHANGE || wp.0 as u32 == SPI_SETWORKAREA.0 => unsafe {
                // schermi cambiati: si ricrea tutto tra un attimo (non dentro il messaggio della finestra)
                SetTimer(self.views[0].hwnd, T_REBUILD, 600, None);
            },
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

