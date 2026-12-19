//! "Ascolto di prova": il microfono, già passato dal cambia voce di Windows, mandato nelle cuffie.
//!
//! Si legge il microfono come una qualsiasi app (Discord, OBS), quindi con l'effetto già applicato,
//! e lo si suona sull'uscita predefinita con poca attesa (~30-50 ms).
//! Molti microfoni USB (es. fifine) rimandano già in cuffia la voce "vera" dall'hardware: mentre
//! si ascolta quella via la si spegne, altrimenti si sentirebbero due voci; alla fine si riaccende.
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;

static RUN: AtomicBool = AtomicBool::new(false);
static THREAD: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Si sta ascoltando adesso.
pub fn active() -> bool {
    RUN.load(Ordering::Relaxed)
}

/// Ultimo problema (da mostrare una volta nelle Impostazioni).
pub fn take_error() -> Option<String> {
    ERROR.lock().ok()?.take()
}

/// Comincia ad ascoltare il microfono `mic` (GUID come nel registro) o, senza, quello predefinito.
pub fn start(mic: Option<String>) {
    if active() {
        return;
    }
    stop();
    RUN.store(true, Ordering::Relaxed);
    let h = std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        if let Err(e) = run(mic) {
            if let Ok(mut g) = ERROR.lock() {
                *g = Some(e);
            }
        }
        RUN.store(false, Ordering::Relaxed);
    });
    if let Ok(mut t) = THREAD.lock() {
        *t = Some(h);
    }
}

/// Smette di ascoltare e rimette la voce dell'hardware nelle cuffie.
pub fn stop() {
    RUN.store(false, Ordering::Relaxed);
    let h = THREAD.lock().ok().and_then(|mut t| t.take());
    if let Some(h) = h {
        let _ = h.join();
    }
}

/// Se l'app si era chiusa di colpo mentre si ascoltava, la voce dell'hardware era rimasta spenta.
pub fn recover() {
    let Some(dev) = crate::sys::setting("ListenSidetone").filter(|s| !s.is_empty()) else { return };
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        if let Ok(en) = CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL) {
            if let Ok(d) = en.GetDevice(&HSTRING::from(dev.as_str())) {
                for m in sidetone_mutes(&d) {
                    let _ = m.SetMute(false, None);
                }
            }
        }
    }
    crate::sys::set_setting("ListenSidetone", "");
}

#[derive(Clone, Copy)]
struct Fmt {
    ch: usize,
    rate: u32,
    float: bool,
    bits: u16,
}

unsafe fn fmt_of(p: *const WAVEFORMATEX) -> Option<Fmt> {
    let f = &*p;
    let tag = f.wFormatTag;
    let sub = if tag == 0xFFFE { (*(p as *const WAVEFORMATEXTENSIBLE)).SubFormat.data1 as u16 } else { tag };
    let float = sub == 3;
    let bits = f.wBitsPerSample;
    if !(float && bits == 32) && !(sub == 1 && (bits == 16 || bits == 32)) {
        return None;
    }
    Some(Fmt { ch: f.nChannels.max(1) as usize, rate: f.nSamplesPerSec, float, bits })
}

