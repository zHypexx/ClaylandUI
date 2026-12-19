//! Funzioni di sistema: ora, lingua della tastiera, batteria, finestre a schermo intero,
//! avvio con Windows, installazione e disinstallazione.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Globalization::LCIDToLocaleName;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

pub const APP_NAME: &str = "ClaylandUI";
pub const CLASS_NAME: PCWSTR = w!("ClaylandUI");
const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\ClaylandUI");
const RUN_VALUE: PCWSTR = w!("ClaylandUI");

pub fn unix_now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub struct Clock {
    pub hm: String,
    pub date: String,
    pub secs_to_next_minute: u32,
}

pub fn clock() -> Clock {
    const DAYS: [&str; 7] = ["Domenica", "Lunedì", "Martedì", "Mercoledì", "Giovedì", "Venerdì", "Sabato"];
    const MONTHS: [&str; 12] = ["Gennaio", "Febbraio", "Marzo", "Aprile", "Maggio", "Giugno", "Luglio", "Agosto", "Settembre", "Ottobre", "Novembre", "Dicembre"];
    let t = unsafe { GetLocalTime() };
    Clock {
        hm: format!("{:02}:{:02}", t.wHour, t.wMinute),
        date: if crate::i18n::en() {
            const D: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
            const M: [&str; 12] = ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
            format!("{}, {} {}", D[(t.wDayOfWeek % 7) as usize], M[((t.wMonth + 11) % 12) as usize], t.wDay)
        } else {
            format!("{} {} {}", DAYS[(t.wDayOfWeek % 7) as usize], t.wDay, MONTHS[((t.wMonth + 11) % 12) as usize])
        },
        secs_to_next_minute: 60 - t.wSecond as u32,
    }
}

pub fn fmt_time(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

// ---- Tastiera ----

pub fn layouts() -> Vec<HKL> {
    unsafe {
        let n = GetKeyboardLayoutList(None);
        if n <= 0 {
            return Vec::new();
        }
        let mut v = vec![HKL::default(); n as usize];
        let got = GetKeyboardLayoutList(Some(&mut v));
        v.truncate(got.max(0) as usize);
        v
    }
}

pub fn current_layout() -> HKL {
    unsafe {
        let fg = GetForegroundWindow();
        let tid = GetWindowThreadProcessId(fg, None);
        GetKeyboardLayout(tid)
    }
}

fn locale_of(h: HKL) -> String {
    let lcid = (h.0 as usize & 0xFFFF) as u32;
    let mut buf = [0u16; 85];
    let n = unsafe { LCIDToLocaleName(lcid, Some(&mut buf), 0) };
    if n <= 1 {
        return String::from("??");
    }
    String::from_utf16_lossy(&buf[..(n - 1) as usize])
}

/// "IT", oppure "EN-US"/"EN-GB" quando ci sono più tastiere della stessa lingua.
pub fn layout_label(h: HKL, all: &[HKL]) -> String {
    let loc = locale_of(h);
    let lang = loc.split('-').next().unwrap_or("").to_uppercase();
    let dup = all.iter().filter(|&&o| o != h && locale_of(o).split('-').next().unwrap_or("").eq_ignore_ascii_case(&lang)).count() > 0;
    if dup {
        loc.to_uppercase()
    } else {
        lang
    }
}

pub fn switch_layout(h: HKL) {
    unsafe {
        let fg = GetForegroundWindow();
        let _ = PostMessageW(fg, WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(h.0 as isize));
    }
}

// ---- Batteria ----

/// (percentuale, in carica) oppure None su un PC senza batteria.
pub fn battery() -> Option<(u8, bool)> {
    let mut s = SYSTEM_POWER_STATUS::default();
    unsafe { GetSystemPowerStatus(&mut s).ok()? };
    if s.BatteryFlag == 128 || s.BatteryFlag == 255 || s.BatteryLifePercent > 100 {
        return None;
    }
    Some((s.BatteryLifePercent, s.ACLineStatus == 1))
}

// ---- Schermo intero ----

pub fn primary_monitor() -> (HMONITOR, RECT) {
    unsafe {
        let m = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(m, &mut mi);
        (m, mi.rcMonitor)
    }
}

/// Un monitor collegato.
#[derive(Clone, Debug, PartialEq)]
pub struct Mon {
    pub hmon: isize,
    pub rect: RECT,
    /// identità che resta uguale fra un avvio e l'altro (percorso del dispositivo del monitor)
    pub key: String,
    /// nome da mostrare (es. "MAG 242F")
    pub name: String,
    pub primary: bool,
}

/// Monitor collegati, il principale per primo, poi da sinistra a destra.
pub fn monitors() -> Vec<Mon> {
    use windows::Win32::Devices::Display::*;
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        let v = &mut *(lp.0 as *mut Vec<(isize, RECT, String, bool)>);
        let mut mi = MONITORINFOEXW::default();
        mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
        if GetMonitorInfoW(m, &mut mi.monitorInfo).as_bool() {
            let n = mi.szDevice.iter().position(|c| *c == 0).unwrap_or(mi.szDevice.len());
            v.push((m.0 as isize, mi.monitorInfo.rcMonitor, String::from_utf16_lossy(&mi.szDevice[..n]), mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0));
        }
        TRUE
    }
    let mut raw: Vec<(isize, RECT, String, bool)> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(cb), LPARAM(&mut raw as *mut _ as isize));
    }
    // nome e identità del monitor fisico collegato a ogni uscita (\\.\DISPLAYn)
    let mut info: HashMap<String, (String, String)> = HashMap::new();
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) == ERROR_SUCCESS {
            let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
            let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
            if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None) == ERROR_SUCCESS {
                for p in paths.iter().take(np as usize) {
                    let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default();
                    src.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
                    src.header.size = std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32;
                    src.header.adapterId = p.sourceInfo.adapterId;
                    src.header.id = p.sourceInfo.id;
                    if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                        continue;
                    }
                    let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME::default();
                    tgt.header.r#type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
                    tgt.header.size = std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32;
                    tgt.header.adapterId = p.targetInfo.adapterId;
                    tgt.header.id = p.targetInfo.id;
                    if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                        continue;
                    }
                    let w = |s: &[u16]| String::from_utf16_lossy(&s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]);
                    info.insert(w(&src.viewGdiDeviceName), (w(&tgt.monitorDevicePath), w(&tgt.monitorFriendlyDeviceName)));
                }
            }
        }
    }
    let mut out: Vec<Mon> = raw
        .into_iter()
        .map(|(h, rect, dev, primary)| {
            let (key, name) = info.get(&dev).cloned().unwrap_or_default();
            Mon { hmon: h, rect, key: if key.is_empty() { dev.clone() } else { key.to_lowercase() }, name, primary }
        })
        .collect();
    out.sort_by_key(|m| (!m.primary, m.rect.left, m.rect.top));
    // nomi mancanti o uguali (due monitor dello stesso modello): si numerano
    for i in 0..out.len() {
        let same = out.iter().filter(|m| m.name == out[i].name).count() > 1;
        if out[i].name.trim().is_empty() || same {
            out[i].name = format!("Monitor {}", i + 1);
        }
    }
    out
}

