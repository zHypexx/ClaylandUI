//! Clip: tiene sempre pronti gli ultimi secondi dello schermo (con l'audio) e li salva in un
//! video quando premi il tasto, come il "replay" delle schede video.
//!
//! Per pesare il meno possibile:
//! - lo schermo si cattura con Windows.Graphics.Capture (lo copia la GPU, niente CPU);
//! - la GPU stessa rimpicciolisce e converte l'immagine (processore video D3D11) e la comprime
//!   in H.264 con il suo encoder (NVENC, Quick Sync, AMF);
//! - l'audio (PC e/o microfono) si comprime in AAC, pochi kB al secondo;
//! - il video compresso va in piccoli file temporanei su disco (non in RAM) e i pezzi più vecchi
//!   della durata scelta si cancellano da soli;
//! - quando salvi, i pezzi già compressi si copiano in un MP4 senza ricomprimere nulla.
//!
//! Spente (la scelta di partenza) non costano niente: nessun thread, nessuna cattura.
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::*;
use windows::Foundation::TimeSpan;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::WinRT::Direct3D11::*;
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys;

/// Durate che si possono scegliere (secondi).
pub const SECS: [u32; 5] = [15, 30, 60, 120, 300];
/// Qualità video: Mbps a 1080p 60 fps (si scala con risoluzione e fotogrammi).
const QUALITY: [f32; 4] = [4.0, 8.0, 14.0, 25.0];
/// Qualità audio (kbps): quelle che l'encoder AAC di Windows accetta.
pub const AUDIO_KBPS: [u32; 4] = [96, 128, 160, 192];
/// id del tasto rapido sull'isola
pub const HOTKEY_ID: i32 = 0x5200;
const RATE: u32 = 48_000;
const HNS: i64 = 10_000_000;
/// ogni quanto si svuotano le casse e il microfono: poche letture grandi pesano molto meno di
/// tante piccole (il video ha il suo ritmo, l'audio si allinea coi tempi dei pacchetti)
const AUDIO_TICK: Duration = Duration::from_millis(100);
/// memoria di Windows per l'audio non ancora letto (100 ns): basta anche se il PC è sotto sforzo
const AUDIO_BUF: i64 = 10_000_000;
/// l'audio si produce con questo ritardo (ms), il tempo che arrivino i pacchetti
const AUDIO_LAG_MS: i64 = 200;
/// texture NV12 che girano tra convertitore ed encoder
const POOL: usize = 6;

type R<T> = std::result::Result<T, String>;

trait Ctx<T> {
    fn ctx(self, msg: &str) -> R<T>;
}

impl<T> Ctx<T> for windows::core::Result<T> {
    fn ctx(self, msg: &str) -> R<T> {
        self.map_err(|e| format!("{msg} (0x{:08X})", e.code().0 as u32))
    }
}

// ---------- impostazioni ----------

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Opts {
    pub on: bool,
    pub secs: u32,
    /// 0 come lo schermo, 1 1080p, 2 720p
    pub res: u8,
    pub fps: u32,
    /// 0 bassa, 1 media, 2 alta, 3 massima
    pub q: u8,
    /// audio del PC
    pub sys: bool,
    /// microfono
    pub mic: bool,
    /// indice di AUDIO_KBPS
    pub aq: u8,
    /// tasto per salvare
    pub mods: u32,
    pub vk: u32,
}

/// Prova (--cliptest): impostazioni e cartella finte, niente avvisi all'isola.
static TEST: Mutex<Option<(Opts, PathBuf)>> = Mutex::new(None);

fn test_mode() -> Option<(Opts, PathBuf)> {
    TEST.lock().ok()?.clone()
}

pub fn opts() -> Opts {
    if let Some((o, _)) = test_mode() {
        return o;
    }
    let n = |k: &str, d: u32| sys::setting(k).and_then(|s| s.parse::<u32>().ok()).unwrap_or(d);
    let b = |k: &str, d: bool| match sys::setting(k).as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => d,
    };
    let (mods, vk) = sys::setting("ClipKey")
        .and_then(|s| {
            let mut p = s.split(',');
            Some((p.next()?.parse().ok()?, p.next()?.parse().ok()?))
        })
        .unwrap_or((MOD_ALT.0, 0x79));
    let secs = n("ClipSecs", 30);
    // solo per le prove di fluidità: clip accese come quelle dell'utente, senza microfono
    let forced = crate::testing_run() && std::env::var("DI_CLIP").is_ok();
    Opts {
        on: forced || b("ClipOn", false),
        secs: if SECS.contains(&secs) { secs } else { 30 },
        res: n("ClipRes", 0).min(2) as u8,
        fps: if n("ClipFps", 60) == 30 { 30 } else { 60 },
        q: n("ClipQ", 2).min(3) as u8,
        sys: b("ClipSys", true),
        mic: !forced && b("ClipMic", false),
        aq: n("ClipAq", 2).min(3) as u8,
        mods,
        vk,
    }
}

pub fn save_opts(o: &Opts) {
    let bs = |v: bool| if v { "1" } else { "0" };
    sys::set_setting("ClipOn", bs(o.on));
    sys::set_setting("ClipSecs", &o.secs.to_string());
    sys::set_setting("ClipRes", &o.res.to_string());
    sys::set_setting("ClipFps", &o.fps.to_string());
    sys::set_setting("ClipQ", &o.q.to_string());
    sys::set_setting("ClipSys", bs(o.sys));
    sys::set_setting("ClipMic", bs(o.mic));
    sys::set_setting("ClipAq", &o.aq.to_string());
    sys::set_setting("ClipKey", &format!("{},{}", o.mods, o.vk));
}

/// Dimensioni dello schermo principale in pixel veri.
pub fn screen_size() -> (u32, u32) {
    unsafe {
        let mut dm = DEVMODEW { dmSize: std::mem::size_of::<DEVMODEW>() as u16, ..Default::default() };
        if EnumDisplaySettingsW(None, ENUM_CURRENT_SETTINGS, &mut dm).as_bool() && dm.dmPelsWidth > 0 {
            (dm.dmPelsWidth, dm.dmPelsHeight)
        } else {
            (1920, 1080)
        }
    }
}

/// Dimensioni del video, con le proporzioni dello schermo (pari, come vuole l'H.264).
pub fn out_size(o: &Opts, sw: u32, sh: u32) -> (u32, u32) {
    let target = match o.res {
        1 => 1080,
        2 => 720,
        _ => sh,
    };
    let (w, h) = if target >= sh { (sw, sh) } else { ((sw as u64 * target as u64 / sh.max(1) as u64) as u32, target) };
    (w.max(2) & !1, h.max(2) & !1)
}

pub fn video_bitrate(o: &Opts, w: u32, h: u32) -> u32 {
    let load = (w as f32 * h as f32 * o.fps as f32) / (1920.0 * 1080.0 * 60.0);
    ((QUALITY[o.q as usize] * load.powf(0.75)).max(1.5) * 1e6) as u32
}

/// Quanto pesa più o meno una clip (MB).
pub fn clip_mb(o: &Opts) -> f32 {
    let (sw, sh) = screen_size();
    let (w, h) = out_size(o, sw, sh);
    let audio = if o.sys || o.mic { AUDIO_KBPS[o.aq as usize] as f32 * 1000.0 } else { 0.0 };
    (video_bitrate(o, w, h) as f32 + audio) * o.secs as f32 / 8.0 / 1e6
}

/// Cartella delle clip: Video\ClaylandUI.
pub fn folder() -> PathBuf {
    if let Some((_, d)) = test_mode() {
        return d;
    }
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Videos, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s).join("ClaylandUI");
            }
        }
    }
    PathBuf::from(std::env::var("USERPROFILE").unwrap_or_else(|_| ".".into())).join("Videos").join("ClaylandUI")
}

pub fn open_folder() {
    let f = folder();
    let _ = std::fs::create_dir_all(&f);
    sys::open_uri(&f.to_string_lossy());
}

// ---------- messaggi verso l'isola ----------

/// wparam: 0 errore (testo in take_note), 1 clip salvata.
pub fn msg() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ClaylandUI.Clip")) })
}

static NOTE: Mutex<Option<String>> = Mutex::new(None);

/// Testo da mostrare sull'isola dopo un messaggio.
pub fn take_note() -> Option<String> {
    NOTE.lock().ok()?.take()
}

fn post(ok: bool, text: String) {
    if let Ok(mut g) = NOTE.lock() {
        *g = Some(text);
    }
    if test_mode().is_some() {
        return;
    }
    unsafe {
        if let Ok(h) = FindWindowW(sys::CLASS_NAME, None) {
            if !h.0.is_null() {
                let _ = PostMessageW(h, msg(), WPARAM(ok as usize), LPARAM(0));
            }
        }
    }
}

/// Registra (o toglie) il tasto per salvare. false se un'altra app lo usa già.
pub fn register_hotkey(hwnd: HWND) -> bool {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
        let o = opts();
        if !o.on || o.vk == 0 {
            return true;
        }
        RegisterHotKey(hwnd, HOTKEY_ID, HOT_KEY_MODIFIERS(o.mods) | MOD_NOREPEAT, o.vk).is_ok()
    }
}

