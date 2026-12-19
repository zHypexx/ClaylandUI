//! Rete: schede attive, IP, gateway e stato di Internet. Windows ci avvisa quando cambia qualcosa.

use std::collections::HashMap;
use std::ffi::c_void;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::NetworkManagement::WiFi::*;
use windows::Win32::Networking::NetworkListManager::*;
use windows::Win32::Networking::WinSock::*;
use windows::Win32::System::Com::*;

use crate::{post, Ev};

#[derive(Clone, Default, PartialEq)]
pub struct Adapter {
    /// nome della rete (es. il nome del Wi-Fi) o della scheda
    pub name: String,
    pub alias: String,
    pub wifi: bool,
    pub ip: String,
    pub gw: String,
}

#[derive(Clone, Default, PartialEq)]
pub struct NetState {
    pub adapters: Vec<Adapter>,
    pub internet: bool,
    pub local: bool,
    /// qualità del segnale Wi-Fi 0-100, se disponibile
    pub signal: Option<u32>,
}

impl NetState {
    pub fn main(&self) -> Option<&Adapter> {
        self.adapters.iter().find(|a| !a.gw.is_empty()).or(self.adapters.first())
    }
}

unsafe extern "system" fn on_hint(_ctx: *const c_void, _h: NL_NETWORK_CONNECTIVITY_HINT) {
    post(Ev::Net);
}

unsafe extern "system" fn on_iface(_ctx: *const c_void, _row: *const MIB_IPINTERFACE_ROW, _t: MIB_NOTIFICATION_TYPE) {
    post(Ev::Net);
}

pub fn watch() {
    unsafe {
        let mut h1 = HANDLE::default();
        let _ = NotifyNetworkConnectivityHintChange(Some(on_hint), None, false, &mut h1);
        let mut h2 = HANDLE::default();
        let _ = NotifyIpInterfaceChange(AF_UNSPEC, Some(on_iface), None, false, &mut h2);
    }
}

fn guid_str(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1, g.data2, g.data3, g.data4[0], g.data4[1], g.data4[2], g.data4[3], g.data4[4], g.data4[5], g.data4[6], g.data4[7]
    )
}

unsafe fn sockaddr_v4(a: &SOCKET_ADDRESS) -> Option<String> {
    let sa = a.lpSockaddr;
    if sa.is_null() || (*sa).sa_family != AF_INET {
        return None;
    }
    let sin = &*(sa as *const SOCKADDR_IN);
    let b = sin.sin_addr.S_un.S_un_b;
    Some(format!("{}.{}.{}.{}", b.s_b1, b.s_b2, b.s_b3, b.s_b4))
}

/// Nomi delle reti connesse (es. nome del Wi-Fi), per id della scheda.
unsafe fn network_names() -> HashMap<String, String> {
    let mut map = HashMap::new();
    let Ok(nlm) = CoCreateInstance::<_, INetworkListManager>(&NetworkListManager, None, CLSCTX_ALL) else { return map };
    let Ok(en) = nlm.GetNetworkConnections() else { return map };
    loop {
        let mut item: [Option<INetworkConnection>; 1] = [None];
        let mut got = 0u32;
        if en.Next(&mut item, Some(&mut got)).is_err() || got == 0 {
            break;
        }
        if let Some(c) = &item[0] {
            if let (Ok(id), Ok(n)) = (c.GetAdapterId(), c.GetNetwork()) {
                if let Ok(name) = n.GetName() {
                    map.insert(guid_str(&id), name.to_string());
                }
            }
        }
    }
    map
}

unsafe fn wifi_signal() -> Option<u32> {
    let mut ver = 0u32;
    let mut h = HANDLE::default();
    if WlanOpenHandle(2, None, &mut ver, &mut h) != 0 {
        return None;
    }
    let mut out = None;
    let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
    if WlanEnumInterfaces(h, None, &mut list) == 0 && !list.is_null() {
        let l = &*list;
        let items = std::slice::from_raw_parts(l.InterfaceInfo.as_ptr(), l.dwNumberOfItems as usize);
        for it in items {
            if it.isState != wlan_interface_state_connected {
                continue;
            }
            let mut size = 0u32;
            let mut data: *mut c_void = std::ptr::null_mut();
            if WlanQueryInterface(h, &it.InterfaceGuid, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) == 0 && !data.is_null() {
                let a = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
                out = Some(a.wlanAssociationAttributes.wlanSignalQuality);
                WlanFreeMemory(data);
            }
        }
        WlanFreeMemory(list as *const c_void);
    }
    let _ = WlanCloseHandle(h, None);
    out
}

