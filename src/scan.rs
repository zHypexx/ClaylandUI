//! Analisi antivirus: si trascinano file, cartelle o archivi (.zip…) sull'isola e li controlla
//! l'antivirus di Windows.
//!
//! Prima si usa Microsoft Defender dalla riga di comando (`MpCmdRun -Scan -ScanType 3 -File`),
//! che apre anche gli archivi e applica le sue azioni (quarantena) come una scansione normale.
//! Se Defender non è attivo (c'è un altro antivirus), si passa ogni file all'antivirus
//! predefinito tramite AMSI, l'interfaccia di Windows che ogni antivirus registrato riceve.
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::*;

use crate::{post, Ev};

static BUSY: AtomicBool = AtomicBool::new(false);

#[derive(Clone)]
pub enum ScanEv {
    /// file trascinato sopra l'isola (true) o andato via (false)
    Hover(bool),
    /// analisi partita: nome da mostrare
    Started(String),
    /// già in corso un'altra analisi
    Busy,
    /// fatta: nome, minacce trovate (nomi)
    Done(String, Vec<String>),
    Failed(String),
}

/// L'isola accetta file e cartelle trascinati.
pub fn register(hwnd: HWND) {
    unsafe {
        let _ = OleInitialize(None);
        let t: IDropTarget = Target(hwnd.0 as isize).into();
        let _ = RegisterDragDrop(hwnd, &t);
    }
}

#[implement(IDropTarget)]
struct Target(isize);

/// Isola su cui si è trascinato l'ultimo file (quella che mostra l'analisi).
static TARGET: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn target() -> isize {
    TARGET.load(Ordering::Relaxed)
}

fn has_files(d: Option<&IDataObject>) -> bool {
    let Some(d) = d else { return false };
    unsafe { d.QueryGetData(&fmt()).is_ok() }
}

fn fmt() -> FORMATETC {
    FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

fn files(d: &IDataObject) -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        let Ok(mut m) = d.GetData(&fmt()) else { return out };
        let h = HDROP(m.u.hGlobal.0);
        let n = DragQueryFileW(h, u32::MAX, None);
        for i in 0..n {
            let len = DragQueryFileW(h, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let got = DragQueryFileW(h, i, Some(&mut buf)) as usize;
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
        }
        ReleaseStgMedium(&mut m);
    }
    out
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, d: Option<&IDataObject>, _k: MODIFIERKEYS_FLAGS, _pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        let ok = has_files(d);
        if ok && !BUSY.load(Ordering::Relaxed) {
            TARGET.store(self.0, Ordering::Relaxed);
        }
        unsafe {
            *eff = if ok { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
        }
        if ok {
            post(Ev::Scan(ScanEv::Hover(true)));
        }
        Ok(())
    }

    fn DragOver(&self, _k: MODIFIERKEYS_FLAGS, _pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        unsafe {
            // l'effetto deciso all'ingresso resta valido: si copia (i file non si spostano)
            if *eff & DROPEFFECT_COPY != DROPEFFECT_NONE {
                *eff = DROPEFFECT_COPY;
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        post(Ev::Scan(ScanEv::Hover(false)));
        Ok(())
    }

    fn Drop(&self, d: Option<&IDataObject>, _k: MODIFIERKEYS_FLAGS, _pt: &POINTL, eff: *mut DROPEFFECT) -> Result<()> {
        let paths = d.map(files).unwrap_or_default();
        unsafe {
            *eff = if paths.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY };
        }
        if paths.is_empty() {
            post(Ev::Scan(ScanEv::Hover(false)));
        } else {
            start(paths);
        }
        Ok(())
    }
}

fn label(paths: &[PathBuf]) -> String {
    let first = paths.first().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "file".into());
    let first: String = if first.chars().count() > 28 { first.chars().take(26).collect::<String>() + "…" } else { first };
    if paths.len() > 1 {
        format!("{first} e altri {}", paths.len() - 1)
    } else {
        first
    }
}

