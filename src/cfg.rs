//! Impostazioni personalizzabili (HKCU\Software\ClaylandUI), condivise da isola, barra e
//! finestra Impostazioni. La finestra le scrive e avvisa l'isola, che le rilegge.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;

use crate::sys;

/// Colori d'accento proposti (oltre a quello di Windows).
pub const ACCENTS: [(&str, (f32, f32, f32)); 8] = [
    ("Blu", (0.38, 0.65, 1.0)),
    ("Azzurro", (0.30, 0.82, 0.93)),
    ("Verde", (0.29, 0.87, 0.50)),
    ("Giallo", (0.98, 0.80, 0.27)),
    ("Arancione", (0.99, 0.57, 0.24)),
    ("Rosso", (0.97, 0.44, 0.44)),
    ("Rosa", (0.96, 0.45, 0.71)),
    ("Viola", (0.66, 0.55, 0.98)),
];

/// Elementi della pillola (isola a riposo), nell'ordine predefinito.
pub const PILL_ITEMS: [&str; 6] = ["Meteo", "CPU e RAM", "Rete", "Bluetooth", "Batteria", "Lingua"];
/// Elementi dell'isola: ognuno può stare nei controlli rapidi (mouse sopra) e/o nel pannello.
pub const ITEMS: [&str; 15] = ["Musica", "Volume", "Rete", "Bluetooth", "Lingua", "Cambio voce", "App in background", "Casse e microfono", "Meteo", "CPU e RAM", "Timer", "Traduttore", "Disegno", "Soundboard", "Clip"];
pub const N_ITEMS: usize = ITEMS.len();
pub const IT_MUSIC: u8 = 0;
pub const IT_VOL: u8 = 1;
pub const IT_NET: u8 = 2;
pub const IT_BT: u8 = 3;
pub const IT_LANG: u8 = 4;
pub const IT_VOICE: u8 = 5;
pub const IT_TRAY: u8 = 6;
pub const IT_DEVS: u8 = 7;
pub const IT_WEATHER: u8 = 8;
pub const IT_SYS: u8 = 9;
pub const IT_TIMER: u8 = 10;
pub const IT_TRANSLATE: u8 = 11;
pub const IT_DRAW: u8 = 12;
pub const IT_SOUND: u8 = 13;
pub const IT_CLIP: u8 = 14;
const PANEL_DEFAULT: [u8; N_ITEMS] = [8, 9, 10, 0, 1, 7, 5, 13, 14, 11, 6, 2, 3, 4, 12];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cfg {
    /// 0 = colore di Windows, 1.. = ACCENTS[n-1]
    pub accent: u8,
    /// 0 piccola, 1 normale, 2 grande
    pub island_size: u8,
    /// come compare l'isola: 0 scorre, 1 rimbalzo, 2 sfuma, 3 zoom, 4 nessuna
    pub island_anim: u8,
    /// bordo dello schermo dell'isola: 0 alto, 1 basso, 2 sinistra, 3 destra
    pub island_edge: u8,
    /// bordo dello schermo della barra delle applicazioni (stessi valori)
    pub dock_edge: u8,
    /// con isola e barra sullo stesso bordo, dove sta l'isola nella barra: 0 inizio, 1 centro, 2 fine
    pub island_bar_pos: u8,
    /// isola e barra sullo stesso bordo: 0 isola sopra la barra, 1 affiancate, 2 isola nella barra
    pub merge_style: u8,
    /// angoli della barra: 0 squadrati, 1 normali, 2 arrotondati, 3 pillola
    pub dock_round: u8,
    /// lingua: 0 come Windows, 1 italiano, 2 inglese
    pub ui_lang: u8,
    /// a schermo intero, quanto tenere il mouse in alto: 0 subito, 1 0,3 s, 2 0,5 s, 3 1 s
    pub island_trigger: u8,
    pub show_eq: bool,
    pub show_net: bool,
    pub show_bt: bool,
    pub show_battery: bool,
    pub show_lang: bool,
    pub osd_volume: bool,
    pub osd_conn: bool,
    pub hide_fullscreen: bool,
    pub dock: bool,
    /// 0 piccola (32), 1 normale (40), 2 grande (48)
    pub dock_size: u8,
    /// 0 si nasconde se coperta, 1 sempre visibile, 2 nascosta finché non porti il mouse in basso
    pub dock_hide: u8,
    /// 0 trasparente, 1 normale, 2 pieno
    pub dock_bg: u8,
    pub dock_start: bool,
    pub dock_desktop: bool,
    pub dock_trash: bool,
    pub dock_counter: bool,
    pub dock_previews: bool,
    pub pill_weather: bool,
    pub pill_sys: bool,
    pub side_bubbles: bool,
    /// modalità privacy: niente titoli dei brani, IP, nomi delle reti e città
    pub privacy: bool,
    /// le finestre di ClaylandUI non compaiono quando si condivide lo schermo
    pub capture_hide: bool,
    /// aggiornamenti da GitHub installati da soli
    pub auto_update: bool,
    /// ordine degli elementi della pillola (indici di PILL_ITEMS)
    pub pill_order: [u8; 6],
    /// controlli rapidi: ordine (indici di ITEMS) e quali sono accesi (bit)
    pub quick_order: [u8; N_ITEMS],
    pub quick_show: u32,
    /// pannello: ordine e quali sono accesi (bit)
    pub panel_order: [u8; N_ITEMS],
    pub panel_show: u32,
    /// tema: 0 scuro, 1 chiaro, 2 personalizzato
    pub theme: u8,
    /// colori del tema personalizzato (0xRRGGBB)
    pub c_bg: u32,
    pub c_fg: u32,
    pub c_card: u32,
    /// opacità dello sfondo dell'isola (40-100 %), per tutti i temi
    pub opacity: u8,
    /// colore d'accento libero (usato quando accent == ACCENT_CUSTOM)
    pub accent_rgb: u32,
    /// materiale di isola e barra: vetro liquido al posto dello sfondo pieno
    pub glass: bool,
    /// vetro colorato (altrimenti trasparente), colore e intensità (10-90 %)
    pub glass_tint_on: bool,
    pub glass_tint: u32,
    pub glass_tint_a: u8,
    /// sfocatura 0 leggera, 1 media, 2 forte; lente 0 lieve, 1 normale, 2 forte
    pub glass_blur: u8,
    pub glass_lens: u8,
    /// testo sopra il vetro: 0 automatico, 1 chiaro, 2 scuro
    pub glass_text: u8,
}

