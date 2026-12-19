//! clay_voice.dll: effetto "voce" di ClaylandUI per il motore audio di Windows.
//!
//! È un APO (Audio Processing Object) di sistema, come quelli di Equalizer APO: Windows lo carica
//! nel processo audio (audiodg.exe) sul microfono scelto, e ogni app che usa quel microfono
//! riceve la voce già cambiata. Le regolazioni si leggono da HKLM\SOFTWARE\ClaylandUI\Voice con
//! un thread che aspetta le modifiche: il thread audio legge solo numeri atomici, niente registro
//! né memoria allocata mentre elabora. Lo stesso thread scrive in Voice\Stato\InUso l'ora in cui
//! l'effetto stava lavorando, così le impostazioni possono dire se Windows lo sta usando.
#![allow(non_snake_case)]

pub mod dsp;

mod agg;
pub mod pad;
use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::Once;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::*;

/// {7D1E3A52-6B4C-4F0E-9C2A-5D8B1F3E6A47}
pub const CLSID_VOICE: GUID = GUID::from_u128(0x7d1e3a52_6b4c_4f0e_9c2a_5d8b1f3e6a47);
const FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);
const PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);

/// Come sono scritti i campioni: Windows di solito usa float, ma alcuni microfoni arrivano
/// all'effetto in interi; l'effetto li accetta tutti e converte da sé.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sample {
    F32,
    I16,
    I24,
    /// 32 bit, anche i 24 bit "dentro 32" (allineati in alto, si leggono uguali)
    I32,
}

impl Sample {
    fn of(f: &UNCOMPRESSEDAUDIOFORMAT) -> Option<Sample> {
        match (f.guidFormatType, f.dwBytesPerSampleContainer) {
            (g, 4) if g == FLOAT => Some(Sample::F32),
            (g, 2) if g == PCM => Some(Sample::I16),
            (g, 3) if g == PCM => Some(Sample::I24),
            (g, 4) if g == PCM => Some(Sample::I32),
            _ => None,
        }
    }
    fn bytes(self) -> usize {
        match self {
            Sample::I16 => 2,
            Sample::I24 => 3,
            _ => 4,
        }
    }
    #[inline]
    unsafe fn read(self, p: *const u8, i: usize) -> f32 {
        match self {
            Sample::F32 => (p as *const f32).add(i).read_unaligned(),
            Sample::I16 => (p.add(i * 2) as *const i16).read_unaligned() as f32 / 32768.0,
            Sample::I24 => {
                let b = p.add(i * 3);
                (((*b as u32) << 8 | (*b.add(1) as u32) << 16 | (*b.add(2) as u32) << 24) as i32) as f32 / 2147483648.0
            }
            Sample::I32 => (p.add(i * 4) as *const i32).read_unaligned() as f32 / 2147483648.0,
        }
    }
    #[inline]
    unsafe fn write(self, p: *mut u8, i: usize, v: f32) {
        let v = v.clamp(-1.0, 1.0);
        match self {
            Sample::F32 => (p as *mut f32).add(i).write_unaligned(v),
            Sample::I16 => (p.add(i * 2) as *mut i16).write_unaligned((v * 32767.0) as i16),
            Sample::I24 => {
                let x = ((v as f64 * 2147483647.0) as i32 as u32) >> 8;
                let b = p.add(i * 3);
                *b = x as u8;
                *b.add(1) = (x >> 8) as u8;
                *b.add(2) = (x >> 16) as u8;
            }
            Sample::I32 => (p.add(i * 4) as *mut i32).write_unaligned((v as f64 * 2147483647.0) as i32),
        }
    }
}

/// Cosa ha chiesto Windows all'effetto (in Voice\Stato\Formati): serve a capire i problemi.
fn note(line: &str) {
    use std::sync::Mutex;
    static LOCK: Mutex<bool> = Mutex::new(false);
    if std::env::var_os("DI_VOICE_NO_WATCH").is_some() {
        return;
    }
    let Ok(mut started) = LOCK.lock() else { return };
    unsafe {
        // rilegge ogni volta: più processi (e riavvii dell'audio) scrivono nello stesso registro
        let mut l = String::new();
        let mut buf = vec![0u16; 4096];
        let mut len = (buf.len() * 2) as u32;
        if RegGetValueW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\ClaylandUI\\Voice\\Stato"), w!("Formati"), RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY, None, Some(buf.as_mut_ptr() as *mut c_void), Some(&mut len)).is_ok() {
            let n = (len as usize / 2).saturating_sub(1).min(buf.len());
            l = String::from_utf16_lossy(&buf[..n]);
        }
        if !*started {
            *started = true;
            let exe = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
            l.push_str(&format!("--- {exe} pid {}\n", std::process::id()));
        }
        l.push_str(line);
        l.push('\n');
        if l.len() > 3000 {
            let cut = l.len() - 2500;
            let cut = l[cut..].find('\n').map(|n| cut + n + 1).unwrap_or(cut);
            l.drain(..cut);
        }
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\ClaylandUI\\Voice\\Stato"), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut k).is_ok() {
            let w: Vec<u16> = l.encode_utf16().chain(Some(0)).collect();
            let _ = RegSetValueExW(k, w!("Formati"), 0, REG_SZ, Some(std::slice::from_raw_parts(w.as_ptr() as *const u8, w.len() * 2)));
            let _ = RegCloseKey(k);
        }
    }
}

