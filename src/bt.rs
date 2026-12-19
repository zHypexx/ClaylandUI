//! Bluetooth: radio (on/off), dispositivi associati e, solo con il pannello aperto, ricerca dei nuovi.
//!
//! Gli osservatori di Windows sui dispositivi Bluetooth (DeviceWatcher) girano SOLO col pannello
//! aperto: tenuti sempre accesi fanno lavorare la radio (cerca i dispositivi associati non presenti,
//! scansioni LE) e con una sola chiavetta la musica A2DP perde banda: tagli e qualità che cala.
//! A pannello chiuso basta sapere chi si collega o si scollega: lo dicono gli avvisi passivi dello
//! stack (eventi HCI, vedi `Hci`), e solo allora si rilegge una volta l'elenco degli associati.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::*;
use windows::Devices::Enumeration::*;
use windows::Devices::Radios::*;
use windows::Foundation::Collections::IIterable;
use windows::Foundation::{IPropertyValue, PropertyType, TypedEventHandler};
use windows::Win32::Devices::Bluetooth::*;
use windows::Win32::Foundation::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{post, Ev};

const CLASSIC: &str = "{e0cbf06c-cd8b-4647-bb8a-263b43f0f974}";
const LE: &str = "{bb7bb05e-5972-42b5-94fc-76eaa7084d49}";

#[derive(Clone, Default, PartialEq)]
pub struct Dev {
    pub id: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
    pub addr: u64,
    pub major: u32,
    pub le: bool,
}

type Map = Arc<Mutex<HashMap<String, (DeviceInformation, Dev)>>>;

pub struct Bt {
    pub devs: Map,
    paired: Option<DeviceWatcher>,
    scan: Option<DeviceWatcher>,
}

fn props_list() -> Option<IIterable<HSTRING>> {
    let v: Vec<HSTRING> = [
        "System.Devices.Aep.IsConnected",
        "System.Devices.Aep.IsPaired",
        "System.Devices.Aep.DeviceAddress",
        "System.Devices.Aep.Bluetooth.Cod.Major",
        "System.Devices.Aep.ProtocolId",
    ]
    .iter()
    .map(|s| HSTRING::from(*s))
    .collect();
    IIterable::<HSTRING>::try_from(v).ok()
}

fn prop(info: &DeviceInformation, key: &str) -> Option<IPropertyValue> {
    let v = info.Properties().ok()?.Lookup(&HSTRING::from(key)).ok()?;
    v.cast::<IPropertyValue>().ok()
}

fn prop_bool(info: &DeviceInformation, key: &str) -> Option<bool> {
    prop(info, key)?.GetBoolean().ok()
}

fn prop_u32(info: &DeviceInformation, key: &str) -> Option<u32> {
    let p = prop(info, key)?;
    match p.Type().ok()? {
        PropertyType::UInt8 => p.GetUInt8().ok().map(|v| v as u32),
        PropertyType::UInt16 => p.GetUInt16().ok().map(|v| v as u32),
        PropertyType::UInt32 => p.GetUInt32().ok(),
        PropertyType::Int32 => p.GetInt32().ok().map(|v| v as u32),
        _ => None,
    }
}

fn to_dev(info: &DeviceInformation) -> Dev {
    let addr = prop(info, "System.Devices.Aep.DeviceAddress")
        .and_then(|p| p.GetString().ok())
        .map(|s| u64::from_str_radix(&s.to_string().replace([':', '-'], ""), 16).unwrap_or(0))
        .unwrap_or(0);
    let le = prop(info, "System.Devices.Aep.ProtocolId")
        .and_then(|p| p.GetGuid().ok())
        .map(|g| format!("{g:?}").to_lowercase().contains("bb7bb05e"))
        .unwrap_or(false);
    Dev {
        id: info.Id().map(|h| h.to_string()).unwrap_or_default(),
        name: info.Name().map(|h| h.to_string()).unwrap_or_default(),
        paired: prop_bool(info, "System.Devices.Aep.IsPaired").unwrap_or(false),
        connected: prop_bool(info, "System.Devices.Aep.IsConnected").unwrap_or(false),
        addr,
        major: prop_u32(info, "System.Devices.Aep.Bluetooth.Cod.Major").unwrap_or(0),
        le,
    }
}

