//! Icone dell'area di notifica ("In background").
//!
//! Windows non offre un elenco delle icone della tray. Come Seelen UI, apriamo una finestra
//! nascosta di classe `Shell_TrayWnd`, tenuta sopra quella della barra delle applicazioni:
//! `Shell_NotifyIcon` manda i suoi messaggi alla prima che trova, cioè a noi. Ogni messaggio
//! viene inoltrato subito alla barra vera (che continua a funzionare come prima) e ne teniamo
//! una copia. All'avvio chiediamo ai programmi di ripresentare le loro icone ("TaskbarCreated").

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;

/// NOTIFYICONDATAW come lo spedisce la shell: maniglie a 32 bit anche sui sistemi a 64 bit.
#[repr(C)]
#[derive(Clone, Copy)]
struct Nid32 {
    cb_size: u32,
    hwnd: u32,
    uid: u32,
    flags: u32,
    callback: u32,
    hicon: u32,
    tip: [u16; 128],
    state: u32,
    state_mask: u32,
    info: [u16; 256],
    version: u32,
    info_title: [u16; 64],
    info_flags: u32,
    guid: GUID,
    balloon_icon: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct TrayData {
    signature: u32,
    message: u32,
    nid: Nid32,
}

const SIGNATURE: u32 = 0x3475_3423;
const NIF_MESSAGE: u32 = 0x01;
const NIF_ICON: u32 = 0x02;
const NIF_TIP: u32 = 0x04;
const NIF_STATE: u32 = 0x08;
const NIF_GUID: u32 = 0x20;
const NIS_HIDDEN: u32 = 0x01;
const WM_RAISE: u32 = WM_APP + 1;

pub struct Px {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

#[derive(Clone)]
pub struct Icon {
    pub key: u64,
    pub hwnd: isize,
    pub uid: u32,
    pub callback: u32,
    pub version: u32,
    pub tip: String,
    pub hidden: bool,
    pub px: Option<Arc<Px>>,
    pub rev: u64,
}

static ICONS: Mutex<Vec<Icon>> = Mutex::new(Vec::new());
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static REV: AtomicU64 = AtomicU64::new(1);

/// Icone visibili, nell'ordine in cui sono comparse.
pub fn snapshot() -> Vec<Icon> {
    ICONS.lock().map(|v| v.iter().filter(|i| !i.hidden).cloned().collect()).unwrap_or_default()
}

/// Tutte le icone ricevute, anche nascoste (per la diagnostica).
pub fn debug() -> String {
    ICONS
        .lock()
        .map(|v| {
            v.iter()
                .map(|i| format!("[{:?} hidden={} px={} cb={:#x} v={} hwnd={:#x}]", i.tip, i.hidden, i.px.as_ref().map(|p| format!("{}x{}", p.w, p.h)).unwrap_or("-".into()), i.callback, i.version, i.hwnd))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

pub fn start() {
    std::thread::Builder::new().name("tray".into()).spawn(run).ok();
}

/// La barra delle applicazioni può tornare sopra di noi (clic sulla barra, riavvio di Explorer).
pub fn raise() {
    let h = TRAY_HWND.load(Ordering::Relaxed);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(HWND(h as *mut _), WM_RAISE, WPARAM(0), LPARAM(0));
        }
    }
}

fn run() {
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).map(|h| h.into()).unwrap_or_default();
        let class = w!("Shell_TrayWnd");
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(proc_), hInstance: hinst, lpszClassName: class, ..Default::default() };
        if RegisterClassExW(&wc) == 0 {
            return;
        }
        let Ok(h) = CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_TOPMOST, class, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, hinst, None) else {
            return;
        };
        TRAY_HWND.store(h.0 as isize, Ordering::Relaxed);
        // anche i programmi con meno privilegi (es. in sandbox) devono poterci scrivere
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        sync(h);
        SetTimer(h, 1, 2000, None);
        let created = RegisterWindowMessageW(w!("TaskbarCreated"));
        if created != 0 {
            let _ = PostMessageW(HWND_BROADCAST, created, WPARAM(0), LPARAM(0));
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

unsafe fn pid_of(h: HWND) -> u32 {
    let mut pid = 0u32;
    GetWindowThreadProcessId(h, Some(&mut pid));
    pid
}

/// La prossima Shell_TrayWnd sotto la nostra (di un altro processo); altrimenti quella di Explorer.
unsafe fn next_tray(us: HWND) -> Option<HWND> {
    let me = GetCurrentProcessId();
    let mut after = us;
    while let Ok(n) = FindWindowExW(HWND::default(), after, w!("Shell_TrayWnd"), PCWSTR::null()) {
        if n.0.is_null() {
            break;
        }
        if pid_of(n) != me {
            return Some(n);
        }
        after = n;
    }
    let shell = pid_of(GetShellWindow());
    let mut after = HWND::default();
    while let Ok(n) = FindWindowExW(HWND::default(), after, w!("Shell_TrayWnd"), PCWSTR::null()) {
        if n.0.is_null() {
            break;
        }
        if n != us && pid_of(n) == shell {
            return Some(n);
        }
        after = n;
    }
    None
}

/// Resta in cima e copia il rettangolo della barra vera (chi lo legge da noi ottiene quello giusto).
unsafe fn sync(h: HWND) {
    let mut r = RECT::default();
    if let Some(t) = next_tray(h) {
        let _ = GetWindowRect(t, &mut r);
    }
    let _ = SetWindowPos(h, HWND_TOPMOST, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE);
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            // prima la barra vera, poi la nostra copia: il mittente aspetta solo il tempo necessario
            let r = match next_tray(h) {
                Some(t) => {
                    let mut res = 0usize;
                    let ok = SendMessageTimeoutW(t, WM_COPYDATA, wp, lp, SMTO_ABORTIFHUNG, 4000, Some(&mut res));
                    if ok.0 == 0 {
                        LRESULT(0)
                    } else {
                        LRESULT(res as isize)
                    }
                }
                None => LRESULT(0),
            };
            if lp.0 != 0 {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == 1 && !cds.lpData.is_null() && cds.cbData as usize >= 8 + 24 {
                    record(cds);
                }
            }
            return r;
        }
        WM_TIMER => {
            sync(h);
            prune();
            return LRESULT(0);
        }
        WM_RAISE => {
            sync(h);
            return LRESULT(0);
        }
        _ => {}
    }
    DefWindowProcW(h, msg, wp, lp)
}