fn desc(f: &UNCOMPRESSEDAUDIOFORMAT) -> String {
    let kind = if f.guidFormatType == FLOAT { "float" } else if f.guidFormatType == PCM { "pcm" } else { "altro" };
    format!("{kind}{}/{} {}ch {}Hz", f.dwBytesPerSampleContainer * 8, f.dwValidBitsPerSample, f.dwSamplesPerFrame, f.fFramesPerSecond)
}

/// Regolazioni attuali (scritte dal thread del registro, lette dal thread audio).
/// Tono, timbro e volume in centesimi; radio ed eco in percento.
static ON: AtomicBool = AtomicBool::new(false);
static PITCH: AtomicI32 = AtomicI32::new(0);
static FORMANT: AtomicI32 = AtomicI32::new(0);
static ROBOT: AtomicBool = AtomicBool::new(false);
static RADIO: AtomicU32 = AtomicU32::new(0);
static ECHO: AtomicU32 = AtomicU32::new(0);
static GAIN: AtomicI32 = AtomicI32::new(0);
/// cambia ogni volta che cambiano le regolazioni
static GEN: AtomicU32 = AtomicU32::new(1);
/// effetti agganciati a un flusso audio in questo momento
static ACTIVE: AtomicU32 = AtomicU32::new(0);
/// Se qualcosa va storto nell'elaborazione, l'effetto si spegne da solo (niente audio rotto).
static BROKEN: AtomicBool = AtomicBool::new(false);
/// blocchi elaborati con l'effetto / passati così com'erano (per il registro di diagnosi)
static N_FX: AtomicU32 = AtomicU32::new(0);
static N_PASS: AtomicU32 = AtomicU32::new(0);
static WATCH: Once = Once::new();

fn current() -> dsp::Params {
    if !ON.load(Ordering::Relaxed) || BROKEN.load(Ordering::Relaxed) {
        return dsp::Params::default();
    }
    dsp::Params {
        pitch: PITCH.load(Ordering::Relaxed) as f32 / 100.0,
        formant: FORMANT.load(Ordering::Relaxed) as f32 / 100.0,
        robot: ROBOT.load(Ordering::Relaxed),
        radio: RADIO.load(Ordering::Relaxed) as f32 / 100.0,
        echo: ECHO.load(Ordering::Relaxed) as f32 / 100.0,
        gain: GAIN.load(Ordering::Relaxed) as f32 / 100.0,
    }
}

#[doc(hidden)]
pub fn set_params_for_test(p: Option<dsp::Params>) {
    let p = p.map(|p| (true, p)).unwrap_or((false, dsp::Params::default()));
    ON.store(p.0, Ordering::Relaxed);
    PITCH.store((p.1.pitch * 100.0) as i32, Ordering::Relaxed);
    FORMANT.store((p.1.formant * 100.0) as i32, Ordering::Relaxed);
    ROBOT.store(p.1.robot, Ordering::Relaxed);
    RADIO.store((p.1.radio * 100.0) as u32, Ordering::Relaxed);
    ECHO.store((p.1.echo * 100.0) as u32, Ordering::Relaxed);
    GAIN.store((p.1.gain * 100.0) as i32, Ordering::Relaxed);
    GEN.fetch_add(1, Ordering::Release);
}

fn start_watch() {
    if std::env::var_os("DI_VOICE_NO_WATCH").is_some() {
        return;
    }
    WATCH.call_once(|| {
        let _ = std::thread::Builder::new().name("clay-voice-reg".into()).spawn(watch);
    });
}

const KEY: PCWSTR = w!("SOFTWARE\\ClaylandUI\\Voice");

fn dword(k: HKEY, name: PCWSTR) -> Option<u32> {
    let mut v = 0u32;
    let mut size = 4u32;
    unsafe { RegGetValueW(k, None, name, RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut c_void), Some(&mut size)).is_ok().then_some(v) }
}