fn make_watcher(aqs: &str, map: &Map) -> Option<DeviceWatcher> {
    let w = DeviceInformation::CreateWatcherWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(aqs), &props_list()?, DeviceInformationKind::AssociationEndpoint).ok()?;
    let m = map.clone();
    let _ = w.Added(&TypedEventHandler::<DeviceWatcher, DeviceInformation>::new(move |_, info| {
        if let Some(info) = info.as_ref() {
            let d = to_dev(info);
            m.lock().unwrap().insert(d.id.clone(), (info.clone(), d));
            post(Ev::Bt);
        }
        Ok(())
    }));
    let m = map.clone();
    let _ = w.Updated(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, upd| {
        if let Some(upd) = upd.as_ref() {
            let id = upd.Id().map(|h| h.to_string()).unwrap_or_default();
            let mut g = m.lock().unwrap();
            if let Some((info, d)) = g.get_mut(&id) {
                let _ = info.Update(upd);
                *d = to_dev(info);
            }
            drop(g);
            post(Ev::Bt);
        }
        Ok(())
    }));
    let m = map.clone();
    let _ = w.Removed(&TypedEventHandler::<DeviceWatcher, DeviceInformationUpdate>::new(move |_, upd| {
        if let Some(upd) = upd.as_ref() {
            let id = upd.Id().map(|h| h.to_string()).unwrap_or_default();
            m.lock().unwrap().remove(&id);
            post(Ev::Bt);
        }
        Ok(())
    }));
    w.Start().ok()?;
    Some(w)
}

fn paired_aqs() -> String {
    format!("(System.Devices.Aep.ProtocolId:=\"{CLASSIC}\" OR System.Devices.Aep.ProtocolId:=\"{LE}\") AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#True")
}

static REFRESHING: AtomicBool = AtomicBool::new(false);

impl Bt {
    /// Nessun osservatore all'avvio: una sola lettura degli associati (vedi `refresh`).
    pub fn new() -> Bt {
        let b = Bt { devs: Arc::new(Mutex::new(HashMap::new())), paired: None, scan: None };
        b.refresh();
        b
    }

    /// Stesso elenco dei dispositivi di un'altra isola (un solo osservatore per tutti i monitor).
    pub fn share(&self) -> Bt {
        Bt { devs: self.devs.clone(), paired: None, scan: None }
    }

    /// Rilegge una volta i dispositivi associati (chi è collegato), in un thread a parte.
    /// Col pannello aperto non serve: ci pensano gli osservatori.
    pub fn refresh(&self) {
        if self.paired.is_some() || REFRESHING.swap(true, Ordering::AcqRel) {
            return;
        }
        let map = self.devs.clone();
        std::thread::spawn(move || {
            unsafe {
                let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            }
            let found = props_list().and_then(|p| {
                DeviceInformation::FindAllAsyncWithKindAqsFilterAndAdditionalProperties(&HSTRING::from(paired_aqs()), &p, DeviceInformationKind::AssociationEndpoint)
                    .and_then(|op| op.get())
                    .ok()
            });
            if let Some(list) = found {
                let mut fresh = HashMap::new();
                for info in list {
                    let d = to_dev(&info);
                    fresh.insert(d.id.clone(), (info, d));
                }
                let mut g = map.lock().unwrap();
                g.retain(|_, (_, d)| !d.paired);
                g.extend(fresh);
                drop(g);
                post(Ev::Bt);
            }
            REFRESHING.store(false, Ordering::Release);
        });
    }