fn key_of(hwnd: u32, uid: u32, guid: Option<GUID>) -> u64 {
    match guid {
        Some(g) => {
            let v = g.to_u128();
            (v as u64) ^ ((v >> 64) as u64) | (1 << 63)
        }
        None => ((hwnd as u64) << 32) | uid as u64,
    }
}

fn wide(s: &[u16]) -> String {
    let n = s.iter().position(|&c| c == 0).unwrap_or(s.len());
    String::from_utf16_lossy(&s[..n])
}

unsafe fn record(cds: &COPYDATASTRUCT) {
    let mut d: TrayData = std::mem::zeroed();
    let n = (cds.cbData as usize).min(std::mem::size_of::<TrayData>());
    std::ptr::copy_nonoverlapping(cds.lpData as *const u8, &mut d as *mut TrayData as *mut u8, n);
    if d.signature != SIGNATURE {
        return;
    }
    let nid = d.nid;
    let guid = (nid.flags & NIF_GUID != 0).then_some(nid.guid);
    let key = key_of(nid.hwnd, nid.uid, guid);
    let hwnd = nid.hwnd as i32 as isize;
    // l'icona si legge fuori dal blocco: può richiedere qualche istante
    let px = if matches!(d.message, 0 | 1) && nid.flags & NIF_ICON != 0 { icon_px(HICON(nid.hicon as i32 as isize as *mut c_void)) } else { None };
    let Ok(mut list) = ICONS.lock() else { return };
    let pos = list.iter().position(|i| i.key == key);
    // si avvisa l'isola solo se cambia qualcosa che si vede (le icone animate mandano lo stesso
    // disegno di continuo)
    let mut changed = true;
    match d.message {
        // NIM_ADD, NIM_MODIFY (anche per icone presenti prima del nostro avvio)
        0 | 1 => {
            let i = match pos {
                Some(i) => i,
                None => {
                    if d.message == 1 && nid.flags & NIF_ICON == 0 {
                        return;
                    }
                    list.push(Icon { key, hwnd, uid: nid.uid, callback: 0, version: 0, tip: String::new(), hidden: false, px: None, rev: 0 });
                    list.len() - 1
                }
            };
            let fresh = pos.is_none();
            let ic = &mut list[i];
            changed = fresh || ic.hwnd != hwnd;
            ic.hwnd = hwnd;
            ic.uid = nid.uid;
            if nid.flags & NIF_MESSAGE != 0 {
                ic.callback = nid.callback;
            }
            if nid.flags & NIF_ICON != 0 {
                let same = match (&px, &ic.px) {
                    (Some(a), Some(b)) => a.w == b.w && a.h == b.h && a.px == b.px,
                    (None, _) => true,
                    _ => false,
                };
                if !same {
                    ic.px = px;
                    ic.rev = REV.fetch_add(1, Ordering::Relaxed);
                    changed = true;
                }
            }
            if nid.flags & NIF_TIP != 0 {
                let t = wide(&nid.tip);
                if t != ic.tip {
                    ic.tip = t;
                    changed = true;
                }
            }
            if nid.flags & NIF_STATE != 0 && nid.state_mask & NIS_HIDDEN != 0 {
                let h = nid.state & NIS_HIDDEN != 0;
                if h != ic.hidden {
                    ic.hidden = h;
                    changed = true;
                }
            }
        }
        // NIM_DELETE
        2 => {
            if let Some(i) = pos {
                list.remove(i);
            } else {
                return;
            }
        }
        // NIM_SETVERSION
        4 => {
            if let Some(i) = pos {
                list[i].version = nid.version;
            } else {
                return;
            }
        }
        _ => return,
    }
    drop(list);
    if changed {
        crate::post(crate::Ev::Tray);
    }
}