static MONS: std::sync::Mutex<Vec<Mon>> = std::sync::Mutex::new(Vec::new());

/// Monitor dell'isola con questa identità: maniglia e rettangolo attuali.
pub fn monitor_by_key(key: &str) -> Option<(HMONITOR, RECT)> {
    for attempt in 0..2 {
        if attempt == 1 {
            *MONS.lock().unwrap() = monitors();
        }
        let hit = MONS.lock().unwrap().iter().find(|m| m.key == key).map(|m| m.hmon);
        if let Some(h) = hit {
            let m = HMONITOR(h as *mut _);
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if unsafe { GetMonitorInfoW(m, &mut mi) }.as_bool() {
                return Some((m, mi.rcMonitor));
            }
        }
    }
    None
}

/// Identità del monitor (vedi `Mon::key`), dalla sua maniglia.
pub fn monitor_key(h: HMONITOR) -> Option<String> {
    for attempt in 0..2 {
        if attempt == 1 {
            *MONS.lock().unwrap() = monitors();
        }
        if let Some(k) = MONS.lock().unwrap().iter().find(|m| m.hmon == h.0 as isize).map(|m| m.key.clone()) {
            return Some(k);
        }
    }
    None
}

/// Area di lavoro del monitor (senza la barra di Windows).
pub fn work_area(m: HMONITOR) -> Option<RECT> {
    unsafe {
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        GetMonitorInfoW(m, &mut mi).as_bool().then_some(mi.rcWork)
    }
}

/// C'è una finestra in primo piano ingrandita o a schermo intero sul monitor dell'isola?
pub fn covered(own: HWND, mon: HMONITOR, mon_rect: &RECT) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg == own || !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let mut cls = [0u16; 64];
        let n = GetClassNameW(fg, &mut cls);
        let cls = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
        if matches!(cls.as_str(), "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow") {
            return false;
        }
        if MonitorFromWindow(fg, MONITOR_DEFAULTTONULL) != mon {
            return false;
        }
        if IsZoomed(fg).as_bool() {
            return true;
        }
        let mut r = RECT::default();
        if GetWindowRect(fg, &mut r).is_err() {
            return false;
        }
        r.left <= mon_rect.left && r.top <= mon_rect.top && r.right >= mon_rect.right && r.bottom >= mon_rect.bottom
    }
}

/// Si sta giocando. Due tipi di segnale:
/// - il programma in primo piano è un gioco riconosciuto da Windows (elenco della Game Bar,
///   `HKCU\System\GameConfigStore\Children`): vale finché resta in primo piano, anche quando il
///   cursore ricompare (per esempio sopra la nostra isola o nella lobby);
/// - per gli altri programmi, solo segnali del momento: cursore bloccato, schermo intero esclusivo
///   o cursore nascosto. Il cursore nascosto da solo non basta per "ricordare" un gioco: Windows lo
///   nasconde anche mentre scrivi (es. su Discord) e lo rimostra appena muovi il mouse.
pub fn in_game() -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.0.is_null() && is_known_game(fg) {
            return true;
        }
        let mut ci = CURSORINFO { cbSize: std::mem::size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_ok() && ci.flags.0 & CURSOR_SHOWING.0 == 0 {
            return true;
        }
        let mut clip = RECT::default();
        if GetClipCursor(&mut clip).is_ok() {
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            if clip.right - clip.left < vw || clip.bottom - clip.top < vh {
                return true;
            }
        }
        matches!(SHQueryUserNotificationState(), Ok(QUNS_RUNNING_D3D_FULL_SCREEN))
    }
}