/// Indice di `accent` per il colore d'accento scelto liberamente.
pub const ACCENT_CUSTOM: u8 = ACCENTS.len() as u8 + 1;
/// Carattere predefinito.
pub const DEFAULT_FONT: &str = "Segoe UI Variable Text";

impl Cfg {
    pub fn pill_on(&self, item: u8) -> bool {
        match item {
            0 => self.pill_weather,
            1 => self.pill_sys,
            2 => self.show_net,
            3 => self.show_bt,
            4 => self.show_battery,
            _ => self.show_lang,
        }
    }
    pub fn set_pill_on(&mut self, item: u8, v: bool) {
        match item {
            0 => self.pill_weather = v,
            1 => self.pill_sys = v,
            2 => self.show_net = v,
            3 => self.show_bt = v,
            4 => self.show_battery = v,
            _ => self.show_lang = v,
        }
    }
    pub fn quick_on(&self, item: u8) -> bool {
        self.quick_show & (1 << item) != 0
    }
    pub fn panel_on(&self, item: u8) -> bool {
        self.panel_show & (1 << item) != 0
    }
}

/// Sposta l'elemento in posizione `i` di un passo (su = -1, giù = +1).
fn order<const N: usize>(name: &str) -> [u8; N] {
    let mut def = [0u8; N];
    for (i, v) in def.iter_mut().enumerate() {
        *v = i as u8;
    }
    order_or(name, def)
}