// ---------- motore ----------

/// 0 spente, 1 in avvio, 2 pronte, 3 errore
static STATE: AtomicU8 = AtomicU8::new(0);
static GEN: AtomicU32 = AtomicU32::new(0);
/// risposta di Windows alla richiesta "senza bordo giallo" (per la prova)
static BORDER: Mutex<String> = Mutex::new(String::new());
/// quante volte si è svuotato l'archivio (per la prova)
static RESETS: AtomicU32 = AtomicU32::new(0);

struct Engine {
    key: (u8, u32, u8, bool, bool, u8),
    sh: Arc<Shared>,
}

static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);

pub fn state() -> u8 {
    STATE.load(Ordering::Relaxed)
}

/// Prova da riga di comando. Variabili: DI_CLIP="ris,fps,qualità,pc,mic,qaudio,secondi",
/// DI_CLIP_WAIT = millisecondi di registrazione. Restituisce un resoconto.
pub fn self_test(dir: PathBuf) -> String {
    let v: Vec<u32> = std::env::var("DI_CLIP").unwrap_or_default().split(',').filter_map(|x| x.trim().parse().ok()).collect();
    let g = |i: usize, d: u32| v.get(i).copied().unwrap_or(d);
    let o = Opts { on: true, res: g(0, 0) as u8, fps: g(1, 60), q: g(2, 2) as u8, sys: g(3, 1) == 1, mic: g(4, 0) == 1, aq: g(5, 2) as u8, secs: g(6, 15), mods: 0, vk: 0 };
    let wait: u64 = std::env::var("DI_CLIP_WAIT").ok().and_then(|s| s.parse().ok()).unwrap_or(8000);
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut t) = TEST.lock() {
        *t = Some((o, dir));
    }
    let t0 = Instant::now();
    apply();
    let mut ready = None;
    while t0.elapsed() < Duration::from_millis(wait) {
        if ready.is_none() && state() == 2 {
            ready = Some(t0.elapsed().as_millis());
        }
        if state() == 3 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let sh = ENGINE.lock().ok().and_then(|g| g.as_ref().map(|e| e.sh.clone()));
    let (n_v, n_a, keys) = sh.as_ref().and_then(|s| s.store.lock().ok().map(|st| (st.entries.iter().filter(|e| !e.audio).count(), st.entries.iter().filter(|e| e.audio).count(), st.entries.iter().filter(|e| e.key && !e.audio).count()))).unwrap_or((0, 0, 0));
    let t1 = Instant::now();
    let saved = match &sh {
        Some(s) => save_now(s),
        None => Err("motore non partito".into()),
    };
    let save_ms = t1.elapsed().as_millis();
    let note = take_note().unwrap_or_default();
    if let Some(s) = sh {
        s.stop.store(true, Ordering::Relaxed);
    }
    std::thread::sleep(Duration::from_millis(300));
    format!("ready_ms={ready:?} state={} video={n_v} audio={n_a} keys={keys} save={saved:?} save_ms={save_ms} resets={} border={} note={note}\n", state(), RESETS.load(Ordering::Relaxed), BORDER.lock().map(|b| b.clone()).unwrap_or_default())
}

