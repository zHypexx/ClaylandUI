//! ClaylandUI: isola in cima allo schermo e barra delle applicazioni per Windows, nativa.
#![windows_subsystem = "windows"]
#![allow(non_snake_case, clippy::too_many_arguments, clippy::type_complexity)]

mod anim;
mod app;
mod audio;
mod bt;
mod cfg;
mod dock;
mod draw;
mod gfx;
mod media;
mod net;
mod preview;
mod settings;
mod setup;
mod svg;
mod sys;
mod tray;
mod ui;
mod weather;
mod sysmon;
mod theme;
mod voice;
mod listen;
mod scan;
mod i18n;
mod soundboard;
mod clip;
mod glass;
mod translate;
mod features;
mod update;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::OnceLock;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::RegisterPowerSettingNotification;
use windows::Win32::System::SystemServices::GUID_BATTERY_PERCENTAGE_REMAINING;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const WM_APP_EV: u32 = WM_APP + 1;
/// Uscita chiesta: il giro dei messaggi si ferma anche se la barra ne ha ancora in coda
/// (altrimenti WM_QUIT non arriverebbe mai e il programma resterebbe aperto a metà).
static QUITTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub const WM_APP_FRAME: u32 = WM_APP + 2;
pub const WM_APP_MENU: u32 = WM_APP + 3;
pub const WM_APP_CHECK: u32 = WM_APP + 4;
/// Clic sulla nostra icona tra le app in background.
const WM_APP_TRAYICON: u32 = WM_APP + 5;

fn taskbar_created_msg() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) })
}

/// Aggiunge (o toglie) l'icona di ClaylandUI tra le app in background.
unsafe fn tray_icon(hwnd: HWND, add: bool) {
    use windows::Win32::UI::Shell::*;
    let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_APP_TRAYICON,
        ..Default::default()
    };
    if !add {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
        return;
    }
    let cx = GetSystemMetrics(SM_CXSMICON);
    nid.hIcon = LoadImageW(hinst, PCWSTR(1 as *const u16), IMAGE_ICON, cx, cx, LR_DEFAULTCOLOR).map(|h| HICON(h.0)).unwrap_or_default();
    for (i, c) in "ClaylandUI".encode_utf16().enumerate() {
        nid.szTip[i] = c;
    }
    let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
}

