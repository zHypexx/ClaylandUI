//! Soundboard: suoni che partono con un clic o con un tasto e arrivano dentro il microfono.
//!
//! I suoni si leggono con Media Foundation (mp3, wav, m4a, wma, flac…), si tengono in memoria
//! già pronti (mono, 48 kHz) e un thread li mescola al ritmo del tempo reale dentro la memoria
//! condivisa dell'effetto voce (vedi apo/src/pad.rs): l'effetto li somma al microfono, quindi li
//! sente chiunque ti ascolti (Discord, giochi, OBS). Se vuoi li senti anche tu nelle cuffie.
//! Le impostazioni (suoni e tasti) stanno nel registro, come il resto.
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::sys;

const RATE: u32 = 48_000;
/// suoni più lunghi si tagliano qui
const MAX_SECS: usize = 120;
pub const MAX_SOUNDS: usize = 24;
const NAME: PCWSTR = w!("Global\\ClaylandUI.Soundboard");
const CAP: usize = 1 << 16;
const HDR: usize = 64;
const MAGIC: u32 = 0x4243_4c43;
/// id dei tasti rapidi registrati
pub const HOTKEY_BASE: i32 = 0x5100;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sound {
    pub name: String,
    pub path: String,
    /// MOD_ALT | MOD_CONTROL | MOD_SHIFT | MOD_WIN
    pub mods: u32,
    /// tasto virtuale, 0 = nessuno
    pub vk: u32,
}

pub fn load() -> Vec<Sound> {
    let n: usize = sys::setting("SoundCount").and_then(|s| s.parse().ok()).unwrap_or(0);
    (0..n.min(MAX_SOUNDS))
        .filter_map(|i| {
            let s = sys::setting(&format!("Sound{i}"))?;
            let mut p = s.split('\u{1f}');
            let name = p.next()?.to_string();
            let path = p.next()?.to_string();
            let mods = p.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            let vk = p.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            Some(Sound { name, path, mods, vk })
        })
        .collect()
}

pub fn save(list: &[Sound]) {
    for (i, s) in list.iter().enumerate() {
        sys::set_setting(&format!("Sound{i}"), &format!("{}\u{1f}{}\u{1f}{}\u{1f}{}", s.name, s.path, s.mods, s.vk));
    }
    sys::set_setting("SoundCount", &list.len().to_string());
}

/// Volume dei suoni, 0..100.
pub fn volume() -> u32 {
    sys::setting("SoundVol").and_then(|s| s.parse().ok()).unwrap_or(80).min(100)
}

pub fn set_volume(v: u32) {
    sys::set_setting("SoundVol", &v.min(100).to_string());
}

/// Li senti anche tu nelle cuffie.
pub fn hear() -> bool {
    sys::setting("SoundHear").as_deref() != Some("0")
}

pub fn set_hear(on: bool) {
    sys::set_setting("SoundHear", if on { "1" } else { "0" });
}

/// Nome leggibile di un tasto rapido ("Ctrl+Alt+1").
pub fn key_name(mods: u32, vk: u32) -> String {
    if vk == 0 {
        return String::new();
    }
    let mut s = String::new();
    for (m, n) in [(MOD_CONTROL.0, "Ctrl+"), (MOD_ALT.0, "Alt+"), (MOD_SHIFT.0, "Maiusc+"), (MOD_WIN.0, "Win+")] {
        if mods & m != 0 {
            s.push_str(if n == "Maiusc+" && crate::i18n::en() { "Shift+" } else { n });
        }
    }
    let key = match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).map(|c| c.to_string()).unwrap_or_default(),
        0x60..=0x69 => format!("Num {}", vk - 0x60),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => unsafe {
            let sc = MapVirtualKeyW(vk, MAPVK_VK_TO_VSC);
            let mut buf = [0u16; 32];
            let n = GetKeyNameTextW((sc << 16) as i32, &mut buf);
            if n > 0 {
                String::from_utf16_lossy(&buf[..n as usize])
            } else {
                format!("#{vk}")
            }
        },
    };
    s + &key
}

// ---------- messaggi tra le Impostazioni e l'isola ----------

/// Messaggio registrato: wparam = numero del suono, u32::MAX = ferma tutto.
pub fn msg() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| unsafe { RegisterWindowMessageW(w!("ClaylandUI.Soundboard")) })
}

