//! Soundboard: suoni che ClaylandUI manda dentro il microfono.
//!
//! L'effetto crea una memoria condivisa (`Global\ClaylandUI.Soundboard`): un'intestazione e un
//! anello di campioni mono in float. L'app ci scrive i suoni già mescolati, al ritmo del tempo
//! reale, e aggiorna la posizione di scrittura; ogni effetto agganciato a un'app (Discord, OBS…)
//! ha la sua posizione di lettura e somma quei campioni alla voce. Così due app che usano il
//! microfono insieme sentono entrambe il suono intero.
//! Nel thread audio: solo letture di memoria e numeri atomici, niente lucchetti né allocazioni.
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::Once;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::System::Memory::*;

pub const NAME: PCWSTR = w!("Global\\ClaylandUI.Soundboard");
/// campioni nell'anello (potenza di 2): circa 1,4 secondi a 48 kHz
pub const CAP: usize = 1 << 16;
pub const MAGIC: u32 = 0x4243_4c43;

#[repr(C)]
pub struct Header {
    pub magic: u32,
    /// frequenza dell'ultimo flusso del microfono agganciato (l'app scrive a questa)
    pub rate: AtomicU32,
    /// quanti campioni sono stati scritti in tutto (posizione assoluta)
    pub write: AtomicU64,
    _pad: [u8; 48],
}

pub const SIZE: usize = std::mem::size_of::<Header>() + CAP * 4;

static MAP: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());
static INIT: Once = Once::new();

/// Crea (o apre) la memoria condivisa. Da chiamare fuori dal thread audio.
pub fn open() {
    INIT.call_once(|| unsafe {
        // tutti possono leggere e scrivere, anche i processi a integrità bassa
        let mut sd = PSECURITY_DESCRIPTOR::default();
        let ok = ConvertStringSecurityDescriptorToSecurityDescriptorW(w!("D:(A;;GA;;;WD)(A;;GA;;;AC)S:(ML;;NW;;;LW)"), SDDL_REVISION_1, &mut sd, None).is_ok();
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: sd.0, bInheritHandle: FALSE };
        let h = match CreateFileMappingW(INVALID_HANDLE_VALUE, if ok { Some(&sa) } else { None }, PAGE_READWRITE, 0, SIZE as u32, NAME) {
            Ok(h) => h,
            Err(_) => return,
        };
        let fresh = GetLastError() != ERROR_ALREADY_EXISTS;
        let v = MapViewOfFile(h, FILE_MAP_ALL_ACCESS, 0, 0, SIZE);
        if v.Value.is_null() {
            let _ = CloseHandle(h);
            return;
        }
        let p = v.Value as *mut u8;
        if fresh || (*(p as *const Header)).magic != MAGIC {
            std::ptr::write_bytes(p, 0, SIZE);
            (*(p as *mut Header)).magic = MAGIC;
        }
        // la memoria resta aperta finché c'è il processo audio
        MAP.store(p, Ordering::Release);
    });
}

fn header() -> Option<&'static Header> {
    let p = MAP.load(Ordering::Acquire);
    (!p.is_null()).then(|| unsafe { &*(p as *const Header) })
}

pub fn set_rate(rate: u32) {
    if let Some(h) = header() {
        h.rate.store(rate, Ordering::Relaxed);
    }
}

/// Posizione di lettura di un effetto.
pub struct Reader {
    pos: u64,
    rate: u32,
}

impl Reader {
    /// Parte da "adesso": i suoni già passati non si risentono.
    pub fn new(rate: u32) -> Reader {
        Reader { pos: header().map(|h| h.write.load(Ordering::Acquire)).unwrap_or(0), rate }
    }

    /// Chiama `add(i, campione)` per i primi campioni pronti (al massimo `frames`).
    #[inline]
    pub fn mix(&mut self, frames: usize, mut add: impl FnMut(usize, f32)) -> bool {
        let p = MAP.load(Ordering::Acquire);
        if p.is_null() {
            return false;
        }
        let h = unsafe { &*(p as *const Header) };
        let w = h.write.load(Ordering::Acquire);
        if w <= self.pos {
            if w < self.pos {
                // l'app è ripartita da zero
                self.pos = w;
            }
            return false;
        }
        // rimasti indietro (es. effetto fermo): si salta avanti, tenendo 20 ms
        let keep = (self.rate / 50).max(1) as u64;
        if w - self.pos > (CAP / 2) as u64 {
            self.pos = w - keep;
        }
        let data = unsafe { p.add(std::mem::size_of::<Header>()) as *const f32 };
        let n = ((w - self.pos) as usize).min(frames);
        for i in 0..n {
            let s = unsafe { *data.add(((self.pos + i as u64) as usize) & (CAP - 1)) };
            add(i, if s.is_finite() { s } else { 0.0 });
        }
        self.pos += n as u64;
        n > 0
    }
}