    /// Pannello Bluetooth aperto: osservatori degli associati e ricerca dei nuovi; chiuso: tutto fermo.
    pub fn set_scanning(&mut self, on: bool) {
        if on {
            if self.paired.is_none() {
                self.paired = make_watcher(&paired_aqs(), &self.devs);
            }
            if self.scan.is_none() {
                let aqs = format!("System.Devices.Aep.ProtocolId:=\"{CLASSIC}\" AND System.Devices.Aep.IsPaired:=System.StructuredQueryType.Boolean#False");
                self.scan = make_watcher(&aqs, &self.devs);
            }
        } else {
            let had = self.paired.is_some() || self.scan.is_some();
            for w in [self.paired.take(), self.scan.take()].into_iter().flatten() {
                let _ = w.Stop();
            }
            if had {
                self.devs.lock().unwrap().retain(|_, (_, d)| d.paired);
                post(Ev::Bt);
            }
        }
    }

    /// Osservatori accesi (solo col pannello Bluetooth aperto).
    pub fn watching(&self) -> bool {
        self.paired.is_some() || self.scan.is_some()
    }

    pub fn snapshot(&self) -> Vec<Dev> {
        let g = self.devs.lock().unwrap();
        let mut v: Vec<Dev> = g.values().map(|(_, d)| d.clone()).filter(|d| !d.name.trim().is_empty()).collect();
        v.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.paired.cmp(&a.paired)).then(a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        // lo stesso dispositivo può comparire due volte (classico + LE): teniamo il primo per nome
        let mut seen = std::collections::HashSet::new();
        v.retain(|d| seen.insert((d.name.clone(), d.paired)));
        v
    }
}

// ---- Operazioni lente: girano nel thread di lavoro ----

static RADIO: Mutex<Option<Radio>> = Mutex::new(None);

pub fn radio_init() {
    let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.get()) else {
        post(Ev::Radio(None));
        return;
    };
    for r in list {
        if r.Kind().ok() == Some(RadioKind::Bluetooth) {
            let _ = r.StateChanged(&TypedEventHandler::<Radio, IInspectable>::new(|sender, _| {
                if let Some(s) = sender.as_ref() {
                    post(Ev::Radio(Some(s.State().ok() == Some(RadioState::On))));
                }
                Ok(())
            }));
            post(Ev::Radio(Some(r.State().ok() == Some(RadioState::On))));
            *RADIO.lock().unwrap() = Some(r);
            return;
        }
    }
    post(Ev::Radio(None));
}

pub fn radio_set(on: bool) {
    let r = RADIO.lock().unwrap().clone();
    if let Some(r) = r {
        let _ = Radio::RequestAccessAsync().and_then(|op| op.get());
        let _ = r.SetStateAsync(if on { RadioState::On } else { RadioState::Off }).and_then(|op| op.get());
    }
}

/// Riconnette un dispositivo audio classico riattivando i suoi profili (A2DP e vivavoce).
pub fn connect(addr: u64) {
    const A2DP_SINK: GUID = GUID::from_u128(0x0000110b_0000_1000_8000_00805f9b34fb);
    const HFP: GUID = GUID::from_u128(0x0000111e_0000_1000_8000_00805f9b34fb);
    unsafe {
        let mut info: BLUETOOTH_DEVICE_INFO = std::mem::zeroed();
        info.dwSize = std::mem::size_of::<BLUETOOTH_DEVICE_INFO>() as u32;
        info.Address.Anonymous.ullLong = addr;
        for g in [A2DP_SINK, HFP] {
            let _ = BluetoothSetServiceState(None, &info, &g, BLUETOOTH_SERVICE_DISABLE);
            let _ = BluetoothSetServiceState(None, &info, &g, BLUETOOTH_SERVICE_ENABLE);
        }
    }
}

/// Stacca il collegamento senza dissociare il dispositivo.
pub fn disconnect(addr: u64) {
    const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041_000C;
    unsafe {
        let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
        let mut radio = HANDLE::default();
        let Ok(find) = BluetoothFindFirstRadio(&params, &mut radio) else { return };
        let mut ret = 0u32;
        let _ = DeviceIoControl(radio, IOCTL_BTH_DISCONNECT_DEVICE, Some(&addr as *const u64 as *const _), 8, None, 0, Some(&mut ret), None);
        let _ = CloseHandle(radio);
        let _ = BluetoothFindRadioClose(find);
    }
}