/// La finestra appartiene a un gioco dell'elenco di Windows. Il risultato si ricorda per finestra:
/// il registro si rilegge solo quando cambia la finestra in primo piano.
fn is_known_game(h: HWND) -> bool {
    use std::sync::Mutex;
    static LAST: Mutex<(isize, bool)> = Mutex::new((0, false));
    if let Ok(l) = LAST.lock() {
        if l.0 == h.0 as isize {
            return l.1;
        }
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(h, Some(&mut pid));
    }
    let path = process_path(pid).to_lowercase();
    let game = !path.is_empty() && known_games().iter().any(|g| *g == path);
    if let Ok(mut l) = LAST.lock() {
        *l = (h.0 as isize, game);
    }
    game
}

/// Percorso completo dell'eseguibile di un processo.
fn process_path(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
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

/// I giochi che Windows ha riconosciuto su questo PC (percorsi in minuscolo).
fn known_games() -> Vec<String> {
    let mut out = Vec::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!("System\\GameConfigStore\\Children"), 0, KEY_READ, &mut k).is_err() {
            return out;
        }
        let mut i = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(k, i, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None).is_err() {
                break;
            }
            i += 1;
            let sub = HSTRING::from(String::from_utf16_lossy(&name[..len as usize]));
            if let Some(p) = reg_get_str(k, PCWSTR(sub.as_ptr()), w!("MatchedExeFullPath")) {
                if !p.is_empty() {
                    out.push(p.to_lowercase());
                }
            }
        }
        let _ = RegCloseKey(k);
    }
    out
}

/// Colore d'accento di Windows (variante chiara, come usava il widget Seelen).
pub fn accent() -> (f32, f32, f32) {
    if let Some(c) = crate::cfg::accent() {
        return c;
    }
    windows_accent()
}

pub fn windows_accent() -> (f32, f32, f32) {
    use windows::UI::ViewManagement::{UIColorType, UISettings};
    UISettings::new()
        .and_then(|u| u.GetColorValue(UIColorType::AccentLight1))
        .map(|c| (c.R as f32 / 255.0, c.G as f32 / 255.0, c.B as f32 / 255.0))
        .unwrap_or((0.48, 0.65, 1.0))
}

/// Nome dell'eseguibile di un processo (es. "explorer.exe").
pub fn process_name(pid: u32) -> String {
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n).is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(h);
        if !ok {
            return String::new();
        }
        let path = String::from_utf16_lossy(&buf[..n as usize]);
        path.rsplit('\\').next().unwrap_or("").to_string()
    }
}

pub fn open_uri(uri: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(uri), None, None, SW_SHOWNORMAL);
    }
}

// ---- Ottimizzazioni per i giochi in finestra (Impostazioni › Schermo › Grafica) ----

const DX_KEY: PCWSTR = w!("Software\\Microsoft\\DirectX\\UserGpuPreferences");
const DX_GLOBAL: PCWSTR = w!("DirectXUserGlobalSettings");

/// Accesa: Windows può mostrare finestre sopra un gioco senza il piccolo scatto del cambio di modalità.
pub fn game_opt() -> bool {
    reg_get_str(HKEY_CURRENT_USER, DX_KEY, DX_GLOBAL).is_some_and(|s| s.split(';').any(|p| p.trim() == "SwapEffectUpgradeEnable=1"))
}

/// Cambia solo questa voce: le altre preferenze grafiche di Windows restano com'erano.
pub fn set_game_opt(on: bool) {
    let old = reg_get_str(HKEY_CURRENT_USER, DX_KEY, DX_GLOBAL).unwrap_or_default();
    let mut parts: Vec<String> = old.split(';').map(|p| p.trim().to_string()).filter(|p| !p.is_empty() && !p.starts_with("SwapEffectUpgradeEnable=")).collect();
    parts.push(format!("SwapEffectUpgradeEnable={};", if on { 1 } else { 0 }));
    reg_set_str(HKEY_CURRENT_USER, DX_KEY, DX_GLOBAL, &parts.join(";"));
}

/// Al primo avvio la si accende una volta sola; poi decide chi usa l'app (Impostazioni › Generale).
pub fn game_opt_first_run() {
    if setting("GameOptAuto").as_deref() != Some("1") {
        set_game_opt(true);
        set_setting("GameOptAuto", "1");
    }
}

// ---- Registro ----

fn reg_set_str(root: HKEY, path: PCWSTR, name: PCWSTR, val: &str) -> bool {
    unsafe {
        let mut k = HKEY::default();
        if RegCreateKeyExW(root, path, 0, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut k, None).is_err() {
            return false;
        }
        let w: Vec<u16> = val.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2);
        let ok = RegSetValueExW(k, name, 0, REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(k);
        ok
    }
}

