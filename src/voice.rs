//! Cambia voce: mette l'effetto di ClaylandUI (clay_voice.dll, dentro questo .exe) sul
//! microfono vero, come fa Equalizer APO, e ne regola tono, timbro, radio, eco e volume.
//!
//! Installare o togliere l'effetto tocca chiavi di sistema: lo fa una copia di questo programma
//! avviata come amministratore (`--voice-install <id>`, `--voice-remove <id>`,
//! `--voice-remove-all`). I valori originali del microfono vengono salvati prima e rimessi al
//! loro posto quando si toglie l'effetto. Ogni passo finisce in %ProgramData%\ClaylandUI\voce.log.
use std::io::Write as _;
use std::path::PathBuf;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::System::Registry::*;

pub const CLSID: &str = "{7D1E3A52-6B4C-4F0E-9C2A-5D8B1F3E6A47}";
const DLL_NAME: &str = "clay_voice.dll";

static DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/clay_voice.dll"));

const CAPTURE: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\MMDevices\\Audio\\Capture";
const VOICE_KEY: &str = "SOFTWARE\\ClaylandUI\\Voice";
const STATE_KEY: &str = "SOFTWARE\\ClaylandUI\\Voice\\Stato";
const BACKUP_KEY: &str = "SOFTWARE\\ClaylandUI\\VoiceBackup";
/// Senza questo Windows carica nel servizio audio solo effetti firmati da Microsoft o dai produttori.
const AUDIO_KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Audio";
const UNPROTECTED: &str = "DisableProtectedAudioDG";
/// Valore che c'era prima di noi (u32::MAX = non c'era), per rimetterlo quando si toglie l'effetto.
const UNPROTECTED_BACKUP: &str = "__AudioProtetto";
/// effetto "di flusso" (SFX) dell'endpoint, la sua versione "composita" (Windows 10 1709+)
/// e le modalità in cui si applica
const PK_SFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},5";
const PK_SFX_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13";
const PK_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},5";
/// Effetto "di endpoint": lo mettevano la 1.3.10; ora si toglie (Windows ne ignora l'uscita).
const PK_EFX: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},7";
const PK_EFX_COMPOSITE: &str = "{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},15";
const PK_EFX_MODES: &str = "{d3993a3f-99c2-4402-b5ec-a92a0367664b},6";
/// Tutti i valori che tocchiamo in FxProperties (salvati prima, rimessi da "Togli").
const FX_KEYS: [&str; 6] = [PK_SFX, PK_SFX_COMPOSITE, PK_MODES, PK_EFX, PK_EFX_COMPOSITE, PK_EFX_MODES];
/// "Disattiva miglioramenti audio" (nelle proprietà dell'endpoint)
/// Pacchetto di effetti di Windows (Voice Clarity): se c'è, Windows usa solo quello e ignora il nostro.
const PK_PACK: &str = "{9e6136e0-57ab-4949-b57a-3627be142855},100";
/// Il microfono permette il flusso "RAW" (salta tutti gli effetti: lo usa Discord).
const PK_RAW: &str = "{8943b373-388c-4395-b557-bc6dbaffafdb},2";
/// Modalità esclusiva permessa / con priorità (anche questa salta gli effetti).
const PK_EXCL: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},3";
const PK_EXCL_PRIO: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},4";
const PK_NOFX: &str = "{1da5d803-d492-4edd-8c23-e0c0ffee7f0e},5";
const PK_NAME: &str = "{a45c254e-df1c-4efd-8020-67d146a850e0},2";
const PK_DEVICE: &str = "{b3f8fa53-0004-438e-9003-51a46e139bfc},6";
/// modalità: predefinita, comunicazioni (Discord, Teams…), voce, multimediale, film, notifiche
const MODES: [&str; 6] = [
    "{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}",
    "{98951333-B9CD-48B1-A0A3-FF40682D73F7}",
    "{FC1CFC9B-B9D6-4CFA-B5E0-4BB2166878B2}",
    "{4780004E-7133-41D8-8C74-660DADD2C0EE}",
    "{B26FEB0D-EC94-477C-9494-D1AB8E753F6E}",
    "{9CF2A70B-F377-403B-BD6B-360863E0355C}",
];
const APO_IFACE: &str = "{5FA00F27-ADD6-499A-8A9D-6B98521FA75B}";