/// Accende, spegne o riavvia secondo le impostazioni (all'avvio e quando cambiano).
pub fn apply() {
    let o = opts();
    let Ok(mut g) = ENGINE.lock() else { return };
    let key = (o.res, o.fps, o.q, o.sys, o.mic, o.aq);
    if !o.on {
        if let Some(e) = g.take() {
            e.sh.stop.store(true, Ordering::Relaxed);
        }
        STATE.store(0, Ordering::Relaxed);
        return;
    }
    if let Some(e) = g.as_ref() {
        if e.key == key && !e.sh.stop.load(Ordering::Relaxed) {
            // cambia solo la durata: niente da riavviare
            e.sh.keep.store(o.secs, Ordering::Relaxed);
            return;
        }
        e.sh.stop.store(true, Ordering::Relaxed);
    }
    let gen = GEN.fetch_add(1, Ordering::Relaxed) + 1;
    let root = std::env::temp_dir().join("ClaylandUI-clip");
    let dir = root.join(std::process::id().to_string()).join(gen.to_string());
    // avanzi di sessioni vecchie (anche di un'isola chiusa male): solo delle copie non più
    // aperte, così una prova non cancella le clip dell'isola che sta girando
    if gen == 1 {
        if let Ok(rd) = std::fs::read_dir(&root) {
            for e in rd.flatten() {
                let alive = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).is_some_and(|pid| pid != std::process::id() && process_alive(pid));
                if !alive {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
    }
    let _ = std::fs::create_dir_all(&dir);
    let sh = Arc::new(Shared {
        stop: AtomicBool::new(false),
        keep: AtomicU32::new(o.secs),
        store: Mutex::new(Store::new(dir)),
        base: now_hns(),
        audio_on: o.sys || o.mic,
    });
    STATE.store(1, Ordering::Relaxed);
    let v = sh.clone();
    std::thread::Builder::new().name("clip-video".into()).spawn(move || video_thread(v, o)).ok();
    if o.sys || o.mic {
        let a = sh.clone();
        std::thread::Builder::new().name("clip-audio".into()).spawn(move || audio_thread(a, o)).ok();
    }
    *g = Some(Engine { key, sh });
}

/// Salva gli ultimi secondi (dal tasto o dall'isola). Il risultato arriva con msg().
pub fn save() {
    let sh = ENGINE.lock().ok().and_then(|g| g.as_ref().map(|e| e.sh.clone()));
    let Some(sh) = sh else {
        post(false, "Le clip sono spente: accendile dalle impostazioni".into());
        return;
    };
    std::thread::Builder::new()
        .name("clip-save".into())
        .spawn(move || match save_now(&sh) {
            Ok(secs) => post(true, format!("Clip salvata · {}", dur_label(secs))),
            Err(e) => post(false, e),
        })
        .ok();
}

pub fn dur_label(secs: u32) -> String {
    if secs >= 60 && secs % 60 == 0 {
        format!("{} min", secs / 60)
    } else if secs >= 60 {
        format!("{} min {} s", secs / 60, secs % 60)
    } else {
        format!("{secs} s")
    }
}

/// Tempo in unità da 100 ns (lo stesso orologio dei pacchetti audio di WASAPI).
fn now_hns() -> i64 {
    static F: OnceLock<i64> = OnceLock::new();
    let f = *F.get_or_init(|| {
        let mut f = 0i64;
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1)
    });
    let mut c = 0i64;
    unsafe {
        let _ = QueryPerformanceCounter(&mut c);
    }
    (c as i128 * HNS as i128 / f as i128) as i64
}

struct Shared {
    stop: AtomicBool,
    /// secondi da tenere
    keep: AtomicU32,
    store: Mutex<Store>,
    /// inizio dell'orologio comune (100 ns)
    base: i64,
    audio_on: bool,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
    fn keep_hns(&self) -> i64 {
        // un po' di margine per partire da un fotogramma chiave
        (self.keep.load(Ordering::Relaxed) as i64 + 3) * HNS
    }
}

// ---------- archivio su disco ----------

#[derive(Clone, Copy)]
struct Entry {
    /// tempo dall'inizio (100 ns)
    t: i64,
    chunk: u32,
    off: u64,
    len: u32,
    key: bool,
    audio: bool,
}

struct Store {
    dir: PathBuf,
    entries: VecDeque<Entry>,
    file: Option<BufWriter<File>>,
    chunk: u32,
    off: u64,
    chunk_t: i64,
    /// primo pezzo ancora su disco
    first: u32,
    sps: Vec<u8>,
    pps: Vec<u8>,
    w: u32,
    h: u32,
    fps: u32,
    abr: u32,
    /// salvataggi in corso: intanto non si cancella nessun pezzo
    saving: u32,
}

impl Store {
    fn new(dir: PathBuf) -> Store {
        Store { dir, entries: VecDeque::new(), file: None, chunk: 0, off: 0, chunk_t: 0, first: 1, sps: Vec::new(), pps: Vec::new(), w: 0, h: 0, fps: 60, abr: 0, saving: 0 }
    }

    fn path(&self, c: u32) -> PathBuf {
        self.dir.join(format!("c{c}.bin"))
    }

    /// Butta via tutto (cambiano dimensioni o parametri del video).
    fn reset(&mut self) {
        RESETS.fetch_add(1, Ordering::Relaxed);
        self.entries.clear();
        if let Some(mut f) = self.file.take() {
            let _ = f.flush();
        }
        if self.saving == 0 {
            for c in self.first..=self.chunk {
                let _ = std::fs::remove_file(self.path(c));
            }
            self.first = self.chunk + 1;
        }
    }

    fn push(&mut self, t: i64, data: &[u8], key: bool, audio: bool, keep: i64) {
        if data.is_empty() {
            return;
        }
        // un pezzo nuovo ogni 10 secondi circa
        if self.file.is_none() || t - self.chunk_t > 10 * HNS {
            if let Some(mut f) = self.file.take() {
                let _ = f.flush();
            }
            self.chunk += 1;
            // file temporaneo: Windows lo tiene in memoria finché può (vive solo ~40 s), invece di
            // scriverlo sempre sull'SSD
            let mut oo = std::fs::OpenOptions::new();
            oo.write(true).create(true).truncate(true);
            std::os::windows::fs::OpenOptionsExt::attributes(&mut oo, 0x100); // FILE_ATTRIBUTE_TEMPORARY
            match oo.open(self.path(self.chunk)) {
                Ok(f) => self.file = Some(BufWriter::with_capacity(256 * 1024, f)),
                Err(_) => return,
            }
            self.off = 0;
            self.chunk_t = t;
        }
        let Some(f) = self.file.as_mut() else { return };
        if f.write_all(data).is_err() {
            // disco pieno o simili: si riprova col pezzo dopo
            self.file = None;
            return;
        }
        self.entries.push_back(Entry { t, chunk: self.chunk, off: self.off, len: data.len() as u32, key, audio });
        self.off += data.len() as u64;
        // via quello che è più vecchio della durata scelta
        while let Some(e) = self.entries.front() {
            if e.t < t - keep {
                self.entries.pop_front();
            } else {
                break;
            }
        }
        if self.saving == 0 {
            let keep_from = self.entries.front().map(|e| e.chunk).unwrap_or(self.chunk);
            while self.first < keep_from {
                let _ = std::fs::remove_file(self.path(self.first));
                self.first += 1;
            }
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        self.file = None;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

// ---------- video ----------

fn video_thread(sh: Arc<Shared>, o: Opts) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    }
    let mut fails = 0;
    while !sh.stopped() {
        let t = Instant::now();
        match unsafe { video_run(&sh, &o) } {
            Ok(()) => break,
            Err(e) => {
                if t.elapsed() > Duration::from_secs(60) {
                    fails = 0;
                }
                fails += 1;
                if fails >= 4 || sh.stopped() {
                    if !sh.stopped() {
                        STATE.store(3, Ordering::Relaxed);
                        post(false, format!("Clip: {e}"));
                    }
                    break;
                }
                // la scheda video si è riavviata, è cambiato lo schermo…: si riprova
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    if sh.stopped() {
        return;
    }
    if STATE.load(Ordering::Relaxed) != 3 {
        STATE.store(0, Ordering::Relaxed);
    }
}

/// Converte e rimpicciolisce sulla GPU: BGRA dello schermo → NV12 per l'encoder.
struct Conv {
    vctx: ID3D11VideoContext,
    vp: ID3D11VideoProcessor,
    src: ID3D11Texture2D,
    iv: ID3D11VideoProcessorInputView,
    ovs: Vec<ID3D11VideoProcessorOutputView>,
    sw: u32,
    sh: u32,
}

impl Conv {
    unsafe fn new(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, sw: u32, sh: u32, ow: u32, oh: u32, fps: u32, outs: &[ID3D11Texture2D]) -> R<Conv> {
        let vdev: ID3D11VideoDevice = dev.cast().ctx("La scheda video non converte il video")?;
        let vctx: ID3D11VideoContext = ctx.cast().ctx("La scheda video non converte il video")?;
        let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: sw,
            InputHeight: sh,
            OutputFrameRate: rate,
            OutputWidth: ow,
            OutputHeight: oh,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        let en = vdev.CreateVideoProcessorEnumerator(&desc).ctx("La scheda video non converte il video")?;
        let vp = vdev.CreateVideoProcessor(&en, 0).ctx("La scheda video non converte il video")?;
        let td = D3D11_TEXTURE2D_DESC {
            Width: sw,
            Height: sh,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut src = None;
        dev.CreateTexture2D(&td, None, Some(&mut src)).ctx("Memoria della scheda video finita")?;
        let src = src.ok_or("Memoria della scheda video finita")?;
        let ivd = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: 0 } },
        };
        let mut iv = None;
        vdev.CreateVideoProcessorInputView(&src, &en, &ivd, Some(&mut iv)).ctx("La scheda video non converte il video")?;
        let iv = iv.ok_or("La scheda video non converte il video")?;
        let ovd = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 } },
        };
        let mut ovs = Vec::new();
        for t in outs {
            let mut ov = None;
            vdev.CreateVideoProcessorOutputView(t, &en, &ovd, Some(&mut ov)).ctx("La scheda video non converte il video")?;
            ovs.push(ov.ok_or("La scheda video non converte il video")?);
        }
        // colori: RGB pieno in ingresso, BT.709 16-235 in uscita (come i video normali)
        vctx.VideoProcessorSetStreamColorSpace(&vp, 0, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0 });
        vctx.VideoProcessorSetOutputColorSpace(&vp, &D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 0x4 | 0x10 });
        vctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
        vctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        // proporzioni giuste anche se lo schermo cambia risoluzione: bande nere
        let k = (ow as f32 / sw as f32).min(oh as f32 / sh as f32);
        let (dw, dh) = ((sw as f32 * k) as i32, (sh as f32 * k) as i32);
        let dx = (ow as i32 - dw) / 2;
        let dy = (oh as i32 - dh) / 2;
        let src_r = RECT { left: 0, top: 0, right: sw as i32, bottom: sh as i32 };
        let dst_r = RECT { left: dx, top: dy, right: dx + dw, bottom: dy + dh };
        vctx.VideoProcessorSetStreamSourceRect(&vp, 0, true, Some(&src_r));
        vctx.VideoProcessorSetStreamDestRect(&vp, 0, true, Some(&dst_r));
        let black = D3D11_VIDEO_COLOR { Anonymous: D3D11_VIDEO_COLOR_0 { RGBA: D3D11_VIDEO_COLOR_RGBA { R: 0.0, G: 0.0, B: 0.0, A: 1.0 } } };
        vctx.VideoProcessorSetOutputBackgroundColor(&vp, false, &black);
        Ok(Conv { vctx, vp, src, iv, ovs, sw, sh })
    }

    unsafe fn run(&self, i: usize) -> R<()> {
        let mut st = D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(Some(self.iv.clone())), ..std::mem::zeroed() };
        let r = self.vctx.VideoProcessorBlt(&self.vp, &self.ovs[i], 0, std::slice::from_ref(&st));
        ManuallyDrop::drop(&mut st.pInputSurface);
        r.ctx("La scheda video non converte il video")
    }
}

/// Encoder H.264 della scheda video (asincrono: chiede lui i fotogrammi).
struct Enc {
    t: IMFTransform,
    gen: IMFMediaEventGenerator,
    need: u32,
    provides: bool,
    out_size: u32,
    fps: u32,
    api: Option<ICodecAPI>,
    /// tempo dell'ultimo fotogramma chiave uscito (o chiesto)
    last_key: i64,
}