fn run(mic: Option<String>) -> std::result::Result<(), String> {
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).map_err(|_| "Audio di Windows non disponibile")?;
        let cap_dev = match &mic {
            Some(g) => en.GetDevice(&HSTRING::from(format!("{{0.0.1.00000000}}.{g}"))),
            None => en.GetDefaultAudioEndpoint(eCapture, eConsole),
        }
        .map_err(|_| "Microfono non trovato")?;
        let out_dev = en.GetDefaultAudioEndpoint(eRender, eConsole).map_err(|_| "Nessuna uscita audio")?;

        let cap: IAudioClient = cap_dev.Activate(CLSCTX_ALL, None).map_err(|_| "Microfono non disponibile")?;
        let out: IAudioClient = out_dev.Activate(CLSCTX_ALL, None).map_err(|_| "Cuffie non disponibili")?;
        let cf_p = cap.GetMixFormat().map_err(|_| "Microfono non disponibile")?;
        let of_p = out.GetMixFormat().map_err(|_| "Cuffie non disponibili")?;
        let (cf, of) = (fmt_of(cf_p), fmt_of(of_p));
        let init = (|| {
            cap.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_EVENTCALLBACK, 100_000, 0, cf_p, None)?;
            out.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, 400_000, 0, of_p, None)
        })();
        CoTaskMemFree(Some(cf_p as *const _));
        CoTaskMemFree(Some(of_p as *const _));
        let (Some(cf), Some(of)) = (cf, of) else { return Err("Formato audio non supportato".into()) };
        if init.is_err() {
            return Err("Il microfono o le cuffie sono usati in modo esclusivo da un'altra app".into());
        }
        let ev = CreateEventW(None, false, false, None).map_err(|_| "Errore interno")?;
        let _ = cap.SetEventHandle(ev);
        let cc: IAudioCaptureClient = cap.GetService().map_err(|_| "Microfono non disponibile")?;
        let rc: IAudioRenderClient = out.GetService().map_err(|_| "Cuffie non disponibili")?;
        let obuf = out.GetBufferSize().unwrap_or(0);

        // la voce "vera" che l'hardware manda in cuffia: spenta mentre si ascolta
        let muted: Vec<IAudioMute> = sidetone_mutes(&out_dev).into_iter().filter(|m| m.GetMute().map(|b| !b.as_bool()).unwrap_or(false)).collect();
        if !muted.is_empty() {
            if let Ok(id) = out_dev.GetId() {
                crate::sys::set_setting("ListenSidetone", &id.to_string().unwrap_or_default());
                CoTaskMemFree(Some(id.0 as *const _));
            }
            for m in &muted {
                let _ = m.SetMute(true, None);
            }
        }

        let mut task = 0u32;
        let mm = AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task).ok();

        let ratio = cf.rate as f64 / of.rate as f64;
        let max_lat = (of.rate as usize) * 50 / 1000; // oltre 50 ms si butta il vecchio
        let mut inb: Vec<f32> = Vec::with_capacity(4096);
        let mut t = 0.0f64;
        let mut q: VecDeque<f32> = VecDeque::with_capacity(8192);
        let _ = cap.Start();
        let _ = out.Start();
        while RUN.load(Ordering::Relaxed) {
            if WaitForSingleObject(ev, 200) != WAIT_OBJECT_0 {
                continue;
            }
            // microfono -> mono
            while cc.GetNextPacketSize().unwrap_or(0) > 0 {
                let mut data: *mut u8 = std::ptr::null_mut();
                let mut n = 0u32;
                let mut flags = 0u32;
                if cc.GetBuffer(&mut data, &mut n, &mut flags, None, None).is_err() {
                    break;
                }
                let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
                for i in 0..n as usize {
                    let mut s = 0.0f32;
                    if !silent {
                        for c in 0..cf.ch {
                            s += read(data, i * cf.ch + c, &cf);
                        }
                        s /= cf.ch as f32;
                    }
                    inb.push(s);
                }
                let _ = cc.ReleaseBuffer(n);
            }
            // stessa frequenza delle cuffie (interpolazione lineare)
            while t + 1.0 < inb.len() as f64 {
                let k = t as usize;
                let f = (t - k as f64) as f32;
                q.push_back(inb[k] + (inb[k + 1] - inb[k]) * f);
                t += ratio;
            }
            let used = (t as usize).min(inb.len());
            inb.drain(..used);
            t -= used as f64;
            // cuffie: poca attesa, il vecchio si scarta
            let pad = out.GetCurrentPadding().unwrap_or(obuf) as usize;
            if q.len() + pad > max_lat {
                let drop = (q.len() + pad - max_lat).min(q.len());
                q.drain(..drop);
            }
            let n = q.len().min((obuf as usize).saturating_sub(pad));
            if n == 0 {
                continue;
            }
            if let Ok(p) = rc.GetBuffer(n as u32) {
                for i in 0..n {
                    let s = q.pop_front().unwrap_or(0.0).clamp(-1.0, 1.0);
                    for c in 0..of.ch {
                        write(p, i * of.ch + c, &of, s);
                    }
                }
                let _ = rc.ReleaseBuffer(n as u32, 0);
            }
        }
        let _ = cap.Stop();
        let _ = out.Stop();
        if let Some(h) = mm {
            let _ = AvRevertMmThreadCharacteristics(h);
        }
        for m in &muted {
            let _ = m.SetMute(false, None);
        }
        if !muted.is_empty() {
            crate::sys::set_setting("ListenSidetone", "");
        }
        let _ = CloseHandle(ev);
        Ok(())
    }
}