/// L'effetto è incluso in questa versione del programma.
pub fn available() -> bool {
    !DLL.is_empty()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mic {
    /// GUID dell'endpoint, es. {32492d66-...}
    pub id: String,
    pub name: String,
    pub device: String,
    pub installed: bool,
    pub default: bool,
}

// ---------- regolazioni ----------

/// Regolazioni della voce (le stesse dell'effetto).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Set {
    pub on: bool,
    /// semitoni −12..12
    pub pitch: f32,
    /// semitoni −12..12
    pub formant: f32,
    pub robot: bool,
    /// 0..1
    pub radio: f32,
    /// 0..1
    pub echo: f32,
    /// dB −12..12
    pub gain: f32,
}

const fn pr(pitch: f32, formant: f32, robot: bool, radio: f32, echo: f32) -> Set {
    Set { on: true, pitch, formant, robot, radio, echo, gain: 0.0 }
}

/// Voci pronte (uguali a quelle dell'effetto).
pub const PRESETS: [(&str, Set); 7] = [
    ("Profonda", pr(-5.0, -2.5, false, 0.0, 0.0)),
    ("Acuta", pr(5.0, 2.5, false, 0.0, 0.0)),
    ("Bambino", pr(8.0, 4.5, false, 0.0, 0.0)),
    ("Gigante", pr(-9.0, -5.0, false, 0.0, 0.15)),
    ("Robot", pr(0.0, -0.5, true, 0.0, 0.0)),
    ("Radio", pr(0.0, 0.0, false, 1.0, 0.0)),
    ("Caverna", pr(-2.0, -1.0, false, 0.0, 0.7)),
];

impl Set {
    /// Stessa voce (l'interruttore non conta).
    pub fn same(&self, o: &Set) -> bool {
        let c = |a: f32, b: f32| (a - b).abs() < 0.051;
        c(self.pitch, o.pitch) && c(self.formant, o.formant) && self.robot == o.robot && c(self.radio, o.radio) && c(self.echo, o.echo) && c(self.gain, o.gain)
    }

    fn encode(&self) -> String {
        format!("{}|{:.2}|{:.2}|{}|{:.2}|{:.2}|{:.1}", self.on as u8, self.pitch, self.formant, self.robot as u8, self.radio, self.echo, self.gain)
    }

    fn decode(s: &str) -> Option<Set> {
        let v: Vec<&str> = s.split('|').collect();
        if v.len() != 7 {
            return None;
        }
        let f = |i: usize, lo: f32, hi: f32| v[i].trim().parse::<f32>().ok().filter(|x| x.is_finite()).map(|x| x.clamp(lo, hi));
        Some(Set { on: v[0] == "1", pitch: f(1, -12.0, 12.0)?, formant: f(2, -12.0, 12.0)?, robot: v[3] == "1", radio: f(4, 0.0, 1.0)?, echo: f(5, 0.0, 1.0)?, gain: f(6, -12.0, 12.0)? })
    }
}

/// Regolazioni scelte (quelle dell'utente; l'effetto le riceve da `set`).
pub fn get() -> Set {
    crate::sys::setting("Voce").and_then(|s| Set::decode(&s)).unwrap_or(Set { on: true, ..PRESETS[0].1 })
}

/// Salva le regolazioni e le passa all'effetto, che le applica in un attimo.
/// false se l'effetto non è ancora installato.
pub fn set(v: &Set) -> bool {
    crate::sys::set_setting("Voce", &v.encode());
    push(v)
}