fn read_params(k: HKEY) {
    let i = |n: PCWSTR, lim: i32| (dword(k, n).unwrap_or(0) as i32).clamp(-lim, lim);
    let u = |n: PCWSTR| dword(k, n).unwrap_or(0).min(100);
    ON.store(dword(k, w!("On")).unwrap_or(0) != 0, Ordering::Relaxed);
    PITCH.store(i(w!("Pitch"), 1200), Ordering::Relaxed);
    FORMANT.store(i(w!("Formant"), 1200), Ordering::Relaxed);
    ROBOT.store(dword(k, w!("Robot")).unwrap_or(0) != 0, Ordering::Relaxed);
    RADIO.store(u(w!("Radio")), Ordering::Relaxed);
    ECHO.store(u(w!("Echo")), Ordering::Relaxed);
    GAIN.store(i(w!("Gain"), 1200), Ordering::Relaxed);
    GEN.fetch_add(1, Ordering::Release);
}

/// Segna "sto lavorando adesso" (secondi Unix) in Voice\Stato.
fn heartbeat() {
    if std::env::var_os("DI_VOICE_NO_WATCH").is_some() {
        return;
    }
    if ACTIVE.load(Ordering::Relaxed) == 0 {
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as u32).unwrap_or(0);
    unsafe {
        let mut k = HKEY::default();
        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, w!("SOFTWARE\\ClaylandUI\\Voice\\Stato"), 0, KEY_SET_VALUE | KEY_WOW64_64KEY, &mut k).is_ok() {
            let _ = RegSetValueExW(k, w!("InUso"), 0, REG_DWORD, Some(&now.to_le_bytes()));
            let _ = RegCloseKey(k);
        }
    }
}

/// Nel registro di diagnosi: quanti blocchi passano dall'effetto (al massimo qualche riga per processo).
fn status() {
    static LAST: AtomicU32 = AtomicU32::new(0);
    static LINES: AtomicU32 = AtomicU32::new(0);
    let (fx, pass) = (N_FX.load(Ordering::Relaxed), N_PASS.load(Ordering::Relaxed));
    if ACTIVE.load(Ordering::Relaxed) == 0 || fx.wrapping_add(pass) == LAST.load(Ordering::Relaxed) || LINES.load(Ordering::Relaxed) >= 6 {
        return;
    }
    LAST.store(fx.wrapping_add(pass), Ordering::Relaxed);
    LINES.fetch_add(1, Ordering::Relaxed);
    note(&format!(
        "lavoro: {fx} blocchi cambiati, {pass} lasciati com'erano, acceso {}, rotto {}, tono {}",
        ON.load(Ordering::Relaxed),
        BROKEN.load(Ordering::Relaxed),
        PITCH.load(Ordering::Relaxed)
    ));
}

/// Legge le regolazioni e aspetta che cambino (al massimo 10 s, poi rilegge comunque).
fn watch() {
    unsafe {
        let ev = CreateEventW(None, false, false, None).unwrap_or_default();
        loop {
            let mut k = HKEY::default();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, KEY, 0, KEY_READ | KEY_NOTIFY | KEY_WOW64_64KEY, &mut k).is_err() {
                ON.store(false, Ordering::Relaxed);
                GEN.fetch_add(1, Ordering::Release);
                std::thread::sleep(std::time::Duration::from_secs(5));
                continue;
            }
            loop {
                read_params(k);
                heartbeat();
                status();
                if ev.is_invalid() || RegNotifyChangeKeyValue(k, false, REG_NOTIFY_CHANGE_LAST_SET, ev, true).is_err() {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    break;
                }
                if WaitForSingleObject(ev, 10_000) != WAIT_OBJECT_0 {
                    // nessun avviso: rilegge comunque (la chiave potrebbe essere stata ricreata)
                    break;
                }
            }
            let _ = RegCloseKey(k);
        }
    }
}

struct State {
    voice: dsp::Voice,
    ch: usize,
    out_ch: usize,
    inp: Sample,
    out: Sample,
    gen: u32,
    /// suoni della soundboard da sommare alla voce
    pad: pad::Reader,
}

#[implement(IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects2)]
struct VoiceApo {
    /// Scritto solo in LockForProcess/UnlockForProcess, che Windows non chiama mai insieme ad
    /// APOProcess: per questo basta una cella senza lucchetti.
    st: UnsafeCell<Option<State>>,
}

fn fmt_of(t: &IAudioMediaType) -> Option<UNCOMPRESSEDAUDIOFORMAT> {
    let mut f = UNCOMPRESSEDAUDIOFORMAT::default();
    unsafe { t.GetUncompressedAudioFormat(&mut f).ok()? };
    Some(f)
}