pub fn query() -> NetState {
    let mut st = NetState::default();
    unsafe {
        let mut hint = NL_NETWORK_CONNECTIVITY_HINT::default();
        if GetNetworkConnectivityHint(&mut hint).is_ok() {
            let lvl = hint.ConnectivityLevel.0;
            st.internet = lvl == NetworkConnectivityLevelHintInternetAccess.0 || lvl == NetworkConnectivityLevelHintConstrainedInternetAccess.0;
            st.local = st.internet || lvl == NetworkConnectivityLevelHintLocalAccess.0;
        }

        let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        let mut size: u32 = 16 * 1024;
        let mut buf: Vec<u64> = Vec::new();
        for _ in 0..3 {
            buf = vec![0u64; (size as usize + 7) / 8];
            let r = GetAdaptersAddresses(AF_UNSPEC.0 as u32, flags, None, Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH), &mut size);
            if r == ERROR_BUFFER_OVERFLOW.0 {
                continue;
            }
            if r != 0 {
                buf.clear();
            }
            break;
        }
        if buf.is_empty() {
            return st;
        }
        let names = network_names();
        let mut any_wifi = false;
        let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !p.is_null() {
            let a = &*p;
            p = a.Next;
            if a.OperStatus != IfOperStatusUp {
                continue;
            }
            // 6 = Ethernet, 71 = Wi-Fi; si escludono loopback, tunnel ecc.
            let wifi = a.IfType == 71;
            if a.IfType != 6 && !wifi {
                continue;
            }
            let mut ip = String::new();
            let mut u = a.FirstUnicastAddress;
            while !u.is_null() {
                if let Some(s) = sockaddr_v4(&(*u).Address) {
                    ip = s;
                    break;
                }
                u = (*u).Next;
            }
            let mut gw = String::new();
            let mut g = a.FirstGatewayAddress;
            while !g.is_null() {
                if let Some(s) = sockaddr_v4(&(*g).Address) {
                    gw = s;
                    break;
                }
                g = (*g).Next;
            }
            let alias = a.FriendlyName.to_string().unwrap_or_default();
            let desc = a.Description.to_string().unwrap_or_default().to_lowercase();
            // schede virtuali senza gateway (Hyper-V, VirtualBox, VMware...) non interessano
            let virt = ["virtual", "hyper-v", "vmware", "vpn", "tap-", "loopback", "bluetooth"].iter().any(|k| desc.contains(k));
            if gw.is_empty() && (virt || ip.is_empty()) {
                continue;
            }
            let id = a.AdapterName.to_string().unwrap_or_default().to_uppercase();
            // per il Wi-Fi si mostra il nome della rete; per il cavo il nome della scheda ("Ethernet"),
            // perché Windows chiama le reti via cavo con nomi generici come "Rete 2"
            let name = if wifi { names.get(&id).cloned().unwrap_or_else(|| alias.clone()) } else { alias.clone() };
            any_wifi |= wifi;
            st.adapters.push(Adapter { name, alias, wifi, ip, gw });
        }
        // prima le schede con gateway (quelle che portano a Internet)
        st.adapters.sort_by_key(|a| a.gw.is_empty());
        if any_wifi {
            st.signal = wifi_signal();
        }
    }
    st
}


/// Tempo di risposta (ms) di un indirizzo IPv4, o None se non risponde.
pub fn ping(ip: [u8; 4], timeout_ms: u32) -> Option<u32> {
    use windows::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho, ICMP_ECHO_REPLY};
    unsafe {
        let h = IcmpCreateFile().ok()?;
        let data = *b"claylandui-ping";
        let mut reply = vec![0u8; std::mem::size_of::<ICMP_ECHO_REPLY>() + data.len() + 8];
        let addr = u32::from_ne_bytes(ip);
        let n = IcmpSendEcho(h, addr, data.as_ptr() as *const _, data.len() as u16, None, reply.as_mut_ptr() as *mut _, reply.len() as u32, timeout_ms);
        let _ = IcmpCloseHandle(h);
        if n == 0 {
            return None;
        }
        let r = &*(reply.as_ptr() as *const ICMP_ECHO_REPLY);
        (r.Status == 0).then_some(r.RoundTripTime)
    }
}

// ---------- reti Wi-Fi ----------