fn reg_set_dword(root: HKEY, path: PCWSTR, name: PCWSTR, val: u32) {
    unsafe {
        let mut k = HKEY::default();
        if RegCreateKeyExW(root, path, 0, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut k, None).is_ok() {
            let _ = RegSetValueExW(k, name, 0, REG_DWORD, Some(&val.to_le_bytes()));
            let _ = RegCloseKey(k);
        }
    }
}

fn reg_get_str(root: HKEY, path: PCWSTR, name: PCWSTR) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        let r = RegGetValueW(root, path, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size));
        if r.is_err() {
            return None;
        }
        let n = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

fn reg_delete_value(root: HKEY, path: PCWSTR, name: PCWSTR) {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(root, path, 0, KEY_SET_VALUE, &mut k).is_ok() {
            let _ = RegDeleteValueW(k, name);
            let _ = RegCloseKey(k);
        }
    }
}

/// Con "invisibile nelle condivisioni" la finestra non compare in Discord, Teams, OBS e negli
/// screenshot: chi la usa la vede, chi guarda lo schermo condiviso no.
/// Per un attimo fuori dalla cattura: il vetro fotografa lo sfondo senza vedere sé stesso.
static GLASS_SNAP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn set_glass_snap(on: bool) {
    if GLASS_SNAP.swap(on, std::sync::atomic::Ordering::AcqRel) != on {
        capture_affinity_all();
    }
}

pub fn capture_affinity(h: HWND) {
    // col vetro e "invisibile" spento le finestre restano nelle dirette: escono dalla cattura
    // solo per l'attimo in cui il vetro fotografa lo sfondo
    let c = crate::cfg::get();
    let hide = c.capture_hide || GLASS_SNAP.load(std::sync::atomic::Ordering::Acquire);
    unsafe {
        let _ = SetWindowDisplayAffinity(h, if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE });
    }
}

/// Rimette la regola su tutte le finestre aperte di ClaylandUI (isola, barra, anteprime).
pub fn capture_affinity_all() {
    unsafe extern "system" fn each(h: HWND, _: LPARAM) -> BOOL {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, Some(&mut pid));
        if pid == std::process::id() {
            let mut cls = [0u16; 64];
            let n = GetClassNameW(h, &mut cls);
            let c = String::from_utf16_lossy(&cls[..n.max(0) as usize]);
            // il disegno sullo schermo resta visibile: serve proprio a mostrare
            if c.starts_with("ClaylandUI") && c != "ClaylandUIDraw" && c != "ClaylandUISettings" {
                capture_affinity(h);
            }
        }
        true.into()
    }
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(0));
    }
}

// ---- Impostazioni (HKCU\\Software\\ClaylandUI) ----

const SETTINGS_KEY: PCWSTR = w!("Software\\ClaylandUI");

pub fn setting(name: &str) -> Option<String> {
    let n = HSTRING::from(name);
    reg_get_str(HKEY_CURRENT_USER, SETTINGS_KEY, PCWSTR(n.as_ptr()))
}

pub fn set_setting(name: &str, val: &str) {
    let n = HSTRING::from(name);
    reg_set_str(HKEY_CURRENT_USER, SETTINGS_KEY, PCWSTR(n.as_ptr()), val);
}

/// Tutte le impostazioni il cui nome comincia con `prefix` (nome, valore).
pub fn settings_with_prefix(prefix: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, SETTINGS_KEY, 0, KEY_READ, &mut k).is_err() {
            return out;
        }
        let mut i = 0u32;
        loop {
            let mut name = [0u16; 256];
            let mut nlen = name.len() as u32;
            let mut ty = 0u32;
            let mut data = vec![0u8; 4096];
            let mut dlen = data.len() as u32;
            let r = RegEnumValueW(k, i, PWSTR(name.as_mut_ptr()), &mut nlen, None, Some(&mut ty), Some(data.as_mut_ptr()), Some(&mut dlen));
            let ty = REG_VALUE_TYPE(ty);
            if r.is_err() {
                break;
            }
            i += 1;
            let n = String::from_utf16_lossy(&name[..nlen as usize]);
            if ty == REG_SZ && n.starts_with(prefix) {
                let w: Vec<u16> = data[..dlen as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
                out.push((n, String::from_utf16_lossy(&w)));
            }
        }
        let _ = RegCloseKey(k);
    }
    out
}

/// Finestra di Windows per scegliere un file audio (soundboard).
pub fn sound_file_dialog(owner: HWND) -> Option<PathBuf> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let d: IFileDialog = CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?;
        let filt = [
            COMDLG_FILTERSPEC { pszName: w!("Audio"), pszSpec: w!("*.mp3;*.wav;*.m4a;*.aac;*.wma;*.flac;*.ogg") },
            COMDLG_FILTERSPEC { pszName: w!("*.*"), pszSpec: w!("*.*") },
        ];
        let _ = d.SetFileTypes(&filt);
        let _ = d.SetTitle(&HSTRING::from(crate::i18n::tr("Scegli un suono").as_ref()));
        d.Show(owner).ok()?;
        let item = d.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Finestra di Windows per scegliere un file .ditema (salvare o aprire).