/// Dalle Impostazioni: fa suonare all'isola (che tiene aperto il mixer).
pub fn remote_play(i: usize) {
    unsafe {
        if let Ok(h) = FindWindowW(sys::CLASS_NAME, None) {
            if !h.0.is_null() {
                let _ = PostMessageW(h, msg(), WPARAM(i), LPARAM(0));
            }
        }
    }
}

pub fn remote_stop() {
    remote_play(usize::MAX);
}

// ---------- tasti rapidi (nell'isola) ----------

static REGISTERED: AtomicU32 = AtomicU32::new(0);

/// Registra i tasti dei suoni sulla finestra dell'isola (rifatto quando cambiano).
pub fn register_hotkeys(hwnd: HWND) {
    unsafe {
        for i in 0..REGISTERED.swap(0, Ordering::Relaxed) as i32 {
            let _ = UnregisterHotKey(hwnd, HOTKEY_BASE + i);
        }
        let list = load();
        for (i, s) in list.iter().enumerate() {
            if s.vk != 0 {
                let _ = RegisterHotKey(hwnd, HOTKEY_BASE + i as i32, HOT_KEY_MODIFIERS(s.mods) | MOD_NOREPEAT, s.vk);
            }
        }
        REGISTERED.store(list.len() as u32, Ordering::Relaxed);
    }
}

// ---------- mixer ----------

enum Cmd {
    Play(usize),
    Stop,
}

static TX: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);
/// suoni che stanno suonando adesso (per l'isola)
static PLAYING: AtomicU32 = AtomicU32::new(0);
static LAST_ERR: Mutex<Option<String>> = Mutex::new(None);
/// ultimo suono partito (posizione + 1), per illuminarlo
static LAST: AtomicU64 = AtomicU64::new(0);

pub fn playing() -> u32 {
    PLAYING.load(Ordering::Relaxed)
}

pub fn last_played() -> Option<usize> {
    match LAST.load(Ordering::Relaxed) {
        0 => None,
        n => Some(n as usize - 1),
    }
}

pub fn take_error() -> Option<String> {
    LAST_ERR.lock().ok()?.take()
}

pub fn play(i: usize) {
    send(Cmd::Play(i));
}

pub fn stop() {
    send(Cmd::Stop);
}

fn send(c: Cmd) {
    let mut g = match TX.lock() {
        Ok(g) => g,
        Err(_) => return,
    };
    if g.is_none() {
        let (tx, rx) = channel();
        std::thread::Builder::new().name("soundboard".into()).spawn(move || engine(rx)).ok();
        *g = Some(tx);
    }
    if let Some(tx) = g.as_ref() {
        let _ = tx.send(c);
    }
}

struct Voice {
    clip: Arc<Vec<f32>>,
    pos: usize,
}

/// Memoria condivisa dell'effetto voce (esiste solo se l'effetto è attivo su un microfono e
/// un'app lo sta usando).
struct Ring {
    p: *mut u8,
}

impl Ring {
    fn open() -> Option<Ring> {
        unsafe {
            let h = OpenFileMappingW(FILE_MAP_READ.0 | FILE_MAP_WRITE.0, false, NAME).ok()?;
            let v = MapViewOfFile(h, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, HDR + CAP * 4);
            let _ = CloseHandle(h);
            if v.Value.is_null() {
                return None;
            }
            let p = v.Value as *mut u8;
            if *(p as *const u32) != MAGIC {
                let _ = UnmapViewOfFile(v);
                return None;
            }
            Some(Ring { p })
        }
    }
    fn rate(&self) -> u32 {
        let r = unsafe { (*(self.p.add(4) as *const AtomicU32)).load(Ordering::Relaxed) };
        if (8000..=384_000).contains(&r) {
            r
        } else {
            RATE
        }
    }
    fn write_pos(&self) -> &AtomicU64 {
        unsafe { &*(self.p.add(8) as *const AtomicU64) }
    }
    fn push(&self, s: &[f32]) {
        let w = self.write_pos().load(Ordering::Relaxed);
        let data = unsafe { self.p.add(HDR) as *mut f32 };
        for (i, v) in s.iter().enumerate() {
            unsafe { *data.add(((w + i as u64) as usize) & (CAP - 1)) = *v };
        }
        self.write_pos().store(w + s.len() as u64, Ordering::Release);
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS { Value: self.p as *mut _ });
        }
    }
}

/// Da 48 kHz a un'altra frequenza, a pezzi (interpolazione lineare).
struct Resample {
    step: f64,
    t: f64,
    prev: f32,
}