/// Una rete Wi-Fi nei paraggi.
#[derive(Clone, Debug, PartialEq)]
pub struct Wifi {
    pub ssid: String,
    /// 0-100
    pub signal: u32,
    pub secure: bool,
    pub connected: bool,
    /// Windows la conosce già (profilo salvato): si collega senza password
    pub saved: bool,
    profile: String,
    iface: GUID,
    /// autenticazione e cifratura per il profilo nuovo
    auth: i32,
    cipher: i32,
}

struct Wlan(HANDLE);

impl Wlan {
    fn open() -> Option<Wlan> {
        let mut ver = 0u32;
        let mut h = HANDLE::default();
        unsafe { (WlanOpenHandle(2, None, &mut ver, &mut h) == 0).then_some(Wlan(h)) }
    }
    fn ifaces(&self) -> Vec<GUID> {
        let mut out = Vec::new();
        unsafe {
            let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
            if WlanEnumInterfaces(self.0, None, &mut list) == 0 && !list.is_null() {
                let l = &*list;
                for it in std::slice::from_raw_parts(l.InterfaceInfo.as_ptr(), l.dwNumberOfItems as usize) {
                    out.push(it.InterfaceGuid);
                }
                WlanFreeMemory(list as *const c_void);
            }
        }
        out
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe {
            let _ = WlanCloseHandle(self.0, None);
        }
    }
}

/// Il PC ha una scheda Wi-Fi.
pub fn has_wifi() -> bool {
    Wlan::open().is_some_and(|w| !w.ifaces().is_empty())
}

/// Chiede alla scheda di cercare le reti (il risultato arriva in qualche secondo).
pub fn wifi_scan() {
    if let Some(w) = Wlan::open() {
        for g in w.ifaces() {
            unsafe {
                let _ = WlanScan(w.0, &g, None, None, None);
            }
        }
    }
}

/// Perché l'elenco delle reti non c'è.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WifiErr {
    /// posizione di Windows spenta (da Windows 11 24H2 serve per vedere le reti)
    Denied,
    /// Wi-Fi spento
    Off,
}

/// Il Wi-Fi della scheda `g` è spento (dal pulsante di Windows o da un interruttore).
fn radio_off(w: &Wlan, g: &GUID) -> bool {
    unsafe {
        let mut size = 0u32;
        let mut p: *mut c_void = std::ptr::null_mut();
        if WlanQueryInterface(w.0, g, wlan_intf_opcode_radio_state, None, &mut size, &mut p, None) != 0 || p.is_null() {
            return false;
        }
        let rs = &*(p as *const WLAN_RADIO_STATE);
        let n = (rs.dwNumberOfPhys as usize).min(rs.PhyRadioState.len());
        let off = n > 0 && rs.PhyRadioState[..n].iter().all(|s| s.dot11SoftwareRadioState == dot11_radio_state_off || s.dot11HardwareRadioState == dot11_radio_state_off);
        WlanFreeMemory(p);
        off
    }
}

/// Accende o spegne il Wi-Fi (come il pulsante di Windows).
pub fn wifi_radio(on: bool) {
    use windows::Devices::Radios::*;
    let _ = Radio::RequestAccessAsync().and_then(|op| op.get());
    if let Ok(list) = Radio::GetRadiosAsync().and_then(|op| op.get()) {
        for r in list {
            if r.Kind().ok() == Some(RadioKind::WiFi) {
                let _ = r.SetStateAsync(if on { RadioState::On } else { RadioState::Off }).and_then(|op| op.get());
            }
        }
    }
}