/// Eventi dai thread di sistema verso l'interfaccia.
#[derive(Clone)]
pub enum Ev {
    Media(media::MediaState),
    Volume { vol: f32, muted: bool, external: bool },
    AudioDevices,
    Net,
    Bt,
    BtPaired(bool),
    Radio(Option<bool>),
    Tray,
    Weather,
    Ping(Option<u32>),
    Wifi(std::result::Result<Vec<net::Wifi>, net::WifiErr>),
    Translated(u64, std::result::Result<String, String>, Option<&'static str>),
    /// file trascinati sull'isola e analisi antivirus
    Scan(scan::ScanEv),
}

/// Lavori lenti, eseguiti fuori dal thread dell'interfaccia.
pub enum Job {
    Init,
    MediaRefresh,
    MediaRebind,
    MediaCmd(u8),
    MediaSelect(usize),
    MediaSeek(f64),
    Radio(bool),
    BtConnect(u64),
    BtDisconnect(u64),
    BtPair(String),
}

static HWND_MAIN: AtomicIsize = AtomicIsize::new(0);
static EV_TX: OnceLock<Sender<Ev>> = OnceLock::new();
static JOB_TX: OnceLock<Sender<Job>> = OnceLock::new();
pub static EV_PENDING: AtomicBool = AtomicBool::new(false);

/// Un'isola per monitor: la prima è quella del monitor principale (finestra `HWND_MAIN`).
type AppRef = std::rc::Rc<RefCell<app::App>>;
thread_local! {
    static APPS: RefCell<Vec<(isize, AppRef)>> = const { RefCell::new(Vec::new()) };
    static EV_RX: RefCell<Option<Receiver<Ev>>> = const { RefCell::new(None) };
    /// eventi arrivati ma non ancora consegnati a tutte le isole
    static EV_WAIT: RefCell<Vec<Ev>> = const { RefCell::new(Vec::new()) };
}
/// Classe delle finestre delle isole sugli altri monitor (diversa da quella principale, che
/// Impostazioni e aggiornamento cercano per nome).
const CLASS_EXTRA: PCWSTR = w!("ClaylandUIExtra");
/// All'isola principale: rifare l'elenco delle isole (monitor o impostazioni cambiati).
const WM_APP_MONS: u32 = WM_APP + 6;

fn app_for(hwnd: HWND) -> Option<AppRef> {
    APPS.with(|a| a.borrow().iter().find(|(h, _)| *h == hwnd.0 as isize).map(|(_, r)| r.clone()))
}

/// Finestra dell'isola che sta sul monitor `hmon`.
pub fn island_on_monitor(hmon: isize) -> Option<HWND> {
    APPS.with(|a| a.borrow().iter().find(|(_, r)| r.try_borrow().map(|r| r.hmon().0 as isize == hmon).unwrap_or(false)).map(|(h, _)| HWND(*h as *mut _)))
}

fn all_apps() -> Vec<AppRef> {
    APPS.with(|a| a.borrow().iter().map(|(_, r)| r.clone()).collect())
}

/// Consegna gli eventi in arrivo a tutte le isole (quelli dell'analisi solo a quella su cui si
/// è trascinato il file). Se un'isola è occupata si riprova dopo, senza perderne.
fn deliver_events() {
    EV_PENDING.store(false, Ordering::Release);
    EV_RX.with(|rx| {
        if let Some(rx) = rx.borrow().as_ref() {
            EV_WAIT.with(|w| w.borrow_mut().extend(rx.try_iter()));
        }
    });
    let apps = all_apps();
    let mut guards = Vec::with_capacity(apps.len());
    for a in &apps {
        match a.try_borrow_mut() {
            Ok(g) => guards.push(g),
            Err(_) => {
                unsafe {
                    let _ = PostMessageW(main_hwnd(), WM_APP_EV, WPARAM(0), LPARAM(0));
                }
                return;
            }
        }
    }
    drop(guards);
    let evs = EV_WAIT.with(|w| std::mem::take(&mut *w.borrow_mut()));
    let scan_to = scan::target();
    for ev in evs {
        let only = matches!(ev, Ev::Scan(_)).then_some(scan_to).filter(|h| apps.iter().any(|a| a.borrow().hwnd().0 as isize == *h));
        for a in &apps {
            let mut a = a.borrow_mut();
            if only.is_some_and(|h| a.hwnd().0 as isize != h) || (only.is_none() && matches!(ev, Ev::Scan(_)) && !a.is_main()) {
                continue;
            }
            let key = a.mon_key().to_string();
            cfg::with_mon(Some(&key), || a.on_event(ev.clone()));
        }
    }
}

/// Crea le isole che mancano e chiude quelle in più: una per ogni monitor su cui è accesa.
unsafe fn sync_islands() {
    let testing = testing_run();
    let mons = sys::monitors();
    let want: Vec<sys::Mon> = mons.iter().filter(|m| !m.primary && cfg::island_on(&m.key)).cloned().collect();
    let want: Vec<sys::Mon> = if testing && std::env::var("DI_MULTI").is_err() { Vec::new() } else { want };
    // quella principale si spegne o si riaccende (resta sempre: tiene icona, tasti e analisi)
    if let Some(main) = app_for(main_hwnd()) {
        if let Ok(mut a) = main.try_borrow_mut() {
            if let Some(p) = mons.iter().find(|m| m.primary) {
                cfg::with_mon(Some(&p.key), || {
                    a.set_mon_key(&p.key);
                    a.set_off(!cfg::island_on(&p.key));
                });
            }
        }
    }
    // isole di monitor scollegati o spenti
    let gone: Vec<(isize, AppRef)> = APPS.with(|a| {
        let mut a = a.borrow_mut();
        let (keep, gone): (Vec<_>, Vec<_>) = a.drain(..).partition(|(h, r)| *h == HWND_MAIN.load(Ordering::Relaxed) || r.try_borrow().map(|r| want.iter().any(|m| m.key == r.mon_key())).unwrap_or(true));
        *a = keep;
        gone
    });
    for (h, r) in gone {
        if let Ok(mut a) = r.try_borrow_mut() {
            a.shutdown();
        }
        let _ = DestroyWindow(HWND(h as *mut _));
    }
    // isole nuove
    let have: Vec<String> = all_apps().iter().filter_map(|r| r.try_borrow().ok().map(|a| a.mon_key().to_string())).collect();
    let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
    for m in want.iter().filter(|m| !have.contains(&m.key)) {
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let Ok(hwnd) = CreateWindowExW(ex, CLASS_EXTRA, w!("ClaylandUI"), WS_POPUP, m.rect.left, m.rect.top, 100, 100, None, None, hinst, None).inspect(|h| sys::capture_affinity(*h)) else {
            continue;
        };
        let main = app_for(main_hwnd());
        let a = {
            let share = main.as_ref().and_then(|r| r.try_borrow().ok());
            cfg::with_mon(Some(&m.key), || app::App::new(hwnd, m.key.clone(), false, share.as_deref()))
        };
        let r = std::rc::Rc::new(RefCell::new(a));
        APPS.with(|a| a.borrow_mut().push((hwnd.0 as isize, r.clone())));
        cfg::with_mon(Some(&m.key), || r.borrow_mut().start());
        if !testing {
            scan::register(hwnd);
        }
    }
}

/// Messaggio con cui la finestra Impostazioni avvisa l'isola di rileggere le impostazioni.
pub fn cfg_msg() -> u32 {
    static M: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ClaylandUIConfigChanged")) })
}

fn testing_run() -> bool {
    std::env::args().any(|a| a == "--selftest")
}

/// Uscita immediata, senza smontare i componenti di sistema: il dispositivo grafico condiviso
/// (in memoria del thread) verrebbe rilasciato quando DirectX è già smontato, e Windows lo
/// segnalerebbe come un arresto anomalo. Windows libera comunque tutto.
pub fn quit_now() -> ! {
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
        windows::Win32::System::Threading::ExitProcess(0)
    }
}

