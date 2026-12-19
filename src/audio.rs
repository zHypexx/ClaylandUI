//! Volume e dispositivi audio (Core Audio). Le notifiche arrivano da Windows: niente polling.

use std::ffi::c_void;

use windows::core::*;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Media::Audio::Endpoints::*;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

use crate::{post, Ev};

/// Contesto delle modifiche fatte dall'isola: così non mostriamo l'avviso per i nostri cambi.
const OUR_CTX: GUID = GUID::from_u128(0x5d1c7a4e_93b2_4f0a_9e61_2b7c0d8e4f11);

#[implement(IAudioEndpointVolumeCallback)]
struct VolCb;

impl IAudioEndpointVolumeCallback_Impl for VolCb_Impl {
    fn OnNotify(&self, p: *mut AUDIO_VOLUME_NOTIFICATION_DATA) -> Result<()> {
        if let Some(d) = unsafe { p.as_ref() } {
            post(Ev::Volume { vol: d.fMasterVolume, muted: d.bMuted.as_bool(), external: d.guidEventContext != OUR_CTX });
        }
        Ok(())
    }
}

#[implement(IMMNotificationClient)]
struct DevCb;

impl IMMNotificationClient_Impl for DevCb_Impl {
    fn OnDeviceStateChanged(&self, _id: &PCWSTR, _s: DEVICE_STATE) -> Result<()> {
        post(Ev::AudioDevices);
        Ok(())
    }
    fn OnDeviceAdded(&self, _id: &PCWSTR) -> Result<()> {
        post(Ev::AudioDevices);
        Ok(())
    }
    fn OnDeviceRemoved(&self, _id: &PCWSTR) -> Result<()> {
        post(Ev::AudioDevices);
        Ok(())
    }
    fn OnDefaultDeviceChanged(&self, _flow: EDataFlow, role: ERole, _id: &PCWSTR) -> Result<()> {
        if role == eMultimedia {
            post(Ev::AudioDevices);
        }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
        Ok(())
    }
}

// Interfaccia non documentata (la usa anche il pannello Audio di Windows) per cambiare il dispositivo predefinito.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn GetMixFormat(&self, id: PCWSTR, f: *mut *mut c_void) -> HRESULT;
    fn GetDeviceFormat(&self, id: PCWSTR, d: i32, f: *mut *mut c_void) -> HRESULT;
    fn ResetDeviceFormat(&self, id: PCWSTR) -> HRESULT;
    fn SetDeviceFormat(&self, id: PCWSTR, a: *mut c_void, b: *mut c_void) -> HRESULT;
    fn GetProcessingPeriod(&self, id: PCWSTR, d: i32, a: *mut i64, b: *mut i64) -> HRESULT;
    fn SetProcessingPeriod(&self, id: PCWSTR, a: *mut i64) -> HRESULT;
    fn GetShareMode(&self, id: PCWSTR, m: *mut c_void) -> HRESULT;
    fn SetShareMode(&self, id: PCWSTR, m: *mut c_void) -> HRESULT;
    fn GetPropertyValue(&self, id: PCWSTR, k: *const c_void, v: *mut c_void) -> HRESULT;
    fn SetPropertyValue(&self, id: PCWSTR, k: *const c_void, v: *mut c_void) -> HRESULT;
    fn SetDefaultEndpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
    fn SetEndpointVisibility(&self, id: PCWSTR, v: i32) -> HRESULT;
}
const CLSID_POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

#[derive(Clone, Default)]
pub struct Device {
    pub id: String,
    pub name: String,
}

pub struct Audio {
    en: IMMDeviceEnumerator,
    vol: Option<IAudioEndpointVolume>,
    cb: IAudioEndpointVolumeCallback,
    _dev_cb: Option<IMMNotificationClient>,
    /// avvisi di volume e dispositivi (solo l'isola principale: le altre ricevono gli eventi da lei)
    notify: bool,
}

impl Audio {
    pub fn new() -> Option<Audio> {
        Self::make(true)
    }