/// Va bene qualsiasi formato non compresso (float o interi a 16/24/32 bit, quanti canali si
/// vuole): l'effetto converte da sé. Serve solo la stessa frequenza in entrata e in uscita.
fn check(what: &str, opposite: Option<&IAudioMediaType>, req: Option<&IAudioMediaType>) -> Result<IAudioMediaType> {
    let req = req.ok_or_else(|| Error::from(E_POINTER))?;
    let f = fmt_of(req).ok_or_else(|| Error::from(APOERR_FORMAT_NOT_SUPPORTED))?;
    let o = opposite.and_then(fmt_of);
    let ok = Sample::of(&f).is_some() && f.dwSamplesPerFrame > 0 && f.fFramesPerSecond >= 8000.0 && o.map(|o| o.fFramesPerSecond == f.fFramesPerSecond).unwrap_or(true);
    note(&format!("{what} {} (altro lato {}) {}", desc(&f), o.map(|o| desc(&o)).unwrap_or_else(|| "-".into()), if ok { "sì" } else { "NO" }));
    if ok {
        Ok(req.clone())
    } else {
        Err(APOERR_FORMAT_NOT_SUPPORTED.into())
    }
}

fn wcopy(dst: &mut [u16], s: &str) {
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().chain(Some(0))) {
        *d = c;
    }
}

impl VoiceApo_Impl {
    #[allow(clippy::mut_from_ref)]
    fn state(&self) -> &mut Option<State> {
        unsafe { &mut *self.st.get() }
    }
}

impl IAudioProcessingObject_Impl for VoiceApo_Impl {
    fn Reset(&self) -> Result<()> {
        if let Some(s) = self.state() {
            s.voice.reset();
        }
        Ok(())
    }

    fn GetLatency(&self) -> Result<i64> {
        Ok(match self.state() {
            Some(s) => (s.voice.latency() as f64 / s.voice_rate() * 1e7) as i64,
            None => 0,
        })
    }

    fn GetRegistrationProperties(&self) -> Result<*mut APO_REG_PROPERTIES> {
        note("proprietà chieste");
        unsafe {
            let p = CoTaskMemAlloc(std::mem::size_of::<APO_REG_PROPERTIES>()) as *mut APO_REG_PROPERTIES;
            if p.is_null() {
                return Err(E_OUTOFMEMORY.into());
            }
            p.write(APO_REG_PROPERTIES::default());
            let r = &mut *p;
            r.clsid = CLSID_VOICE;
            r.Flags = APO_FLAG_DEFAULT;
            wcopy(&mut r.szFriendlyName, "ClaylandUI - Voce");
            wcopy(&mut r.szCopyrightInfo, "ClaylandUI");
            r.u32MajorVersion = 1;
            r.u32MinorVersion = 0;
            r.u32MinInputConnections = 1;
            r.u32MaxInputConnections = 1;
            r.u32MinOutputConnections = 1;
            r.u32MaxOutputConnections = 1;
            r.u32MaxInstances = u32::MAX;
            r.u32NumAPOInterfaces = 1;
            r.iidAPOInterfaceList = [IAudioSystemEffects::IID];
            Ok(p)
        }
    }

    fn Initialize(&self, cb: u32, data: *const u8) -> Result<()> {
        let mut what = String::from("inizializzato");
        if !data.is_null() && cb as usize >= std::mem::size_of::<APOInitSystemEffects2>() {
            let i = unsafe { &*(data as *const APOInitSystemEffects2) };
            let m = i.AudioProcessingMode;
            let mode = if m == GUID::from_u128(0xC18E2F7E_933D_4965_B7D1_1EEF228D2AF3) { "predefinito" } else if m == GUID::from_u128(0x98951333_B9CD_48B1_A0A3_FF40682D73F7) { "comunicazioni" } else if m == GUID::from_u128(0x9E90EA20_B493_4FD1_A1A8_7E1361A956CF) { "raw" } else if m == GUID::from_u128(0xFC1CFC9B_B9D6_4CFA_B5E0_4BB2166878B2) { "voce" } else { "altro" };
            what = format!("inizializzato: modo {mode}{}", if i.InitializeForDiscoveryOnly.as_bool() { ", solo scoperta" } else { "" });
        } else {
            what.push_str(&format!(" (dati {cb} byte)"));
        }
        note(&what);
        Ok(())
    }

    fn IsInputFormatSupported(&self, opposite: Option<&IAudioMediaType>, req: Option<&IAudioMediaType>) -> Result<IAudioMediaType> {
        check("entrata", opposite, req)
    }