impl Enc {
    unsafe fn new(dev: &ID3D11Device, luid: LUID, w: u32, h: u32, fps: u32, bitrate: u32) -> R<Enc> {
        let out_info = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: MFVideoFormat_H264 };
        let flags = MFT_ENUM_FLAG(MFT_ENUM_FLAG_HARDWARE.0 | MFT_ENUM_FLAG_SORTANDFILTER.0);
        let mut acts: *mut Option<IMFActivate> = std::ptr::null_mut();
        let mut n = 0u32;
        // l'encoder della stessa scheda che cattura
        let mut attrs: Option<IMFAttributes> = None;
        let _ = MFCreateAttributes(&mut attrs, 1);
        let mut ok = false;
        if let Some(a) = &attrs {
            let bytes = std::slice::from_raw_parts(&luid as *const LUID as *const u8, std::mem::size_of::<LUID>());
            if a.SetBlob(&MFT_ENUM_ADAPTER_LUID, bytes).is_ok() {
                ok = MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&out_info), a, &mut acts, &mut n).is_ok() && n > 0;
            }
        }
        if !ok {
            if !acts.is_null() {
                CoTaskMemFree(Some(acts as *const _));
                acts = std::ptr::null_mut();
            }
            n = 0;
            let _ = MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&out_info), &mut acts, &mut n);
        }
        let mut t: Option<IMFTransform> = None;
        if !acts.is_null() {
            for a in std::slice::from_raw_parts_mut(acts, n as usize) {
                if let Some(a) = a.take() {
                    if t.is_none() {
                        t = a.ActivateObject::<IMFTransform>().ok();
                    }
                }
            }
            CoTaskMemFree(Some(acts as *const _));
        }
        let t = t.ok_or("La scheda video non ha un encoder H.264")?;
        let ta = t.GetAttributes().ctx("Encoder video non utilizzabile")?;
        ta.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1).ctx("Encoder video non utilizzabile")?;
        let _ = ta.SetUINT32(&MF_LOW_LATENCY, 1);
        let mut token = 0u32;
        let mut mgr: Option<IMFDXGIDeviceManager> = None;
        MFCreateDXGIDeviceManager(&mut token, &mut mgr).ctx("Encoder video non utilizzabile")?;
        let mgr = mgr.ok_or("Encoder video non utilizzabile")?;
        mgr.ResetDevice(dev, token).ctx("Encoder video non utilizzabile")?;
        t.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize).ctx("Encoder video non utilizzabile")?;
        // qualità: bitrate medio, un fotogramma chiave al secondo, niente fotogrammi B
        let api = t.cast::<ICodecAPI>().ok();
        if let Some(api) = &api {
            let set = |g: &GUID, v: VARIANT| {
                let _ = api.SetValue(g, &v);
            };
            set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(2u32));
            set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(bitrate));
            set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(fps));
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));
            set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));
        }
        let size = ((w as u64) << 32) | h as u64;
        let rate = ((fps as u64) << 32) | 1;
        let out = MFCreateMediaType().ctx("Errore interno")?;
        let _ = out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
        let _ = out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264);
        let _ = out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate);
        let _ = out.SetUINT64(&MF_MT_FRAME_SIZE, size);
        let _ = out.SetUINT64(&MF_MT_FRAME_RATE, rate);
        let _ = out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1);
        let _ = out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
        let _ = out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32);
        let _ = out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
        let _ = out.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32);
        let _ = out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32);
        let _ = out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32);
        if t.SetOutputType(0, &out, 0).is_err() {
            // profilo alto non supportato: principale
            let _ = out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32);
            t.SetOutputType(0, &out, 0).ctx("L'encoder video non accetta queste impostazioni")?;
        }
        let mut input = None;
        for i in 0..32 {
            let Ok(it) = t.GetInputAvailableType(0, i) else { break };
            if it.GetGUID(&MF_MT_SUBTYPE).ok() == Some(MFVideoFormat_NV12) {
                input = Some(it);
                break;
            }
        }
        let input = match input {
            Some(i) => i,
            None => {
                let i = MFCreateMediaType().ctx("Errore interno")?;
                let _ = i.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video);
                let _ = i.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12);
                i
            }
        };
        let _ = input.SetUINT64(&MF_MT_FRAME_SIZE, size);
        let _ = input.SetUINT64(&MF_MT_FRAME_RATE, rate);
        let _ = input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32);
        let _ = input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, (1u64 << 32) | 1);
        t.SetInputType(0, &input, 0).ctx("L'encoder video non accetta queste impostazioni")?;
        let info = t.GetOutputStreamInfo(0).ctx("Encoder video non utilizzabile")?;
        let provides = info.dwFlags & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32) != 0;
        let gen: IMFMediaEventGenerator = t.cast().ctx("Encoder video non utilizzabile")?;
        let _ = t.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
        t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0).ctx("Encoder video non utilizzabile")?;
        t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0).ctx("Encoder video non utilizzabile")?;
        Ok(Enc { t, gen, need: 0, provides, out_size: info.cbSize.max(w * h), fps, api, last_key: i64::MIN / 2 })
    }

    /// Chiede un fotogramma chiave adesso. false se l'encoder non lo sa fare.
    unsafe fn force_key(&self) -> bool {
        match &self.api {
            Some(a) => a.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32)).is_ok(),
            None => false,
        }
    }

    /// Gestisce le richieste dell'encoder (fotogrammi da dare, dati pronti).
    unsafe fn pump(&mut self, sh: &Shared) -> R<()> {
        loop {
            let ev = match self.gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                Ok(e) => e,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(format!("Encoder video fermo (0x{:08X})", e.code().0 as u32)),
            };
            let ty = MF_EVENT_TYPE(ev.GetType().unwrap_or(0) as i32);
            if ty == METransformNeedInput {
                self.need += 1;
            } else if ty == METransformHaveOutput {
                self.output(sh)?;
            }
        }
    }

    unsafe fn output(&mut self, sh: &Shared) -> R<()> {
        let own = if self.provides {
            None
        } else {
            let s = MFCreateSample().ctx("Errore interno")?;
            let b = MFCreateMemoryBuffer(self.out_size).ctx("Errore interno")?;
            s.AddBuffer(&b).ctx("Errore interno")?;
            Some(s)
        };
        let mut db = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(own), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
        let mut status = 0u32;
        let r = self.t.ProcessOutput(0, &mut db, &mut status);
        let sample = ManuallyDrop::take(&mut db[0].pSample);
        drop(ManuallyDrop::take(&mut db[0].pEvents));
        match r {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                // l'encoder ha ridefinito l'uscita: si riprende il suo formato
                if let Ok(ty) = self.t.GetOutputAvailableType(0, 0) {
                    let _ = self.t.SetOutputType(0, &ty, 0);
                }
                return Ok(());
            }
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
            Err(e) => return Err(format!("Encoder video fermo (0x{:08X})", e.code().0 as u32)),
        }
        let Some(s) = sample else { return Ok(()) };
        let t = s.GetSampleTime().unwrap_or(0);
        let Ok(b) = s.ConvertToContiguousBuffer() else { return Ok(()) };
        let mut p: *mut u8 = std::ptr::null_mut();
        let mut len = 0u32;
        if b.Lock(&mut p, None, Some(&mut len)).is_err() {
            return Ok(());
        }
        let data = std::slice::from_raw_parts(p, len as usize);
        let mut avcc = Vec::with_capacity(data.len() + 16);
        let mut key = false;
        let mut sps: Option<&[u8]> = None;
        let mut pps: Option<&[u8]> = None;
        for nal in nals(data) {
            match nal[0] & 0x1f {
                7 => sps = Some(nal),
                8 => pps = Some(nal),
                9 | 12 => {}
                ty => {
                    if ty == 5 {
                        key = true;
                        self.last_key = self.last_key.max(t);
                    }
                    avcc.extend_from_slice(&(nal.len() as u32).to_be_bytes());
                    avcc.extend_from_slice(nal);
                }
            }
        }
        if let Ok(mut st) = sh.store.lock() {
            if let (Some(a), Some(b)) = (sps, pps) {
                if st.sps != a || st.pps != b {
                    // parametri nuovi: quello di prima non si può più unire
                    st.reset();
                    st.sps = a.to_vec();
                    st.pps = b.to_vec();
                }
            }
            if !st.sps.is_empty() {
                st.fps = self.fps;
                let keep = sh.keep_hns();
                st.push(t, &avcc, key, false, keep);
            }
        }
        let _ = b.Unlock();
        Ok(())
    }
}