impl Resample {
    fn new(to: u32) -> Resample {
        Resample { step: RATE as f64 / to as f64, t: 0.0, prev: 0.0 }
    }
    fn run(&mut self, x: &[f32], out: &mut Vec<f32>) {
        out.clear();
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend_from_slice(x);
            return;
        }
        // indice 0 = ultimo campione del pezzo prima
        let at = |k: usize| if k == 0 { self.prev } else { x[k - 1] };
        while self.t + 1.0 <= x.len() as f64 {
            let k = self.t as usize;
            let f = (self.t - k as f64) as f32;
            let (a, b) = (at(k), at(k + 1));
            out.push(a + (b - a) * f);
            self.t += self.step;
        }
        self.t -= x.len() as f64;
        if let Some(l) = x.last() {
            self.prev = *l;
        }
    }
}

/// Uscita nelle cuffie, per sentire i suoni anche tu.
struct Monitor {
    client: IAudioClient,
    render: IAudioRenderClient,
    ch: usize,
    float: bool,
    buf: u32,
    rs: Resample,
    tmp: Vec<f32>,
}

impl Monitor {
    fn open() -> Option<Monitor> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev = en.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            let client: IAudioClient = dev.Activate(CLSCTX_ALL, None).ok()?;
            let f = client.GetMixFormat().ok()?;
            let (ch, rate, bits, tag) = ((*f).nChannels as usize, (*f).nSamplesPerSec, (*f).wBitsPerSample, (*f).wFormatTag);
            let sub = if tag == 0xFFFE { (*(f as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 as u16 } else { tag };
            let r = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 1_000_000, 0, f, None);
            CoTaskMemFree(Some(f as *const _));
            r.ok()?;
            let float = sub == 3 && bits == 32;
            if !float && !(sub == 1 && bits == 16) {
                return None;
            }
            let render: IAudioRenderClient = client.GetService().ok()?;
            let buf = client.GetBufferSize().ok()?;
            client.Start().ok()?;
            Some(Monitor { client, render, ch: ch.max(1), float, buf, rs: Resample::new(rate), tmp: Vec::new() })
        }
    }
    fn push(&mut self, x: &[f32]) {
        self.rs.run(x, &mut self.tmp);
        unsafe {
            let pad = self.client.GetCurrentPadding().unwrap_or(self.buf);
            let n = (self.tmp.len() as u32).min(self.buf.saturating_sub(pad));
            if n == 0 {
                return;
            }
            let Ok(p) = self.render.GetBuffer(n) else { return };
            for i in 0..n as usize {
                let s = self.tmp[i];
                for c in 0..self.ch {
                    if self.float {
                        *(p as *mut f32).add(i * self.ch + c) = s;
                    } else {
                        *(p as *mut i16).add(i * self.ch + c) = (s * 32767.0) as i16;
                    }
                }
            }
            let _ = self.render.ReleaseBuffer(n, 0);
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        unsafe {
            let _ = self.client.Stop();
        }
    }
}

fn set_err(e: &str) {
    if let Ok(mut g) = LAST_ERR.lock() {
        *g = Some(e.to_string());
    }
}