pub fn theme_file_dialog(owner: HWND, save: bool, name: &str) -> Option<PathBuf> {
    use windows::Win32::System::Com::*;
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::*;
    unsafe {
        let d: IFileDialog = if save {
            CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        } else {
            CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?.cast().ok()?
        };
        let filt = [
            COMDLG_FILTERSPEC { pszName: w!("Tema di ClaylandUI"), pszSpec: w!("*.ditema") },
            COMDLG_FILTERSPEC { pszName: w!("Tutti i file"), pszSpec: w!("*.*") },
        ];
        let _ = d.SetFileTypes(&filt);
        let _ = d.SetDefaultExtension(w!("ditema"));
        let _ = d.SetTitle(if save { w!("Esporta tema") } else { w!("Importa tema") });
        if save {
            let clean: String = name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
            let _ = d.SetFileName(&HSTRING::from(if clean.trim().is_empty() { "Tema".to_string() } else { clean }));
        }
        d.Show(owner).ok()?;
        let item = d.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

pub fn delete_setting(name: &str) {
    let n = HSTRING::from(name);
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, SETTINGS_KEY, PCWSTR(n.as_ptr()));
    }
}

/// Testo negli appunti (per incollare nella casella di ricerca).
pub fn clipboard_text() -> Option<String> {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        OpenClipboard(None).ok()?;
        let mut out = None;
        if let Ok(h) = GetClipboardData(13) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 && n < 4096 {
                    n += 1;
                }
                out = Some(String::from_utf16_lossy(std::slice::from_raw_parts(p, n)));
                let _ = GlobalUnlock(g);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Mette un testo negli appunti.
pub fn set_clipboard_text(t: &str) {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    let w: Vec<u16> = t.encode_utf16().chain(Some(0)).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
                let _ = GlobalUnlock(g);
                let _ = SetClipboardData(13, HANDLE(g.0));
            }
        }
        let _ = CloseClipboard();
    }
}

// ---- Avvio con Windows ----
// Installazione per un utente: valore in HKCU\...\Run. Per tutti: in HKLM\...\Run, e ognuno può
// spegnerlo per sé come fa Impostazioni > App > Avvio (StartupApproved).

const APPROVED_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");

pub fn exe_path() -> PathBuf {
    std::env::current_exe().unwrap_or_default()
}

fn reg_get_bin(root: HKEY, path: PCWSTR, name: PCWSTR) -> Option<Vec<u8>> {
    unsafe {
        let mut buf = [0u8; 64];
        let mut size = buf.len() as u32;
        RegGetValueW(root, path, name, RRF_RT_REG_BINARY, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
        Some(buf[..size as usize].to_vec())
    }
}

fn reg_set_bin(root: HKEY, path: PCWSTR, name: PCWSTR, val: &[u8]) {
    unsafe {
        let mut k = HKEY::default();
        if RegCreateKeyExW(root, path, 0, None, REG_OPTION_NON_VOLATILE, KEY_SET_VALUE, None, &mut k, None).is_ok() {
            let _ = RegSetValueExW(k, name, 0, REG_BINARY, Some(val));
            let _ = RegCloseKey(k);
        }
    }
}

fn machine_autostart() -> bool {
    reg_get_str(HKEY_LOCAL_MACHINE, RUN_KEY, RUN_VALUE).is_some() || reg_get_str(HKEY_LOCAL_MACHINE, RUN_KEY, OLD_RUN_VALUE).is_some()
}

pub fn autostart_enabled() -> bool {
    if reg_get_str(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE).is_some() {
        return true;
    }
    // per tutti gli utenti: acceso, a meno che l'utente non l'abbia spento (primo byte dispari)
    machine_autostart() && reg_get_bin(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE).map(|b| b.first().map(|x| x % 2 == 0).unwrap_or(true)).unwrap_or(true)
}

pub fn set_autostart(on: bool) {
    if machine_autostart() {
        let mut v = vec![if on { 2u8 } else { 3u8 }];
        v.extend_from_slice(&[0u8; 11]);
        reg_set_bin(HKEY_CURRENT_USER, APPROVED_KEY, RUN_VALUE, &v);
        reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
        return;
    }
    if on {
        reg_set_str(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE, &format!("\"{}\"", exe_path().display()));
    } else {
        reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    }
}

// ---- Installazione ----

fn env_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(fallback))
}

/// Cartella d'installazione: per un utente in AppData\Local\Programs, per tutti in Programmi.
pub fn install_dir_for(all: bool) -> PathBuf {
    if all {
        std::env::var_os("ProgramW6432").map(PathBuf::from).unwrap_or_else(|| env_dir("ProgramFiles", "C:\\Program Files")).join("ClaylandUI")
    } else {
        env_dir("LOCALAPPDATA", ".").join("Programs").join("ClaylandUI")
    }
}

