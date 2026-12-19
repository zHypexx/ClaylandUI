//! Aggregazione COM: il motore audio di Windows crea gli effetti "dentro" un suo oggetto
//! (CoCreateInstance con un IUnknown esterno). Senza questo Windows scarta l'effetto.
//!
//! L'oggetto interno ha un IUnknown "non delegante" (conta i suoi riferimenti) e, per ogni
//! interfaccia dell'effetto, una piccola facciata il cui IUnknown passa tutto all'oggetto esterno
//! e i cui metodi chiamano quelli veri dell'effetto (fatto con windows-rs).

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Apo::*;

/// Facciata di un'interfaccia: vtable, puntatore all'interfaccia vera, oggetto esterno.
#[repr(C)]
struct Tear {
    vtbl: *const c_void,
    real: *mut c_void,
    outer: *mut c_void,
}

#[repr(C)]
struct Inner {
    vtbl: *const IUnknown_Vtbl,
    refs: AtomicU32,
    tears: [Tear; 5],
    // tengono vivo l'effetto vero (rilasciati quando l'oggetto interno muore)
    _keep: (IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects, IAudioSystemEffects2),
}

/// Crea l'oggetto interno per `outer` (non lo trattiene, come vuole COM). Ritorna il suo IUnknown
/// non delegante, con un riferimento.
pub fn create(outer: *mut c_void, real: IUnknown) -> Result<*mut c_void> {
    let keep: (IAudioProcessingObject, IAudioProcessingObjectRT, IAudioProcessingObjectConfiguration, IAudioSystemEffects, IAudioSystemEffects2) =
        (real.cast()?, real.cast()?, real.cast()?, real.cast()?, real.cast()?);
    let tear = |vtbl: *const c_void, real: *mut c_void| Tear { vtbl, real, outer };
    let inner = Box::new(Inner {
        vtbl: &INNER_VT,
        refs: AtomicU32::new(1),
        tears: [
            tear(&APO_VT as *const _ as *const c_void, keep.0.as_raw()),
            tear(&RT_VT as *const _ as *const c_void, keep.1.as_raw()),
            tear(&CFG_VT as *const _ as *const c_void, keep.2.as_raw()),
            tear(&SE_VT as *const _ as *const c_void, keep.3.as_raw()),
            tear(&SE2_VT as *const _ as *const c_void, keep.4.as_raw()),
        ],
        _keep: keep,
    });
    Ok(Box::into_raw(inner) as *mut c_void)
}

// ---------- IUnknown non delegante (quello che riceve solo l'oggetto esterno) ----------

static INNER_VT: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: in_qi, AddRef: in_addref, Release: in_release };

unsafe extern "system" fn in_qi(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    if ppv.is_null() || iid.is_null() {
        return E_POINTER;
    }
    let s = &*(this as *const Inner);
    let iid = *iid;
    if iid == IUnknown::IID {
        in_addref(this);
        *ppv = this;
        return S_OK;
    }
    let i = if iid == IAudioProcessingObject::IID {
        0
    } else if iid == IAudioProcessingObjectRT::IID {
        1
    } else if iid == IAudioProcessingObjectConfiguration::IID {
        2
    } else if iid == IAudioSystemEffects::IID {
        3
    } else if iid == IAudioSystemEffects2::IID {
        4
    } else {
        *ppv = std::ptr::null_mut();
        return E_NOINTERFACE;
    };
    let p = &s.tears[i] as *const Tear as *mut c_void;
    d_addref(p);
    *ppv = p;
    S_OK
}

unsafe extern "system" fn in_addref(this: *mut c_void) -> u32 {
    (*(this as *const Inner)).refs.fetch_add(1, Ordering::AcqRel) + 1
}

unsafe extern "system" fn in_release(this: *mut c_void) -> u32 {
    let n = (*(this as *const Inner)).refs.fetch_sub(1, Ordering::AcqRel) - 1;
    if n == 0 {
        drop(Box::from_raw(this as *mut Inner));
    }
    n
}

// ---------- IUnknown delle facciate: tutto all'oggetto esterno ----------

const DELEG: IUnknown_Vtbl = IUnknown_Vtbl { QueryInterface: d_qi, AddRef: d_addref, Release: d_release };

unsafe fn outer_vt<'a>(this: *mut c_void) -> (*mut c_void, &'a IUnknown_Vtbl) {
    let o = (*(this as *const Tear)).outer;
    (o, &**(o as *const *const IUnknown_Vtbl))
}

unsafe extern "system" fn d_qi(this: *mut c_void, iid: *const GUID, ppv: *mut *mut c_void) -> HRESULT {
    let (o, v) = outer_vt(this);
    (v.QueryInterface)(o, iid, ppv)
}

unsafe extern "system" fn d_addref(this: *mut c_void) -> u32 {
    let (o, v) = outer_vt(this);
    (v.AddRef)(o)
}