fn order_or<const N: usize>(name: &str, def: [u8; N]) -> [u8; N] {
    let Some(s) = st(name) else { return def };
    let mut seen = [false; N];
    let mut v: Vec<u8> = Vec::with_capacity(N);
    for x in s.split(',').filter_map(|x| x.trim().parse::<u8>().ok()) {
        if (x as usize) < N && !std::mem::replace(&mut seen[x as usize], true) {
            v.push(x);
        }
    }
    // elementi aggiunti in una versione più nuova: in fondo
    for (i, s) in seen.iter().enumerate() {
        if !s {
            v.push(i as u8);
        }
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&v);
    out
}

fn order_str(o: &[u8]) -> String {
    o.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
}

impl Default for Cfg {
    fn default() -> Self {
        Cfg {
            accent: 0,
            island_size: 1,
            island_anim: 0,
            island_edge: EDGE_TOP,
            dock_edge: EDGE_BOTTOM,
            island_bar_pos: 1,
            merge_style: 0,
            dock_round: 1,
            ui_lang: 0,
            island_trigger: 2,
            show_eq: true,
            show_net: true,
            show_bt: true,
            show_battery: true,
            show_lang: true,
            osd_volume: true,
            osd_conn: true,
            hide_fullscreen: true,
            dock: false,
            dock_size: 1,
            dock_hide: 0,
            dock_bg: 1,
            dock_start: true,
            dock_desktop: true,
            dock_trash: true,
            dock_counter: true,
            dock_previews: true,
            pill_weather: true,
            pill_sys: false,
            side_bubbles: true,
            privacy: false,
            capture_hide: false,
            auto_update: false,
            pill_order: [0, 1, 2, 3, 4, 5],
            quick_order: [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14],
            // musica, volume, rete, Bluetooth, lingua, voce e soundboard
            quick_show: 0b10_0000_0011_1111,
            panel_order: PANEL_DEFAULT,
            panel_show: (1 << N_ITEMS) - 1,
            theme: 0,
            c_bg: 0x1c1c24,
            c_fg: 0xf5f5f7,
            c_card: 0x2a2a34,
            opacity: 100,
            accent_rgb: 0x61a5ff,
            glass: false,
            glass_tint_on: false,
            glass_tint: 0x9ec5ff,
            glass_tint_a: 30,
            glass_blur: 1,
            glass_lens: 1,
            glass_text: 0,
        }
    }
}

static CFG: Mutex<Option<Cfg>> = Mutex::new(None);

fn b(name: &str, def: bool) -> bool {
    match st(name).as_deref() {
        Some("1") => true,
        Some("0") => false,
        _ => def,
    }
}

fn hex(name: &str, def: u32) -> u32 {
    st(name).and_then(|s| u32::from_str_radix(s.trim_start_matches('#'), 16).ok()).filter(|v| *v <= 0xffffff).unwrap_or(def)
}

pub const EDGE_TOP: u8 = 0;
pub const EDGE_BOTTOM: u8 = 1;
pub const EDGE_LEFT: u8 = 2;
pub const EDGE_RIGHT: u8 = 3;

/// Bordo verticale (sinistra o destra): la barra diventa una colonna.
pub fn edge_vertical(e: u8) -> bool {
    e >= EDGE_LEFT
}

fn n(name: &str, def: u8, max: u8) -> u8 {
    st(name).and_then(|s| s.parse::<u8>().ok()).filter(|v| *v <= max).unwrap_or(def)
}