fn push(v: &Set) -> bool {
    let Some(k) = open(VOICE_KEY, KEY_SET_VALUE) else { return false };
    let c = |x: f32| ((x * 100.0).round() as i32) as u32;
    let ok = set_dword(k, "On", v.on as u32)
        & set_dword(k, "Pitch", c(v.pitch))
        & set_dword(k, "Formant", c(v.formant))
        & set_dword(k, "Robot", v.robot as u32)
        & set_dword(k, "Radio", c(v.radio))
        & set_dword(k, "Echo", c(v.echo))
        & set_dword(k, "Gain", c(v.gain));
    close(k);
    ok
}

/// Voci salvate dall'utente (nome, regolazioni).
pub fn saved() -> Vec<(String, Set)> {
    let mut v: Vec<(String, Set)> = crate::sys::settings_with_prefix("VoceSalvata:")
        .into_iter()
        .filter_map(|(n, s)| Some((n.trim_start_matches("VoceSalvata:").to_string(), Set::decode(&s)?)))
        .collect();
    v.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
    v
}

pub fn save_preset(name: &str, v: &Set) {
    crate::sys::set_setting(&format!("VoceSalvata:{name}"), &Set { on: true, ..*v }.encode());
}

pub fn delete_preset(name: &str) {
    crate::sys::delete_setting(&format!("VoceSalvata:{name}"));
}

/// Windows sta usando l'effetto adesso (qualche app ascolta il microfono).
pub fn in_use() -> bool {
    let Some(k) = open(STATE_KEY, KEY_READ) else { return false };
    let t = get_dword(k, "InUso");
    close(k);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    t.is_some_and(|t| now.saturating_sub(t as u64) < 25)
}

/// Ultimo errore dell'installazione (dal registro dell'utente).
pub fn take_error() -> Option<String> {
    let e = crate::sys::setting("VoiceError");
    crate::sys::delete_setting("VoiceError");
    e
}

fn log(msg: &str) {
    let dir = std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\ProgramData")).join("ClaylandUI");
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("voce.log")) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

// ---------- registro (HKLM, vista a 64 bit) ----------

fn h(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn open(path: &str, access: REG_SAM_FLAGS) -> Option<HKEY> {
    unsafe {
        let mut k = HKEY::default();
        RegOpenKeyExW(HKEY_LOCAL_MACHINE, &h(path), 0, access | KEY_WOW64_64KEY, &mut k).is_ok().then_some(k)
    }
}

fn create(path: &str, sa: Option<*const SECURITY_ATTRIBUTES>) -> Option<HKEY> {
    unsafe {
        let mut k = HKEY::default();
        RegCreateKeyExW(HKEY_LOCAL_MACHINE, &h(path), 0, None, REG_OPTION_NON_VOLATILE, KEY_READ | KEY_WRITE | KEY_WOW64_64KEY, sa, &mut k, None).is_ok().then_some(k)
    }
}

fn close(k: HKEY) {
    unsafe {
        let _ = RegCloseKey(k);
    }
}

fn get_sz(k: HKEY, name: &str) -> Option<String> {
    unsafe {
        let mut buf = [0u16; 1024];
        let mut size = (buf.len() * 2) as u32;
        RegGetValueW(k, None, &h(name), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)).ok().ok()?;
        let n = (size as usize / 2).saturating_sub(1);
        Some(String::from_utf16_lossy(&buf[..n]))
    }
}

fn get_dword(k: HKEY, name: &str) -> Option<u32> {
    unsafe {
        let mut v = 0u32;
        let mut size = 4u32;
        RegGetValueW(k, None, &h(name), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut _), Some(&mut size)).ok().ok()?;
        Some(v)
    }
}

fn set_raw(k: HKEY, name: &str, ty: REG_VALUE_TYPE, data: &[u8]) -> bool {
    unsafe { RegSetValueExW(k, &h(name), 0, ty, Some(data)).is_ok() }
}

fn wide_bytes(s: &str, multi: bool) -> Vec<u8> {
    let mut w: Vec<u16> = s.encode_utf16().collect();
    w.push(0);
    if multi {
        w.push(0);
    }
    w.iter().flat_map(|c| c.to_le_bytes()).collect()
}