unsafe extern "system" fn d_release(this: *mut c_void) -> u32 {
    let (o, v) = outer_vt(this);
    (v.Release)(o)
}

/// L'interfaccia vera dietro una facciata, con la sua vtable.
unsafe fn real<'a, V>(this: *mut c_void) -> (*mut c_void, &'a V) {
    let r = (*(this as *const Tear)).real;
    (r, &**(r as *const *const V))
}

// ---------- IAudioProcessingObject ----------

static APO_VT: IAudioProcessingObject_Vtbl = IAudioProcessingObject_Vtbl {
    base__: DELEG,
    Reset: apo_reset,
    GetLatency: apo_latency,
    GetRegistrationProperties: apo_props,
    Initialize: apo_init,
    IsInputFormatSupported: apo_in_fmt,
    IsOutputFormatSupported: apo_out_fmt,
    GetInputChannelCount: apo_in_ch,
};

unsafe extern "system" fn apo_reset(this: *mut c_void) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.Reset)(r)
}
unsafe extern "system" fn apo_latency(this: *mut c_void, t: *mut i64) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.GetLatency)(r, t)
}
unsafe extern "system" fn apo_props(this: *mut c_void, p: *mut *mut APO_REG_PROPERTIES) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.GetRegistrationProperties)(r, p)
}
unsafe extern "system" fn apo_init(this: *mut c_void, cb: u32, data: *const u8) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.Initialize)(r, cb, data)
}
unsafe extern "system" fn apo_in_fmt(this: *mut c_void, a: *mut c_void, b: *mut c_void, c: *mut *mut c_void) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.IsInputFormatSupported)(r, a, b, c)
}
unsafe extern "system" fn apo_out_fmt(this: *mut c_void, a: *mut c_void, b: *mut c_void, c: *mut *mut c_void) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.IsOutputFormatSupported)(r, a, b, c)
}
unsafe extern "system" fn apo_in_ch(this: *mut c_void, n: *mut u32) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObject_Vtbl>(this);
    (v.GetInputChannelCount)(r, n)
}

// ---------- IAudioProcessingObjectRT ----------

static RT_VT: IAudioProcessingObjectRT_Vtbl = IAudioProcessingObjectRT_Vtbl { base__: DELEG, APOProcess: rt_process, CalcInputFrames: rt_in, CalcOutputFrames: rt_out };

unsafe extern "system" fn rt_process(this: *mut c_void, nin: u32, pin: *const *const APO_CONNECTION_PROPERTY, nout: u32, pout: *mut *mut APO_CONNECTION_PROPERTY) {
    let (r, v) = real::<IAudioProcessingObjectRT_Vtbl>(this);
    (v.APOProcess)(r, nin, pin, nout, pout)
}
unsafe extern "system" fn rt_in(this: *mut c_void, n: u32) -> u32 {
    let (r, v) = real::<IAudioProcessingObjectRT_Vtbl>(this);
    (v.CalcInputFrames)(r, n)
}
unsafe extern "system" fn rt_out(this: *mut c_void, n: u32) -> u32 {
    let (r, v) = real::<IAudioProcessingObjectRT_Vtbl>(this);
    (v.CalcOutputFrames)(r, n)
}

// ---------- IAudioProcessingObjectConfiguration ----------

static CFG_VT: IAudioProcessingObjectConfiguration_Vtbl = IAudioProcessingObjectConfiguration_Vtbl { base__: DELEG, LockForProcess: cfg_lock, UnlockForProcess: cfg_unlock };

unsafe extern "system" fn cfg_lock(this: *mut c_void, nin: u32, pin: *const *const APO_CONNECTION_DESCRIPTOR, nout: u32, pout: *const *const APO_CONNECTION_DESCRIPTOR) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObjectConfiguration_Vtbl>(this);
    (v.LockForProcess)(r, nin, pin, nout, pout)
}
unsafe extern "system" fn cfg_unlock(this: *mut c_void) -> HRESULT {
    let (r, v) = real::<IAudioProcessingObjectConfiguration_Vtbl>(this);
    (v.UnlockForProcess)(r)
}

// ---------- IAudioSystemEffects / IAudioSystemEffects2 ----------

static SE_VT: IAudioSystemEffects_Vtbl = IAudioSystemEffects_Vtbl { base__: DELEG };

static SE2_VT: IAudioSystemEffects2_Vtbl = IAudioSystemEffects2_Vtbl { base__: IAudioSystemEffects_Vtbl { base__: DELEG }, GetEffectsList: se2_list };

unsafe extern "system" fn se2_list(this: *mut c_void, ids: *mut *mut GUID, n: *mut u32, ev: HANDLE) -> HRESULT {
    let (r, v) = real::<IAudioSystemEffects2_Vtbl>(this);
    (v.GetEffectsList)(r, ids, n, ev)
}