/// Toglie le icone dei programmi chiusi senza avvisare.
fn prune() {
    let changed = match ICONS.lock() {
        Ok(mut list) => {
            let before = list.len();
            list.retain(|i| unsafe { IsWindow(HWND(i.hwnd as *mut c_void)).as_bool() });
            list.len() != before
        }
        Err(_) => false,
    };
    if changed {
        crate::post(crate::Ev::Tray);
    }
}

/// Copia i pixel di un'icona (di un altro programma) in BGRA premoltiplicato.
unsafe fn icon_px(h: HICON) -> Option<Arc<Px>> {
    if h.0.is_null() {
        return None;
    }
    let mut ii = ICONINFO::default();
    GetIconInfo(h, &mut ii).ok()?;
    let out = (|| {
        if ii.hbmColor.0.is_null() {
            return None;
        }
        let mut bm = BITMAP::default();
        if GetObjectW(ii.hbmColor, std::mem::size_of::<BITMAP>() as i32, Some(&mut bm as *mut BITMAP as *mut c_void)) == 0 {
            return None;
        }
        let (w, hh) = (bm.bmWidth, bm.bmHeight);
        if w <= 0 || hh <= 0 || w > 256 || hh > 256 {
            return None;
        }
        let info = || BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -hh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(None);
        let mut px = vec![0u8; (w * hh * 4) as usize];
        let mut bi = info();
        let ok = GetDIBits(dc, ii.hbmColor, 0, hh as u32, Some(px.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS) != 0;
        if ok && !px.chunks_exact(4).any(|p| p[3] != 0) {
            // icona senza canale alfa: la trasparenza è nella maschera (bianco = trasparente)
            let mut mask = vec![0u8; px.len()];
            let mut bi = info();
            if !ii.hbmMask.0.is_null() && GetDIBits(dc, ii.hbmMask, 0, hh as u32, Some(mask.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS) != 0 {
                for (p, m) in px.chunks_exact_mut(4).zip(mask.chunks_exact(4)) {
                    p[3] = if m[0] == 0 { 255 } else { 0 };
                }
            } else {
                for p in px.chunks_exact_mut(4) {
                    p[3] = 255;
                }
            }
        }
        let _ = DeleteDC(dc);
        if !ok {
            return None;
        }
        for p in px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            p[0] = (p[0] as u32 * a / 255) as u8;
            p[1] = (p[1] as u32 * a / 255) as u8;
            p[2] = (p[2] as u32 * a / 255) as u8;
        }
        Some(Arc::new(Px { w: w as u32, h: hh as u32, px }))
    })();
    if !ii.hbmColor.0.is_null() {
        let _ = DeleteObject(ii.hbmColor);
    }
    if !ii.hbmMask.0.is_null() {
        let _ = DeleteObject(ii.hbmMask);
    }
    out
}