/// Unità NAL di un flusso H.264 "Annex B" (separate da 00 00 01).
fn nals(d: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut i = 0;
    while i + 3 <= d.len() {
        if d[i] == 0 && d[i + 1] == 0 && d[i + 2] == 1 {
            if let Some(s) = start {
                let mut e = i;
                while e > s && d[e - 1] == 0 {
                    e -= 1;
                }
                if e > s {
                    out.push(&d[s..e]);
                }
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(s) = start {
        if s < d.len() {
            out.push(&d[s..]);
        }
    }
    out
}

unsafe fn video_run(sh: &Shared, o: &Opts) -> R<()> {
    let mut dev = None;
    let mut ctx = None;
    D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))
        .ctx("La scheda video non risponde")?;
    let (dev, ctx) = (dev.ok_or("La scheda video non risponde")?, ctx.ok_or("La scheda video non risponde")?);
    if let Ok(mt) = dev.cast::<ID3D11Multithread>() {
        let _ = mt.SetMultithreadProtected(true);
    }
    let dxgi: IDXGIDevice = dev.cast().ctx("La scheda video non risponde")?;
    let luid = dxgi.GetAdapter().and_then(|a| a.GetDesc()).map(|d| d.AdapterLuid).unwrap_or_default();

    // cattura dello schermo principale
    let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ctx("Questo Windows non permette di catturare lo schermo")?;
    let item: GraphicsCaptureItem = interop.CreateForMonitor(mon).ctx("Non riesco a catturare lo schermo")?;
    let wdev: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).and_then(|i| i.cast()).ctx("Non riesco a catturare lo schermo")?;
    let mut size = item.Size().ctx("Non riesco a catturare lo schermo")?;
    let fmt = DirectXPixelFormat::B8G8R8A8UIntNormalized;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&wdev, fmt, 2, size).ctx("Non riesco a catturare lo schermo")?;
    let session = pool.CreateCaptureSession(&item).ctx("Non riesco a catturare lo schermo")?;
    // a schermo fermo il ciclo dorme finché Windows non manda un'immagine nuova
    let ev = windows::Win32::System::Threading::CreateEventW(None, false, false, None).ctx("Errore interno")?;
    let ev_raw = ev.0 as isize;
    let _ev_guard = EvClose(ev_raw);
    let _ = pool.FrameArrived(&windows::Foundation::TypedEventHandler::<Direct3D11CaptureFramePool, windows::core::IInspectable>::new(move |_, _| {
        let _ = windows::Win32::System::Threading::SetEvent(HANDLE(ev_raw as *mut _));
        Ok(())
    }));
    // niente bordo giallo attorno allo schermo (Windows 11)
    let access = GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Borderless).and_then(|op| op.get());
    let border = session.SetIsBorderRequired(false);
    if let Ok(mut g) = BORDER.lock() {
        *g = format!("{:?} {:?}", access.map(|a| a.0), border.map_err(|e| e.code()));
    }
    let _ = session.SetIsCursorCaptureEnabled(true);
    // Windows non manda più immagini di quante ne servono
    let _ = session.SetMinUpdateInterval(TimeSpan { Duration: HNS / o.fps as i64 });
    session.StartCapture().ctx("Non riesco a catturare lo schermo")?;
    let _guard = Closer(Some(session.clone()), Some(pool.clone()));

    // dimensioni del video: fisse per tutta la sessione (se lo schermo cambia, bande nere)
    let (ow, oh) = out_size(o, size.Width.max(2) as u32, size.Height.max(2) as u32);
    let bitrate = video_bitrate(o, ow, oh);
    {
        let mut st = sh.store.lock().map_err(|_| "Errore interno")?;
        if st.w != ow || st.h != oh {
            st.reset();
            st.sps.clear();
            st.pps.clear();
        }
        st.w = ow;
        st.h = oh;
        st.fps = o.fps;
    }
    let nd = D3D11_TEXTURE2D_DESC {
        Width: ow,
        Height: oh,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_NV12,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: 0,
    };
    let mut nv12 = Vec::new();
    for _ in 0..POOL {
        let mut t = None;
        dev.CreateTexture2D(&nd, None, Some(&mut t)).ctx("Memoria della scheda video finita")?;
        nv12.push(t.ok_or("Memoria della scheda video finita")?);
    }
    let mut enc = Enc::new(&dev, luid, ow, oh, o.fps, bitrate)?;
    let mut conv: Option<Conv> = None;
    let dur = HNS / o.fps as i64;
    let mut next = now_hns();
    let mut slot = 0usize;
    let mut have = false;
    let mut announced = false;
    // campioni pronti, uno per texture (si riusano invece di crearli ogni volta)
    let mut samples = Vec::with_capacity(POOL);
    for t in &nv12 {
        let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, t, 0, false).ctx("Errore interno")?;
        if let Ok(b2) = buf.cast::<IMF2DBuffer>() {
            if let Ok(l) = b2.GetContiguousLength() {
                let _ = buf.SetCurrentLength(l);
            }
        }
        let s = MFCreateSample().ctx("Errore interno")?;
        s.AddBuffer(&buf).ctx("Errore interno")?;
        samples.push(s);
    }
    // schermo fermo: niente da ricomprimere (si manda un fotogramma solo quando cambia
    // qualcosa, o almeno uno al secondo). Serve che l'encoder sappia fare fotogrammi chiave
    // a richiesta; se no, si manda sempre a ritmo fisso.
    let mut fresh = false;
    let mut last_sub = i64::MIN / 2;
    let mut vfr = enc.api.is_some();
    while !sh.stopped() {
        let now = now_hns();
        if next > now {
            std::thread::sleep(Duration::from_nanos(((next - now) * 100) as u64));
        }
        if vfr && !fresh {
            // niente di nuovo: si aspetta un'immagine (o il fotogramma chiave del secondo, o un
            // controllo dello stop ogni 250 ms) invece di svegliarsi a ogni fotogramma
            let rel_now = now_hns() - sh.base;
            let left = (last_sub + HNS) - rel_now;
            if left > 0 {
                let ms = ((left / 10_000) as u32).clamp(1, 250);
                let _ = windows::Win32::System::Threading::WaitForSingleObject(HANDLE(ev_raw as *mut _), ms);
                let now = now_hns();
                if now > next {
                    next = now;
                }
            }
        }
        // l'immagine più recente (le altre si scartano)
        let mut last = None;
        while let Ok(f) = pool.TryGetNextFrame() {
            if let Some(old) = last.replace(f) {
                let _ = old.Close();
            }
        }
        if let Some(f) = last {
            let cs = f.ContentSize().unwrap_or(size);
            if cs.Width != size.Width || cs.Height != size.Height {
                // lo schermo ha cambiato risoluzione (un gioco a schermo intero, per esempio)
                size = cs;
                let _ = f.Close();
                pool.Recreate(&wdev, fmt, 2, size).ctx("Non riesco a catturare lo schermo")?;
                continue;
            }
            let tex: Option<ID3D11Texture2D> = f.Surface().and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>()).and_then(|a| a.GetInterface()).ok();
            if let Some(tex) = tex {
                let mut d = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut d);
                if conv.as_ref().map(|c| (c.sw, c.sh)) != Some((d.Width, d.Height)) {
                    conv = Some(Conv::new(&dev, &ctx, d.Width, d.Height, ow, oh, o.fps, &nv12)?);
                }
                if let Some(c) = &conv {
                    ctx.CopyResource(&c.src, &tex);
                    have = true;
                    fresh = true;
                }
            }
            let _ = f.Close();
        }
        enc.pump(sh)?;
        let rel = next - sh.base;
        let due = !vfr || fresh || rel - last_sub >= HNS;
        if have && enc.need > 0 && due {
            if let Some(c) = &conv {
                // un fotogramma chiave almeno ogni secondo (per poter tagliare la clip lì)
                if vfr && rel - enc.last_key >= HNS + 3 * dur {
                    if enc.force_key() {
                        enc.last_key = rel;
                    } else {
                        vfr = false;
                    }
                }
                c.run(slot)?;
                let s = &samples[slot];
                let _ = s.SetSampleTime(rel);
                let _ = s.SetSampleDuration(dur);
                enc.t.ProcessInput(0, s, 0).ctx("Encoder video fermo")?;
                enc.need -= 1;
                slot = (slot + 1) % POOL;
                fresh = false;
                last_sub = rel;
                if !announced {
                    announced = true;
                    STATE.store(2, Ordering::Relaxed);
                }
            }
        }
        enc.pump(sh)?;
        next += dur;
        // rimasti indietro (PC sotto sforzo): si salta avanti invece di rincorrere
        let now = now_hns();
        if now - next > 4 * dur {
            next = now;
        }
    }
    Ok(())
}

/// Il processo `pid` è ancora aperto.
fn process_alive(pid: u32) -> bool {
    use windows::Win32::System::Threading::*;
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok() && code == 259; // STILL_ACTIVE
        let _ = CloseHandle(h);
        ok
    }
}

/// Chiude l'evento dei fotogrammi all'uscita.
struct EvClose(isize);
impl Drop for EvClose {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(HANDLE(self.0 as *mut _));
        }
    }
}

/// Chiude cattura e pool all'uscita (anche con errore).
struct Closer(Option<GraphicsCaptureSession>, Option<Direct3D11CaptureFramePool>);

impl Drop for Closer {
    fn drop(&mut self) {
        if let Some(s) = self.0.take() {
            let _ = s.Close();
        }
        if let Some(p) = self.1.take() {
            let _ = p.Close();
        }
    }
}

// ---------- audio ----------

/// Una sorgente (casse in "loopback" o microfono), messa in fila a 48 kHz stereo secondo
/// l'orologio dei pacchetti: i silenzi (niente pacchetti) restano silenzi al posto giusto.
struct Src {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    ch: usize,
    float: bool,
    rate: u32,
    /// campioni stereo intrecciati
    q: VecDeque<f32>,
    /// posizione (fotogrammi a 48 kHz dall'inizio) del prossimo campione che entra in fila
    next: i64,
    step: f64,
    t: f64,
    prev: [f32; 2],
    tmp: Vec<f32>,
    id: String,
}

impl Src {
    unsafe fn open(loopback: bool) -> Option<Src> {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = en.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole).ok()?;
        let id = dev.GetId().ok().and_then(|p| {
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s
        })?;
        let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
        let f = client.GetMixFormat().ok()?;
        let (ch, rate, bits, tag) = ((*f).nChannels as usize, (*f).nSamplesPerSec, (*f).wBitsPerSample, (*f).wFormatTag);
        let sub = if tag == 0xFFFE { (*(f as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 as u16 } else { tag };
        let flags = if loopback { AUDCLNT_STREAMFLAGS_LOOPBACK } else { 0 };
        let r = client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, AUDIO_BUF, 0, f, None);
        CoTaskMemFree(Some(f as *const _));
        r.ok()?;
        let float = sub == 3 && bits == 32;
        if !float && !(sub == 1 && bits == 16) {
            return None;
        }
        let cap: IAudioCaptureClient = client.GetService().ok()?;
        client.Start().ok()?;
        Some(Src { client, cap, ch: ch.max(1), float, rate: rate.max(1), q: VecDeque::new(), next: i64::MIN, step: rate.max(1) as f64 / RATE as f64, t: 0.0, prev: [0.0; 2], tmp: Vec::new(), id })
    }