fn installed_exe_for(all: bool) -> PathBuf {
    install_dir_for(all).join("ClaylandUI.exe")
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

pub fn is_installed_copy() -> bool {
    let me = exe_path();
    same_path(&me, &installed_exe_for(false)) || same_path(&me, &installed_exe_for(true))
}

/// Some(true) = installata per tutti, Some(false) = per questo utente, None = non installata.
pub fn installed_mode() -> Option<bool> {
    if installed_exe_for(true).exists() {
        Some(true)
    } else if installed_exe_for(false).exists() {
        Some(false)
    } else {
        legacy_mode()
    }
}

// ---- Vecchio nome (Dynamic Island, fino alla 1.2) ----

const OLD_SETTINGS_KEY: PCWSTR = w!("Software\\DynamicIsland");
const OLD_UNINSTALL_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\DynamicIslandRS");
const OLD_RUN_VALUE: PCWSTR = w!("DynamicIsland");
const OLD_CLASS: PCWSTR = w!("DynamicIslandRS");
const OLD_SETTINGS_CLASS: PCWSTR = w!("DynamicIslandSettings");
const OLD_LINKS: [&str; 2] = ["Dynamic Island.lnk", "Impostazioni Dynamic Island.lnk"];

fn old_dir(all: bool) -> PathBuf {
    if all {
        std::env::var_os("ProgramW6432").map(PathBuf::from).unwrap_or_else(|| env_dir("ProgramFiles", "C:\\Program Files")).join("DynamicIsland")
    } else {
        env_dir("LOCALAPPDATA", ".").join("Programs").join("DynamicIsland")
    }
}

/// Com'era installata la vecchia versione (per aggiornarla allo stesso modo).
fn legacy_mode() -> Option<bool> {
    if old_dir(true).join("DynamicIsland.exe").exists() {
        Some(true)
    } else if old_dir(false).join("DynamicIsland.exe").exists() {
        Some(false)
    } else {
        None
    }
}

/// Porta le impostazioni dal vecchio nome al nuovo, una volta sola.
pub fn migrate_settings() {
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, SETTINGS_KEY, 0, KEY_READ, &mut k).is_ok() {
            let _ = RegCloseKey(k);
            return;
        }
        let mut old = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, OLD_SETTINGS_KEY, 0, KEY_READ, &mut old).is_err() {
            return;
        }
        let mut new = HKEY::default();
        if RegCreateKeyExW(HKEY_CURRENT_USER, SETTINGS_KEY, 0, None, REG_OPTION_NON_VOLATILE, KEY_ALL_ACCESS, None, &mut new, None).is_ok() {
            if RegCopyTreeW(old, None, new).is_ok() {
                let _ = RegCloseKey(old);
                old = HKEY::default();
                let _ = RegDeleteTreeW(HKEY_CURRENT_USER, OLD_SETTINGS_KEY);
            }
            let _ = RegCloseKey(new);
        }
        if !old.is_invalid() {
            let _ = RegCloseKey(old);
        }
    }
}

/// Toglie la vecchia "Dynamic Island": file, collegamenti, avvio automatico e voce in
/// "App installate". `all` richiede i permessi di amministratore.
fn remove_legacy(all: bool) {
    let root = if all { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    reg_delete_value(root, RUN_KEY, OLD_RUN_VALUE);
    reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, OLD_RUN_VALUE);
    unsafe {
        let _ = RegDeleteTreeW(root, OLD_UNINSTALL_KEY);
        if all {
            let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\DynamicIsland"));
        }
    }
    for l in OLD_LINKS {
        let _ = std::fs::remove_file(programs_dir(all).join(l));
    }
    let _ = std::fs::remove_file(desktop_dir(all).join(OLD_LINKS[0]));
    let dir = old_dir(all);
    if dir.exists() && std::fs::remove_dir_all(&dir).is_err() {
        // ancora in uso: ci riprova cmd fra qualche secondo
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd.exe")
            .raw_arg(format!("/c ping 127.0.0.1 -n 4 >nul & rmdir /s /q \"{}\"", dir.display()))
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn();
    }
}

/// La copia in esecuzione è quella installata per tutti gli utenti.
pub fn running_all_users() -> bool {
    same_path(&exe_path(), &installed_exe_for(true))
}

fn programs_dir(all: bool) -> PathBuf {
    if all {
        env_dir("ProgramData", "C:\\ProgramData").join("Microsoft\\Windows\\Start Menu\\Programs")
    } else {
        env_dir("APPDATA", ".").join("Microsoft\\Windows\\Start Menu\\Programs")
    }
}

fn desktop_dir(all: bool) -> PathBuf {
    unsafe {
        let id = if all { &FOLDERID_PublicDesktop } else { &FOLDERID_Desktop };
        if let Ok(p) = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    env_dir("USERPROFILE", ".").join("Desktop")
}

const LINK_MAIN: &str = "ClaylandUI.lnk";
const LINK_SETTINGS: &str = "Impostazioni ClaylandUI.lnk";

fn msg(text: &str, flags: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(APP_NAME), flags | MB_SETFOREGROUND) }
}

pub enum Choice {
    Run,
    Quit,
}