fn read() -> Cfg {
    let d = Cfg::default();
    let c = Cfg {
        accent: n("Accent", d.accent, ACCENT_CUSTOM),
        island_size: n("IslandSize", d.island_size, 2),
        island_anim: n("IslandAnim", d.island_anim, 4),
        island_edge: std::env::var("DI_IEDGE").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 3).unwrap_or_else(|| n("IslandEdge", d.island_edge, 3)),
        dock_round: std::env::var("DI_DROUND").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 3).unwrap_or_else(|| n("DockRound", d.dock_round, 3)),
        merge_style: std::env::var("DI_MSTYLE").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 2).unwrap_or_else(|| n("MergeStyle", d.merge_style, 2)),
        island_bar_pos: std::env::var("DI_IBPOS").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 2).unwrap_or_else(|| n("IslandBarPos", d.island_bar_pos, 2)),
        dock_edge: std::env::var("DI_DEDGE").ok().and_then(|v| v.parse().ok()).filter(|v| *v <= 3).unwrap_or_else(|| n("DockEdge", d.dock_edge, 3)),
        ui_lang: n("Language", d.ui_lang, 2),
        island_trigger: n("IslandTrigger", d.island_trigger, 3),
        show_eq: b("ShowEq", d.show_eq),
        show_net: b("ShowNet", d.show_net),
        show_bt: b("ShowBt", d.show_bt),
        show_battery: b("ShowBattery", d.show_battery),
        show_lang: b("ShowLang", d.show_lang),
        osd_volume: b("OsdVolume", d.osd_volume),
        osd_conn: b("OsdConn", d.osd_conn),
        hide_fullscreen: b("HideFullscreen", d.hide_fullscreen),
        dock: b("Dock", d.dock),
        dock_size: n("DockSize", d.dock_size, 2),
        dock_hide: n("DockHide", d.dock_hide, 2),
        dock_bg: n("DockBg", d.dock_bg, 2),
        dock_start: b("DockStart", d.dock_start),
        dock_desktop: b("DockDesktop", d.dock_desktop),
        dock_trash: b("DockTrash", d.dock_trash),
        dock_counter: b("DockCounter", d.dock_counter),
        dock_previews: b("DockPreviews", d.dock_previews),
        pill_weather: b("PillWeather", d.pill_weather),
        pill_sys: b("PillSys", d.pill_sys),
        side_bubbles: b("SideBubbles", d.side_bubbles),
        privacy: b("Privacy", d.privacy),
        capture_hide: b("NascondiInCondivisione", d.capture_hide),
        auto_update: b("AutoUpdate", d.auto_update),
        pill_order: order("PillOrder"),
        quick_order: order("QuickOrder"),
        // elementi nuovi (assenti nell'ordine salvato da una versione vecchia): come da predefinito
        quick_show: {
            let saved = st("QuickOrder").map(|s| s.split(',').count()).unwrap_or(N_ITEMS);
            let mut q = st("QuickShow").and_then(|s| s.parse::<u32>().ok()).unwrap_or(d.quick_show) & ((1 << N_ITEMS) - 1);
            for i in saved..N_ITEMS {
                q = (q & !(1 << i)) | (d.quick_show & (1 << i));
            }
            q
        },
        panel_order: order_or("PanelOrder", PANEL_DEFAULT),
        panel_show: match st("PanelShow").and_then(|s| s.parse::<u32>().ok()) {
            Some(v) => {
                // elementi nuovi (assenti nell'ordine salvato): accesi
                let saved = st("PanelOrder").map(|s| s.split(',').count()).unwrap_or(N_ITEMS);
                let mut v = v & ((1 << N_ITEMS) - 1);
                for i in saved..N_ITEMS {
                    v |= 1 << i;
                }
                v
            }
            None => {
                // dalla versione vecchia: meteo, sistema e timer si potevano già spegnere
                let mut v = d.panel_show;
                for (k, it) in [("PanelWeather", IT_WEATHER), ("PanelSys", IT_SYS), ("PanelTimer", IT_TIMER)] {
                    if !b(k, true) {
                        v &= !(1 << it);
                    }
                }
                v
            }
        },
        theme: n("Theme", d.theme, 2),
        c_bg: hex("ThemeBg", d.c_bg),
        c_fg: hex("ThemeFg", d.c_fg),
        c_card: hex("ThemeCard", d.c_card),
        opacity: n("Opacity", d.opacity, 100).max(40),
        accent_rgb: hex("AccentRgb", d.accent_rgb),
        // DI_GLASS: solo per le prove (vetro acceso senza toccare il registro)
        glass: b("Glass", d.glass) || std::env::var("DI_GLASS").is_ok(),
        glass_tint_on: b("GlassTintOn", d.glass_tint_on),
        glass_tint: hex("GlassTint", d.glass_tint),
        glass_tint_a: n("GlassTintA", d.glass_tint_a, 90).max(10),
        glass_blur: n("GlassBlur", d.glass_blur, 2),
        glass_lens: n("GlassLens", d.glass_lens, 2),
        glass_text: n("GlassText", d.glass_text, 2),
    };
    crate::i18n::apply(c.ui_lang);
    c
}