    /// Legge i pacchetti arrivati. false se il dispositivo non c'è più.
    unsafe fn read(&mut self, base: i64) -> bool {
        loop {
            let n = match self.cap.GetNextPacketSize() {
                Ok(n) => n,
                Err(_) => return false,
            };
            if n == 0 {
                return true;
            }
            let mut p: *mut u8 = std::ptr::null_mut();
            let mut frames = 0u32;
            let mut flags = 0u32;
            let mut qpc = 0u64;
            if self.cap.GetBuffer(&mut p, &mut frames, &mut flags, None, Some(&mut qpc)).is_err() {
                return false;
            }
            // in stereo, alla frequenza del dispositivo
            self.tmp.clear();
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || p.is_null();
            for i in 0..frames as usize {
                let (l, r) = if silent {
                    (0.0, 0.0)
                } else {
                    let get = |c: usize| -> f32 {
                        let k = i * self.ch + c.min(self.ch - 1);
                        if self.float {
                            *(p as *const f32).add(k)
                        } else {
                            *(p as *const i16).add(k) as f32 / 32768.0
                        }
                    };
                    (get(0), get(1))
                };
                self.tmp.push(l);
                self.tmp.push(r);
            }
            let _ = self.cap.ReleaseBuffer(frames);
            // dove va questo pacchetto sulla linea del tempo
            if qpc != 0 {
                let pos = ((qpc as i64 - base) as i128 * RATE as i128 / HNS as i128) as i64;
                if self.next == i64::MIN {
                    self.next = pos;
                } else if (pos - self.next).abs() > (RATE / 50) as i64 {
                    if pos > self.next && pos - self.next < 2 * RATE as i64 {
                        // un buco (silenzio senza pacchetti): si riempie di zeri
                        for _ in 0..(pos - self.next) {
                            self.q.push_back(0.0);
                            self.q.push_back(0.0);
                        }
                    } else {
                        self.q.clear();
                    }
                    self.next = pos;
                }
            } else if self.next == i64::MIN {
                self.next = ((now_hns() - base) as i128 * RATE as i128 / HNS as i128) as i64;
            }
            // a 48 kHz (interpolazione lineare, a pezzi)
            let tmp = std::mem::take(&mut self.tmp);
            let n = tmp.len() / 2;
            if self.rate == RATE {
                self.q.extend(tmp.iter());
                self.next += n as i64;
            } else {
                let at = |k: usize, c: usize| if k == 0 { self.prev[c] } else { tmp[(k - 1) * 2 + c] };
                let mut made = 0i64;
                while self.t + 1.0 <= n as f64 {
                    let k = self.t as usize;
                    let f = (self.t - k as f64) as f32;
                    for c in 0..2 {
                        let (a, b) = (at(k, c), at(k + 1, c));
                        self.q.push_back(a + (b - a) * f);
                    }
                    made += 1;
                    self.t += self.step;
                }
                self.t -= n as f64;
                if n > 0 {
                    self.prev = [tmp[(n - 1) * 2], tmp[(n - 1) * 2 + 1]];
                }
                self.next += made;
            }
            self.tmp = tmp;
        }
    }

    /// Somma in `out` (stereo intrecciato, dal fotogramma `from`) i campioni che ci sono.
    fn add_to(&self, from: i64, out: &mut [f32]) {
        add_range(&self.q, self.next - (self.q.len() / 2) as i64, from, out);
    }

    /// Butta quello che sta prima di `f`.
    fn drop_before(&mut self, f: i64) {
        let start = self.next - (self.q.len() / 2) as i64;
        let k = (f - start).clamp(0, (self.q.len() / 2) as i64) as usize;
        self.q.drain(..k * 2);
    }
}

/// Somma in `out` (dal fotogramma `from`) la parte di `q` (che comincia al fotogramma `start`)
/// che cade lì dentro; il resto resta com'è.
fn add_range(q: &VecDeque<f32>, start: i64, from: i64, out: &mut [f32]) {
    let a = from.max(start);
    let b = (from + (out.len() / 2) as i64).min(start.saturating_add((q.len() / 2) as i64));
    if b <= a {
        return;
    }
    let dst = &mut out[((a - from) * 2) as usize..((b - from) * 2) as usize];
    for (d, v) in dst.iter_mut().zip(q.range(((a - start) * 2) as usize..((b - start) * 2) as usize)) {
        *d += v;
    }
}

impl Drop for Src {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

/// Id del dispositivo predefinito (per accorgersi quando cambia: cuffie ↔ casse).
unsafe fn default_id(en: &IMMDeviceEnumerator, loopback: bool) -> Option<String> {
    let dev = en.GetDefaultAudioEndpoint(if loopback { eRender } else { eCapture }, eConsole).ok()?;
    let p = dev.GetId().ok()?;
    let s = p.to_string().ok();
    CoTaskMemFree(Some(p.0 as *const _));
    s
}

/// Encoder AAC di Windows (software, leggerissimo).
struct Aac {
    t: IMFTransform,
    out_size: u32,
    /// fotogrammi audio in ingresso finora (posizione del primo = start)
    start: i64,
    in_frames: i64,
    out_frames: i64,
}

impl Aac {
    unsafe fn new(kbps: u32, start: i64) -> R<Aac> {
        let t: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER).ctx("Encoder audio non disponibile")?;
        let input = MFCreateMediaType().ctx("Errore interno")?;
        let _ = input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM);
        let _ = input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        let _ = input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE);
        let _ = input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2);
        let _ = input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4);
        let _ = input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, RATE * 4);
        let out = MFCreateMediaType().ctx("Errore interno")?;
        let _ = out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC);
        let _ = out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        let _ = out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE);
        let _ = out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2);
        let _ = out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, kbps * 125);
        let _ = out.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0);
        let _ = out.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29);
        if t.SetInputType(0, &input, 0).is_err() || t.SetOutputType(0, &out, 0).is_err() {
            t.SetOutputType(0, &out, 0).ctx("Encoder audio non utilizzabile")?;
            t.SetInputType(0, &input, 0).ctx("Encoder audio non utilizzabile")?;
        }
        let info = t.GetOutputStreamInfo(0).ctx("Encoder audio non utilizzabile")?;
        let _ = t.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0);
        let _ = t.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0);
        Ok(Aac { t, out_size: info.cbSize.max(8192), start, in_frames: 0, out_frames: 0 })
    }

    unsafe fn encode(&mut self, pcm: &[i16], sh: &Shared) -> R<()> {
        let bytes = pcm.len() as u32 * 2;
        let b = MFCreateMemoryBuffer(bytes).ctx("Errore interno")?;
        let mut p: *mut u8 = std::ptr::null_mut();
        b.Lock(&mut p, None, None).ctx("Errore interno")?;
        std::ptr::copy_nonoverlapping(pcm.as_ptr() as *const u8, p, bytes as usize);
        let _ = b.Unlock();
        let _ = b.SetCurrentLength(bytes);
        let s = MFCreateSample().ctx("Errore interno")?;
        s.AddBuffer(&b).ctx("Errore interno")?;
        let n = pcm.len() as i64 / 2;
        let _ = s.SetSampleTime((self.start + self.in_frames) * HNS / RATE as i64);
        let _ = s.SetSampleDuration(n * HNS / RATE as i64);
        self.in_frames += n;
        self.t.ProcessInput(0, &s, 0).ctx("Encoder audio fermo")?;
        loop {
            let os = MFCreateSample().ctx("Errore interno")?;
            let ob = MFCreateMemoryBuffer(self.out_size).ctx("Errore interno")?;
            os.AddBuffer(&ob).ctx("Errore interno")?;
            let mut db = [MFT_OUTPUT_DATA_BUFFER { dwStreamID: 0, pSample: ManuallyDrop::new(Some(os)), dwStatus: 0, pEvents: ManuallyDrop::new(None) }];
            let mut status = 0u32;
            let r = self.t.ProcessOutput(0, &mut db, &mut status);
            let os = ManuallyDrop::take(&mut db[0].pSample);
            drop(ManuallyDrop::take(&mut db[0].pEvents));
            match r {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                Err(_) => return Err("Encoder audio fermo".into()),
            }
            let Some(os) = os else { continue };
            let Ok(ob) = os.ConvertToContiguousBuffer() else { continue };
            let mut p: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            if ob.Lock(&mut p, None, Some(&mut len)).is_ok() {
                if len > 0 {
                    // un pacchetto AAC = 1024 campioni
                    let t = (self.start + self.out_frames * 1024) * HNS / RATE as i64;
                    self.out_frames += 1;
                    if let Ok(mut st) = sh.store.lock() {
                        let keep = sh.keep_hns();
                        st.push(t, std::slice::from_raw_parts(p, len as usize), true, true, keep);
                    }
                }
                let _ = ob.Unlock();
            }
        }
    }
}