fn multi(items: &[&str]) -> Vec<u8> {
    let mut w: Vec<u16> = Vec::new();
    for s in items {
        w.extend(s.encode_utf16());
        w.push(0);
    }
    w.push(0);
    w.iter().flat_map(|c| c.to_le_bytes()).collect()
}

fn set_sz(k: HKEY, name: &str, v: &str) -> bool {
    set_raw(k, name, REG_SZ, &wide_bytes(v, false))
}

fn set_dword(k: HKEY, name: &str, v: u32) -> bool {
    set_raw(k, name, REG_DWORD, &v.to_le_bytes())
}

fn get_raw(k: HKEY, name: &str) -> Option<(REG_VALUE_TYPE, Vec<u8>)> {
    unsafe {
        let mut ty = REG_VALUE_TYPE::default();
        let mut len = 0u32;
        let n = h(name);
        RegQueryValueExW(k, &n, None, Some(&mut ty), None, Some(&mut len)).ok().ok()?;
        let mut buf = vec![0u8; len as usize];
        RegQueryValueExW(k, &n, None, Some(&mut ty), Some(buf.as_mut_ptr()), Some(&mut len)).ok().ok()?;
        buf.truncate(len as usize);
        Some((ty, buf))
    }
}

fn delete_value(k: HKEY, name: &str) {
    unsafe {
        let _ = RegDeleteValueW(k, &h(name));
    }
}

fn subkeys(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(k) = open(path, KEY_READ) else { return out };
    unsafe {
        let mut i = 0;
        loop {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(k, i, PWSTR(name.as_mut_ptr()), &mut len, None, PWSTR::null(), None, None).is_err() {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
            i += 1;
        }
    }
    close(k);
    out
}

fn delete_tree(path: &str) {
    unsafe {
        let _ = RegDeleteTreeW(HKEY_LOCAL_MACHINE, &h(path));
        let _ = RegDeleteKeyExW(HKEY_LOCAL_MACHINE, &h(path), KEY_WOW64_64KEY.0, 0);
    }
}

// ---------- stato ----------

fn installed_on(id: &str) -> bool {
    open(&format!("{CAPTURE}\\{id}\\FxProperties"), KEY_READ).map(|k| {
        let ours = |name| get_sz(k, name).is_some_and(|v| v.eq_ignore_ascii_case(CLSID));
        let r = ours(PK_EFX) || ours(PK_SFX);
        close(k);
        r
    }) == Some(true)
}

/// GUID del microfono predefinito di Windows.
fn default_mic() -> Option<String> {
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    unsafe {
        let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let d = en.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?;
        let id = d.GetId().ok()?;
        let s = id.to_string().ok();
        CoTaskMemFree(Some(id.0 as *const _));
        s.and_then(|s| s.rsplit('.').next().map(|g| g.to_string()))
    }
}

/// Microfoni collegati, col predefinito per primo.
pub fn mics() -> Vec<Mic> {
    let def = default_mic();
    let mut v: Vec<Mic> = subkeys(CAPTURE)
        .into_iter()
        .filter_map(|id| {
            let k = open(&format!("{CAPTURE}\\{id}"), KEY_READ)?;
            let state = get_dword(k, "DeviceState");
            close(k);
            if state != Some(1) {
                return None;
            }
            let (name, device) = match open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_READ) {
                Some(p) => {
                    let r = (get_sz(p, PK_NAME).unwrap_or_else(|| "Microfono".into()), get_sz(p, PK_DEVICE).unwrap_or_default());
                    close(p);
                    r
                }
                None => ("Microfono".into(), String::new()),
            };
            Some(Mic { installed: installed_on(&id), default: def.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&id)), id, name, device })
        })
        .collect();
    v.sort_by_key(|m| !m.default);
    v
}

/// L'effetto è attivo su almeno un microfono.
pub fn installed_any() -> bool {
    subkeys(CAPTURE).iter().any(|id| installed_on(id))
}

// ---------- installazione (come amministratore) ----------

fn dll_path() -> PathBuf {
    crate::sys::install_dir_for(true).join(DLL_NAME)
}