/// Reti visibili, la connessa per prima, poi per segnale.
pub fn wifi_list() -> std::result::Result<Vec<Wifi>, WifiErr> {
    let mut out: Vec<Wifi> = Vec::new();
    let Some(w) = Wlan::open() else { return Ok(out) };
    let ifaces = w.ifaces();
    if !ifaces.is_empty() && ifaces.iter().all(|g| radio_off(&w, g)) {
        return Err(WifiErr::Off);
    }
    for g in ifaces {
        unsafe {
            let mut list: *mut WLAN_AVAILABLE_NETWORK_LIST = std::ptr::null_mut();
            let r = WlanGetAvailableNetworkList(w.0, &g, 0, None, &mut list);
            if r == ERROR_ACCESS_DENIED.0 {
                return Err(WifiErr::Denied);
            }
            if r != 0 || list.is_null() {
                continue;
            }
            let l = &*list;
            for n in std::slice::from_raw_parts(l.Network.as_ptr(), l.dwNumberOfItems as usize) {
                let len = (n.dot11Ssid.uSSIDLength as usize).min(32);
                if len == 0 {
                    continue;
                }
                let ssid = String::from_utf8_lossy(&n.dot11Ssid.ucSSID[..len]).to_string();
                let profile = String::from_utf16_lossy(&n.strProfileName).trim_end_matches('\0').to_string();
                let item = Wifi {
                    ssid: ssid.clone(),
                    signal: n.wlanSignalQuality,
                    secure: n.bSecurityEnabled.as_bool(),
                    connected: n.dwFlags & WLAN_AVAILABLE_NETWORK_CONNECTED != 0,
                    saved: n.dwFlags & WLAN_AVAILABLE_NETWORK_HAS_PROFILE != 0 && !profile.is_empty(),
                    profile,
                    iface: g,
                    auth: n.dot11DefaultAuthAlgorithm.0,
                    cipher: n.dot11DefaultCipherAlgorithm.0,
                };
                // la stessa rete compare più volte (con e senza profilo): si tiene la più utile
                match out.iter_mut().find(|o| o.ssid == ssid) {
                    Some(o) => {
                        if (item.connected, item.saved, item.signal) > (o.connected, o.saved, o.signal) {
                            *o = item;
                        }
                    }
                    None => out.push(item),
                }
            }
            WlanFreeMemory(list as *const c_void);
        }
    }
    out.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.signal.cmp(&a.signal)));
    Ok(out)
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Si collega: con il profilo salvato, oppure creando un profilo con la password data
/// (o senza, per le reti aperte). Il risultato si vede dallo stato della rete.
pub fn wifi_connect(n: &Wifi, password: Option<&str>) -> std::result::Result<(), String> {
    let w = Wlan::open().ok_or("Wi-Fi non disponibile")?;
    let profile = if n.saved {
        n.profile.clone()
    } else {
        // 1 aperta, 4 WPA-PSK, 7 WPA2-PSK, 9 WPA3-SAE (DOT11_AUTH_ALGORITHM)
        let (auth, enc) = match (n.secure, n.auth) {
            (false, _) => ("open", "none"),
            (true, 4) => ("WPAPSK", if n.cipher == 2 { "TKIP" } else { "AES" }),
            (true, 9) => ("WPA3SAE", "AES"),
            (true, 7) => ("WPA2PSK", if n.cipher == 2 { "TKIP" } else { "AES" }),
            _ => return Err("Questa rete si configura dalle impostazioni di Windows".into()),
        };
        let key = match (n.secure, password) {
            (true, Some(p)) if p.len() >= 8 => format!(
                "<sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
                xml(p)
            ),
            (true, _) => return Err("La password è di almeno 8 caratteri".into()),
            _ => String::new(),
        };
        let sae = if auth == "WPA3SAE" { "<transitionMode xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v4\">true</transitionMode>" } else { "" };
        let doc = format!(
            "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{n}</name><SSIDConfig><SSID><name>{n}</name></SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX>{sae}</authEncryption>{key}</security></MSM></WLANProfile>",
            n = xml(&n.ssid)
        );
        let mut reason = 0u32;
        let r = unsafe { WlanSetProfile(w.0, &n.iface, 0, &HSTRING::from(doc), None, true, None, &mut reason) };
        if r != 0 {
            return Err("Windows non ha accettato la rete".into());
        }
        n.ssid.clone()
    };
    let name = HSTRING::from(profile);
    let params = WLAN_CONNECTION_PARAMETERS {
        wlanConnectionMode: wlan_connection_mode_profile,
        strProfile: PCWSTR(name.as_ptr()),
        pDot11Ssid: std::ptr::null_mut(),
        pDesiredBssidList: std::ptr::null_mut(),
        dot11BssType: dot11_BSS_type_any,
        dwFlags: 0,
    };
    let r = unsafe { WlanConnect(w.0, &n.iface, &params, None) };
    if r != 0 {
        return Err("Connessione non riuscita".into());
    }
    Ok(())
}

/// Toglie la rete appena creata (password sbagliata).
pub fn wifi_forget(n: &Wifi) {
    if let Some(w) = Wlan::open() {
        unsafe {
            let _ = WlanDeleteProfile(w.0, &n.iface, &HSTRING::from(n.ssid.as_str()), None);
        }
    }
}

pub fn wifi_disconnect() {
    if let Some(w) = Wlan::open() {
        for g in w.ifaces() {
            unsafe {
                let _ = WlanDisconnect(w.0, &g, None);
            }
        }
    }
}