    /// Per le isole degli altri monitor: comanda il volume ma non si iscrive agli avvisi.
    pub fn new_quiet() -> Option<Audio> {
        Self::make(false)
    }

    fn make(notify: bool) -> Option<Audio> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev_cb = notify.then(|| -> IMMNotificationClient { DevCb.into() });
            if let Some(cb) = &dev_cb {
                let _ = en.RegisterEndpointNotificationCallback(cb);
            }
            let mut a = Audio { en, vol: None, cb: VolCb.into(), _dev_cb: dev_cb, notify };
            a.bind();
            Some(a)
        }
    }

    /// Si aggancia al dispositivo di uscita predefinito (da rifare quando cambia).
    pub fn bind(&mut self) {
        unsafe {
            if let Some(v) = self.vol.take() {
                if self.notify {
                    let _ = v.UnregisterControlChangeNotify(&self.cb);
                }
            }
            if let Ok(dev) = self.en.GetDefaultAudioEndpoint(eRender, eMultimedia) {
                if let Ok(v) = dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) {
                    if self.notify {
                        let _ = v.RegisterControlChangeNotify(&self.cb);
                    }
                    self.vol = Some(v);
                }
            }
        }
    }

    pub fn get(&self) -> (f32, bool) {
        unsafe {
            match &self.vol {
                Some(v) => (v.GetMasterVolumeLevelScalar().unwrap_or(0.0), v.GetMute().map(|b| b.as_bool()).unwrap_or(false)),
                None => (0.0, false),
            }
        }
    }

    pub fn set(&self, level: f32) {
        unsafe {
            if let Some(v) = &self.vol {
                let level = level.clamp(0.0, 1.0);
                let _ = v.SetMasterVolumeLevelScalar(level, &OUR_CTX);
                if level > 0.0 && v.GetMute().map(|b| b.as_bool()).unwrap_or(false) {
                    let _ = v.SetMute(false, &OUR_CTX);
                }
            }
        }
    }

    pub fn toggle_mute(&self) {
        unsafe {
            if let Some(v) = &self.vol {
                let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                let _ = v.SetMute(!m, &OUR_CTX);
            }
        }
    }

    pub fn devices(&self, capture: bool) -> Vec<Device> {
        let mut out = Vec::new();
        unsafe {
            let flow = if capture { eCapture } else { eRender };
            let Ok(coll) = self.en.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else { return out };
            let n = coll.GetCount().unwrap_or(0);
            for i in 0..n {
                if let Ok(d) = coll.Item(i) {
                    out.push(Device { id: dev_id(&d), name: dev_name(&d) });
                }
            }
        }
        out
    }

    pub fn default_device(&self, capture: bool) -> Device {
        unsafe {
            let flow = if capture { eCapture } else { eRender };
            match self.en.GetDefaultAudioEndpoint(flow, eMultimedia) {
                Ok(d) => Device { id: dev_id(&d), name: dev_name(&d) },
                Err(_) => Device::default(),
            }
        }
    }

    pub fn set_default(&self, id: &str) {
        unsafe {
            let Ok(pc) = CoCreateInstance::<_, IPolicyConfig>(&CLSID_POLICY_CONFIG, None, CLSCTX_ALL) else { return };
            let w = HSTRING::from(id);
            for role in [eConsole, eMultimedia, eCommunications] {
                let _ = pc.SetDefaultEndpoint(PCWSTR(w.as_ptr()), role);
            }
        }
    }
}

unsafe fn dev_id(d: &IMMDevice) -> String {
    match d.GetId() {
        Ok(p) => {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s
        }
        Err(_) => String::new(),
    }
}

unsafe fn dev_name(d: &IMMDevice) -> String {
    let Ok(store) = d.OpenPropertyStore(STGM_READ) else { return String::new() };
    let Ok(v) = store.GetValue(&PKEY_Device_FriendlyName) else { return String::new() };
    match PropVariantToStringAlloc(&v) {
        Ok(p) => {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s
        }
        Err(_) => String::new(),
    }
}