/// Scrive la DLL in Programmi; se quella vecchia è in uso la sposta da parte.
/// true se il file è cambiato.
pub fn write_dll() -> std::result::Result<bool, String> {
    let p = dll_path();
    if std::fs::read(&p).map(|b| b == DLL).unwrap_or(false) {
        return Ok(false);
    }
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if std::fs::write(&p, DLL).is_ok() {
        return Ok(true);
    }
    // in uso dal servizio audio: si rinomina (permesso anche se caricata) e si cancella al riavvio
    let old = p.with_extension(format!("{}.old", std::process::id()));
    std::fs::rename(&p, &old).map_err(|e| format!("Non riesco a sostituire {DLL_NAME} ({e})"))?;
    unsafe {
        use windows::Win32::Storage::FileSystem::*;
        let _ = MoveFileExW(&HSTRING::from(old.as_os_str()), None, MOVEFILE_DELAY_UNTIL_REBOOT);
    }
    std::fs::write(&p, DLL).map_err(|e| format!("Non riesco a scrivere {DLL_NAME} ({e})"))?;
    Ok(true)
}

fn register() -> std::result::Result<(), String> {
    let path = dll_path().display().to_string();
    let err = || "Non riesco a registrare l'effetto (servono i permessi di amministratore)".to_string();
    let k = create(&format!("SOFTWARE\\Classes\\CLSID\\{CLSID}"), None).ok_or_else(err)?;
    set_sz(k, "", "ClaylandUI - Voce");
    close(k);
    let k = create(&format!("SOFTWARE\\Classes\\CLSID\\{CLSID}\\InprocServer32"), None).ok_or_else(err)?;
    set_sz(k, "", &path);
    set_sz(k, "ThreadingModel", "Both");
    close(k);
    let k = create(&format!("SOFTWARE\\Classes\\AudioEngine\\AudioProcessingObjects\\{CLSID}"), None).ok_or_else(err)?;
    set_sz(k, "FriendlyName", "ClaylandUI - Voce");
    set_sz(k, "Copyright", "ClaylandUI");
    for (n, v) in [("MajorVersion", 1u32), ("MinorVersion", 0), ("Flags", 14), ("MinInputConnections", 1), ("MaxInputConnections", 1), ("MinOutputConnections", 1), ("MaxOutputConnections", 1), ("MaxInstances", u32::MAX), ("NumAPOInterfaces", 1)] {
        set_dword(k, n, v);
    }
    set_sz(k, "APOInterface0", APO_IFACE);
    close(k);
    allow_unsigned();
    // chiave delle regolazioni: la scrive l'utente, la legge il servizio audio, che scrive in
    // Stato quando lavora. I permessi si rimettono ogni volta (anche se la chiave c'era già).
    let sddl = w!("D:P(A;OICI;KA;;;SY)(A;OICI;KA;;;BA)(A;OICI;KRKW;;;BU)(A;OICI;KRKW;;;LS)(A;OICI;KR;;;WD)(A;OICI;KR;;;AC)");
    unsafe {
        let mut psd = PSECURITY_DESCRIPTOR::default();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(sddl, SDDL_REVISION_1, &mut psd, None).is_ok() {
            let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: psd.0, bInheritHandle: false.into() };
            for path in [VOICE_KEY, STATE_KEY] {
                match create(path, Some(&sa)) {
                    Some(k) => {
                        let mut kk = HKEY::default();
                        if RegOpenKeyExW(HKEY_LOCAL_MACHINE, &h(path), 0, KEY_ALL_ACCESS | KEY_WOW64_64KEY, &mut kk).is_ok() {
                            let _ = RegSetKeySecurity(kk, DACL_SECURITY_INFORMATION, psd);
                            close(kk);
                        }
                        close(k);
                    }
                    None => log(&format!("non riesco a creare {path}")),
                }
            }
            let _ = LocalFree(HLOCAL(psd.0));
        }
    }
    push(&get());
    Ok(())
}