    fn IsOutputFormatSupported(&self, opposite: Option<&IAudioMediaType>, req: Option<&IAudioMediaType>) -> Result<IAudioMediaType> {
        check("uscita", opposite, req)
    }

    fn GetInputChannelCount(&self) -> Result<u32> {
        Ok(self.state().as_ref().map(|s| s.ch as u32).unwrap_or(0))
    }
}

impl State {
    fn voice_rate(&self) -> f64 {
        self.voice.rate() as f64
    }
}

impl IAudioProcessingObjectConfiguration_Impl for VoiceApo_Impl {
    fn LockForProcess(&self, nin: u32, pin: *const *const APO_CONNECTION_DESCRIPTOR, nout: u32, pout: *const *const APO_CONNECTION_DESCRIPTOR) -> Result<()> {
        if nin != 1 || nout != 1 || pin.is_null() || pout.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let get = |p: *const *const APO_CONNECTION_DESCRIPTOR| -> Result<UNCOMPRESSEDAUDIOFORMAT> {
            unsafe {
                let d = &**p;
                let t = d.pFormat.as_ref().ok_or_else(|| Error::from(E_INVALIDARG))?;
                fmt_of(t).ok_or_else(|| Error::from(APOERR_FORMAT_NOT_SUPPORTED))
            }
        };
        let (f, fo) = (get(pin)?, get(pout)?);
        note(&format!("avvio: {} -> {} (acceso {})", desc(&f), desc(&fo), ON.load(Ordering::Relaxed)));
        let (Some(inp), Some(out)) = (Sample::of(&f), Sample::of(&fo)) else {
            return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
        };
        if f.dwSamplesPerFrame == 0 || fo.dwSamplesPerFrame == 0 {
            return Err(APOERR_FORMAT_NOT_SUPPORTED.into());
        }
        start_watch();
        pad::open();
        pad::set_rate(fo.fFramesPerSecond as u32);
        let mut voice = dsp::Voice::new(f.fFramesPerSecond);
        let gen = GEN.load(Ordering::Acquire);
        voice.set_params(current());
        if self.state().is_none() {
            ACTIVE.fetch_add(1, Ordering::Relaxed);
        }
        *self.state() = Some(State { voice, ch: f.dwSamplesPerFrame as usize, out_ch: fo.dwSamplesPerFrame as usize, inp, out, gen, pad: pad::Reader::new(fo.fFramesPerSecond as u32) });
        heartbeat();
        Ok(())
    }

    fn UnlockForProcess(&self) -> Result<()> {
        if self.state().take().is_some() {
            ACTIVE.fetch_sub(1, Ordering::Relaxed);
        }
        Ok(())
    }
}

impl IAudioProcessingObjectRT_Impl for VoiceApo_Impl {
    fn APOProcess(&self, nin: u32, pin: *const *const APO_CONNECTION_PROPERTY, nout: u32, pout: *mut *mut APO_CONNECTION_PROPERTY) {
        if nin < 1 || nout < 1 || pin.is_null() || pout.is_null() {
            return;
        }
        let (inp, out) = unsafe { (&**pin, &mut **pout) };
        let frames = inp.u32ValidFrameCount as usize;
        let src = inp.pBuffer as *const u8;
        let dst = out.pBuffer as *mut u8;
        out.u32ValidFrameCount = inp.u32ValidFrameCount;
        let Some(st) = self.state() else {
            out.u32BufferFlags = inp.u32BufferFlags;
            return;
        };
        if dst.is_null() {
            return;
        }
        let (ch, och) = (st.ch, st.out_ch);
        let gen = GEN.load(Ordering::Acquire);
        if gen != st.gen {
            st.gen = gen;
            st.voice.set_params(current());
        }
        let silent = inp.u32BufferFlags == BUFFER_SILENT || src.is_null();
        if !st.voice.active() {
            // spento: passa l'audio così com'è (convertito solo se i formati sono diversi)
            if silent {
                unsafe { std::ptr::write_bytes(dst, 0, frames * och * st.out.bytes()) };
            } else if st.inp == st.out && ch == och {
                if src != dst as *const u8 {
                    unsafe { std::ptr::copy(src, dst, frames * ch * st.inp.bytes()) };
                }
            } else {
                unsafe {
                    for i in 0..frames {
                        for c in 0..och {
                            let v = st.inp.read(src, i * ch + c.min(ch - 1));
                            st.out.write(dst, i * och + c, v);
                        }
                    }
                }
            }
            out.u32BufferFlags = inp.u32BufferFlags;
            if mix_pad(st, dst, frames) {
                out.u32BufferFlags = BUFFER_VALID;
            }
            N_PASS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        N_FX.fetch_add(1, Ordering::Relaxed);
        let inv = 1.0 / ch as f32;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
            for i in 0..frames {
                let mut x = 0.0f32;
                if !silent {
                    for c in 0..ch {
                        x += st.inp.read(src, i * ch + c);
                    }
                    x *= inv;
                }
                let y = st.voice.tick(x);
                let y = if y.is_finite() { y } else { 0.0 };
                for c in 0..och {
                    st.out.write(dst, i * och + c, y);
                }
            }
        }));
        if r.is_err() {
            BROKEN.store(true, Ordering::Relaxed);
        }
        mix_pad(st, dst, frames);
        out.u32BufferFlags = BUFFER_VALID;
    }

    fn CalcInputFrames(&self, n: u32) -> u32 {
        n
    }

    fn CalcOutputFrames(&self, n: u32) -> u32 {
        n
    }
}