/// Chiude un'eventuale isola già aperta (serve per aggiornare il file in uso).
fn close_running() {
    unsafe {
        // anche la vecchia "Dynamic Island", se è aperta
        for class in [CLASS_NAME, OLD_CLASS] {
            let mut waited = 0;
            while let Ok(h) = FindWindowW(class, None) {
                if h.0.is_null() || waited > 40 {
                    break;
                }
                if waited == 0 {
                    let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
                waited += 1;
            }
        }
        // anche la finestra Impostazioni usa il file
        for class in [crate::settings::CLASS, OLD_SETTINGS_CLASS] {
            if let Ok(h) = FindWindowW(class, None) {
                if !h.0.is_null() {
                    let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
            }
        }
    }
    // una copia installata che non si è chiusa da sola (bloccata a metà, per esempio senza
    // più l'isola ma con la barra ancora aperta) terrebbe occupati i file: si chiude di forza
    kill_installed_copies();
}

/// Termina i processi che girano dalle cartelle d'installazione (tranne questo).
fn kill_installed_copies() {
    use windows::Win32::System::ProcessStatus::EnumProcesses;
    use windows::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE};
    let targets: Vec<String> = [true, false].iter().map(|&a| installed_exe_for(a).to_string_lossy().to_lowercase()).collect();
    let me = std::process::id();
    unsafe {
        let mut pids = vec![0u32; 4096];
        let mut got = 0u32;
        if EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut got).is_err() {
            return;
        }
        for &pid in &pids[..(got as usize / 4).min(pids.len())] {
            if pid == 0 || pid == me {
                continue;
            }
            let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) else { continue };
            let mut buf = [0u16; 512];
            let mut n = buf.len() as u32;
            if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n).is_ok() {
                let path = String::from_utf16_lossy(&buf[..n as usize]).to_lowercase();
                if targets.iter().any(|t| *t == path) {
                    let _ = TerminateProcess(h, 1);
                    let _ = WaitForSingleObject(h, 3000);
                }
            }
            let _ = CloseHandle(h);
        }
    }
}

fn create_shortcut(target: &Path, link: &Path, args: &str, desc: &str) -> Result<()> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        sl.SetPath(&HSTRING::from(target.as_os_str()))?;
        if !args.is_empty() {
            sl.SetArguments(&HSTRING::from(args))?;
        }
        if let Some(dir) = target.parent() {
            sl.SetWorkingDirectory(&HSTRING::from(dir.as_os_str()))?;
        }
        sl.SetDescription(&HSTRING::from(desc))?;
        let pf: IPersistFile = sl.cast()?;
        pf.Save(&HSTRING::from(link.as_os_str()), true)?;
    }
    Ok(())
}

/// Copia il programma e crea collegamenti, avvio automatico e voce in "App installate".
/// Per tutti gli utenti va eseguita come amministratore. Non avvia l'isola.
pub fn install_files(all: bool, autostart: bool, desktop: bool) -> std::result::Result<(), String> {
    let dir = install_dir_for(all);
    let dst = installed_exe_for(all);
    close_running();
    if !same_path(&exe_path(), &dst) {
        let mut ok = false;
        for _ in 0..10 {
            if std::fs::create_dir_all(&dir).is_ok() && std::fs::copy(exe_path(), &dst).is_ok() {
                ok = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        if !ok {
            return Err("Non riesco a copiare il programma. Chiudi ClaylandUI e riprova.".into());
        }
    }
    if all {
        // l'effetto voce in uso va aggiornato insieme al programma
        crate::voice::update_if_installed();
    }
    let progs = programs_dir(all);
    let _ = std::fs::create_dir_all(&progs);
    let _ = create_shortcut(&dst, &progs.join(LINK_MAIN), "", "L'isola in cima allo schermo");
    let _ = create_shortcut(&dst, &progs.join(LINK_SETTINGS), "--settings", "Personalizza isola e barra");
    let dl = desktop_dir(all).join(LINK_MAIN);
    if desktop {
        let _ = create_shortcut(&dst, &dl, "", "L'isola in cima allo schermo");
    } else {
        let _ = std::fs::remove_file(&dl);
    }
    let root = if all { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    let exe = format!("\"{}\"", dst.display());
    if autostart {
        reg_set_str(root, RUN_KEY, RUN_VALUE, &exe);
    } else {
        reg_delete_value(root, RUN_KEY, RUN_VALUE);
    }
    // la vecchia "Dynamic Island" lascia il posto a ClaylandUI
    remove_legacy(false);
    if all {
        remove_legacy(true);
    }
    let k = UNINSTALL_KEY;
    reg_set_str(root, k, w!("DisplayName"), APP_NAME);
    reg_set_str(root, k, w!("DisplayVersion"), env!("CARGO_PKG_VERSION"));
    reg_set_str(root, k, w!("Publisher"), APP_NAME);
    reg_set_str(root, k, w!("DisplayIcon"), &dst.display().to_string());
    reg_set_str(root, k, w!("InstallLocation"), &dir.display().to_string());
    reg_set_str(root, k, w!("UninstallString"), &format!("{exe} --uninstall"));
    reg_set_dword(root, k, w!("NoModify"), 1);
    reg_set_dword(root, k, w!("NoRepair"), 1);
    let size_kb = std::fs::metadata(&dst).map(|m| (m.len() / 1024) as u32).unwrap_or(0);
    reg_set_dword(root, k, w!("EstimatedSize"), size_kb);
    Ok(())
}

/// Toglie l'installazione per questo utente (quando si passa a "per tutti").
pub fn remove_user_install() {
    reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, UNINSTALL_KEY);
    }
    let progs = programs_dir(false);
    let _ = std::fs::remove_file(progs.join(LINK_MAIN));
    let _ = std::fs::remove_file(progs.join(LINK_SETTINGS));
    let _ = std::fs::remove_file(desktop_dir(false).join(LINK_MAIN));
    let _ = std::fs::remove_dir_all(install_dir_for(false));
}

/// Avvia la copia installata (come utente normale).
pub fn launch_installed(all: bool) {
    let _ = std::process::Command::new(installed_exe_for(all)).spawn();
}

/// Aggiornamento veloce senza finestra: mantiene il tipo d'installazione già presente.
/// Se è "per tutti gli utenti" chiede il permesso di amministratore e toglie eventuali copie
/// "solo per me" rimaste.
pub fn install() -> bool {
    if installed_mode() == Some(true) {
        let mut args = String::from("--install-all");
        if machine_autostart() {
            args += " --autostart";
        }
        if desktop_dir(true).join(LINK_MAIN).exists() || desktop_dir(true).join(OLD_LINKS[0]).exists() {
            args += " --desktop";
        }
        close_running();
        return match run_elevated(&args) {
            Ok(0) => {
                remove_user_install();
                remove_legacy(false);
                launch_installed(true);
                true
            }
            Ok(c) => {
                msg(&format!("Aggiornamento non riuscito (codice {c}).\nChiudi ClaylandUI e riprova."), MB_OK | MB_ICONERROR);
                false
            }
            Err(None) => {
                msg("Aggiornamento non riuscito: serve il permesso di amministratore.", MB_OK | MB_ICONERROR);
                false
            }
            Err(Some(e)) => {
                msg(&format!("Aggiornamento non riuscito: {e}"), MB_OK | MB_ICONERROR);
                false
            }
        };
    }
    match install_files(false, true, false) {
        Ok(()) => {
            launch_installed(false);
            true
        }
        Err(e) => {
            msg(&format!("Installazione non riuscita.\n{e}"), MB_OK | MB_ICONERROR);
            false
        }
    }
}

pub fn is_elevated() -> bool {
    use windows::Win32::Security::*;
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut tok).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut n = 0u32;
        let ok = GetTokenInformation(tok, TokenElevation, Some(&mut e as *mut _ as *mut _), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut n).is_ok();
        let _ = CloseHandle(tok);
        ok && e.TokenIsElevated != 0
    }
}