/// Lascia caricare al servizio audio il nostro effetto (non firmato), come fanno gli equalizzatori.
/// Ritorna true se il valore è cambiato (serve riavviare l'audio).
fn allow_unsigned() -> bool {
    let Some(a) = open(AUDIO_KEY, KEY_READ | KEY_SET_VALUE).or_else(|| create(AUDIO_KEY, None)) else {
        log("non riesco ad aprire le impostazioni audio di Windows");
        return false;
    };
    let cur = get_dword(a, UNPROTECTED);
    let mut changed = false;
    if cur != Some(1) {
        if let Some(bk) = create(BACKUP_KEY, None) {
            if get_dword(bk, UNPROTECTED_BACKUP).is_none() {
                set_dword(bk, UNPROTECTED_BACKUP, cur.unwrap_or(u32::MAX));
            }
            close(bk);
        }
        changed = set_dword(a, UNPROTECTED, 1);
        log(&format!("effetti non firmati permessi: {}", if changed { "ok" } else { "scrittura rifiutata" }));
    }
    close(a);
    changed
}

/// Rimette com'era il permesso per gli effetti non firmati.
fn restore_protection() {
    let Some(bk) = open(BACKUP_KEY, KEY_READ) else { return };
    let old = get_dword(bk, UNPROTECTED_BACKUP);
    close(bk);
    let Some(old) = old else { return };
    if let Some(a) = open(AUDIO_KEY, KEY_READ | KEY_SET_VALUE) {
        if old == u32::MAX {
            delete_value(a, UNPROTECTED);
        } else {
            set_dword(a, UNPROTECTED, old);
        }
        close(a);
        log("protezione degli effetti audio rimessa com'era");
    }
}

/// Svuota il registro di diagnosi dell'effetto, così parte pulito dopo il riavvio dell'audio.
fn clear_trace() {
    if let Some(k) = open(STATE_KEY, KEY_SET_VALUE) {
        delete_value(k, "Formati");
        close(k);
    }
}

fn unregister() {
    restore_protection();
    delete_tree(&format!("SOFTWARE\\Classes\\AudioEngine\\AudioProcessingObjects\\{CLSID}"));
    delete_tree(&format!("SOFTWARE\\Classes\\CLSID\\{CLSID}"));
    delete_tree(VOICE_KEY);
    delete_tree(BACKUP_KEY);
}

/// Le app non possono più saltare l'effetto: niente flusso RAW né modalità esclusiva sul microfono.
/// I valori di prima vanno nel backup (o un segno che non c'erano) e "Togli" li rimette.
fn force_through(id: &str) {
    let bk_path = format!("{BACKUP_KEY}\\{id}");
    let Some(p) = open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_READ | KEY_SET_VALUE) else {
        log("non riesco a modificare le proprietà del microfono");
        return;
    };
    let Some(bk) = create(&bk_path, None) else {
        close(p);
        return;
    };
    // RAW non si può spegnere (Windows lo riscrive dal driver): ci pensa l'effetto sull'endpoint
    let wanted: [(&str, REG_VALUE_TYPE, Vec<u8>); 2] = [(PK_EXCL, REG_DWORD, 0u32.to_le_bytes().to_vec()), (PK_EXCL_PRIO, REG_DWORD, 0u32.to_le_bytes().to_vec())];
    let mut ok = true;
    for (name, ty, data) in wanted {
        let mark = format!("__assente:{name}");
        if get_raw(bk, name).is_none() && get_dword(bk, &mark).is_none() {
            match get_raw(p, name) {
                Some((t, d)) => {
                    set_raw(bk, name, t, &d);
                }
                None => {
                    set_dword(bk, &mark, 1);
                }
            }
        }
        ok &= set_raw(p, name, ty, &data);
    }
    log(&format!("modalità esclusiva spenta sul microfono: {}", if ok { "ok" } else { "scrittura rifiutata" }));
    close(bk);
    close(p);
}