pub fn save(c: &Cfg) {
    let bs = |v: bool| if v { "1" } else { "0" };
    put("Accent", &c.accent.to_string());
    put("IslandSize", &c.island_size.to_string());
    put("IslandAnim", &c.island_anim.to_string());
    put("IslandEdge", &c.island_edge.to_string());
    put("DockEdge", &c.dock_edge.to_string());
    put("IslandBarPos", &c.island_bar_pos.to_string());
    put("MergeStyle", &c.merge_style.to_string());
    put("DockRound", &c.dock_round.to_string());
    put("Language", &c.ui_lang.to_string());
    crate::i18n::apply(c.ui_lang);
    put("IslandTrigger", &c.island_trigger.to_string());
    put("ShowEq", bs(c.show_eq));
    put("ShowNet", bs(c.show_net));
    put("ShowBt", bs(c.show_bt));
    put("ShowBattery", bs(c.show_battery));
    put("ShowLang", bs(c.show_lang));
    put("OsdVolume", bs(c.osd_volume));
    put("OsdConn", bs(c.osd_conn));
    put("HideFullscreen", bs(c.hide_fullscreen));
    put("Dock", bs(c.dock));
    put("DockSize", &c.dock_size.to_string());
    put("DockHide", &c.dock_hide.to_string());
    put("DockBg", &c.dock_bg.to_string());
    put("DockStart", bs(c.dock_start));
    put("DockDesktop", bs(c.dock_desktop));
    put("DockTrash", bs(c.dock_trash));
    put("DockCounter", bs(c.dock_counter));
    put("DockPreviews", bs(c.dock_previews));
    put("PillWeather", bs(c.pill_weather));
    put("PillSys", bs(c.pill_sys));
    put("SideBubbles", bs(c.side_bubbles));
    put("Privacy", bs(c.privacy));
    put("NascondiInCondivisione", bs(c.capture_hide));
    put("AutoUpdate", bs(c.auto_update));
    put("PillOrder", &order_str(&c.pill_order));
    put("QuickOrder", &order_str(&c.quick_order));
    put("QuickShow", &c.quick_show.to_string());
    put("PanelOrder", &order_str(&c.panel_order));
    put("PanelShow", &c.panel_show.to_string());
    put("Theme", &c.theme.to_string());
    put("ThemeBg", &format!("{:06x}", c.c_bg));
    put("ThemeFg", &format!("{:06x}", c.c_fg));
    put("ThemeCard", &format!("{:06x}", c.c_card));
    put("Opacity", &c.opacity.to_string());
    put("AccentRgb", &format!("{:06x}", c.accent_rgb));
    put("Glass", bs(c.glass));
    put("GlassTintOn", bs(c.glass_tint_on));
    put("GlassTint", &format!("{:06x}", c.glass_tint));
    put("GlassTintA", &c.glass_tint_a.to_string());
    put("GlassBlur", &c.glass_blur.to_string());
    put("GlassLens", &c.glass_lens.to_string());
    put("GlassText", &c.glass_text.to_string());
    match scope() {
        None => *CFG.lock().unwrap() = Some(*c),
        Some(p) => {
            put(&format!("{p}Custom"), "1");
            MON.lock().unwrap().clear();
            CUSTOM.lock().unwrap().clear();
        }
    }
    GEN.fetch_add(1, Ordering::Relaxed);
}