/// Riavvia questo programma come amministratore con `args` e aspetta che finisca.
/// Ok(codice d'uscita), Err(None) se l'utente ha rifiutato.
pub fn run_elevated(args: &str) -> std::result::Result<u32, Option<String>> {
    unsafe {
        let file = HSTRING::from(exe_path().as_os_str());
        let params = HSTRING::from(args);
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(file.as_ptr()),
            lpParameters: PCWSTR(params.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };
        if ShellExecuteExW(&mut info).is_err() {
            let e = GetLastError();
            return Err(if e == ERROR_CANCELLED { None } else { Some(format!("Errore {}", e.0)) });
        }
        if info.hProcess.is_invalid() {
            return Ok(0);
        }
        WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        Ok(code)
    }
}

pub fn uninstall() {
    let all = running_all_users();
    if all && !is_elevated() {
        // per tutti gli utenti servono i permessi di amministratore
        let _ = run_elevated("--uninstall");
        return;
    }
    if msg("Vuoi disinstallare ClaylandUI?", MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    close_running();
    // cambia-voce: rimette i microfoni com'erano
    if crate::voice::installed_any() || install_dir_for(true).join("clay_voice.dll").exists() {
        if is_elevated() {
            crate::voice::remove_all();
        } else {
            let _ = run_elevated("--voice-remove-all");
        }
    }
    // la barra di Windows torna visibile
    crate::dock::restore_taskbar();
    let root = if all { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER };
    reg_delete_value(root, RUN_KEY, RUN_VALUE);
    reg_delete_value(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE);
    unsafe {
        let _ = RegDeleteTreeW(root, UNINSTALL_KEY);
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, SETTINGS_KEY);
    }
    let progs = programs_dir(all);
    let _ = std::fs::remove_file(progs.join(LINK_MAIN));
    let _ = std::fs::remove_file(progs.join(LINK_SETTINGS));
    let _ = std::fs::remove_file(desktop_dir(all).join(LINK_MAIN));
    msg("ClaylandUI è stata disinstallata.", MB_OK | MB_ICONINFORMATION);
    let dir = install_dir_for(all);
    if dir.exists() {
        // l'eseguibile in uso non si può cancellare subito: lo fa cmd dopo qualche secondo
        use std::os::windows::process::CommandExt;
        let _ = std::process::Command::new("cmd.exe")
            .raw_arg(format!("/c ping 127.0.0.1 -n 3 >nul & rmdir /s /q \"{}\"", dir.display()))
            .creation_flags(CREATE_NO_WINDOW.0)
            .spawn();
    }
}

/// Una sola isola alla volta.
pub fn single_instance() -> Option<HANDLE> {
    unsafe {
        let h = CreateMutexW(None, true, w!("Local\\ClaylandUI.single")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(h)
    }
}