/// Rimette RAW e modalità esclusiva come erano prima dell'effetto.
fn restore_through(id: &str, bk: HKEY) {
    let Some(p) = open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_READ | KEY_SET_VALUE) else { return };
    for name in [PK_RAW, PK_EXCL, PK_EXCL_PRIO] {
        if let Some((t, d)) = get_raw(bk, name) {
            set_raw(p, name, t, &d);
        } else if get_dword(bk, &format!("__assente:{name}")).is_some() {
            delete_value(p, name);
        }
    }
    close(p);
}

/// Mette l'effetto sul microfono `id`, salvando prima i valori originali.
fn attach(id: &str) -> std::result::Result<(), String> {
    let fx_path = format!("{CAPTURE}\\{id}\\FxProperties");
    let fx = open(&fx_path, KEY_READ | KEY_SET_VALUE).or_else(|| create(&fx_path, None)).ok_or("Windows non permette di modificare questo microfono")?;
    let bk_path = format!("{BACKUP_KEY}\\{id}");
    let fresh = open(&bk_path, KEY_READ).map(|k| {
        let done = get_dword(k, "__salvato").is_some();
        close(k);
        !done
    }).unwrap_or(true);
    if fresh {
        let bk = create(&bk_path, None).ok_or("Non riesco a salvare le impostazioni del microfono")?;
        for name in FX_KEYS {
            if let Some((ty, data)) = get_raw(fx, name) {
                set_raw(bk, name, ty, &data);
            }
        }
        if let Some(p) = open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_READ) {
            if let Some((ty, data)) = get_raw(p, PK_NOFX) {
                set_raw(bk, PK_NOFX, ty, &data);
            }
            close(p);
        }
        set_dword(bk, "__salvato", 1);
        close(bk);
    }
    // Voice Clarity: lo mettiamo da parte finché l'effetto è attivo, poi torna com'era
    if let Some((ty, data)) = get_raw(fx, PK_PACK) {
        if let Some(bk) = create(&bk_path, None) {
            if get_raw(bk, PK_PACK).is_none() {
                set_raw(bk, PK_PACK, ty, &data);
            }
            close(bk);
        }
        delete_value(fx, PK_PACK);
        log("Voice Clarity di Windows sospeso su questo microfono");
    }
    // l'effetto "di endpoint" (provato in 1.3.10) gira ma Windows ne butta via l'uscita:
    // si toglie e si rimette quello che c'era prima
    let bk = open(&bk_path, KEY_READ);
    for name in [PK_EFX, PK_EFX_COMPOSITE, PK_EFX_MODES] {
        match bk.and_then(|b| get_raw(b, name)) {
            Some((ty, data)) => {
                set_raw(fx, name, ty, &data);
            }
            None => delete_value(fx, name),
        }
    }
    if let Some(b) = bk {
        close(b);
    }
    let ok = set_sz(fx, PK_SFX, CLSID) && set_raw(fx, PK_SFX_COMPOSITE, REG_MULTI_SZ, &wide_bytes(CLSID, true)) && set_raw(fx, PK_MODES, REG_MULTI_SZ, &multi(&MODES));
    log(&format!("effetto sul microfono {id}: {}", if ok { "ok" } else { "scrittura rifiutata" }));
    force_through(id);
    close(fx);
    if !ok {
        return Err("Windows non permette di aggiungere effetti a questo microfono".into());
    }
    // "miglioramenti audio" spenti = nessun effetto: si riaccendono
    if let Some(p) = open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_READ | KEY_SET_VALUE) {
        if get_dword(p, PK_NOFX).unwrap_or(0) != 0 {
            set_dword(p, PK_NOFX, 0);
        }
        close(p);
    }
    Ok(())
}