fn audio_thread(sh: Arc<Shared>, o: Opts) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
        let kbps = AUDIO_KBPS[o.aq as usize];
        if let Ok(mut st) = sh.store.lock() {
            st.abr = kbps * 1000;
        }
        let mut sys_src = if o.sys { Src::open(true) } else { None };
        let mut mic_src = if o.mic { Src::open(false) } else { None };
        let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) else { return };
        const LAG: i64 = RATE as i64 * AUDIO_LAG_MS / 1000;
        let frame_now = |sh: &Shared| ((now_hns() - sh.base) as i128 * RATE as i128 / HNS as i128) as i64;
        let mut done = (frame_now(&sh) - LAG).max(0);
        let mut aac = match Aac::new(kbps, done) {
            Ok(a) => a,
            Err(_) => return,
        };
        let mut pcm: Vec<i16> = Vec::with_capacity(RATE as usize);
        let mut mix: Vec<f32> = Vec::with_capacity(RATE as usize);
        let mut check = Instant::now();
        while !sh.stopped() {
            std::thread::sleep(AUDIO_TICK);
            for src in [&mut sys_src, &mut mic_src] {
                if let Some(s) = src.as_mut() {
                    if !s.read(sh.base) {
                        // dispositivo sparito: si riapre col controllo qui sotto
                        *src = None;
                    }
                }
            }
            // cambiato il dispositivo predefinito (cuffie, casse…) o sparito: si segue il nuovo
            if check.elapsed() > Duration::from_secs(2) {
                check = Instant::now();
                if o.sys {
                    let cur = default_id(&en, true);
                    if sys_src.as_ref().map(|s| Some(&s.id) != cur.as_ref()).unwrap_or(true) {
                        sys_src = Src::open(true);
                    }
                }
                if o.mic {
                    let cur = default_id(&en, false);
                    if mic_src.as_ref().map(|s| Some(&s.id) != cur.as_ref()).unwrap_or(true) {
                        mic_src = Src::open(false);
                    }
                }
            }
            let target = frame_now(&sh) - LAG;
            if target <= done {
                continue;
            }
            // dopo una pausa lunga (PC in sospensione…) si riparte da adesso
            if target - done > RATE as i64 * 2 {
                done = target - RATE as i64 / 10;
            }
            mix.clear();
            mix.resize((target - done) as usize * 2, 0.0);
            for s in [&sys_src, &mic_src].into_iter().flatten() {
                s.add_to(done, &mut mix);
            }
            pcm.clear();
            pcm.extend(mix.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16));
            for s in [&mut sys_src, &mut mic_src].into_iter().flatten() {
                s.drop_before(target);
            }
            // il tempo dell'encoder segue i campioni: se si è saltato, ripartenza
            let expected = aac.start + aac.out_frames * 1024;
            if (done - expected).abs() > RATE as i64 {
                match Aac::new(kbps, done) {
                    Ok(a) => aac = a,
                    Err(_) => return,
                }
            }
            done = target;
            if aac.encode(&pcm, &sh).is_err() {
                match Aac::new(kbps, done) {
                    Ok(a) => aac = a,
                    Err(_) => return,
                }
            }
        }
    }
}

// ---------- salvataggio (MP4) ----------

/// Salva fino a questo istante. L'audio arriva un po' dopo il video: si aspetta quello degli
/// ultimi momenti, ma la clip finisce comunque quando è stato premuto il tasto.
fn save_now(sh: &Shared) -> R<u32> {
    let at = now_hns() - sh.base;
    if sh.audio_on {
        std::thread::sleep(Duration::from_millis(AUDIO_LAG_MS as u64) + AUDIO_TICK + Duration::from_millis(50));
    }
    write_clip(sh, at)
}

fn write_clip(sh: &Shared, until: i64) -> R<u32> {
    let secs = sh.keep.load(Ordering::Relaxed) as i64;
    // copia dell'indice (i dati restano su disco)
    let (list, sps, pps, w, h, fps, abr, dir) = {
        let mut st = sh.store.lock().map_err(|_| "Errore interno")?;
        if let Some(f) = st.file.as_mut() {
            let _ = f.flush();
        }
        if st.sps.is_empty() {
            return Err("La clip non è ancora pronta: riprova tra un attimo".into());
        }
        let newest = st.entries.iter().rev().find(|e| !e.audio && e.t <= until).map(|e| e.t).ok_or("La clip non è ancora pronta: riprova tra un attimo")?;
        let from = newest - secs * HNS;
        // si parte da un fotogramma chiave
        let v0 = st.entries.iter().find(|e| !e.audio && e.key && e.t >= from).or_else(|| st.entries.iter().find(|e| !e.audio && e.key)).map(|e| e.t).ok_or("La clip non è ancora pronta: riprova tra un attimo")?;
        let half = 512 * HNS / RATE as i64;
        let list: Vec<Entry> = st.entries.iter().filter(|e| e.t <= until && if e.audio { e.t >= v0 - half } else { e.t >= v0 }).copied().collect();
        st.saving += 1;
        (list, st.sps.clone(), st.pps.clone(), st.w, st.h, st.fps, st.abr, st.dir.clone())
    };
    let r = mux(&list, &sps, &pps, w, h, fps, abr, &dir, sh.audio_on);
    if let Ok(mut st) = sh.store.lock() {
        st.saving -= 1;
    }
    r
}