/// Analizza in un thread a parte; l'esito arriva all'isola come evento.
pub fn start(paths: Vec<PathBuf>) {
    if BUSY.swap(true, Ordering::AcqRel) {
        post(Ev::Scan(ScanEv::Busy));
        return;
    }
    let name = label(&paths);
    post(Ev::Scan(ScanEv::Started(name.clone())));
    std::thread::spawn(move || {
        let r = scan(&paths);
        BUSY.store(false, Ordering::Release);
        post(Ev::Scan(match r {
            Ok(t) => ScanEv::Done(name, t),
            Err(e) => ScanEv::Failed(e),
        }));
    });
}

fn scan(paths: &[PathBuf]) -> std::result::Result<Vec<String>, String> {
    match defender(paths) {
        Some(r) => r,
        None => amsi(paths),
    }
}

fn mpcmdrun() -> Option<PathBuf> {
    let pf = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Program Files"));
    let p = pf.join("Windows Defender").join("MpCmdRun.exe");
    p.exists().then_some(p)
}

/// Defender dalla riga di comando. `None` se non c'è o non risponde (antivirus diverso).
fn defender(paths: &[PathBuf]) -> Option<std::result::Result<Vec<String>, String>> {
    let exe = mpcmdrun()?;
    let mut threats = Vec::new();
    for p in paths {
        let out = std::process::Command::new(&exe)
            .args(["-Scan", "-ScanType", "3", "-File"])
            .arg(p)
            .creation_flags(0x0800_0000) // nessuna finestra nera
            .output()
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        match out.status.code() {
            Some(0) => {}
            Some(2) => {
                // "Threat                  : Virus:DOS/EICAR_Test_File"
                let mut found = false;
                for l in text.lines() {
                    let t = l.trim_start();
                    if t.starts_with("Threat ") && !t.contains("information") {
                        if let Some((_, n)) = t.split_once(':') {
                            threats.push(n.trim().to_string());
                            found = true;
                        }
                    }
                }
                if !found {
                    threats.push("minaccia".into());
                }
            }
            // Defender spento o in mano a un altro antivirus: si prova con quello predefinito
            _ if threats.is_empty() && p == &paths[0] => return None,
            _ => return Some(Err("l'antivirus non ha finito l'analisi".into())),
        }
    }
    Some(Ok(threats))
}

/// Ogni file passato all'antivirus predefinito (AMSI). Gli archivi arrivano interi: è
/// l'antivirus a decidere se aprirli.
fn amsi(paths: &[PathBuf]) -> std::result::Result<Vec<String>, String> {
    use windows::Win32::System::Antimalware::*;
    unsafe {
        let ctx = AmsiInitialize(w!("ClaylandUI")).map_err(|_| "nessun antivirus disponibile".to_string())?;
        let mut threats = Vec::new();
        let mut files = Vec::new();
        for p in paths {
            collect(p, &mut files, 0);
        }
        for f in files.iter().take(20_000) {
            let Ok(meta) = std::fs::metadata(f) else { continue };
            if meta.len() > 64 * 1024 * 1024 {
                continue;
            }
            let Ok(data) = std::fs::read(f) else { continue };
            let name = HSTRING::from(f.as_os_str());
            if let Ok(r) = AmsiScanBuffer(ctx, data.as_ptr() as *const _, data.len() as u32, &name, None) {
                if r.0 >= AMSI_RESULT_DETECTED.0 {
                    threats.push(f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                }
            }
        }
        AmsiUninitialize(ctx);
        Ok(threats)
    }
}

fn collect(p: &Path, out: &mut Vec<PathBuf>, depth: u32) {
    if depth > 32 || out.len() > 20_000 {
        return;
    }
    if p.is_dir() {
        if let Ok(rd) = std::fs::read_dir(p) {
            for e in rd.flatten() {
                collect(&e.path(), out, depth + 1);
            }
        }
    } else if p.is_file() {
        out.push(p.to_path_buf());
    }
}