pub fn main_hwnd() -> HWND {
    HWND(HWND_MAIN.load(Ordering::Relaxed) as *mut _)
}

/// Manda un evento all'interfaccia. Un solo messaggio in coda alla volta, anche se arrivano a raffica.
pub fn post(ev: Ev) {
    if let Some(tx) = EV_TX.get() {
        let _ = tx.send(ev);
    }
    if !EV_PENDING.swap(true, Ordering::AcqRel) {
        unsafe {
            let _ = PostMessageW(main_hwnd(), WM_APP_EV, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn job(j: Job) {
    if let Some(tx) = JOB_TX.get() {
        let _ = tx.send(j);
    }
}

fn worker(rx: Receiver<Job>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let mut m = media::Media::new();
    while let Ok(first) = rx.recv() {
        let mut jobs = vec![first];
        while let Ok(j) = rx.try_recv() {
            jobs.push(j);
        }
        let (mut refresh, mut rebind) = (false, false);
        for j in jobs {
            match j {
                Job::Init => {
                    bt::radio_init();
                    m.init();
                }
                Job::MediaRefresh => refresh = true,
                Job::MediaRebind => rebind = true,
                Job::MediaCmd(c) => m.cmd(c),
                Job::MediaSelect(i) => m.select(i),
                Job::MediaSeek(p) => m.seek(p),
                Job::Radio(on) => bt::radio_set(on),
                Job::BtConnect(a) => bt::connect(a),
                Job::BtDisconnect(a) => bt::disconnect(a),
                Job::BtPair(id) => {
                    std::thread::spawn(move || {
                        unsafe {
                            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                        }
                        bt::pair(&id);
                    });
                }
            }
        }
        if rebind {
            m.rebind();
        } else if refresh {
            // le notifiche arrivano spesso a gruppi: un attimo di attesa e una sola lettura
            std::thread::sleep(std::time::Duration::from_millis(40));
            while let Ok(j) = rx.try_recv() {
                if let Job::MediaCmd(c) = j {
                    m.cmd(c);
                }
            }
            m.refresh();
        }
    }
}

unsafe extern "system" fn on_winevent(_h: HWINEVENTHOOK, _e: u32, _w: HWND, _o: i32, _c: i32, _t: u32, _ms: u32) {
    let _ = PostMessageW(main_hwnd(), WM_APP_CHECK, WPARAM(0), LPARAM(0));
    tray::raise();
    dock::check();
}

unsafe fn show_menu(hwnd: HWND) {
    let Ok(m) = CreatePopupMenu() else { return };
    let auto = sys::autostart_enabled();
    let _ = AppendMenuW(m, MF_STRING | if auto { MF_CHECKED } else { MF_UNCHECKED }, 1, &HSTRING::from(crate::i18n::tr("Avvio con Windows").as_ref()));
    let dock_on = dock::enabled();
    let _ = AppendMenuW(m, MF_STRING | if dock_on { MF_CHECKED } else { MF_UNCHECKED }, 5, &HSTRING::from(crate::i18n::tr("Barra delle applicazioni (al posto di quella di Windows)").as_ref()));
    let private = cfg::get().privacy;
    let _ = AppendMenuW(m, MF_STRING | if private { MF_CHECKED } else { MF_UNCHECKED }, 7, &HSTRING::from(crate::i18n::tr("Modalità privacy").as_ref()));
    let _ = AppendMenuW(m, MF_STRING, 4, &HSTRING::from(crate::i18n::tr("Impostazioni audio").as_ref()));
    let _ = AppendMenuW(m, MF_STRING, 6, &HSTRING::from(crate::i18n::tr("Impostazioni…").as_ref()));
    let _ = AppendMenuW(m, MF_SEPARATOR, 0, None);
    if sys::is_installed_copy() {
        let _ = AppendMenuW(m, MF_STRING, 2, &HSTRING::from(crate::i18n::tr("Disinstalla…").as_ref()));
    }
    let _ = AppendMenuW(m, MF_STRING, 3, &HSTRING::from(crate::i18n::tr("Esci").as_ref()));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let prev = GetForegroundWindow();
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY, pt.x, pt.y, 0, hwnd, None);
    let _ = PostMessageW(hwnd, WM_NULL, WPARAM(0), LPARAM(0));
    let _ = DestroyMenu(m);
    if !prev.0.is_null() {
        let _ = SetForegroundWindow(prev);
    }
    match cmd.0 {
        1 => sys::set_autostart(!auto),
        2 => {
            let _ = std::process::Command::new(sys::exe_path()).arg("--uninstall").spawn();
        }
        3 => {
            let _ = DestroyWindow(hwnd);
        }
        4 => sys::open_uri("ms-settings:sound"),
        5 => dock::set_enabled(!dock_on),
        6 => {
            let _ = std::process::Command::new(sys::exe_path()).arg("--settings").spawn();
        }
        7 => {
            let mut c = cfg::get();
            c.privacy = !private;
            cfg::save(&c);
            let _ = PostMessageW(hwnd, cfg_msg(), WPARAM(0), LPARAM(0));
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if hwnd != main_hwnd() {
        return extra_proc(hwnd, msg, wp, lp);
    }
    match msg {
        WM_APP_MENU => {
            show_menu(hwnd);
            return LRESULT(0);
        }
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_CLOSE => {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        WM_APP_TRAYICON => {
            // versione 4: l'evento è nella parte bassa di lParam
            match (lp.0 & 0xFFFF) as u32 {
                0x400 => {
                    // NIN_SELECT (clic sinistro): apre le Impostazioni
                    let _ = std::process::Command::new(sys::exe_path()).arg("--settings").spawn();
                }
                WM_CONTEXTMENU => show_menu(hwnd),
                _ => {}
            }
            return LRESULT(0);
        }
        m if m == taskbar_created_msg() && m != 0 => {
            // barra (o il nostro aggancio) ricreata: si rimette l'icona
            if !testing_run() {
                tray_icon(hwnd, true);
            }
        }
        WM_DESTROY => {
            tray_icon(hwnd, false);
            dock::shutdown();
            QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
            PostQuitMessage(0);
            return LRESULT(0);
        }
        WM_APP_EV => {
            deliver_events();
            return LRESULT(0);
        }
        WM_APP_MONS => {
            sync_islands();
            return LRESULT(0);
        }
        _ => {}
    }
    // monitor collegati o tolti, impostazioni cambiate: si rifà l'elenco delle isole
    if msg == WM_DISPLAYCHANGE || msg == cfg_msg() {
        let _ = PostMessageW(hwnd, WM_APP_MONS, WPARAM(0), LPARAM(0));
    }
    // avvisi mandati all'isola principale che riguardano anche le altre
    if msg == WM_APP_CHECK || msg == cfg_msg() || msg == crate::dock::WM_ISLAND_SLOT || msg == crate::dock::WM_ISLAND_REVEAL || msg == WM_POWERBROADCAST {
        let lp2 = if msg == WM_POWERBROADCAST { LPARAM(0) } else { lp };
        APPS.with(|a| {
            for (h, _) in a.borrow().iter().skip(1) {
                let _ = PostMessageW(HWND(*h as *mut _), msg, wp, lp2);
            }
        });
    }
    dispatch(hwnd, msg, wp, lp)
}

/// Finestre delle isole sugli altri monitor.
unsafe fn extra_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        // si chiudono solo da sync_islands
        WM_CLOSE => return LRESULT(0),
        _ => {}
    }
    if app_for(hwnd).is_none() {
        return DefWindowProcW(hwnd, msg, wp, lp);
    }
    dispatch(hwnd, msg, wp, lp)
}

unsafe fn dispatch(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let handled = match app_for(hwnd) {
        None => Ok(None),
        Some(r) => match r.try_borrow_mut() {
            Ok(mut app) => {
                let key = app.mon_key().to_string();
                Ok(cfg::with_mon(Some(&key), || app.handle(msg, wp, lp)))
            }
            Err(_) => Err(()),
        },
    };
    match handled {
        Ok(Some(r)) => r,
        Ok(None) => DefWindowProcW(hwnd, msg, wp, lp),
        Err(()) => {
            // messaggio arrivato mentre l'isola era occupata: i nostri si rimettono in coda
            if msg == WM_APP_EV || msg == WM_APP_FRAME || msg == WM_APP_CHECK || msg == crate::dock::WM_ISLAND_REVEAL {
                let _ = PostMessageW(hwnd, msg, wp, lp);
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wp, lp)
            }
        }
    }
}

/// Momento di avvio e tappe dell'avvio (solo per le prove: tempi in ms).
pub static START: OnceLock<std::time::Instant> = OnceLock::new();
pub static TRACE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
pub fn trace(what: &str) {
    if let (Some(t0), Ok(mut t)) = (START.get(), TRACE.lock()) {
        if t.len() < 4000 {
            t.push_str(&format!("{}={} ", what, t0.elapsed().as_millis()));
        }
    }
}

fn main() {
    let _ = START.set(std::time::Instant::now());
    sys::migrate_settings();
    // vetro: gli shader si preparano mentre si apre il resto
    if cfg::get().glass && !std::env::args().any(|a| a == "--settings") {
        glass::warm();
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--uninstall") {
        sys::uninstall();
        return;
    }
    // --dock: attiva la barra delle applicazioni; --install: installa o aggiorna senza domande
    if args.iter().any(|a| a == "--dock") {
        sys::set_setting("Dock", "1");
    }
    if args.iter().any(|a| a == "--install") {
        sys::install();
        return;
    }
    // parte dell'installazione "per tutti gli utenti", eseguita come amministratore
    if args.iter().any(|a| a == "--install-all") {
        let r = sys::install_files(true, args.iter().any(|a| a == "--autostart"), args.iter().any(|a| a == "--desktop"));
        unsafe { windows::Win32::System::Threading::ExitProcess(if r.is_ok() { 0 } else { 2 }) };
    }
    // cambia-voce: installazione sul microfono (come amministratore)
    let arg_after = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).cloned();
    if let Some(id) = arg_after("--voice-install") {
        let r = voice::install(&id);
        if let Err(e) = &r {
            sys::set_setting("VoiceError", e);
        }
        unsafe { windows::Win32::System::Threading::ExitProcess(if r.is_ok() { 0 } else { 2 }) };
    }
    if let Some(id) = arg_after("--voice-remove") {
        voice::remove(&id);
        unsafe { windows::Win32::System::Threading::ExitProcess(0) };
    }
    if args.iter().any(|a| a == "--voice-remove-all") {
        voice::remove_all();
        unsafe { windows::Win32::System::Threading::ExitProcess(0) };
    }
    if args.iter().any(|a| a == "--settings") {
        settings::run();
        quit_now();
    }
    // prova delle clip: registra qualche secondo e salva in una cartella data (niente registro)
    if let Some(dir) = arg_after("--cliptest") {
        let r = clip::self_test(std::path::PathBuf::from(&dir));
        let _ = std::fs::write(std::path::Path::new(&dir).join("cliptest.txt"), r);
        unsafe { windows::Win32::System::Threading::ExitProcess(0) };
    }
    let portable = args.iter().any(|a| a == "--portable");
    gfx::set_text_family(&cfg::font());
    if !portable && !sys::is_installed_copy() {
        match setup::run() {
            sys::Choice::Run => {}
            sys::Choice::Quit => return,
        }
    }
    // le prove (--selftest) possono girare accanto all'isola già aperta
    let testing = std::env::args().any(|a| a == "--selftest");
    let _single = if testing { None } else { Some(sys::single_instance()) };
    if matches!(_single, Some(None)) {
        // l'isola è già aperta (es. collegamento sul desktop): si aprono le Impostazioni
        settings::run();
        quit_now();
    }

    let (ev_tx, ev_rx) = channel::<Ev>();
    let (job_tx, job_rx) = channel::<Job>();
    let _ = EV_TX.set(ev_tx);
    let _ = JOB_TX.set(job_tx);

    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: sys::CLASS_NAME,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        RegisterClassExW(&WNDCLASSEXW { lpszClassName: CLASS_EXTRA, ..wc });
        let ex = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_NOREDIRECTIONBITMAP;
        let Ok(hwnd) = CreateWindowExW(ex, sys::CLASS_NAME, w!("ClaylandUI"), WS_POPUP, 0, 0, 100, 100, None, None, hinst, None).inspect(|h| sys::capture_affinity(*h)) else {
            return;
        };
        HWND_MAIN.store(hwnd.0 as isize, Ordering::Relaxed);

        std::thread::Builder::new().name("lavoro".into()).spawn(move || worker(job_rx)).ok();
        job(Job::Init);

        trace("finestra");
        EV_RX.with(|r| *r.borrow_mut() = Some(ev_rx));
        let pkey = sys::monitors().into_iter().find(|m| m.primary).map(|m| m.key).unwrap_or_default();
        let app = cfg::with_mon(Some(&pkey), || app::App::new(hwnd, pkey.clone(), true, None));
        trace("app_new");
        let r = std::rc::Rc::new(RefCell::new(app));
        APPS.with(|a| a.borrow_mut().push((hwnd.0 as isize, r.clone())));
        cfg::with_mon(Some(&pkey), || r.borrow_mut().start());
        trace("app_start");
        // isole degli altri monitor, dopo che quella principale è pronta
        let _ = PostMessageW(hwnd, WM_APP_MONS, WPARAM(0), LPARAM(0));
        if !testing {
            // file e cartelle trascinati sull'isola: analisi antivirus
            scan::register(hwnd);
            soundboard::register_hotkeys(hwnd);
            // clip: si accendono solo se scelte nelle impostazioni, qualche secondo dopo l'avvio
            // (all'accesso a Windows c'è già tanto da fare: prima isola e barra)
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_secs(6));
                clip::apply();
            });
            clip::register_hotkey(hwnd);
        }
        if testing && std::env::var("DI_CLIP").is_ok() {
            clip::apply();
        }
        trace("clip");
        tray::start();
        trace("tray");
        if !testing {
            // dopo che l'aggancio è pronto, così l'icona compare anche nella riga "In background"
            std::thread::sleep(std::time::Duration::from_millis(150));
            tray_icon(hwnd, true);
        }
        if !testing_run() || std::env::var("DI_DOCK").is_ok() {
            dock::start();
            trace("barra");
        }
        if !testing_run() {
            sys::game_opt_first_run();
            listen::recover();
            update::start_auto();
        }

        for ev in [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MOVESIZEEND, EVENT_SYSTEM_MINIMIZEEND] {
            SetWinEventHook(ev, ev, None, Some(on_winevent), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        if sys::battery().is_some() {
            let _ = RegisterPowerSettingNotification(hwnd, &GUID_BATTERY_PERCENTAGE_REMAINING, REGISTER_NOTIFICATION_FLAGS(0));
        }

        let mut msg = MSG::default();
        let slow_log = testing_run();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            let t = std::time::Instant::now();
            DispatchMessageW(&msg);
            // Windows genera i timer solo con la coda vuota: mentre l'isola si anima (un fotogramma
            // ne chiama un altro) non arriverebbero mai, e la barra non tornerebbe dal bordo né
            // terrebbe nascosta quella di Windows. Qui si prendono quelli già scaduti.
            let mut tm = MSG::default();
            let mut n = 0;
            while n < 16 && !QUITTING.load(std::sync::atomic::Ordering::Relaxed) && PeekMessageW(&mut tm, None, WM_TIMER, WM_TIMER, PM_REMOVE).as_bool() {
                DispatchMessageW(&tm);
                n += 1;
            }
            if QUITTING.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            // solo nelle prove: messaggi che bloccano l'interfaccia a lungo
            if slow_log {
                let ms = t.elapsed().as_millis();
                if ms >= 20 {
                    let mut cls = [0u16; 32];
                    let n = GetClassNameW(msg.hwnd, &mut cls);
                    trace(&format!("lento[{}:{:#x}:{}]", String::from_utf16_lossy(&cls[..n.max(0) as usize]), msg.message, msg.wParam.0));
                    trace(&format!("ms{}", ms));
                }
            }
        }
    }
    // uscita immediata: si evita lo smontaggio dei componenti di sistema (WinRT, Bluetooth),
    // che a volte va in errore in chiusura. Windows libera comunque tutto.
    unsafe {
        let _ = windows::Win32::System::Threading::TerminateProcess(windows::Win32::System::Threading::GetCurrentProcess(), 0);
    }
}