/// Associa un dispositivo nuovo. Se serve un PIN o una conferma, Windows mostra la sua finestra.
pub fn pair(id: &str) {
    let ok = DeviceInformation::CreateFromIdAsync(&HSTRING::from(id))
        .and_then(|op| op.get())
        .and_then(|info| info.Pairing())
        .and_then(|p| p.PairAsync())
        .and_then(|op| op.get())
        .and_then(|r| r.Status())
        .map(|s| s == DevicePairingResultStatus::Paired || s == DevicePairingResultStatus::AlreadyPaired)
        .unwrap_or(false);
    post(Ev::BtPaired(ok));
}

// ---- Avvisi passivi di collegamento (eventi HCI dello stack Bluetooth) ----

/// Iscrizione della finestra agli eventi HCI della radio: arrivano come WM_DEVICECHANGE.
pub struct Hci {
    radio: HANDLE,
    note: HDEVNOTIFY,
}

impl Hci {
    pub fn register(hwnd: HWND) -> Option<Hci> {
        unsafe {
            let params = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
            let mut radio = HANDLE::default();
            // con la radio spenta non c'è: si riprova quando si accende (WM_DEVICECHANGE / Ev::Radio)
            let find = BluetoothFindFirstRadio(&params, &mut radio).ok()?;
            let _ = BluetoothFindRadioClose(find);
            let mut f: DEV_BROADCAST_HANDLE = std::mem::zeroed();
            f.dbch_size = std::mem::size_of::<DEV_BROADCAST_HANDLE>() as u32;
            f.dbch_devicetype = DBT_DEVTYP_HANDLE.0;
            f.dbch_handle = radio;
            match RegisterDeviceNotificationW(hwnd, &f as *const _ as *const _, DEVICE_NOTIFY_WINDOW_HANDLE) {
                Ok(note) => Some(Hci { radio, note }),
                Err(_) => {
                    let _ = CloseHandle(radio);
                    None
                }
            }
        }
    }
}

impl Drop for Hci {
    fn drop(&mut self) {
        unsafe {
            let _ = UnregisterDeviceNotification(self.note);
            let _ = CloseHandle(self.radio);
        }
    }
}

/// Cosa dice un WM_DEVICECHANGE sulla radio.
#[derive(PartialEq)]
pub enum HciMsg {
    /// un dispositivo si è collegato o scollegato
    Link,
    /// la radio sta per sparire (chiavetta staccata): chiudere l'iscrizione
    Gone,
    Other,
}

pub fn hci_msg(wp: WPARAM, lp: LPARAM) -> HciMsg {
    const DBT_CUSTOMEVENT: usize = 0x8006;
    const DBT_DEVICEQUERYREMOVE: usize = 0x8001;
    const DBT_DEVICEREMOVEPENDING: usize = 0x8003;
    const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;
    if lp.0 == 0 {
        return HciMsg::Other;
    }
    unsafe {
        let hdr = &*(lp.0 as *const DEV_BROADCAST_HDR);
        if hdr.dbch_devicetype != DBT_DEVTYP_HANDLE {
            return HciMsg::Other;
        }
        match wp.0 {
            DBT_DEVICEQUERYREMOVE | DBT_DEVICEREMOVEPENDING | DBT_DEVICEREMOVECOMPLETE => HciMsg::Gone,
            DBT_CUSTOMEVENT => {
                let h = &*(lp.0 as *const DEV_BROADCAST_HANDLE);
                if h.dbch_eventguid != GUID_BLUETOOTH_HCI_EVENT {
                    return HciMsg::Other;
                }
                let info = &*(h.dbch_data.as_ptr() as *const BTH_HCI_EVENT_INFO);
                // solo i collegamenti veri (ACL classico o LE), non i canali voce SCO
                if info.connectionType as u32 == HCI_CONNECTION_TYPE_ACL || info.connectionType as u32 == HCI_CONNECTION_TYPE_LE {
                    HciMsg::Link
                } else {
                    HciMsg::Other
                }
            }
            _ => HciMsg::Other,
        }
    }
}