/// Impostazioni correnti (lette dal registro la prima volta). Dentro `with_mon` sono quelle
/// di quel monitor, se ne ha di sue.
pub fn get() -> Cfg {
    if let Some(p) = scope() {
        let mut m = MON.lock().unwrap();
        return *m.entry(p).or_insert_with(read);
    }
    let mut g = CFG.lock().unwrap();
    *g.get_or_insert_with(read)
}

/// Rilegge dal registro (dopo un avviso della finestra Impostazioni).
pub fn reload() -> Cfg {
    MON.lock().unwrap().clear();
    CUSTOM.lock().unwrap().clear();
    let c = SCOPE.with(|sc| {
        let old = sc.borrow_mut().take();
        let c = read();
        *sc.borrow_mut() = old;
        c
    });
    *CFG.lock().unwrap() = Some(c);
    GEN.fetch_add(1, Ordering::Relaxed);
    if scope().is_some() {
        get()
    } else {
        c
    }
}

// ---------- impostazioni per monitor ----------
//
// Ogni monitor può avere impostazioni sue per l'isola (e il suo aspetto). Si salvano accanto a
// quelle comuni con un prefisso ("Mon1a2b3c4d.IslandSize"); quelle che non ha seguono le comuni.

/// Impostazioni che un monitor può avere sue.
const PER_MON: &[&str] = &[
    "IslandSize", "IslandAnim", "IslandEdge", "IslandBarPos", "MergeStyle", "IslandTrigger", "ShowEq", "ShowNet", "ShowBt", "ShowBattery", "ShowLang", "OsdVolume", "OsdConn", "HideFullscreen",
    "PillWeather", "PillSys", "SideBubbles", "PillOrder", "QuickOrder", "QuickShow", "PanelOrder", "PanelShow", "Theme", "ThemeBg", "ThemeFg", "ThemeCard", "Opacity", "Accent", "AccentRgb", "Glass",
    "GlassTintOn", "GlassTint", "GlassTintA", "GlassBlur", "GlassLens", "GlassText",
];

thread_local! {
    /// prefisso del monitor di cui si leggono o scrivono le impostazioni
    static SCOPE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}
/// impostazioni lette per ogni monitor che ne ha di sue (per prefisso)
static MON: Mutex<Option<std::collections::HashMap<String, Cfg>>> = Mutex::new(None);
/// quali monitor hanno impostazioni loro (per prefisso)
static CUSTOM: Mutex<Option<std::collections::HashMap<String, bool>>> = Mutex::new(None);

trait Cache<V> {
    fn clear(&mut self);
    fn entry(&mut self, k: String) -> std::collections::hash_map::Entry<'_, String, V>;
}
impl<V> Cache<V> for Option<std::collections::HashMap<String, V>> {
    fn clear(&mut self) {
        *self = None;
    }
    fn entry(&mut self, k: String) -> std::collections::hash_map::Entry<'_, String, V> {
        self.get_or_insert_with(Default::default).entry(k)
    }
}

fn scope() -> Option<String> {
    SCOPE.with(|s| s.borrow().clone())
}

/// Numero che cambia col monitor in uso (per le cache dei colori).
pub fn scope_id() -> u64 {
    SCOPE.with(|s| s.borrow().as_deref().map(fnv).unwrap_or(0))
}