/// Somma all'uscita i suoni della soundboard (anche con il cambia voce spento).
#[inline]
fn mix_pad(st: &mut State, dst: *mut u8, frames: usize) -> bool {
    let (och, out) = (st.out_ch, st.out);
    st.pad.mix(frames, |i, s| unsafe {
        for c in 0..och {
            let v = out.read(dst, i * och + c) + s;
            out.write(dst, i * och + c, v.clamp(-1.0, 1.0));
        }
    })
}

impl IAudioSystemEffects_Impl for VoiceApo_Impl {}

impl IAudioSystemEffects2_Impl for VoiceApo_Impl {
    fn GetEffectsList(&self, ids: *mut *mut GUID, count: *mut u32, _event: HANDLE) -> Result<()> {
        note("lista effetti chiesta");
        unsafe {
            if !ids.is_null() {
                *ids = std::ptr::null_mut();
            }
            if !count.is_null() {
                *count = 0;
            }
        }
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory;

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Option<&IUnknown>, riid: *const GUID, ppv: *mut *mut c_void) -> Result<()> {
        unsafe {
            if ppv.is_null() {
                return Err(E_POINTER.into());
            }
            *ppv = std::ptr::null_mut();
            let iid = if riid.is_null() { GUID::zeroed() } else { *riid };
            let u: IUnknown = VoiceApo { st: UnsafeCell::new(None) }.into();
            if let Some(outer) = outer {
                // così crea gli effetti il motore audio di Windows
                if iid != IUnknown::IID {
                    return Err(CLASS_E_NOAGGREGATION.into());
                }
                let r = agg::create(outer.as_raw(), u);
                note(&format!("creato dentro il motore audio: {}", if r.is_ok() { "ok" } else { "errore" }));
                *ppv = r?;
                return Ok(());
            }
            let r = u.query(riid, ppv);
            note(&format!("creato per {iid:?}: {}", if r.is_ok() { "ok".to_string() } else { format!("errore {:08X}", r.0 as u32) }));
            r.ok()
        }
    }

    fn LockServer(&self, _lock: BOOL) -> Result<()> {
        Ok(())
    }
}

/// # Safety
/// Chiamata da COM con puntatori validi.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(clsid: *const GUID, riid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() || clsid.is_null() {
        return E_POINTER;
    }
    *ppv = std::ptr::null_mut();
    if *clsid != CLSID_VOICE {
        return CLASS_E_CLASSNOTAVAILABLE;
    }
    let f: IClassFactory = Factory.into();
    f.query(riid, ppv)
}