fn file_name() -> String {
    let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("Clip {:04}-{:02}-{:02} {:02}-{:02}-{:02}.mp4", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[allow(clippy::too_many_arguments)]
fn mux(list: &[Entry], sps: &[u8], pps: &[u8], w: u32, h: u32, fps: u32, abr: u32, dir: &std::path::Path, audio_on: bool) -> R<u32> {
    let video: Vec<&Entry> = list.iter().filter(|e| !e.audio).collect();
    let audio: Vec<&Entry> = if audio_on { list.iter().filter(|e| e.audio).collect() } else { Vec::new() };
    if video.len() < 2 {
        return Err("La clip non è ancora pronta: riprova tra un attimo".into());
    }
    // posizione di ogni campione dentro mdat (nell'ordine in cui sono arrivati)
    let mut rel: HashMap<(u32, u64), u64> = HashMap::with_capacity(list.len());
    let mut total = 0u64;
    for e in list {
        if e.audio && !audio_on {
            continue;
        }
        rel.insert((e.chunk, e.off), total);
        total += e.len as u64;
    }
    let v0 = video[0].t;
    let mdat_hdr = if total + 8 > u32::MAX as u64 { 16 } else { 8 };
    let mut ft = Vec::new();
    bx(&mut ft, b"ftyp", |b| {
        b.extend_from_slice(b"isom");
        b.extend_from_slice(&0x200u32.to_be_bytes());
        for c in [b"isom", b"iso2", b"avc1", b"mp41"] {
            b.extend_from_slice(c);
        }
    });
    let build = |base: u64| -> (Vec<u8>, u32) {
        let mut m = Vec::new();
        // video: tempi in 1/90000 s
        let ts: Vec<u64> = video.iter().map(|e| ((e.t - v0).max(0) as u64) * 9 / 1000).collect();
        let mut vd: Vec<u32> = ts.windows(2).map(|p| (p[1].saturating_sub(p[0])).max(1) as u32).collect();
        vd.push(90_000 / fps.max(1));
        let v_dur: u64 = vd.iter().map(|&d| d as u64).sum();
        let a_dur = audio.len() as u64 * 1024;
        let ms = (v_dur * 1000 / 90_000).max(a_dur * 1000 / RATE as u64);
        bx(&mut m, b"moov", |m| {
            fullbx(m, b"mvhd", 0, 0, |b| {
                b.extend_from_slice(&[0; 8]);
                be32(b, 1000);
                be32(b, ms as u32);
                be32(b, 0x0001_0000);
                be16(b, 0x0100);
                b.extend_from_slice(&[0; 10]);
                matrix(b);
                b.extend_from_slice(&[0; 24]);
                be32(b, if audio.is_empty() { 2 } else { 3 });
            });
            // traccia video
            bx(m, b"trak", |t| {
                tkhd(t, 1, v_dur * 1000 / 90_000, false, w, h);
                bx(t, b"mdia", |md| {
                    mdhd(md, 90_000, v_dur);
                    hdlr(md, b"vide", b"VideoHandler\0");
                    bx(md, b"minf", |mi| {
                        fullbx(mi, b"vmhd", 0, 1, |b| b.extend_from_slice(&[0; 8]));
                        dinf(mi);
                        bx(mi, b"stbl", |st| {
                            fullbx(st, b"stsd", 0, 0, |b| {
                                be32(b, 1);
                                bx(b, b"avc1", |a| {
                                    a.extend_from_slice(&[0; 6]);
                                    be16(a, 1);
                                    a.extend_from_slice(&[0; 16]);
                                    be16(a, w as u16);
                                    be16(a, h as u16);
                                    be32(a, 0x0048_0000);
                                    be32(a, 0x0048_0000);
                                    be32(a, 0);
                                    be16(a, 1);
                                    a.extend_from_slice(&[0; 32]);
                                    be16(a, 0x0018);
                                    be16(a, 0xFFFF);
                                    bx(a, b"avcC", |c| {
                                        c.extend_from_slice(&[1, sps.get(1).copied().unwrap_or(100), sps.get(2).copied().unwrap_or(0), sps.get(3).copied().unwrap_or(40), 0xFF, 0xE1]);
                                        be16(c, sps.len() as u16);
                                        c.extend_from_slice(sps);
                                        c.push(1);
                                        be16(c, pps.len() as u16);
                                        c.extend_from_slice(pps);
                                        if matches!(sps.get(1), Some(100 | 110 | 122 | 144)) {
                                            c.extend_from_slice(&[0xFD, 0xF8, 0xF8, 0]);
                                        }
                                    });
                                    // colori BT.709, gamma limitata
                                    bx(a, b"colr", |c| {
                                        c.extend_from_slice(b"nclx");
                                        be16(c, 1);
                                        be16(c, 1);
                                        be16(c, 1);
                                        c.push(0);
                                    });
                                });
                            });
                            stts(st, &vd);
                            fullbx(st, b"stss", 0, 0, |b| {
                                let keys: Vec<u32> = video.iter().enumerate().filter(|(_, e)| e.key).map(|(i, _)| i as u32 + 1).collect();
                                be32(b, keys.len() as u32);
                                for k in keys {
                                    be32(b, k);
                                }
                            });
                            stsc_stsz_co64(st, &video, &rel, base);
                        });
                    });
                });
            });
            if !audio.is_empty() {
                bx(m, b"trak", |t| {
                    tkhd(t, 2, a_dur * 1000 / RATE as u64, true, 0, 0);
                    bx(t, b"mdia", |md| {
                        mdhd(md, RATE, a_dur);
                        hdlr(md, b"soun", b"SoundHandler\0");
                        bx(md, b"minf", |mi| {
                            fullbx(mi, b"smhd", 0, 0, |b| b.extend_from_slice(&[0; 4]));
                            dinf(mi);
                            bx(mi, b"stbl", |st| {
                                fullbx(st, b"stsd", 0, 0, |b| {
                                    be32(b, 1);
                                    bx(b, b"mp4a", |a| {
                                        a.extend_from_slice(&[0; 6]);
                                        be16(a, 1);
                                        a.extend_from_slice(&[0; 8]);
                                        be16(a, 2);
                                        be16(a, 16);
                                        be16(a, 0);
                                        be16(a, 0);
                                        be32(a, RATE << 16);
                                        fullbx(a, b"esds", 0, 0, |e| {
                                            // ES_Descriptor → DecoderConfig (AAC LC) → AudioSpecificConfig
                                            e.extend_from_slice(&[0x03, 25, 0, 0, 0]);
                                            e.extend_from_slice(&[0x04, 17, 0x40, 0x15, 0, 0, 0]);
                                            be32(e, abr);
                                            be32(e, abr);
                                            e.extend_from_slice(&[0x05, 2, 0x11, 0x90]);
                                            e.extend_from_slice(&[0x06, 1, 0x02]);
                                        });
                                    });
                                });
                                stts(st, &vec![1024u32; audio.len()]);
                                stsc_stsz_co64(st, &audio, &rel, base);
                            });
                        });
                    });
                });
            }
        });
        (m, (v_dur / 90_000) as u32)
    };
    let (probe, _) = build(0);
    let base = ft.len() as u64 + probe.len() as u64 + mdat_hdr;
    let (moov, secs) = build(base);

    let out_dir = folder();
    std::fs::create_dir_all(&out_dir).map_err(|_| "Non riesco a creare la cartella Video\\ClaylandUI".to_string())?;
    let path = out_dir.join(file_name());
    let f = File::create(&path).map_err(|_| "Non riesco a scrivere la clip nella cartella Video".to_string())?;
    let mut out = BufWriter::with_capacity(1 << 20, f);
    let fail = |_| "Non riesco a scrivere la clip (disco pieno?)".to_string();
    out.write_all(&ft).map_err(fail)?;
    out.write_all(&moov).map_err(fail)?;
    if mdat_hdr == 16 {
        out.write_all(&1u32.to_be_bytes()).map_err(fail)?;
        out.write_all(b"mdat").map_err(fail)?;
        out.write_all(&(total + 16).to_be_bytes()).map_err(fail)?;
    } else {
        out.write_all(&((total + 8) as u32).to_be_bytes()).map_err(fail)?;
        out.write_all(b"mdat").map_err(fail)?;
    }
    let mut files: HashMap<u32, File> = HashMap::new();
    let mut buf = Vec::new();
    for e in list {
        if e.audio && !audio_on {
            continue;
        }
        if let std::collections::hash_map::Entry::Vacant(v) = files.entry(e.chunk) {
            let f = File::open(dir.join(format!("c{}.bin", e.chunk))).map_err(|_| "Mancano dei pezzi della clip".to_string())?;
            v.insert(f);
        }
        let f = files.get_mut(&e.chunk).ok_or("Errore interno")?;
        buf.resize(e.len as usize, 0);
        f.seek(SeekFrom::Start(e.off)).map_err(|_| "Mancano dei pezzi della clip".to_string())?;
        f.read_exact(&mut buf).map_err(|_| "Mancano dei pezzi della clip".to_string())?;
        out.write_all(&buf).map_err(fail)?;
    }
    out.flush().map_err(fail)?;
    Ok(secs.max(1))
}

fn be16(b: &mut Vec<u8>, v: u16) {
    b.extend_from_slice(&v.to_be_bytes());
}

fn be32(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_be_bytes());
}

fn bx(out: &mut Vec<u8>, name: &[u8; 4], f: impl FnOnce(&mut Vec<u8>)) {
    let at = out.len();
    out.extend_from_slice(&[0; 4]);
    out.extend_from_slice(name);
    f(out);
    let len = (out.len() - at) as u32;
    out[at..at + 4].copy_from_slice(&len.to_be_bytes());
}

fn fullbx(out: &mut Vec<u8>, name: &[u8; 4], ver: u8, flags: u32, f: impl FnOnce(&mut Vec<u8>)) {
    bx(out, name, |b| {
        be32(b, (ver as u32) << 24 | (flags & 0xFF_FFFF));
        f(b);
    });
}

fn matrix(b: &mut Vec<u8>) {
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        be32(b, v);
    }
}

fn tkhd(t: &mut Vec<u8>, id: u32, dur_ms: u64, audio: bool, w: u32, h: u32) {
    fullbx(t, b"tkhd", 0, 3, |b| {
        b.extend_from_slice(&[0; 8]);
        be32(b, id);
        be32(b, 0);
        be32(b, dur_ms as u32);
        b.extend_from_slice(&[0; 8]);
        be16(b, 0);
        be16(b, 0);
        be16(b, if audio { 0x0100 } else { 0 });
        be16(b, 0);
        matrix(b);
        be32(b, w << 16);
        be32(b, h << 16);
    });
}

fn mdhd(m: &mut Vec<u8>, scale: u32, dur: u64) {
    fullbx(m, b"mdhd", 0, 0, |b| {
        b.extend_from_slice(&[0; 8]);
        be32(b, scale);
        be32(b, dur as u32);
        be16(b, 0x55C4);
        be16(b, 0);
    });
}

fn hdlr(m: &mut Vec<u8>, kind: &[u8; 4], name: &[u8]) {
    fullbx(m, b"hdlr", 0, 0, |b| {
        be32(b, 0);
        b.extend_from_slice(kind);
        b.extend_from_slice(&[0; 12]);
        b.extend_from_slice(name);
    });
}

fn dinf(m: &mut Vec<u8>) {
    bx(m, b"dinf", |d| {
        fullbx(d, b"dref", 0, 0, |r| {
            be32(r, 1);
            fullbx(r, b"url ", 0, 1, |_| {});
        });
    });
}

fn stts(st: &mut Vec<u8>, durs: &[u32]) {
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in durs {
        match runs.last_mut() {
            Some((n, v)) if *v == d => *n += 1,
            _ => runs.push((1, d)),
        }
    }
    fullbx(st, b"stts", 0, 0, |b| {
        be32(b, runs.len() as u32);
        for (n, d) in runs {
            be32(b, n);
            be32(b, d);
        }
    });
}

/// Un campione per "chunk": tabelle semplici, posizioni a 64 bit.
fn stsc_stsz_co64(st: &mut Vec<u8>, s: &[&Entry], rel: &HashMap<(u32, u64), u64>, base: u64) {
    fullbx(st, b"stsc", 0, 0, |b| {
        be32(b, 1);
        be32(b, 1);
        be32(b, 1);
        be32(b, 1);
    });
    fullbx(st, b"stsz", 0, 0, |b| {
        be32(b, 0);
        be32(b, s.len() as u32);
        for e in s {
            be32(b, e.len);
        }
    });
    fullbx(st, b"co64", 0, 0, |b| {
        be32(b, s.len() as u32);
        for e in s {
            let o = base + rel.get(&(e.chunk, e.off)).copied().unwrap_or(0);
            b.extend_from_slice(&o.to_be_bytes());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(q: &VecDeque<f32>, start: i64, from: i64, n: usize) -> Vec<f32> {
        let mut out = vec![0.0; n * 2];
        add_range(q, start, from, &mut out);
        out
    }

    #[test]
    fn audio_al_posto_giusto() {
        // tre fotogrammi stereo dal numero 10
        let q: VecDeque<f32> = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0].into();
        assert_eq!(at(&q, 10, 10, 3), [1.0, 2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(at(&q, 10, 9, 3), [0.0, 0.0, 1.0, 2.0, 3.0, 4.0]);
        assert_eq!(at(&q, 10, 12, 3), [5.0, 6.0, 0.0, 0.0, 0.0, 0.0]);
        assert_eq!(at(&q, 10, 13, 2), [0.0; 4]);
        assert_eq!(at(&q, 10, 0, 4), [0.0; 8]);
        // nessun pacchetto ancora arrivato
        assert_eq!(at(&VecDeque::new(), i64::MIN, 5, 2), [0.0; 4]);
    }
}