fn fnv(s: &str) -> u64 {
    s.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

/// Prefisso delle impostazioni di un monitor (dalla sua identità, vedi `sys::Mon::key`).
pub fn mon_prefix(key: &str) -> String {
    format!("Mon{:08x}.", fnv(key) as u32)
}

/// Lettura che tiene conto del monitor: prima la sua impostazione, poi quella comune.
fn st(name: &str) -> Option<String> {
    match scope() {
        Some(p) if PER_MON.contains(&name) => sys::setting(&format!("{p}{name}")).or_else(|| sys::setting(name)),
        _ => sys::setting(name),
    }
}

/// Scrittura che tiene conto del monitor (le impostazioni comuni restano comuni).
fn put(name: &str, v: &str) {
    match scope() {
        Some(p) if PER_MON.contains(&name) => sys::set_setting(&format!("{p}{name}"), v),
        _ => sys::set_setting(name, v),
    }
}

/// Il monitor ha impostazioni sue?
pub fn mon_custom(key: &str) -> bool {
    let p = mon_prefix(key);
    *CUSTOM.lock().unwrap().entry(p.clone()).or_insert_with(|| sys::setting(&format!("{p}Custom")).as_deref() == Some("1"))
}

/// L'isola si vede su questo monitor? (si può spegnere monitor per monitor)
pub fn island_on(key: &str) -> bool {
    sys::setting(&format!("{}Island", mon_prefix(key))).as_deref() != Some("0")
}

pub fn set_island_on(key: &str, on: bool) {
    sys::set_setting(&format!("{}Island", mon_prefix(key)), if on { "1" } else { "0" });
}

/// Esegue `f` con le impostazioni del monitor `key` (quelle comuni se non ne ha di sue).
pub fn with_mon<R>(key: Option<&str>, f: impl FnOnce() -> R) -> R {
    let p = key.filter(|k| mon_custom(k)).map(mon_prefix);
    with_prefix(p, f)
}

fn with_prefix<R>(p: Option<String>, f: impl FnOnce() -> R) -> R {
    let old = SCOPE.with(|s| std::mem::replace(&mut *s.borrow_mut(), p));
    let r = f();
    SCOPE.with(|s| *s.borrow_mut() = old);
    r
}

/// Impostazioni del monitor `key`.
pub fn for_mon(key: &str) -> Cfg {
    with_mon(Some(key), get)
}

/// Finestra Impostazioni: da qui in poi si leggono e scrivono le impostazioni di questo monitor
/// (None: quelle comuni).
pub fn edit_mon(key: Option<&str>) {
    SCOPE.with(|s| *s.borrow_mut() = key.map(mon_prefix));
}

/// Toglie le impostazioni proprie di un monitor: torna a seguire quelle comuni.
pub fn clear_mon(key: &str) {
    let p = mon_prefix(key);
    for n in PER_MON.iter().chain(["Custom"].iter()) {
        sys::delete_setting(&format!("{p}{n}"));
    }
    MON.lock().unwrap().clear();
    CUSTOM.lock().unwrap().clear();
    GEN.fetch_add(1, Ordering::Relaxed);
}

static GEN: AtomicU32 = AtomicU32::new(1);

/// Cambia ogni volta che le impostazioni cambiano (per le cache dei colori).
pub fn generation() -> u32 {
    GEN.load(Ordering::Relaxed)
}

/// Carattere scelto per i testi dell'isola.
pub fn font() -> String {
    sys::setting("Font").filter(|s| !s.trim().is_empty()).unwrap_or_else(|| DEFAULT_FONT.to_string())
}

pub fn set_font(name: &str) {
    if name == DEFAULT_FONT || name.is_empty() {
        sys::delete_setting("Font");
    } else {
        sys::set_setting("Font", name);
    }
    GEN.fetch_add(1, Ordering::Relaxed);
}

pub fn rgb3(v: u32) -> (f32, f32, f32) {
    (((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0)
}

/// Colore d'accento scelto (None = quello di Windows).
pub fn accent() -> Option<(f32, f32, f32)> {
    let c = get();
    let a = c.accent as usize;
    if c.accent == ACCENT_CUSTOM {
        return Some(rgb3(c.accent_rgb));
    }
    (a > 0).then(|| ACCENTS[(a - 1).min(ACCENTS.len() - 1)].1)
}

pub fn island_scale() -> f32 {
    [0.88, 1.0, 1.15][get().island_size.min(2) as usize]
}

pub fn dock_item() -> f32 {
    [32.0, 40.0, 48.0][get().dock_size.min(2) as usize]
}

pub fn dock_bg_alpha() -> f32 {
    [0.55, 0.8, 0.97][get().dock_bg.min(2) as usize]
}