/// Resta caricata: il thread che guarda il registro vive quanto il processo audio.
#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    S_FALSE
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Formato audio finto (quello che il motore di Windows passerebbe all'effetto).
    #[implement(IAudioMediaType)]
    struct Fmt(UNCOMPRESSEDAUDIOFORMAT);

    impl IAudioMediaType_Impl for Fmt_Impl {
        fn IsCompressedFormat(&self) -> Result<BOOL> {
            Ok(false.into())
        }
        fn IsEqual(&self, _o: Option<&IAudioMediaType>) -> Result<u32> {
            Ok(0)
        }
        fn GetAudioFormat(&self) -> *mut windows::Win32::Media::Audio::WAVEFORMATEX {
            std::ptr::null_mut()
        }
        fn GetUncompressedAudioFormat(&self, p: *mut UNCOMPRESSEDAUDIOFORMAT) -> Result<()> {
            unsafe { *p = self.0 };
            Ok(())
        }
    }

    fn fmt(guid: GUID, ch: u32, sr: f32) -> IAudioMediaType {
        Fmt(UNCOMPRESSEDAUDIOFORMAT { guidFormatType: guid, dwSamplesPerFrame: ch, dwBytesPerSampleContainer: 4, dwValidBitsPerSample: 32, fFramesPerSecond: sr, dwChannelMask: 3 }).into()
    }

    /// Oggetto esterno minimo, come quello del motore audio: tiene l'interno e gli passa le domande.
    #[repr(C)]
    struct Outer {
        vtbl: *const IUnknown_Vtbl,
        refs: AtomicU32,
        inner: *mut c_void,
    }
    static OUTER_VT: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: o_qi, AddRef: o_add, Release: o_rel };
    unsafe extern "system" fn o_qi(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
        if *iid == IUnknown::IID {
            o_add(this);
            *ppv = this;
            return S_OK;
        }
        let inner = (*(this as *const Outer)).inner;
        ((**(inner as *const *const IUnknown_Vtbl)).QueryInterface)(inner, iid, ppv)
    }
    unsafe extern "system" fn o_add(this: *mut c_void) -> u32 {
        (*(this as *const Outer)).refs.fetch_add(1, Ordering::AcqRel) + 1
    }
    unsafe extern "system" fn o_rel(this: *mut c_void) -> u32 {
        (*(this as *const Outer)).refs.fetch_sub(1, Ordering::AcqRel) - 1
    }

    /// Come fa il motore audio: crea l'effetto dentro un oggetto suo e usa le interfacce da lì.
    #[test]
    fn creato_dentro_il_motore() {
        std::env::set_var("DI_VOICE_NO_WATCH", "1");
        unsafe {
            let mut f = std::ptr::null_mut();
            assert_eq!(DllGetClassObject(&CLSID_VOICE, &IClassFactory::IID, &mut f), S_OK);
            let factory = IClassFactory::from_raw(f);
            let mut outer = Box::new(Outer { vtbl: &OUTER_VT, refs: AtomicU32::new(1), inner: std::ptr::null_mut() });
            let op = &mut *outer as *mut Outer as *mut c_void;
            let ou = std::mem::ManuallyDrop::new(IUnknown::from_raw(op));
            // un'interfaccia diversa da IUnknown va rifiutata
            let mut p = std::ptr::null_mut();
            let ci = (Interface::vtable(&factory)).CreateInstance;
            assert!(ci(factory.as_raw(), op, &IAudioProcessingObject::IID, &mut p).is_err());
            assert_eq!(ci(factory.as_raw(), op, &IUnknown::IID, &mut p), S_OK);
            outer.inner = p;
            let apo: IAudioProcessingObject = ou.cast().unwrap();
            assert_eq!((*apo.GetRegistrationProperties().unwrap()).clsid, CLSID_VOICE);
            apo.Initialize(&[]).unwrap();
            let cfg: IAudioProcessingObjectConfiguration = apo.cast().unwrap();
            let rt: IAudioProcessingObjectRT = cfg.cast().unwrap();
            let se2: IAudioSystemEffects2 = rt.cast().unwrap();
            // dall'interfaccia si torna all'oggetto esterno
            let back: IUnknown = se2.cast().unwrap();
            assert_eq!(back.as_raw(), op);
            assert_eq!(rt.CalcInputFrames(480), 480);
            let f48 = fmt(FLOAT, 1, 48000.0);
            apo.IsInputFormatSupported(Some(&f48), Some(&f48)).unwrap();
            assert!(outer.refs.load(Ordering::Acquire) > 1);
            drop((apo, cfg, rt, se2, back));
            assert_eq!(outer.refs.load(Ordering::Acquire), 1);
            // l'esterno libera l'interno
            let iv = &**(p as *const *const IUnknown_Vtbl);
            assert_eq!((iv.Release)(p), 0);
        }
    }

    /// Come fa Windows: DllGetClassObject → CreateInstance → formato → Lock → APOProcess.
    #[test]
    fn caricato_come_windows() {
        std::env::set_var("DI_VOICE_NO_WATCH", "1");
        unsafe {
            let mut f: *mut c_void = std::ptr::null_mut();
            assert_eq!(DllGetClassObject(&CLSID_VOICE, &IClassFactory::IID, &mut f), S_OK);
            let factory = IClassFactory::from_raw(f);
            let apo: IAudioProcessingObject = factory.CreateInstance(None).unwrap();
            let props = apo.GetRegistrationProperties().unwrap();
            assert_eq!((*props).clsid, CLSID_VOICE);
            assert_eq!((*props).iidAPOInterfaceList[0], IAudioSystemEffects::IID);
            CoTaskMemFree(Some(props as *const c_void));
            // interfacce richieste a un effetto di sistema
            let _: IAudioSystemEffects = apo.cast().unwrap();
            let _: IAudioSystemEffects2 = apo.cast().unwrap();
            let rt: IAudioProcessingObjectRT = apo.cast().unwrap();
            let conf: IAudioProcessingObjectConfiguration = apo.cast().unwrap();
            // formati: float e interi sì, canali diversi sì, frequenze diverse no
            let ff = fmt(FLOAT, 2, 48000.0);
            assert!(apo.IsInputFormatSupported(&ff, &ff).is_ok());
            let pcm = fmt(PCM, 2, 48000.0);
            assert!(apo.IsInputFormatSupported(None, &pcm).is_ok());
            let pcm16: IAudioMediaType = Fmt(UNCOMPRESSEDAUDIOFORMAT { guidFormatType: PCM, dwSamplesPerFrame: 1, dwBytesPerSampleContainer: 2, dwValidBitsPerSample: 16, fFramesPerSecond: 16000.0, dwChannelMask: 4 }).into();
            assert!(apo.IsInputFormatSupported(None, &pcm16).is_ok());
            assert!(apo.IsOutputFormatSupported(&fmt(FLOAT, 1, 48000.0), &ff).is_ok());
            assert!(apo.IsOutputFormatSupported(&fmt(FLOAT, 2, 44100.0), &ff).is_err());
            apo.Initialize(&[]).unwrap();
            // collegamento: 480 campioni stereo per blocco (10 ms), elaborazione sul posto
            let mut buf = vec![0.0f32; 480 * 2];
            let desc = APO_CONNECTION_DESCRIPTOR { Type: APO_CONNECTION_BUFFER_TYPE(0), pBuffer: buf.as_mut_ptr() as usize, u32MaxFrameCount: 480, pFormat: std::mem::ManuallyDrop::new(Some(ff.clone())), u32Signature: 0 };
            let pd: *const APO_CONNECTION_DESCRIPTOR = &desc;
            conf.LockForProcess(&[pd], &[pd]).unwrap();
            let run = |rt: &IAudioProcessingObjectRT, buf: &mut Vec<f32>, t0: usize| -> f32 {
                for i in 0..480 {
                    let t = (t0 + i) as f32 / 48000.0;
                    let v = 0.3 * (2.0 * std::f32::consts::PI * 220.0 * t).sin();
                    buf[2 * i] = v;
                    buf[2 * i + 1] = v;
                }
                let before = buf.clone();
                let mut p = APO_CONNECTION_PROPERTY { pBuffer: buf.as_mut_ptr() as usize, u32ValidFrameCount: 480, u32BufferFlags: BUFFER_VALID, u32Signature: 0 };
                let pp: *const APO_CONNECTION_PROPERTY = &p;
                let mut po: *mut APO_CONNECTION_PROPERTY = &mut p;
                rt.APOProcess(1, &pp, 1, &mut po);
                assert_eq!(p.u32ValidFrameCount, 480);
                before.iter().zip(buf.iter()).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
            };
            set_params_for_test(None);
            assert_eq!(run(&rt, &mut buf, 0), 0.0, "spento deve lasciare l'audio uguale");
            set_params_for_test(Some(dsp::PRESETS[0].1));
            let mut diff = 0.0f32;
            for b in 1..60 {
                diff = diff.max(run(&rt, &mut buf, b * 480));
            }
            assert!(diff > 0.05, "acceso deve cambiare l'audio ({diff})");
            assert!(buf.iter().all(|v| v.is_finite() && v.abs() <= 1.0));
            assert!(apo.GetLatency().unwrap() > 0);
            // canali uguali in uscita
            assert!(buf.chunks(2).all(|c| c[0] == c[1]));
            conf.UnlockForProcess().unwrap();
            assert_eq!(ACTIVE.load(Ordering::Relaxed), 0);
            set_params_for_test(None);
            std::mem::ManuallyDrop::into_inner(desc.pFormat);
        }
    }

    /// Microfono che arriva in interi a 16 bit: conversione avanti e indietro senza perdite.
    #[test]
    fn interi_16_bit() {
        for v in [-1.0f32, -0.5, 0.0, 0.25, 0.999] {
            let mut b = [0u8; 4];
            unsafe {
                Sample::I16.write(b.as_mut_ptr(), 0, v);
                assert!((Sample::I16.read(b.as_ptr(), 0) - v).abs() < 1e-4);
                Sample::I24.write(b.as_mut_ptr(), 0, v);
                assert!((Sample::I24.read(b.as_ptr(), 0) - v).abs() < 1e-6);
                Sample::I32.write(b.as_mut_ptr(), 0, v);
                assert!((Sample::I32.read(b.as_ptr(), 0) - v).abs() < 1e-6);
            }
        }
    }
}