fn engine(rx: Receiver<Cmd>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
    }
    let mut cache: HashMap<String, Arc<Vec<f32>>> = HashMap::new();
    let mut voices: Vec<Voice> = Vec::new();
    let mut ring: Option<Ring> = None;
    let mut ring_rs = Resample::new(RATE);
    let mut ring_rate = RATE;
    let mut mon: Option<Monitor> = None;
    let mut t0 = Instant::now();
    let mut made = 0u64;
    let mut mix: Vec<f32> = Vec::new();
    let mut tmp: Vec<f32> = Vec::new();
    loop {
        // senza suoni si dorme finché non arriva un comando
        let cmd = if voices.is_empty() {
            match rx.recv() {
                Ok(c) => Some(c),
                Err(_) => return,
            }
        } else {
            rx.recv_timeout(Duration::from_millis(10)).ok()
        };
        match cmd {
            Some(Cmd::Play(i)) => {
                let list = load();
                if let Some(s) = list.get(i) {
                    let clip = match cache.get(&s.path) {
                        Some(c) => Some(c.clone()),
                        None => match decode(&s.path) {
                            Ok(c) => {
                                let c = Arc::new(c);
                                cache.insert(s.path.clone(), c.clone());
                                Some(c)
                            }
                            Err(e) => {
                                set_err(&e);
                                None
                            }
                        },
                    };
                    if let Some(clip) = clip {
                        if voices.is_empty() {
                            // si riparte: tempo da adesso, memoria dell'effetto riaperta
                            t0 = Instant::now();
                            made = 0;
                            ring = Ring::open();
                            if let Some(r) = &ring {
                                ring_rate = r.rate();
                                ring_rs = Resample::new(ring_rate);
                            }
                            mon = if hear() { Monitor::open() } else { None };
                        }
                        if ring.is_none() {
                            set_err("Nessuna app sta usando il microfono col cambia voce: il suono lo senti solo tu");
                        }
                        // stesso suono di nuovo: riparte da capo
                        voices.retain(|v| !Arc::ptr_eq(&v.clip, &clip));
                        voices.push(Voice { clip, pos: 0 });
                        LAST.store(i as u64 + 1, Ordering::Relaxed);
                    }
                }
            }
            Some(Cmd::Stop) => voices.clear(),
            None => {}
        }
        if voices.is_empty() {
            PLAYING.store(0, Ordering::Relaxed);
            mon = None;
            ring = None;
            continue;
        }
        PLAYING.store(voices.len() as u32, Ordering::Relaxed);
        // quanto serve per stare 50 ms avanti rispetto al tempo reale
        let want = (t0.elapsed().as_secs_f64() * RATE as f64) as u64 + (RATE / 20) as u64;
        let n = want.saturating_sub(made).min(RATE as u64 / 5) as usize;
        if n == 0 {
            continue;
        }
        let vol = volume() as f32 / 100.0;
        mix.clear();
        mix.resize(n, 0.0);
        for v in voices.iter_mut() {
            let take = (v.clip.len() - v.pos).min(n);
            for k in 0..take {
                mix[k] += v.clip[v.pos + k] * vol;
            }
            v.pos += take;
        }
        voices.retain(|v| v.pos < v.clip.len());
        for s in mix.iter_mut() {
            *s = s.clamp(-1.0, 1.0);
        }
        made += n as u64;
        if let Some(r) = &ring {
            if r.rate() != ring_rate {
                ring_rate = r.rate();
                ring_rs = Resample::new(ring_rate);
            }
            ring_rs.run(&mix, &mut tmp);
            r.push(&tmp);
        }
        if let Some(m) = mon.as_mut() {
            m.push(&mix);
        }
    }
}

/// Legge un file audio e lo rende mono a 48 kHz.
fn decode(path: &str) -> std::result::Result<Vec<f32>, String> {
    unsafe {
        let r = MFCreateSourceReaderFromURL(&HSTRING::from(path), None).map_err(|_| "Non riesco ad aprire il file audio".to_string())?;
        let first = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let _ = r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        let _ = r.SetStreamSelection(first, true);
        let t = MFCreateMediaType().map_err(|_| "Errore interno".to_string())?;
        let _ = t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float);
        r.SetCurrentMediaType(first, None, &t).map_err(|_| "Formato audio non supportato".to_string())?;
        let cur = r.GetCurrentMediaType(first).map_err(|_| "Formato audio non supportato".to_string())?;
        let ch = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2).max(1) as usize;
        let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(RATE).max(1);
        let limit = rate as usize * MAX_SECS;
        let mut mono: Vec<f32> = Vec::new();
        loop {
            let mut flags = 0u32;
            let mut sample: Option<IMFSample> = None;
            if r.ReadSample(first, 0, None, Some(&mut flags), None, Some(&mut sample)).is_err() {
                break;
            }
            if let Some(s) = sample {
                if let Ok(b) = s.ConvertToContiguousBuffer() {
                    let mut p: *mut u8 = std::ptr::null_mut();
                    let mut len = 0u32;
                    if b.Lock(&mut p, None, Some(&mut len)).is_ok() {
                        let f = std::slice::from_raw_parts(p as *const f32, len as usize / 4);
                        for fr in f.chunks(ch) {
                            mono.push(fr.iter().sum::<f32>() / ch as f32);
                        }
                        let _ = b.Unlock();
                    }
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || mono.len() >= limit {
                break;
            }
        }
        if mono.is_empty() {
            return Err("Il file non contiene audio".into());
        }
        if rate == RATE {
            return Ok(mono);
        }
        // a 48 kHz
        let step = rate as f64 / RATE as f64;
        let n = (mono.len() as f64 / step) as usize;
        let mut out = Vec::with_capacity(n);
        for k in 0..n {
            let t = k as f64 * step;
            let i = t as usize;
            let f = (t - i as f64) as f32;
            let a = mono[i];
            let b = *mono.get(i + 1).unwrap_or(&a);
            out.push(a + (b - a) * f);
        }
        Ok(out)
    }
}