#[inline]
unsafe fn read(p: *const u8, i: usize, f: &Fmt) -> f32 {
    if f.float {
        *(p as *const f32).add(i)
    } else if f.bits == 16 {
        *(p as *const i16).add(i) as f32 / 32768.0
    } else {
        *(p as *const i32).add(i) as f32 / 2147483648.0
    }
}

#[inline]
unsafe fn write(p: *mut u8, i: usize, f: &Fmt, s: f32) {
    if f.float {
        *(p as *mut f32).add(i) = s;
    } else if f.bits == 16 {
        *(p as *mut i16).add(i) = (s * 32767.0) as i16;
    } else {
        *(p as *mut i32).add(i) = (s as f64 * 2147483647.0) as i32;
    }
}

/// Gli interruttori "muto" del ritorno del microfono dentro la scheda audio delle cuffie:
/// quelli dopo il punto in cui l'audio del PC e il microfono si sommano, sul ramo che parte
/// da un ingresso fisico (il microfono), non da quello del PC.
fn sidetone_mutes(dev: &IMMDevice) -> Vec<IAudioMute> {
    let mut out = Vec::new();
    unsafe {
        let Ok(topo) = dev.Activate::<IDeviceTopology>(CLSCTX_ALL, None) else { return out };
        let Ok(c) = topo.GetConnector(0) else { return out };
        let Ok(other) = c.GetConnectedTo() else { return out };
        let Ok(part) = other.cast::<IPart>() else { return out };
        let mut seen = Vec::new();
        walk(&part, false, &mut seen, &mut out, 0);
    }
    out
}

unsafe fn incoming(p: &IPart) -> Vec<IPart> {
    let mut v = Vec::new();
    if let Ok(l) = p.EnumPartsIncoming() {
        for i in 0..l.GetCount().unwrap_or(0) {
            if let Ok(q) = l.GetPart(i) {
                v.push(q);
            }
        }
    }
    v
}

unsafe fn walk(p: &IPart, after_mix: bool, seen: &mut Vec<u32>, out: &mut Vec<IAudioMute>, depth: u32) {
    let id = p.GetLocalId().unwrap_or(u32::MAX);
    if depth > 24 || seen.contains(&id) {
        return;
    }
    seen.push(id);
    let ins = incoming(p);
    if after_mix && from_physical(p, 0) {
        let mut raw: *mut core::ffi::c_void = std::ptr::null_mut();
        if p.Activate(CLSCTX_ALL.0, &IAudioMute::IID, Some(&mut raw)).is_ok() && !raw.is_null() {
            out.push(IAudioMute::from_raw(raw));
        }
    }
    let mix = after_mix || ins.len() > 1;
    for q in &ins {
        walk(q, mix, seen, out, depth + 1);
    }
}

/// Il ramo risale a un ingresso fisico (microfono, linea), non all'audio che arriva dal PC.
unsafe fn from_physical(p: &IPart, depth: u32) -> bool {
    if depth > 24 {
        return false;
    }
    if p.GetPartType().map(|t| t == Connector).unwrap_or(false) {
        if let Ok(c) = p.cast::<IConnector>() {
            if let Ok(t) = c.GetType() {
                return t != ConnectorType::Software_IO && t != ConnectorType::Software_Fixed && t != ConnectorType::Network;
            }
        }
    }
    incoming(p).iter().any(|q| from_physical(q, depth + 1))
}