/// Toglie l'effetto da un microfono e rimette i valori di prima.
fn detach(id: &str) {
    let bk_path = format!("{BACKUP_KEY}\\{id}");
    let bk = open(&bk_path, KEY_READ);
    if let Some(fx) = open(&format!("{CAPTURE}\\{id}\\FxProperties"), KEY_READ | KEY_SET_VALUE) {
        for name in FX_KEYS {
            match bk.and_then(|b| get_raw(b, name)) {
                Some((ty, data)) => {
                    set_raw(fx, name, ty, &data);
                }
                None => delete_value(fx, name),
            }
        }
        if let Some((ty, data)) = bk.and_then(|b| get_raw(b, PK_PACK)) {
            set_raw(fx, PK_PACK, ty, &data);
            log("Voice Clarity di Windows rimesso");
        }
        close(fx);
    }
    if let Some(b) = bk {
        restore_through(id, b);
        if let Some((ty, data)) = get_raw(b, PK_NOFX) {
            if let Some(p) = open(&format!("{CAPTURE}\\{id}\\Properties"), KEY_SET_VALUE) {
                set_raw(p, PK_NOFX, ty, &data);
                close(p);
            }
        }
        close(b);
    }
    delete_tree(&bk_path);
}

/// Riavvia il servizio audio di Windows, così rilegge gli effetti (1-3 secondi senza suono).
fn restart_audio() {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;
    for args in [&["stop", "AudioEndpointBuilder", "/y"][..], &["start", "AudioEndpointBuilder"], &["start", "Audiosrv"]] {
        let _ = std::process::Command::new("net.exe").args(args).creation_flags(NO_WINDOW).status();
    }
}

fn valid_id(id: &str) -> bool {
    id.len() == 38 && id.starts_with('{') && id.ends_with('}') && id[1..37].chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// `--voice-install <id>` (come amministratore).
pub fn install(id: &str) -> std::result::Result<(), String> {
    if !available() {
        return Err("Questa versione non contiene l'effetto voce".into());
    }
    if !valid_id(id) || open(&format!("{CAPTURE}\\{id}"), KEY_READ).map(close).is_none() {
        return Err("Microfono non trovato".into());
    }
    log(&format!("installo sul microfono {id}"));
    let r = write_dll().and_then(|_| register()).and_then(|_| attach(id));
    if let Err(e) = &r {
        log(&format!("errore: {e}"));
        return r;
    }
    clear_trace();
    restart_audio();
    log("fatto, servizio audio riavviato");
    Ok(())
}

/// `--voice-remove <id>` (come amministratore).
pub fn remove(id: &str) {
    log(&format!("tolgo dal microfono {id}"));
    if valid_id(id) {
        detach(id);
    }
    if !installed_any() {
        unregister();
    }
    restart_audio();
    if !installed_any() {
        remove_dll();
    }
}

/// `--voice-remove-all` (disinstallazione).
pub fn remove_all() {
    let mut ids = subkeys(BACKUP_KEY);
    ids.extend(subkeys(CAPTURE).into_iter().filter(|id| installed_on(id)));
    ids.sort();
    ids.dedup();
    let any = !ids.is_empty();
    for id in ids {
        detach(&id);
    }
    unregister();
    if any {
        restart_audio();
    }
    remove_dll();
}

fn remove_dll() {
    let p = dll_path();
    if p.exists() && std::fs::remove_file(&p).is_err() {
        unsafe {
            use windows::Win32::Storage::FileSystem::*;
            let _ = MoveFileExW(&HSTRING::from(p.as_os_str()), None, MOVEFILE_DELAY_UNTIL_REBOOT);
        }
    }
}

/// Aggiornamento del programma (già come amministratore): aggiorna anche la DLL se l'effetto è in uso.
pub fn update_if_installed() {
    if available() && installed_any() {
        let new_dll = write_dll().unwrap_or(false);
        let unlocked = allow_unsigned();
        // porta i microfoni già attivi alla sistemazione giusta (effetto sul flusso)
        let mut moved = false;
        for id in subkeys(CAPTURE).into_iter().filter(|id| installed_on(id)) {
            let _ = attach(&id);
            moved = true;
        }
        let _ = register();
        // il servizio audio legge le impostazioni del microfono solo quando riparte
        if new_dll || unlocked || moved {
            clear_trace();
            restart_audio();
            log("aggiornato, servizio audio riavviato");
        }
    }
}
