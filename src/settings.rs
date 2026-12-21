//! Finestra Impostazioni: personalizza l'isola e la barra delle applicazioni.
//! Ogni modifica si salva subito e l'isola in esecuzione la applica all'istante.

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::cfg::{self, Cfg, ACCENTS, ACCENT_CUSTOM, ITEMS, PILL_ITEMS};
use crate::theme::{self, Def, Pal};
use crate::gfx::*;
use crate::svg::Ic;
use crate::sys;
use crate::ui::*;

pub const CLASS: PCWSTR = w!("ClaylandUISettings");

/// misura all'apertura, minima, e larghezza massima dei contenuti
const W: f32 = 980.0;
const H: f32 = 720.0;
const MIN: (f32, f32) = (800.0, 520.0);
const MAX_W: f32 = 780.0;
const SIDE: f32 = 240.0;
/// ricerca: campo, X, risultati
const FIND_F: u32 = 2600;
const FIND_X: u32 = 2601;
const FIND_R: u32 = 2610; // 2610..2640
/// posto dello scorrimento dei risultati
const FIND_I: usize = 9;
/// pagine nel menu: icona, nome, colore
const PAGES: [(Ic, &str, u32); 8] = [
    (Ic::Pill, "Isola", 0x2f7cf6),
    (Ic::Palette, "Tema", 0xb052e0),
    (Ic::PartlyCloudy, "Widget", 0x1ba6c9),
    (Ic::Taskbar, "Barra delle applicazioni", 0x5a5fe0),
    (Ic::Gear, "Generale", 0x74767f),
    (Ic::Refresh, "Aggiornamenti", 0x2fa866),
    (Ic::Apps, "Funzionalità", 0xe8833a),
    (Ic::Info, "Informazioni", 0x4a8fbd),
];
/// Quello che la ricerca trova fuori dalle righe normali: pagina, scheda, sezione, nome, altre parole.
const EXTRA: [(u32, u8, &str, &str, &str); 34] = [
    (1, 0, "", "Elementi dell'isola", "mostrare nascondere ordine icone batteria rete lingua"),
    (6, 0, "", "Temi", "scuro chiaro personalizzato colori"),
    (6, 0, "TEMA", "Sfondo", "colore isola"),
    (6, 0, "COLORE D'ACCENTO", "Colore d'accento", "evidenza windows"),
    (6, 0, "SFONDO", "Materiale", "liquid glass vetro pieno trasparente"),
    (6, 0, "SFONDO", "Colore del vetro", "tinta liquid glass"),
    (6, 0, "SFONDO", "Sfocatura", "vetro liquid glass blur"),
    (6, 0, "SFONDO", "Effetto lente", "vetro liquid glass rifrazione"),
    (6, 0, "SFONDO", "Testo", "vetro chiaro scuro leggibile"),
    (6, 0, "SFONDO", "Opacità", "trasparenza"),
    (6, 0, "CARATTERE", "Carattere", "font scrittura"),
    (6, 0, "SALVA E CONDIVIDI", "Salva e condividi", "esporta importa codice tema"),
    (5, 0, "METEO", "Meteo", "città temperatura previsioni"),
    (5, 1, "", "Cambio voce", "microfono discord effetti"),
    (5, 1, "", "Ascolto di prova", "senti la voce cuffie"),
    (5, 1, "VOCI", "Voci", "profonda acuta robot radio"),
    (5, 1, "REGOLAZIONI", "Regolazioni", "tono timbro eco radio volume"),
    (5, 1, "MICROFONO", "Microfono", "installa cambio voce"),
    (5, 1, "DISCORD", "Discord", "voce chiamate"),
    (5, 2, "", "Soundboard", "suoni effetti tasti"),
    (5, 2, "", "Volume dei suoni", "soundboard"),
    (5, 2, "", "Ascolto in cuffia", "soundboard suoni"),
    (5, 3, "", "Clip attive", "registrazione schermo video replay"),
    (5, 3, "", "Tasto di salvataggio", "clip scorciatoia combinazione"),
    (5, 3, "", "Durata", "clip secondi minuti"),
    (5, 3, "VIDEO", "Risoluzione", "clip 1080p 720p schermo"),
    (5, 3, "VIDEO", "Fotogrammi", "clip fps 30 60"),
    (5, 3, "VIDEO", "Qualità video", "clip peso"),
    (5, 3, "AUDIO", "Audio del PC", "clip suono"),
    (5, 3, "AUDIO", "Microfono nelle clip", "clip voce"),
    (5, 3, "AUDIO", "Qualità audio", "clip kbps"),
    (9, 0, "", "Funzionalità", "elenco cosa sa fare novità antivirus"),
    (4, 0, "", "Informazioni", "versione licenza gesti"),
    (4, 0, "GESTI", "Gesti", "mouse clic rotellina"),
];

thread_local! {
    /// righe disegnate nell'ultimo fotogramma (nome, posto): la ricerca ci scorre fin sopra
    static MARKS: std::cell::RefCell<Vec<(String, Rc)>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn mark(t: &str, r: Rc) {
    MARKS.with(|m| m.borrow_mut().push((t.to_string(), r)));
}

/// Una voce trovata dalla ricerca.
#[derive(Clone)]
struct Hit {
    page: u32,
    tab: u8,
    group: String,
    title: String,
    /// tutto quello in cui cercare, minuscolo e senza accenti
    words: String,
}

/// Minuscolo e senza accenti: "Funzionalità" si trova anche scrivendo "funzionalita".
fn plain(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'á' => 'a',
            'è' | 'é' => 'e',
            'ì' | 'í' => 'i',
            'ò' | 'ó' => 'o',
            'ù' | 'ú' => 'u',
            '’' => '\'',
            c => c,
        })
        .collect()
}

/// Voci che contengono tutte le parole cercate: prima quelle col nome che comincia così.
fn matches(all: &[Hit], q: &str) -> Vec<Hit> {
    let q = plain(q);
    let words: Vec<&str> = q.split_whitespace().collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<(u8, &Hit)> = all
        .iter()
        .filter(|h| words.iter().all(|w| h.words.contains(w)))
        .map(|h| {
            let t = plain(&crate::i18n::tr(&h.title));
            let rank = if t.starts_with(q.trim()) { 0 } else if words.iter().all(|w| t.contains(w)) { 1 } else { 2 };
            (rank, h)
        })
        .collect();
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1.clone()).take(30).collect()
}

/// Finto sfondo del desktop dietro le anteprime.
fn wallpaper(u: &Ui, r: Rc) {
    let g = u.g();
    g.grad_rr(r, 14.0, Col(0.16, 0.24, 0.46, 1.0), Col(0.42, 0.22, 0.44, 1.0));
    if g.push_clip(r, 14.0, 1.0) {
        g.circle(r.x + r.w * 0.16, r.y + r.h * 1.1, r.h * 0.75, Col(0.25, 0.62, 0.78, 0.28));
        g.circle(r.x + r.w * 0.86, r.y - r.h * 0.1, r.h * 0.7, Col(0.95, 0.55, 0.45, 0.24));
        g.circle(r.x + r.w * 0.62, r.y + r.h * 1.25, r.h * 0.6, Col(0.55, 0.40, 0.95, 0.22));
        g.pop_clip();
    }
    g.stroke_rr(r.inset(0.5, 0.5), 13.5, Col(1.0, 1.0, 1.0, 0.10), 1.0);
}

// id dei controlli
const NAV: u32 = 1; // 1..=4
const T_EQ: u32 = 100;
const T_NET: u32 = 101;
const T_BT: u32 = 102;
const T_BAT: u32 = 103;
const T_LANG: u32 = 104;
const T_OSDV: u32 = 105;
const T_OSDC: u32 = 106;
const T_FULL: u32 = 107;
const T_PRIV: u32 = 150;
const T_CAPT: u32 = 151;
const T_DOCK: u32 = 110;
const T_START: u32 = 111;
const T_DESK: u32 = 112;
const T_TRASH: u32 = 113;
const T_COUNT: u32 = 114;
const T_AUTO: u32 = 120;
const T_GOPT: u32 = 121;
const S_ISIZE: u32 = 200;
const S_DSIZE: u32 = 210;
const S_DBG: u32 = 220;
const S_DHIDE: u32 = 230;
const S_IANIM: u32 = 240;
const S_ITRIG: u32 = 250;
const S_LANG: u32 = 260;
const SW: u32 = 300;
const B_RUN: u32 = 400;
const B_UNINST: u32 = 401;
const B_RESET: u32 = 402;
const B_SEARCH: u32 = 403;
const B_CLEAR: u32 = 404;
const R_CITY: u32 = 410; // 410..416
const T_PVIEW: u32 = 115;
const T_PWX: u32 = 130;
const T_PSYS: u32 = 132;
const T_BUBS: u32 = 135;
/// tema: riquadri, preset salvati (+ elimina), colori, selettore, carattere, condivisione
const TH_TILE: u32 = 700; // 700..703
const TH_PRESET: u32 = 710; // 710..750
const TH_PDEL: u32 = 750; // 750..790
const C_ROW: u32 = 800; // 800..803 apre il selettore di quel colore
const C_HUE: u32 = 810;
const C_SAT: u32 = 811;
const C_VAL: u32 = 812;
const C_HEX: u32 = 813;
const C_OPA: u32 = 814;
const C_QUICK: u32 = 820; // 820..832 colori pronti
const F_FIELD: u32 = 840;
const F_ROW: u32 = 850; // 850..860
const B_SAVE: u32 = 880;
const B_EXPORT: u32 = 881;
const B_COPY: u32 = 882;
const B_IMPORT: u32 = 883;
const B_PASTE: u32 = 884;
const N_FIELD: u32 = 885;
const N_OK: u32 = 886;
const N_CANCEL: u32 = 887;
/// elementi trascinabili nell'anteprima
const D_PILL: u32 = 900; // 900..906
const D_QUICK: u32 = 910; // 910..924
/// cambia voce: voci pronte e salvate, X per eliminare, microfoni, comandi, cursori
const V_PRESET: u32 = 1000; // 1000..1040
const V_PDEL: u32 = 1050; // 1050..1090
const V_MIC: u32 = 1100; // 1100..1120
const V_ON: u32 = 1130;
const V_ROBOT: u32 = 1131;
const V_RESET: u32 = 1132;
const V_SAVE: u32 = 1133;
const V_NAME: u32 = 1134;
const V_NOK: u32 = 1135;
const V_NCANCEL: u32 = 1136;
const V_DISCORD: u32 = 1137;
const V_LISTEN: u32 = 1138;
// soundboard
// schede degli elementi dell'isola (una per elemento, nella modalità scelta)
const G_CARD: u32 = 1500; // 1500..1516
const S_IMODE: u32 = 270; // 270..273
const S_WTAB: u32 = 280; // 280..283
/// bordo dello schermo di isola e barra: 0 alto, 1 basso, 2 sinistra, 3 destra
const S_IEDGE: u32 = 290; // 290..293
const S_DEDGE: u32 = 295; // 295..298
const S_IBPOS: u32 = 1890; // 1890..1892
const S_MSTYLE: u32 = 1894; // 1894..1896
const S_DROUND: u32 = 1898; // 1898..1901
const EDGES: [&str; 4] = ["In alto", "In basso", "A sinistra", "A destra"];
const CARD_H: f32 = 60.0;
const CARD_GAP: f32 = 10.0;
const COLS: usize = 3;
// soundboard
const SB_PLAY: u32 = 1700; // 1700..1724
const SB_KEY: u32 = 1730; // 1730..1754
const SB_DEL: u32 = 1760; // 1760..1784
const SB_ADD: u32 = 1790;
const SB_STOP: u32 = 1791;
const SB_VOL: u32 = 1792; // 1792..1796
const SB_HEAR: u32 = 1797;
// clip
const CL_ON: u32 = 1800;
const CL_KEY: u32 = 1801;
const CL_DIR: u32 = 1802;
const CL_SYS: u32 = 1803;
const CL_MIC: u32 = 1804;
const CL_SECS: u32 = 1810; // 1810..1815
const CL_RES: u32 = 1820; // 1820..1823
const CL_FPS: u32 = 1825; // 1825..1827
const CL_Q: u32 = 1830; // 1830..1834
const CL_AQ: u32 = 1840; // 1840..1844
const CL_END: u32 = 1845;
/// vetro liquido: materiale, colori, intensità, sfocatura, lente, testo
const GL_MAT: u32 = 1850; // 1850..1852
const GL_SW: u32 = 1855; // 1855..1865 (0 nessuno, 1.. pronti, ultimo scelto)
const GL_OPA: u32 = 1866;
const GL_BLUR: u32 = 1870; // 1870..1873
const GL_LENS: u32 = 1875; // 1875..1878
const GL_TEXT: u32 = 1880; // 1880..1883
const GL_END: u32 = 1885;
/// colori pronti per il vetro: nome, 0xRRGGBB
const GLASS_COLS: [(&str, u32); 7] = [("Bianco", 0xffffff), ("Grafite", 0x2c2c30), ("Azzurro", 0x7fb8ff), ("Viola", 0xb48cff), ("Rosa", 0xff8fb8), ("Arancio", 0xffb366), ("Verde", 0x7fdca0)];
const V_SL: u32 = 1140; // 1140..1145: tono, timbro, radio, eco, volume
/// pagine: 1 isola, 6 tema, 5 widget, 7 voce, 2 barra, 3 generale, 8 aggiornamenti,
/// 9 funzionalità, 4 informazioni (in quest'ordine a sinistra)
const ORDER: [u32; 8] = [1, 6, 5, 2, 3, 8, 9, 4];
const TITLES: [&str; 9] = ["Isola", "Barra delle applicazioni", "Generale", "Informazioni", "Widget", "Tema", "Widget", "Aggiornamenti", "Funzionalità"];
// aggiornamenti
const T_AUPD: u32 = 2000;
// monitor: scelta, isola accesa, impostazioni proprie
const S_MON: u32 = 2500; // 2500..2516
const T_MISL: u32 = 2520;
const S_MOWN: u32 = 2521; // 2521..2522
const B_UCHECK: u32 = 2001;
const B_UVER: u32 = 2100; // 2100..2400: versioni
/// colori pronti nel selettore
const QUICK_COLS: [u32; 12] = [0x000000, 0x1c1c24, 0x2b2d42, 0x14213d, 0x1b4332, 0x3c1642, 0x6b2737, 0xf4f4f6, 0xfff4e0, 0xe0f2ff, 0xffd6e8, 0xffffff];
/// caratteri suggeriti quando la ricerca è vuota
const FONT_HINTS: [&str; 10] = ["Segoe UI", "Segoe UI Variable Display", "Bahnschrift", "Cascadia Code", "Consolas", "Georgia", "Verdana", "Trebuchet MS", "Comic Sans MS", "Calibri"];

#[derive(Clone, Copy, PartialEq)]
enum Focus {
    Font,
    Hex,
    Name,
}

/// Elemento dell'anteprima che si sta trascinando.
struct Drag {
    list: u8,
    item: u8,
    grab: f32,
    x0: f32,
    moved: bool,
}

/// Larghezza di ogni scelta: almeno `min`, di più se un nome è lungo.
fn opt_w(u: &Ui, opts: &[&str], min: f32) -> f32 {
    opts.iter().map(|o| u.measure(o, 13.0, 600) + 26.0).fold(min, f32::max)
}

enum Row {
    Toggle(u32, &'static str, &'static str, bool),
    Seg(u32, &'static str, &'static str, &'static [&'static str], usize),
    Button(u32, String, String, &'static str, bool),
}

impl Row {
    fn title(&self) -> &str {
        match self {
            Row::Toggle(_, t, _, _) | Row::Seg(_, t, _, _, _) => t,
            Row::Button(_, t, _, _, _) => t,
        }
    }
    fn desc(&self) -> &str {
        match self {
            Row::Toggle(_, _, d, _) | Row::Seg(_, _, d, _, _) => d,
            Row::Button(_, _, d, _, _) => d,
        }
    }
    /// Quanto spazio resta al testo, accanto al controllo.
    fn text_w(&self, u: &Ui, w: f32) -> f32 {
        match self {
            Row::Toggle(..) => w - 110.0,
            Row::Seg(_, _, _, opts, _) => w - Self::seg_w(u, opts, w) - 60.0,
            Row::Button(_, _, _, lbl, _) => w - u.measure(lbl, 14.0, 500) - 100.0,
        }
    }
    /// Larghezza di una scelta multipla: molte scelte si stringono per lasciare spazio al titolo.
    fn seg_w(u: &Ui, opts: &[&str], w: f32) -> f32 {
        (opts.len() as f32 * opt_w(u, opts, 96.0)).min(w - 240.0)
    }
    /// Altezza della riga: la descrizione va a capo invece di essere tagliata.
    fn height(&self, u: &Ui, w: f32) -> f32 {
        if self.desc().is_empty() {
            return 52.0;
        }
        (12.0 + 21.0 + u.wrap_h(self.desc(), 12.5, 400, self.text_w(u, w)) + 13.0).max(64.0)
    }
}

struct Settings {
    page: u32,
    c: Cfg,
    /// monitor collegati; quale si sta personalizzando (0: tutti)
    mons: Vec<sys::Mon>,
    mon_sel: usize,
    scroll: [f32; 10],
    /// dove deve arrivare lo scorrimento (la rotellina sposta questo, il disegno lo raggiunge piano)
    scroll_to: [f32; 10],
    /// aggiornamenti: versioni pubblicate, richiesta in corso, messaggio, installazione in corso
    upd_list: Option<Vec<crate::update::Release>>,
    upd_rx: Option<std::sync::mpsc::Receiver<std::result::Result<Vec<crate::update::Release>, String>>>,
    upd_msg: String,
    upd_inst: Option<std::sync::mpsc::Receiver<std::result::Result<(), String>>>,
    content_h: f32,
    running: bool,
    query: String,
    results: Vec<crate::weather::City>,
    search_msg: String,
    search_rx: Option<std::sync::mpsc::Receiver<Option<Vec<crate::weather::City>>>>,
    city: Option<String>,
    drag: Option<Drag>,
    drag_target: usize,
    /// Isola: modalità mostrata nelle schede (0 ridotta, 1 espansa, 2 piena)
    imode: u8,
    /// Widget: scheda aperta (0 meteo, 1 cambia voce, 2 soundboard)
    wtab: u8,
    /// scheda trascinata: posizione attuale, punto di partenza, se si è mossa
    gdrag: Option<(usize, f32, f32, bool)>,
    /// griglia delle schede disegnata: x, y, larghezza di una scheda, quante
    grid: (f32, f32, f32, usize),
    /// posizioni disegnate degli elementi trascinabili: (lista, elemento, x, larghezza)
    parts: Vec<(u8, u8, f32, f32)>,
    /// colore aperto nel selettore (0 sfondo, 1 testo, 2 riquadri, 3 accento)
    pick: Option<u8>,
    hsv: (f32, f32, f32),
    bars: (f32, f32),
    opa_bar: (f32, f32),
    gopa_bar: (f32, f32),
    hex: String,
    focus: Focus,
    naming: bool,
    name: String,
    font: String,
    font_q: String,
    fonts: Vec<String>,
    saved: Vec<Def>,
    msg: String,
    vmics: Vec<crate::voice::Mic>,
    /// installazione o rimozione in corso: (microfono, risposta)
    vbusy: Option<(String, std::sync::mpsc::Receiver<std::result::Result<u32, Option<String>>>)>,
    vmsg: String,
    vset: crate::voice::Set,
    vsaved: Vec<(String, crate::voice::Set)>,
    vbars: [(f32, f32); 5],
    vnaming: bool,
    vname: String,
    vuse: bool,
    /// "Ascolto di prova" acceso
    vlisten: bool,
    /// suoni della soundboard
    sounds: Vec<crate::soundboard::Sound>,
    /// suono di cui si sta scegliendo il tasto
    sbind: Option<usize>,
    /// clip: si aspetta il tasto per salvare
    cbind: bool,
    smsg: String,
    /// ricerca nel menu: testo, campo attivo, tutte le voci (raccolte quando serve), trovate
    find: String,
    find_on: bool,
    index: Vec<Hit>,
    hits: Vec<Hit>,
    /// riga da raggiungere dopo un risultato (nome, sezione, tentativi) e riga da evidenziare
    goto: Option<(String, String, u8)>,
    flash: Option<(String, f32)>,
    /// comparsa della pagina: 0 appena aperta, 1 ferma
    enter: f32,
}

/// Apre le Impostazioni (o porta davanti quelle già aperte).
pub fn run() {
    // in prova (istantanea) non si tocca la finestra già aperta
    let snap = std::env::var_os("DI_UI_SNAP").is_some();
    unsafe {
        if let Ok(h) = FindWindowW(CLASS, None) {
            if !h.0.is_null() && !snap {
                if IsIconic(h).as_bool() {
                    let _ = ShowWindow(h, SW_RESTORE);
                }
                let _ = SetForegroundWindow(h);
                return;
            }
        }
    }
    // la vecchia pagina Voce (7) ora sta in Widget
    let page = std::env::var("DI_PAGE").ok().and_then(|p| p.parse().ok()).map(|p: u32| if p == 7 { 5 } else { p }).unwrap_or(1);
    let s = Settings {
        page,
        c: cfg::reload(),
        mons: sys::monitors(),
        mon_sel: 0,
        scroll: [0.0; 10],
        scroll_to: [0.0; 10],
        upd_list: None,
        upd_rx: None,
        upd_msg: String::new(),
        upd_inst: None,
        content_h: 0.0,
        running: island_window().is_some(),
        query: String::new(),
        results: Vec::new(),
        search_msg: String::new(),
        search_rx: None,
        city: crate::weather::city().map(|c| c.0),
        drag: None,
        drag_target: 0,
        imode: std::env::var("DI_IMODE").ok().and_then(|v| v.parse().ok()).unwrap_or(0).min(2),
        wtab: std::env::var("DI_WTAB").ok().and_then(|v| v.parse().ok()).unwrap_or(0),
        gdrag: None,
        grid: (0.0, 0.0, 0.0, 0),
        parts: Vec::new(),
        pick: None,
        hsv: (0.0, 0.0, 0.0),
        bars: (0.0, 1.0),
        opa_bar: (0.0, 1.0),
        gopa_bar: (0.0, 1.0),
        hex: String::new(),
        focus: Focus::Font,
        naming: false,
        name: String::new(),
        font: cfg::font(),
        font_q: String::new(),
        fonts: Vec::new(),
        saved: theme::saved(),
        msg: String::new(),
        vmics: crate::voice::mics(),
        vbusy: None,
        vmsg: String::new(),
        vset: crate::voice::get(),
        vsaved: crate::voice::saved(),
        vbars: [(0.0, 1.0); 5],
        vnaming: false,
        vname: String::new(),
        vuse: crate::voice::in_use(),
        vlisten: false,
        sounds: crate::soundboard::load(),
        sbind: None,
        cbind: false,
        smsg: String::new(),
        find: String::new(),
        find_on: false,
        index: Vec::new(),
        hits: Vec::new(),
        goto: None,
        flash: None,
        enter: 1.0,
    };
    let mut s = s;
    // prove: ricerca già scritta
    if let Ok(q) = std::env::var("DI_FIND") {
        s.find = q;
        s.find_changed();
        if std::env::var_os("DI_FIND_GO").is_some() {
            s.find_open(0);
        }
    }
    if page == 8 {
        s.check_updates();
    }
    // prove: pagina già scorsa e selettore aperto
    if let Some(v) = std::env::var("DI_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
        s.scroll[(page as usize).saturating_sub(1).min(9)] = v;
        s.scroll_to[(page as usize).saturating_sub(1).min(9)] = v;
    }
    if let Some(p) = std::env::var("DI_PICK").ok().and_then(|v| v.parse::<u8>().ok()) {
        s.open_pick(p);
    }
    // prove: monitor già scelto (solo lettura, non si salva niente)
    if let Some(m) = std::env::var("DI_MON").ok().and_then(|v| v.parse::<usize>().ok()) {
        s.mon_sel = m.min(s.mons.len());
        s.apply_mon_scope();
    }
    crate::ui::run(CLASS, Box::new(s));
    // chiudendo le Impostazioni si smette di ascoltarsi (e torna la voce dell'hardware in cuffia)
    crate::listen::stop();
}

fn island_window() -> Option<HWND> {
    unsafe { FindWindowW(sys::CLASS_NAME, None).ok().filter(|h| !h.0.is_null()) }
}

/// Avvisa l'isola in esecuzione di rileggere le impostazioni.
fn notify() {
    if let Some(h) = island_window() {
        unsafe {
            let _ = PostMessageW(h, crate::cfg_msg(), WPARAM(0), LPARAM(0));
        }
    }
}

impl Settings {
    fn set(&mut self, f: impl FnOnce(&mut Cfg)) {
        f(&mut self.c);
        cfg::save(&self.c);
        notify();
    }

    fn rows(&self) -> Vec<(&'static str, Vec<Row>)> {
        self.rows_of(self.page)
    }

    /// Tutte le voci in cui cercare (anche in inglese, se l'interfaccia lo è).
    fn build_index(&self) -> Vec<Hit> {
        let tr = |s: &str| crate::i18n::tr(s).into_owned();
        let hit = |page: u32, tab: u8, group: &str, title: &str, more: &str| {
            let name = PAGES[ORDER.iter().position(|&p| p == page).unwrap_or(0)].1;
            Hit {
                page,
                tab,
                group: group.to_string(),
                title: title.to_string(),
                words: plain(&format!("{title} {} {more} {} {group} {} {name} {}", tr(title), tr(more), tr(group), tr(name))),
            }
        };
        let mut v = Vec::new();
        for (i, p) in ORDER.iter().enumerate() {
            v.push(hit(*p, self.wtab, "", PAGES[i].1, ""));
        }
        for p in [1, 2, 3, 8] {
            for (g, rows) in self.rows_of(p) {
                for r in rows {
                    let id = match &r {
                        Row::Toggle(i, ..) | Row::Seg(i, ..) | Row::Button(i, ..) => *i,
                    };
                    if !(B_UVER..B_UVER + 300).contains(&id) {
                        v.push(hit(p, 0, g, r.title(), r.desc()));
                    }
                }
            }
        }
        for (p, tab, g, t, more) in EXTRA {
            // le pagine ci sono già
            if v.iter().all(|h| h.page != p || h.title != t) {
                v.push(hit(p, tab, g, t, more));
            }
        }
        v
    }

    fn find_changed(&mut self) {
        if self.index.is_empty() {
            self.index = self.build_index();
        }
        self.hits = matches(&self.index, &self.find);
        self.scroll[FIND_I] = 0.0;
        self.scroll_to[FIND_I] = 0.0;
    }

    fn finding(&self) -> bool {
        !self.find.trim().is_empty()
    }

    fn find_close(&mut self) {
        self.find.clear();
        self.find_on = false;
        self.hits.clear();
        self.index.clear();
    }

    /// Apre la pagina di un risultato e scorre fino alla sua riga.
    fn find_open(&mut self, i: usize) {
        let Some(h) = self.hits.get(i).cloned() else { return };
        self.find_close();
        if h.page == 5 {
            self.wtab = h.tab;
        }
        self.go(h.page);
        let p = (h.page as usize - 1).min(9);
        self.scroll[p] = 0.0;
        self.scroll_to[p] = 0.0;
        self.goto = Some((h.title, h.group, 0));
    }

    /// Cambia pagina.
    fn go(&mut self, page: u32) {
        if self.page != page || self.finding() {
            self.enter = 0.0;
        }
        self.find_close();
        self.goto = None;
        self.page = page;
        // la scelta del monitor vale per le pagine Isola e Tema; nelle altre si cambiano
        // le impostazioni comuni
        self.apply_mon_scope();
        if self.page == 8 && self.upd_list.is_none() {
            self.check_updates();
        }
        self.pick = None;
        self.naming = false;
    }

    /// Un carattere scritto nella ricerca.
    fn find_char(&mut self, ch: char) -> bool {
        match ch {
            '\u{8}' => {
                self.find.pop();
            }
            '\r' => {
                self.find_open(0);
                return true;
            }
            '\u{1b}' => {
                self.find_close();
                return true;
            }
            '\u{16}' => self.find += &sys::clipboard_text().unwrap_or_default().replace(['\r', '\n'], " ").chars().take(40).collect::<String>(),
            c if !c.is_control() && self.find.chars().count() < 40 => self.find.push(c),
            _ => return false,
        }
        self.find_changed();
        true
    }

    /// Risultati della ricerca, al posto della pagina.
    fn draw_hits(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        if self.hits.is_empty() {
            u.card(Rc::new(x, y, w, 96.0));
            u.text("Nessun risultato", 15.0, 600, x, y + 24.0, w, 24.0, Al::C, FG);
            u.text("Prova con un'altra parola", 12.5, 400, x, y + 50.0, w, 20.0, Al::C, MUTED);
            return y + 110.0;
        }
        const RH: f32 = 58.0;
        u.card(Rc::new(x, y, w, RH * self.hits.len() as f32));
        for (i, h) in self.hits.iter().enumerate() {
            let id = FIND_R + i as u32;
            let r = Rc::new(x, y, w, RH);
            let hv = u.hover(id);
            if hv > 0.01 {
                u.g().fill_rr(r.inset(4.0, 4.0), 9.0, Col(1.0, 1.0, 1.0, 0.06 * hv));
            }
            if i > 0 {
                u.g().fill_rr(Rc::new(x + 58.0, y, w - 74.0, 1.0), 0.0, LINE);
            }
            let (ic, name, c) = PAGES[ORDER.iter().position(|&p| p == h.page).unwrap_or(0)];
            u.badge(ic, Rc::new(x + 16.0, y + 15.0, 28.0, 28.0), theme::col(c, 1.0));
            u.text(&h.title, 14.0, 500, x + 58.0, y + 9.0, w - 110.0, 20.0, Al::L, FG);
            let tr = |s: &str| crate::i18n::tr(s).into_owned();
            let place = if h.page == 5 { format!("{} › {}", tr(name), tr(["Meteo", "Cambio voce", "Soundboard", "Clip"][h.tab.min(3) as usize])) } else { tr(name) };
            u.text(&place, 12.0, 400, x + 58.0, y + 30.0, w - 110.0, 18.0, Al::L, MUTED);
            u.text("›", 20.0, 400, x + w - 40.0, y - 2.0, 24.0, RH, Al::C, MUTED.a(0.5 + 0.4 * hv));
            u.zone(r, id);
            y += RH;
        }
        y + 26.0
    }

    fn rows_of(&self, page: u32) -> Vec<(&'static str, Vec<Row>)> {
        let c = &self.c;
        match page {
            1 => vec![
                (
                    "ASPETTO",
                    vec![
                        Row::Seg(S_ISIZE, "Dimensione", "Quanto è grande l'isola sullo schermo", &["Piccola", "Normale", "Grande"], c.island_size as usize),
                        Row::Seg(S_IEDGE, "Posizione", if c.dock && c.island_edge == c.dock_edge { "Unita alla barra (stesso bordo)" } else { "Sul bordo della barra si uniscono" }, &EDGES, c.island_edge as usize),
                    ],
                ),
                (
                    "COMPARSA",
                    vec![
                        Row::Seg(S_IANIM, "Animazione", "\"Nessuna\" è la più leggera sopra i giochi", &["Scorre", "Rimbalzo", "Sfuma", "Zoom", "Nessuna"], c.island_anim as usize),
                        Row::Seg(S_ITRIG, "Mouse sul bordo", "A schermo intero, quanto tenerlo sul bordo prima che compaia", &["Subito", "0,3 s", "0,5 s", "1 s"], c.island_trigger as usize),
                    ],
                ),
                (
                    "ALTRO",
                    vec![
                        Row::Toggle(T_EQ, "Barrette della musica", "Si muovono accanto all'ora mentre ascolti", c.show_eq),
                        Row::Toggle(T_BUBS, "Bolle ai lati", "Musica, timer e altre fonti audio accanto all'isola", c.side_bubbles),
                        Row::Toggle(T_OSDV, "Avviso del volume", "", c.osd_volume),
                        Row::Toggle(T_OSDC, "Avvisi di rete e Bluetooth", "Internet perso o tornato, cuffie collegate…", c.osd_conn),
                        Row::Toggle(T_FULL, "Nascosta a schermo intero", "Nei video torna col mouse sul bordo; nei giochi resta nascosta", c.hide_fullscreen),
                    ],
                ),
            ],
            2 => vec![
                ("", vec![Row::Toggle(T_DOCK, "Barra di ClaylandUI", "Al posto di quella di Windows, che torna se la spegni", c.dock)]),
                (
                    "ASPETTO",
                    vec![
                        Row::Seg(S_DSIZE, "Dimensione icone", "", &["Piccole", "Normali", "Grandi"], c.dock_size as usize),
                        Row::Seg(S_DBG, "Sfondo", "", &["Trasparente", "Normale", "Pieno"], c.dock_bg as usize),
                        Row::Seg(S_DROUND, "Angoli", "", &["Squadrati", "Normali", "Arrotondati", "Pillola"], c.dock_round as usize),
                        Row::Seg(S_DEDGE, "Posizione", if c.island_edge == c.dock_edge { "Unita all'isola (stesso bordo)" } else { "Sul bordo dell'isola si uniscono" }, &EDGES, c.dock_edge as usize),
                        Row::Seg(S_MSTYLE, "Unione con l'isola", "Quando sono sullo stesso bordo", &["Sopra la barra", "Affiancate", "Nella barra"], c.merge_style as usize),
                        Row::Seg(S_IBPOS, "Posizione dell'isola", "Rispetto alla barra", &["All'inizio", "Al centro", "Alla fine"], c.island_bar_pos as usize),
                    ],
                ),
                (
                    "COMPORTAMENTO",
                    vec![Row::Seg(S_DHIDE, "Nascondimento automatico", "Riappare col mouse sul suo bordo", &["Se coperta", "Mai", "Sempre"], c.dock_hide as usize)],
                ),
                (
                    "ELEMENTI",
                    vec![
                        Row::Toggle(T_START, "Start", "", c.dock_start),
                        Row::Toggle(T_DESK, "Mostra desktop", "", c.dock_desktop),
                        Row::Toggle(T_TRASH, "Cestino", "", c.dock_trash),
                        Row::Toggle(T_COUNT, "Numero di finestre", "Il pallino col numero sulle app con più finestre", c.dock_counter),
                        Row::Toggle(T_PVIEW, "Anteprime delle finestre", "Passando col mouse su un'app si vedono le sue finestre dal vivo", c.dock_previews),
                    ],
                ),
            ],
            5 => vec![],
            8 => {
                let cur = crate::update::current();
                let mut v = vec![(
                    "",
                    vec![
                        Row::Toggle(T_AUPD, "Aggiornamenti automatici", "Controlla all'avvio e ogni 6 ore e installa le versioni nuove", c.auto_update),
                        Row::Button(
                            B_UCHECK,
                            format!("In uso: versione {}", crate::update::ver_str(cur)),
                            if self.upd_msg.is_empty() { "Le versioni arrivano da GitHub e vengono controllate prima di installarle".to_string() } else { self.upd_msg.clone() },
                            "Controlla adesso",
                            false,
                        ),
                    ],
                )];
                if let Some(list) = &self.upd_list {
                    let rows: Vec<Row> = list
                        .iter()
                        .take(300)
                        .enumerate()
                        .map(|(i, r)| {
                            let newest = i == 0;
                            let (lbl, note) = if r.ver == cur {
                                ("Reinstalla", "In uso")
                            } else if r.ver > cur {
                                ("Aggiorna", if newest { "La più recente" } else { "Più nuova" })
                            } else {
                                ("Torna a questa", "Precedente")
                            };
                            let d = if r.date.is_empty() { note.to_string() } else { format!("{note} · pubblicata il {}", r.date) };
                            Row::Button(B_UVER + i as u32, format!("Versione {}", crate::update::ver_str(r.ver)), d, lbl, r.ver > cur && newest)
                        })
                        .collect();
                    if !rows.is_empty() {
                        v.push(("VERSIONI", rows));
                    }
                }
                v
            }
            3 => {
                let (state, run_label) = if self.running { ("In esecuzione", "Riavvia") } else { ("Non è in esecuzione", "Avvia") };
                let inst = match sys::installed_mode() {
                    Some(true) => ("Installata per tutti gli utenti".to_string(), sys::install_dir_for(true).display().to_string()),
                    Some(false) => ("Installata solo per te".to_string(), sys::install_dir_for(false).display().to_string()),
                    None => ("Non installata".to_string(), "Stai usando una copia portatile".to_string()),
                };
                let installed = sys::installed_mode().is_some();
                let mut v = vec![
                    (
                        "LINGUA",
                        vec![Row::Seg(S_LANG, "Lingua", "Automatica: quella di Windows", &["Automatica", "Italiano", "English"], c.ui_lang as usize)],
                    ),
                    ("AVVIO", vec![Row::Toggle(T_AUTO, "Avvio con Windows", "Parte da sola quando accedi al PC", sys::autostart_enabled())]),
                    (
                        "GIOCHI",
                        vec![Row::Toggle(T_GOPT, "Ottimizzazione dei giochi in finestra", "Impostazione di Windows: meno scatti quando isola o barra compaiono sopra un gioco", sys::game_opt())],
                    ),
                    (
                        "PRIVACY",
                        vec![
                            Row::Toggle(T_PRIV, "Modalità privacy", "Nasconde brani, IP, nomi delle reti e città. Anche dal tasto destro sull'isola", c.privacy),
                            Row::Toggle(T_CAPT, "Invisibilità nelle condivisioni", "Tu la vedi, chi guarda su Discord, Teams o OBS no", c.capture_hide),
                        ],
                    ),
                    ("ISOLA", vec![Row::Button(B_RUN, state.to_string(), String::new(), run_label, false)]),
                ];
                let mut inst_rows = Vec::new();
                if installed {
                    inst_rows.push(Row::Button(B_UNINST, inst.0, inst.1, "Disinstalla", false));
                }
                inst_rows.push(Row::Button(B_RESET, "Impostazioni predefinite".to_string(), "Rimette colori, elementi e barra come all'inizio".to_string(), "Ripristina", false));
                v.push(("INSTALLAZIONE", inst_rows));
                v
            }
            _ => vec![],
        }
    }

    /// Monitor scelto in alto nelle pagine Isola e Tema (None: tutti).
    fn cur_mon(&self) -> Option<sys::Mon> {
        if self.mon_sel == 0 || !matches!(self.page, 1 | 6) {
            return None;
        }
        self.mons.get(self.mon_sel - 1).cloned()
    }

    /// Da qui in poi si leggono e scrivono le impostazioni del monitor scelto (o quelle comuni).
    fn apply_mon_scope(&mut self) {
        let m = self.cur_mon();
        cfg::edit_mon(m.as_ref().map(|m| m.key.as_str()));
        self.c = cfg::reload();
    }

    /// Scelta del monitor (solo con più monitor): per ognuno isola accesa o spenta e
    /// impostazioni proprie o uguali agli altri.
    fn draw_mon_picker(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        if self.mons.len() < 2 {
            return y;
        }
        let mut names: Vec<String> = vec![crate::i18n::tr("Tutti i monitor").into_owned()];
        names.extend(self.mons.iter().map(|m| m.name.clone()));
        let opts: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
        u.segmented(S_MON, Rc::new(x, y, w, 36.0), &opts, self.mon_sel.min(self.mons.len()));
        y += 36.0 + 8.0;
        let Some(m) = self.cur_mon() else {
            u.text("Valgono per i monitor che non hanno impostazioni proprie", 12.5, 400, x, y, w, 18.0, Al::C, MUTED);
            return y + 18.0 + 18.0;
        };
        let own = cfg::mon_custom(&m.key);
        let rows = vec![(
            "",
            vec![
                Row::Toggle(T_MISL, "Isola su questo monitor", if m.primary { "Monitor principale" } else { "" }, cfg::island_on(&m.key)),
                Row::Seg(S_MOWN, "Impostazioni", if own { "Solo per questo monitor" } else { "Cambiandone una qui sotto diventano proprie" }, &["Comuni", "Proprie"], own as usize),
            ],
        )];
        y += 8.0;
        self.draw_groups(u, x, y, w, rows)
    }

    fn draw_rows(&mut self, u: &mut Ui, x: f32, y: f32, w: f32) -> f32 {
        let rows = self.rows();
        self.draw_groups(u, x, y, w, rows)
    }

    fn draw_groups(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32, groups: Vec<(&'static str, Vec<Row>)>) -> f32 {
        for (title, rows) in groups {
            if !title.is_empty() {
                y = Self::section(u, title, x, y, w);
            }
            let hs: Vec<f32> = rows.iter().map(|r| r.height(u, w)).collect();
            let total: f32 = hs.iter().sum();
            let card = Rc::new(x, y, w, total);
            u.card(card);
            let mut ry = y;
            for (i, r) in rows.iter().enumerate() {
                let rh = hs[i];
                mark(r.title(), Rc::new(x, ry, w, rh));
                let tw = r.text_w(u, w);
                if i > 0 {
                    u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
                }
                let right = x + w - 18.0;
                let label = |u: &mut Ui, t: &str, d: &str, top: f32, h: f32| {
                    if d.is_empty() {
                        u.text(t, 14.0, 500, x + 18.0, top, tw, h, Al::L, FG);
                    } else {
                        u.text(t, 14.0, 500, x + 18.0, top + 12.0, tw, 20.0, Al::L, FG);
                        u.wrap(d, 12.5, 400, x + 18.0, top + 33.0, tw, MUTED);
                    }
                };
                match r {
                    Row::Toggle(id, t, d, on) => {
                        label(u, t, d, ry, rh);
                        u.zone(Rc::new(x, ry, w - 76.0, rh), *id);
                        u.toggle(*id, right, ry + rh / 2.0, *on);
                    }
                    Row::Seg(base, t, d, opts, sel) => {
                        let sw = Row::seg_w(u, opts, w);
                        label(u, t, d, ry, rh);
                        u.segmented(*base, Rc::new(right - sw, ry + rh / 2.0 - 16.0, sw, 32.0), opts, *sel);
                    }
                    Row::Button(id, t, d, lbl, primary) => {
                        let bw = u.measure(lbl, 14.0, 500) + 40.0;
                        label(u, t, d, ry, rh);
                        u.button(*id, Rc::new(right - bw, ry + rh / 2.0 - 17.0, bw, 34.0), lbl, *primary, true);
                    }
                }
                ry += rh;
            }
            y += total + 26.0;
        }
        y
    }
}

impl Screen for Settings {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn title(&self) -> String {
        "Impostazioni ClaylandUI".into()
    }

    fn min_size(&self) -> Option<(f32, f32)> {
        Some(MIN)
    }

    fn key(&mut self, vk: u32, _u: &mut Ui) -> bool {
        self.page == 5 && (self.sound_key(vk) || self.clip_key(vk))
    }

    fn char(&mut self, ch: char, u: &mut Ui) -> bool {
        // Ctrl+F, o scrivendo nelle pagine senza campi di testo: si cerca
        if ch == '\u{6}' {
            self.find_on = true;
            u.redraw();
            return true;
        }
        let start = !matches!(self.page, 5 | 6) && !ch.is_control() && !ch.is_whitespace();
        if self.find_on || self.finding() || start {
            self.find_on = true;
            let used = self.find_char(ch);
            u.redraw();
            return used;
        }
        if self.page == 5 && self.vnaming {
            match ch {
                '\u{8}' => {
                    self.vname.pop();
                }
                '\r' => self.voice_click(V_NOK),
                '\u{1b}' => self.vnaming = false,
                '\u{16}' => self.vname += &sys::clipboard_text().unwrap_or_default().replace(['\r', '\n', '|'], " "),
                c if !c.is_control() && c != '|' && self.vname.chars().count() < 30 => self.vname.push(c),
                _ => return false,
            }
            u.redraw();
            return true;
        }
        if self.page == 6 {
            return self.theme_char(ch, u);
        }
        if self.page != 5 {
            return false;
        }
        match ch {
            '\u{8}' => {
                self.query.pop();
            }
            '\r' => self.search(),
            '\u{1b}' => {
                if self.query.is_empty() && self.results.is_empty() {
                    return false;
                }
                self.query.clear();
                self.results.clear();
                self.search_msg.clear();
            }
            '\u{16}' => self.query += &sys::clipboard_text().unwrap_or_default().replace(['\r', '\n'], " "),
            c if !c.is_control() && self.query.chars().count() < 60 => self.query.push(c),
            _ => return false,
        }
        u.redraw();
        true
    }

    fn tick(&mut self, u: &mut Ui) {
        if self.page == 5 {
            let l = crate::listen::active();
            if l != self.vlisten {
                self.vlisten = l;
                u.redraw();
            }
            if let Some(e) = crate::listen::take_error() {
                self.vmsg = e;
                u.redraw();
            }
            let used = crate::voice::in_use();
            if used != self.vuse {
                self.vuse = used;
                u.redraw();
            }
        }
        if let Some((id, rx)) = &self.vbusy {
            if let Ok(r) = rx.try_recv() {
                let id = id.clone();
                self.vbusy = None;
                self.vmics = crate::voice::mics();
                let installed = self.vmics.iter().any(|m| m.id == id && m.installed);
                let err = crate::voice::take_error();
                self.vmsg = match r {
                    Ok(0) if installed => {
                        crate::voice::set(&self.vset);
                        "Fatto. Parla nel microfono per provarlo".into()
                    }
                    Ok(0) => "Tolto: il microfono è tornato com'era".into(),
                    Ok(_) => err.unwrap_or_else(|| "Non è andata: riprova".into()),
                    Err(None) => "Annullato".into(),
                    Err(Some(e)) => e,
                };
                notify();
                u.redraw();
            }
        }
        if let Some(rx) = &self.upd_rx {
            if let Ok(r) = rx.try_recv() {
                self.upd_rx = None;
                match r {
                    Ok(list) => {
                        let cur = crate::update::current();
                        self.upd_msg = if list.is_empty() {
                            "Nessuna versione pubblicata su GitHub per ora".into()
                        } else if list[0].ver > cur {
                            format!("C'è la versione {}", crate::update::ver_str(list[0].ver))
                        } else {
                            "Hai la versione più recente".into()
                        };
                        self.upd_list = Some(list);
                    }
                    Err(e) => self.upd_msg = e,
                }
                u.redraw();
            }
        }
        if let Some(rx) = &self.upd_inst {
            if let Ok(r) = rx.try_recv() {
                self.upd_inst = None;
                self.upd_msg = match r {
                    // l'installazione chiude ClaylandUI (anche questa finestra) e la riapre
                    Ok(()) => "Installazione in corso…".into(),
                    Err(e) => e,
                };
                u.redraw();
            }
        }
        if let Some(rx) = &self.search_rx {
            if let Ok(r) = rx.try_recv() {
                self.search_rx = None;
                match r {
                    Some(list) if !list.is_empty() => {
                        self.results = list;
                        self.search_msg.clear();
                    }
                    Some(_) => self.search_msg = "Nessuna città trovata".into(),
                    None => self.search_msg = "Impossibile cercare: controlla la connessione".into(),
                }
                u.redraw();
            }
        }
        let r = island_window().is_some();
        if r != self.running {
            self.running = r;
            u.redraw();
        }
    }

    fn wheel(&mut self, d: f32, u: &mut Ui) {
        if u.mouse.0 < SIDE {
            return;
        }
        let i = self.scroll_i();
        let max = (self.content_h - u.h + 24.0).max(0.0);
        self.scroll_to[i] = (self.scroll_to[i] - d * 72.0).clamp(0.0, max);
        u.keep_animating();
    }

    fn drag(&mut self, id: u32, phase: u8, u: &mut Ui) -> bool {
        self.on_drag(id, phase, u)
    }

    fn click(&mut self, id: u32, u: &mut Ui) {
        self.find_on = id == FIND_F;
        match id {
            FIND_F => {}
            FIND_X => self.find_close(),
            n if (FIND_R..FIND_R + 30).contains(&n) => self.find_open((n - FIND_R) as usize),
            n if (V_PRESET..V_PDEL + 40).contains(&n) || (V_ON..V_SL).contains(&n) => self.voice_click(n),
            n if (V_MIC..V_MIC + 20).contains(&n) => self.voice_toggle((n - V_MIC) as usize),
            n if (SB_PLAY..=SB_HEAR).contains(&n) => self.sound_click(n, u),
            n if (CL_ON..CL_END).contains(&n) => self.clip_click(n, u),
            n if (GL_MAT..GL_END).contains(&n) && n != GL_OPA => self.glass_click(n),
            n if (NAV..NAV + ORDER.len() as u32).contains(&n) => {
                self.go(ORDER[(n - NAV) as usize]);
            }
            n if (700..900).contains(&n) => self.theme_click(n, u),
            n if (S_MON..S_MON + 17).contains(&n) => {
                self.mon_sel = ((n - S_MON) as usize).min(self.mons.len());
                self.apply_mon_scope();
            }
            T_MISL => {
                if let Some(m) = self.cur_mon() {
                    cfg::set_island_on(&m.key, !cfg::island_on(&m.key));
                    notify();
                }
            }
            n if (S_MOWN..S_MOWN + 2).contains(&n) => {
                if let Some(m) = self.cur_mon() {
                    if n == S_MOWN {
                        // come gli altri: si tolgono le sue impostazioni
                        cfg::clear_mon(&m.key);
                    } else {
                        cfg::save(&self.c);
                    }
                    self.c = cfg::reload();
                    notify();
                }
            }
            T_PVIEW => self.set(|c| c.dock_previews = !c.dock_previews),
            T_PWX => self.set(|c| c.pill_weather = !c.pill_weather),

            T_PSYS => self.set(|c| c.pill_sys = !c.pill_sys),

            T_BUBS => self.set(|c| c.side_bubbles = !c.side_bubbles),
            B_SEARCH => self.search(),
            B_CLEAR => {
                for k in ["WeatherCity", "WeatherLat", "WeatherLon"] {
                    sys::delete_setting(k);
                }
                self.city = None;
                notify();
            }
            n if (R_CITY..R_CITY + 6).contains(&n) => {
                if let Some(c) = self.results.get((n - R_CITY) as usize) {
                    crate::weather::set_city(c);
                    self.city = Some(c.name.clone());
                    self.results.clear();
                    self.query.clear();
                    self.search_msg.clear();
                    notify();
                }
            }
            T_EQ => self.set(|c| c.show_eq = !c.show_eq),
            T_NET => self.set(|c| c.show_net = !c.show_net),
            T_BT => self.set(|c| c.show_bt = !c.show_bt),
            T_BAT => self.set(|c| c.show_battery = !c.show_battery),
            T_LANG => self.set(|c| c.show_lang = !c.show_lang),
            T_OSDV => self.set(|c| c.osd_volume = !c.osd_volume),
            T_OSDC => self.set(|c| c.osd_conn = !c.osd_conn),
            T_FULL => self.set(|c| c.hide_fullscreen = !c.hide_fullscreen),
            T_PRIV => self.set(|c| c.privacy = !c.privacy),
            T_CAPT => self.set(|c| c.capture_hide = !c.capture_hide),
            T_DOCK => self.set(|c| c.dock = !c.dock),
            T_START => self.set(|c| c.dock_start = !c.dock_start),
            T_DESK => self.set(|c| c.dock_desktop = !c.dock_desktop),
            T_TRASH => self.set(|c| c.dock_trash = !c.dock_trash),
            T_COUNT => self.set(|c| c.dock_counter = !c.dock_counter),
            T_AUTO => sys::set_autostart(!sys::autostart_enabled()),
            T_GOPT => sys::set_game_opt(!sys::game_opt()),
            n if (S_ISIZE..S_ISIZE + 3).contains(&n) => self.set(|c| c.island_size = (n - S_ISIZE) as u8),
            n if (S_DSIZE..S_DSIZE + 3).contains(&n) => self.set(|c| c.dock_size = (n - S_DSIZE) as u8),
            n if (S_DBG..S_DBG + 3).contains(&n) => self.set(|c| c.dock_bg = (n - S_DBG) as u8),
            n if (S_DHIDE..S_DHIDE + 3).contains(&n) => self.set(|c| c.dock_hide = (n - S_DHIDE) as u8),
            n if (S_IANIM..S_IANIM + 5).contains(&n) => self.set(|c| c.island_anim = (n - S_IANIM) as u8),
            n if (S_IEDGE..S_IEDGE + 4).contains(&n) => self.set(|c| c.island_edge = (n - S_IEDGE) as u8),
            n if (S_DEDGE..S_DEDGE + 4).contains(&n) => self.set(|c| c.dock_edge = (n - S_DEDGE) as u8),
            n if (S_IBPOS..S_IBPOS + 3).contains(&n) => self.set(|c| c.island_bar_pos = (n - S_IBPOS) as u8),
            n if (S_MSTYLE..S_MSTYLE + 3).contains(&n) => self.set(|c| c.merge_style = (n - S_MSTYLE) as u8),
            n if (S_DROUND..S_DROUND + 4).contains(&n) => self.set(|c| c.dock_round = (n - S_DROUND) as u8),
            n if (S_ITRIG..S_ITRIG + 4).contains(&n) => self.set(|c| c.island_trigger = (n - S_ITRIG) as u8),
            n if (S_WTAB..S_WTAB + 4).contains(&n) => {
                self.wtab = (n - S_WTAB) as u8;
                // la nuova scheda parte dall'inizio
                self.scroll[4] = 0.0;
                self.scroll_to[4] = 0.0;
            }
            n if (S_IMODE..S_IMODE + 3).contains(&n) => {
                self.imode = (n - S_IMODE) as u8;
                self.gdrag = None;
            }
            n if (G_CARD..G_CARD + 16).contains(&n) => self.card_toggle((n - G_CARD) as usize),
            n if (S_LANG..S_LANG + 3).contains(&n) => self.set(|c| c.ui_lang = (n - S_LANG) as u8),
            n if (SW..=SW + ACCENTS.len() as u32).contains(&n) => {
                self.pick = None;
                self.set(|c| c.accent = (n - SW) as u8)
            }
            n if n == SW + ACCENT_CUSTOM as u32 => {
                self.set(|c| c.accent = ACCENT_CUSTOM);
                self.open_pick(3);
            }
            B_RUN => {
                if let Some(h) = island_window() {
                    unsafe {
                        let _ = PostMessageW(h, WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                    for _ in 0..30 {
                        if island_window().is_none() {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                }
                // la copia installata se c'è, altrimenti questa stessa (portatile)
                let mut cmd = std::process::Command::new(sys::exe_path());
                if !sys::is_installed_copy() {
                    cmd.arg("--portable");
                }
                let _ = cmd.spawn();
                self.running = true;
            }
            B_UNINST => {
                let _ = std::process::Command::new(sys::exe_path()).arg("--uninstall").spawn();
                unsafe {
                    let _ = DestroyWindow(u.hwnd);
                }
            }
            T_AUPD => self.set(|c| c.auto_update = !c.auto_update),
            B_UCHECK => self.check_updates(),
            n if (B_UVER..B_UVER + 300).contains(&n) => self.install_version((n - B_UVER) as usize),
            B_RESET => {
                let dock = self.c.dock;
                self.set(|c| {
                    *c = Cfg::default();
                    c.dock = dock;
                });
            }
            _ => {}
        }
        u.redraw();
    }

    fn draw(&mut self, u: &mut Ui) {
        let (win_w, win_h) = (u.w, u.h);
        MARKS.with(|m| m.borrow_mut().clear());
        // barra laterale
        u.g().fill_rr(Rc::new(0.0, 0.0, SIDE, win_h), 0.0, Col(0.0, 0.0, 0.0, if u.mica { 0.18 } else { 0.25 }));
        u.g().fill_rr(Rc::new(SIDE - 1.0, 0.0, 1.0, win_h), 0.0, Col(1.0, 1.0, 1.0, 0.05));
        // il logo del programma: l'isola con la chiave inglese
        u.g().logo(Rc::new(16.0, 14.0, 44.0, 44.0));
        u.text("ClaylandUI", 15.0, 700, 66.0, 18.0, SIDE - 74.0, 20.0, Al::L, FG);
        u.text("Impostazioni", 12.5, 400, 66.0, 37.0, SIDE - 74.0, 18.0, Al::L, MUTED);
        // ricerca
        let fr = Rc::new(12.0, 70.0, SIDE - 24.0, 34.0);
        u.g().fill_rr(fr, 9.0, Col(1.0, 1.0, 1.0, if self.find_on { 0.09 } else { 0.06 }));
        u.g().stroke_rr(fr.inset(0.5, 0.5), 8.5, if self.find_on { u.accent.a(0.9) } else { LINE }, 1.0);
        u.icon(Ic::Search, 14.0, Rc::new(fr.x + 9.0, fr.y, 18.0, fr.h), MUTED);
        let tx = fr.x + 34.0;
        u.zone(fr, FIND_F);
        if self.find.is_empty() {
            u.text("Cerca un'impostazione", 13.0, 400, tx, fr.y, fr.w - 40.0, fr.h, Al::L, MUTED.a(0.8));
        } else {
            u.text(&self.find, 13.0, 400, tx, fr.y, fr.w - 64.0, fr.h, Al::L, FG);
            let xr = Rc::new(fr.x + fr.w - 30.0, fr.y, 26.0, fr.h);
            u.icon(Ic::Close, 10.0, xr, MUTED);
            u.zone(xr, FIND_X);
        }
        if self.find_on {
            let cw = if self.find.is_empty() { 0.0 } else { u.measure(&self.find, 13.0, 400) + 1.0 };
            u.g().fill_rr(Rc::new((tx + cw).min(fr.x + fr.w - 32.0), fr.y + 9.0, 1.5, 16.0), 0.0, FG);
        }
        // l'evidenza scorre fino alla pagina scelta
        const NAV_Y: f32 = 116.0;
        let finding = self.finding();
        let sel = ORDER.iter().position(|&p| p == self.page).unwrap_or(0) as f32;
        let at = u.ease(NAV, sel);
        if !finding {
            let hr = Rc::new(12.0, NAV_Y + at * 41.0, SIDE - 24.0, 38.0);
            u.g().fill_rr(hr, 9.0, Col(1.0, 1.0, 1.0, 0.09));
            u.g().fill_rr(Rc::new(hr.x, hr.y + 11.0, 3.0, 16.0), 1.5, u.accent);
        }
        for (i, (ic, l, c)) in PAGES.iter().enumerate() {
            u.nav(NAV + i as u32, Rc::new(12.0, NAV_Y + i as f32 * 41.0, SIDE - 24.0, 38.0), *ic, l, !finding && self.page == ORDER[i], theme::col(*c, 1.0));
        }
        u.text(&format!("Versione {}", env!("CARGO_PKG_VERSION")), 11.5, 400, 24.0, win_h - 32.0, SIDE - 30.0, 18.0, Al::L, MUTED.a(0.7));

        // contenuto (scorrevole)
        let w = (win_w - SIDE - 64.0).min(MAX_W);
        let x = (SIDE + (win_w - SIDE - w) / 2.0).round();
        let i = self.scroll_i();
        // scorrimento morbido: ogni fotogramma copre una parte della strada che manca
        let max = (self.content_h - win_h + 24.0).max(0.0);
        self.scroll_to[i] = self.scroll_to[i].clamp(0.0, max.max(self.scroll[i].min(self.scroll_to[i])));
        let left = self.scroll_to[i] - self.scroll[i];
        if left.abs() > 0.5 {
            // avvicinamento che dipende dal tempo passato, non dal numero di fotogrammi
            let k = 1.0 - (-u.dt.clamp(0.001, 0.05) * 16.0).exp();
            self.scroll[i] += left * k;
            u.keep_animating();
        } else {
            self.scroll[i] = self.scroll_to[i];
        }
        let sc = self.scroll[i];
        let clip = Rc::new(SIDE, 0.0, win_w - SIDE, win_h);
        // la pagina nuova sale piano mentre compare
        if self.enter < 1.0 {
            self.enter = (self.enter + u.dt.clamp(0.004, 0.05) / 0.2).min(1.0);
            u.keep_animating();
        }
        let e = 1.0 - (1.0 - self.enter).powi(3);
        u.g().push_clip(clip, 0.0, e);
        let mut y = 28.0 - sc + 14.0 * (1.0 - e);
        u.text(if finding { "Risultati" } else { TITLES[i] }, 28.0, 700, x, y, w, 38.0, Al::L, FG);
        y += 58.0;
        match self.page {
            _ if finding => y = self.draw_hits(u, x, y, w),
            1 => {
                y = self.draw_mon_picker(u, x, y, w);
                // anteprima dal vivo: gli elementi si trascinano per riordinarli
                self.parts.clear();
                u.segmented(S_IMODE, Rc::new(x, y, w, 36.0), &["Isola ridotta", "Isola espansa", "Isola piena"], self.imode as usize);
                y += 36.0 + 8.0;
                let desc = ["Sempre in vista, accanto all'ora", "Quando passi il mouse sull'isola", "Quando clicchi l'isola"][self.imode.min(2) as usize];
                u.text(desc, 12.5, 400, x, y, w, 18.0, Al::C, MUTED);
                y += 18.0 + 12.0;
                let ph = self.pv_h();
                let pv = Rc::new(x, y, w, ph);
                self.island_preview(u, pv);
                y += ph + 22.0;
                y = self.draw_cards(u, x, y, w);
                y = self.draw_rows(u, x, y, w);
            }
            6 => {
                y = self.draw_mon_picker(u, x, y, w);
                self.parts.clear();
                let pv = Rc::new(x, y, w, PV_H);
                self.island_preview(u, pv);
                y += PV_H + 24.0;
                y = self.draw_theme(u, x, y, w);
            }
            2 => {
                // anteprima della barra
                let pv = Rc::new(x, y, w, 112.0);
                wallpaper(u, pv);
                self.dock_preview(u, pv);
                y += pv.h + 24.0;
                y = self.draw_rows(u, x, y, w);
            }
            3 | 8 => y = self.draw_rows(u, x, y, w),
            9 => y = self.draw_features(u, x, y, w),
            5 => {
                // un widget alla volta, scelto in alto
                u.segmented(S_WTAB, Rc::new(x, y, w, 36.0), &["Meteo", "Cambio voce", "Soundboard", "Clip"], self.wtab as usize);
                y += 36.0 + 26.0;
                y = match self.wtab {
                    0 => self.draw_city(u, x, y, w),
                    1 => self.draw_voice(u, x, y, w),
                    2 => self.draw_sounds(u, x, y, w),
                    _ => self.draw_clips(u, x, y, w),
                };
            }
            _ => {
                u.g().logo(Rc::new(x + w / 2.0 - 56.0, y, 112.0, 112.0));
                y += 124.0;
                for (t, big) in [
                    ("ClaylandUI", true),
                    ("Un'isola in cima allo schermo e, se vuoi, una barra nuova al posto di quella di Windows.", false),
                    ("Come l'argilla, la modelli tu: scegli cosa vedere, in che ordine e con che colori.", false),
                ] {
                    if big {
                        u.text(t, 17.0, 700, x, y, w, 26.0, Al::C, FG);
                        y += 36.0;
                    } else {
                        let tw = w - 80.0;
                        let h = u.wrap_h(t, 13.5, 400, tw);
                        if h < 24.0 {
                            u.text(t, 13.5, 400, x, y, w, h, Al::C, MUTED);
                        } else {
                            u.wrap(t, 13.5, 400, x + 40.0, y, tw, MUTED);
                        }
                        y += h + 12.0;
                    }
                }
                y += 10.0;
                u.text(&format!("Versione {}", env!("CARGO_PKG_VERSION")), 12.5, 600, x, y, w, 20.0, Al::C, MUTED);
                y += 40.0;
                // gesti: tutto quello che si può fare senza aprire il pannello
                y = Self::section(u, "GESTI", x, y, w);
                let gesti = [
                    ("Mouse sull'isola", "Si allarga e mostra i controlli"),
                    ("Clic su un controllo", "Lo apre; la freccia ti riporta indietro"),
                    ("Clic sull'isola", "Apre il pannello"),
                    ("Rotellina", "Alza o abbassa il volume"),
                    ("Cerchi ai lati", "Clic per vedere quell'attività"),
                    ("Matita", "Disegna sullo schermo, Esc per uscire"),
                    ("Tasto destro", "Impostazioni ed Esci"),
                    ("Trascina file sull'isola", "Analisi con l'antivirus di Windows"),
                ];
                let rh = 40.0;
                u.card(Rc::new(x, y, w, rh * gesti.len() as f32));
                for (i, (a, b)) in gesti.iter().enumerate() {
                    let ry = y + i as f32 * rh;
                    if i > 0 {
                        u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
                    }
                    u.text(a, 13.5, 600, x + 18.0, ry, 230.0, rh, Al::L, FG);
                    u.text(b, 13.0, 400, x + 250.0, ry, w - 268.0, rh, Al::L, MUTED);
                }
                y += rh * gesti.len() as f32 + 26.0;
                u.text("Meteo: MET Norway (CC BY 4.0) · Ricerca città: © OpenStreetMap", 11.5, 400, x, y, w, 18.0, Al::C, MUTED.a(0.8));
                y += 22.0;
                u.text("Software libero con licenza GNU GPL 3.0 · github.com/zHypexx/ClaylandUI", 11.5, 400, x, y, w, 18.0, Al::C, MUTED.a(0.8));
                y += 30.0;
            }
        }
        // riga trovata con la ricerca: si illumina e poi si spegne
        if let Some((t, left)) = self.flash.take() {
            if let Some(r) = MARKS.with(|m| m.borrow().iter().find(|k| k.0 == t).map(|k| k.1)) {
                let k = (left / 0.5).min(1.0);
                u.g().fill_rr(r.inset(2.0, 2.0), 10.0, u.accent.a(0.16 * k));
                u.g().stroke_rr(r.inset(2.0, 2.0), 10.0, u.accent.a(0.9 * k), 1.5);
            }
            if left > u.dt {
                self.flash = Some((t, left - u.dt));
                u.keep_animating();
            }
        }
        u.g().pop_clip();
        self.content_h = y + sc;
        let max = (self.content_h - win_h + 24.0).max(0.0);
        if let Some((t, g, n)) = self.goto.take() {
            let at = MARKS.with(|m| {
                let m = m.borrow();
                m.iter().find(|k| k.0 == t).or_else(|| m.iter().find(|k| !g.is_empty() && k.0 == g)).cloned()
            });
            if let Some((name, r)) = at {
                self.scroll_to[i] = (r.y + sc - win_h * 0.3).clamp(0.0, max);
                self.flash = Some((name, 1.8));
            } else if n < 2 {
                self.goto = Some((t, g, n + 1));
            }
            u.keep_animating();
        }
        // indicatore di scorrimento
        if max > 0.0 {
            let vh = win_h * win_h / self.content_h;
            let vy = (win_h - vh) * (sc / max);
            u.g().fill_rr(Rc::new(win_w - 7.0, vy + 4.0, 3.0, vh - 8.0), 1.5, Col(1.0, 1.0, 1.0, 0.18));
        }
    }
}

impl Settings {
    fn scroll_i(&self) -> usize {
        if self.finding() {
            FIND_I
        } else {
            (self.page as usize - 1).min(8)
        }
    }

    fn check_updates(&mut self) {
        if self.upd_rx.is_some() {
            return;
        }
        self.upd_msg = "Controllo le versioni su GitHub…".into();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::update::list());
        });
        self.upd_rx = Some(rx);
    }

    fn install_version(&mut self, i: usize) {
        if self.upd_inst.is_some() {
            return;
        }
        let Some(r) = self.upd_list.as_ref().and_then(|l| l.get(i)).cloned() else { return };
        if r.ver < crate::update::current() && self.c.auto_update {
            // tornando indietro, "Aggiornamenti automatici" riporterebbe subito alla più nuova
            self.set(|c| c.auto_update = false);
        }
        self.upd_msg = format!("Scarico e controllo la versione {}…", crate::update::ver_str(r.ver));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::update::install(&r));
        });
        self.upd_inst = Some(rx);
    }

    /// Elenco delle funzionalità (da FUNZIONALITA.md).
    fn draw_features(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let intro = "Tutto quello che ClaylandUI sa fare. Le novità di ogni versione si aggiungono qui.";
        let ih = u.wrap_h(intro, 13.0, 400, w);
        u.wrap(intro, 13.0, 400, x, y, w, MUTED);
        y += ih + 20.0;
        for (title, items) in crate::features::groups() {
            u.text(&title.to_uppercase(), 11.0, 700, x + 2.0, y, w, 18.0, Al::L, MUTED);
            y += 24.0;
            let tw = w - 36.0;
            let hs: Vec<f32> = items.iter().map(|(_, d)| 14.0 + 20.0 + if d.is_empty() { 0.0 } else { u.wrap_h(d, 12.5, 400, tw) } + 14.0).collect();
            let total: f32 = hs.iter().sum();
            u.card(Rc::new(x, y, w, total));
            let mut ry = y;
            for (i, ((name, desc), h)) in items.iter().zip(hs.iter()).enumerate() {
                if i > 0 {
                    u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
                }
                u.text(name, 14.0, 600, x + 18.0, ry + 12.0, tw, 20.0, Al::L, FG);
                if !desc.is_empty() {
                    u.wrap(desc, 12.5, 400, x + 18.0, ry + 34.0, tw, MUTED);
                }
                ry += h;
            }
            y += total + 26.0;
        }
        y
    }

    fn search(&mut self) {
        let q = self.query.trim().to_string();
        if q.len() < 2 || self.search_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.search_rx = Some(rx);
        self.results.clear();
        self.search_msg = "Ricerca in corso…".into();
        std::thread::spawn(move || {
            unsafe {
                let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
            }
            let _ = tx.send(crate::weather::search(&q));
        });
    }

    /// Scheda della città per il meteo: casella di ricerca e risultati.
    fn draw_city(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let rows = self.results.len() as f32;
        let msg_h = if self.search_msg.is_empty() { 0.0 } else { 30.0 };
        let card_h = 64.0 + 62.0 + rows * 46.0 + msg_h + 8.0;
        u.card(Rc::new(x, y, w, card_h));
        // città attuale
        let right = x + w - 18.0;
        match &self.city {
            Some(c) => {
                u.text(c, 14.0, 500, x + 18.0, y + 12.0, w - 160.0, 20.0, Al::L, FG);
                u.text("Si aggiorna ogni 30 minuti · dati MET Norway", 12.5, 400, x + 18.0, y + 33.0, w - 160.0, 18.0, Al::L, MUTED);
                let bw = u.measure("Rimuovi", 14.0, 500) + 40.0;
                u.button(B_CLEAR, Rc::new(right - bw, y + 15.0, bw, 34.0), "Rimuovi", false, true);
            }
            None => {
                u.text("Nessuna città scelta", 14.0, 500, x + 18.0, y + 12.0, w - 40.0, 20.0, Al::L, FG);
                u.text("Cercala qui sotto: si usano solo le sue coordinate, niente posizione del PC", 12.5, 400, x + 18.0, y + 33.0, w - 40.0, 18.0, Al::L, MUTED);
            }
        }
        y += 64.0;
        u.g().fill_rr(Rc::new(x + 16.0, y, w - 32.0, 1.0), 0.0, LINE);
        // casella di testo (qualsiasi tasto premuto in questa pagina finisce qui)
        let bw = u.measure("Cerca", 14.0, 500) + 40.0;
        let field = Rc::new(x + 16.0, y + 14.0, w - 32.0 - bw - 10.0, 34.0);
        u.g().fill_rr(field, 8.0, Col(0.0, 0.0, 0.0, 0.25));
        u.g().stroke_rr(field.inset(0.5, 0.5), 7.5, u.accent.a(0.7), 1.0);
        u.icon(Ic::Search, 15.0, Rc::new(field.x + 6.0, field.y, 24.0, field.h), MUTED);
        let tx = field.x + 34.0;
        if self.query.is_empty() {
            u.text("Scrivi il nome della città e premi Invio", 13.5, 400, tx, field.y, field.w - 40.0, field.h, Al::L, MUTED.a(0.8));
            u.g().fill_rr(Rc::new(tx - 1.0, field.y + 9.0, 1.5, 16.0), 0.0, FG);
        } else {
            let tw = u.measure(&self.query, 13.5, 400);
            u.text(&self.query, 13.5, 400, tx, field.y, field.w - 40.0, field.h, Al::L, FG);
            u.g().fill_rr(Rc::new((tx + tw + 1.0).min(field.x + field.w - 8.0), field.y + 9.0, 1.5, 16.0), 0.0, FG);
        }
        u.button(B_SEARCH, Rc::new(right - bw, y + 14.0, bw, 34.0), "Cerca", true, self.query.trim().len() >= 2 && self.search_rx.is_none());
        y += 62.0;
        if !self.search_msg.is_empty() {
            u.text(&self.search_msg, 12.5, 500, x + 18.0, y, w - 36.0, 22.0, Al::L, MUTED);
            y += 30.0;
        }
        for (i, c) in self.results.iter().enumerate() {
            let r = Rc::new(x + 8.0, y, w - 16.0, 42.0);
            let id = R_CITY + i as u32;
            if u.hot == Some(id) {
                u.g().fill_rr(r, 8.0, Col(1.0, 1.0, 1.0, 0.06));
            }
            u.text(&c.name, 14.0, 600, r.x + 12.0, r.y + 3.0, r.w - 24.0, 20.0, Al::L, FG);
            u.text(&c.detail, 12.0, 400, r.x + 12.0, r.y + 22.0, r.w - 24.0, 17.0, Al::L, MUTED);
            u.zone(r, id);
            y += 46.0;
        }
        y + 8.0 + 26.0
    }

    /// Barra in miniatura con le opzioni scelte.
    fn dock_preview(&self, u: &mut Ui, pv: Rc) {
        let c = &self.c;
        let item = [32.0, 40.0, 48.0][c.dock_size.min(2) as usize] * 0.8;
        let gap = 6.0;
        let mut n_left = 0;
        if c.dock_start {
            n_left += 1;
        }
        if c.dock_desktop {
            n_left += 1;
        }
        let n_apps = 5;
        let n_right = if c.dock_trash { 1 } else { 0 };
        let groups = [n_left, n_apps, n_right];
        let n: usize = groups.iter().sum();
        let seps = groups.iter().filter(|g| **g > 0).count().saturating_sub(1);
        let bw = 12.0 + n as f32 * item + (n - 1) as f32 * gap + seps as f32 * (gap + 1.0);
        let bh = item + 12.0;
        let bar = Rc::new(pv.cx() - bw / 2.0, pv.y + (pv.h - 24.0 - bh) / 2.0 + 4.0, bw, bh);
        let alpha = [0.55, 0.8, 0.97][c.dock_bg.min(2) as usize];
        // angoli come nella barra vera (in scala)
        let rr = match c.dock_round {
            0 => 5.0,
            2 => 16.0,
            3 => bh / 2.0,
            _ => 11.0,
        };
        u.g().fill_rr(bar, rr, Col(0.094, 0.094, 0.106, alpha));
        u.g().stroke_rr(bar.inset(0.5, 0.5), rr - 0.5, Col(1.0, 1.0, 1.0, 0.06), 1.0);
        let a = u.accent;
        let cols = [Col(0.98, 0.45, 0.2, 1.0), Col(0.98, 0.78, 0.25, 1.0), Col(0.35, 0.4, 0.95, 1.0), Col(0.12, 0.84, 0.38, 1.0), Col(0.85, 0.47, 0.34, 1.0)];
        let mut x = bar.x + 6.0;
        let y = bar.y + 6.0;
        let mut first = true;
        for (gi, &g) in groups.iter().enumerate() {
            if g == 0 {
                continue;
            }
            if !first {
                u.g().fill_rr(Rc::new(x, y + item * 0.2, 1.0, item * 0.6), 0.0, Col(0.44, 0.44, 0.48, 0.8));
                x += 1.0 + gap;
            }
            first = false;
            for k in 0..g {
                let r = Rc::new(x, y, item, item);
                u.g().fill_rr(r, item * 0.25, Col(1.0, 1.0, 1.0, 0.07));
                let inner = r.inset(item * 0.2, item * 0.2);
                match gi {
                    0 => {
                        let ic = if k == 0 && c.dock_start { Ic::WinLogo } else { Ic::ShowDesktop };
                        let col = if ic == Ic::WinLogo { Col(0.3, 0.68, 1.0, 1.0) } else { FG };
                        u.icon(ic, inner.w * 0.85, inner, col);
                    }
                    1 => {
                        u.g().fill_rr(inner, inner.w * 0.28, cols[k]);
                        if k < 3 {
                            if k == 0 {
                                u.g().fill_rr(Rc::new(r.cx() - item / 4.0, bar.y + bar.h - 4.5, item / 2.0, 2.5), 1.25, a);
                            } else {
                                u.g().circle(r.cx(), bar.y + bar.h - 3.2, 1.3, Col(0.63, 0.63, 0.67, 1.0));
                            }
                        }
                        if k == 1 && c.dock_counter {
                            u.g().circle(r.x + item - 4.0, r.y + item - 10.0, 7.0, Col(0.32, 0.32, 0.36, 1.0));
                            u.text("2", 9.0, 700, r.x + item - 11.0, r.y + item - 17.0, 14.0, 14.0, Al::C, FG);
                        }
                    }
                    _ => u.icon(Ic::ShowDesktop, 0.0, inner, FG.a(0.0)),
                }
                if gi == 2 {
                    // cestino stilizzato
                    let b = Rc::new(inner.x + inner.w * 0.22, inner.y + inner.h * 0.25, inner.w * 0.56, inner.h * 0.7);
                    u.g().fill_rr(b, 3.0, Col(0.75, 0.85, 0.95, 0.9));
                    u.g().fill_rr(Rc::new(inner.x + inner.w * 0.12, inner.y + inner.h * 0.1, inner.w * 0.76, inner.h * 0.1), 1.5, Col(0.75, 0.85, 0.95, 0.9));
                }
                x += item + gap;
            }
        }
        let modes = ["Si nasconde quando una finestra la copre", "Sempre visibile", "Nascosta: riappare col mouse in basso"];
        let note = if c.dock { modes[c.dock_hide.min(2) as usize] } else { "Spenta: c'è la barra di Windows" };
        u.text(note, 11.5, 500, pv.x, pv.y + pv.h - 24.0, pv.w, 16.0, Al::C, Col(1.0, 1.0, 1.0, 0.85));
    }
}

// ---------- anteprima trascinabile ----------

const PV_H: f32 = 190.0;
const PICK_H: f32 = 160.0;

fn hsv_to_col(h: f32, s: f32, v: f32) -> Col {
    let h = (h.fract() + 1.0).fract() * 6.0;
    let i = h.floor();
    let f = h - i;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    let (r, g, b) = match i as i32 {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };
    Col(r, g, b, 1.0)
}

fn col_to_hsv(c: Col) -> (f32, f32, f32) {
    let max = c.0.max(c.1).max(c.2);
    let min = c.0.min(c.1).min(c.2);
    let d = max - min;
    let h = if d < 1e-6 {
        0.0
    } else if max == c.0 {
        ((c.1 - c.2) / d).rem_euclid(6.0) / 6.0
    } else if max == c.1 {
        ((c.2 - c.0) / d + 2.0) / 6.0
    } else {
        ((c.0 - c.1) / d + 4.0) / 6.0
    };
    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

/// Colore di un riquadro semitrasparente sopra lo sfondo, come colore pieno.
fn over(top: Col, base: Col) -> Col {
    Col(base.0 * (1.0 - top.3) + top.0 * top.3, base.1 * (1.0 - top.3) + top.1 * top.3, base.2 * (1.0 - top.3) + top.2 * top.3, 1.0)
}

/// Sposta `item` nella posizione `target` tra gli elementi accesi; quelli spenti restano dove sono.
/// Elementi del pannello che stanno in alto, come chip accanto all'ora.
fn is_head(it: u8) -> bool {
    matches!(it, cfg::IT_NET | cfg::IT_BT | cfg::IT_LANG | cfg::IT_DRAW)
}

/// Altezza (in piccolo) di un widget nell'anteprima dell'isola piena.
fn panel_block_h(it: u8) -> f32 {
    match it {
        0 => 46.0,                       // musica
        cfg::IT_WEATHER | cfg::IT_DEVS => 36.0,
        1 => 18.0,                       // volume
        _ => 28.0,
    }
}

const ITEM_IC: [Ic; cfg::N_ITEMS] = [Ic::Music, Ic::Volume, Ic::Wifi, Ic::Bluetooth, Ic::Keyboard, Ic::Mic, Ic::Apps, Ic::Headphones, Ic::PartlyCloudy, Ic::Cpu, Ic::Timer, Ic::Translate, Ic::Pen, Ic::Pad, Ic::Clip];
const PILL_IC: [Ic; 6] = [Ic::PartlyCloudy, Ic::Cpu, Ic::Wifi, Ic::Bluetooth, Ic::Battery, Ic::Keyboard];

fn item_icon(it: u8) -> Ic {
    ITEM_IC.get(it as usize).copied().unwrap_or(Ic::Apps)
}

/// Sposta l'elemento in `from` alla posizione `to`, facendo scorrere gli altri.
fn move_to(v: &mut [u8], from: usize, to: usize) {
    if from >= v.len() || to >= v.len() {
        return;
    }
    if from < to {
        v[from..=to].rotate_left(1);
    } else {
        v[to..=from].rotate_right(1);
    }
}

fn reorder<const N: usize>(order: &mut [u8; N], on: impl Fn(u8) -> bool, item: u8, target: usize) {
    let slots: Vec<usize> = (0..N).filter(|&i| on(order[i])).collect();
    let mut seq: Vec<u8> = slots.iter().map(|&i| order[i]).filter(|&it| it != item).collect();
    seq.insert(target.min(seq.len()), item);
    for (slot, it) in slots.into_iter().zip(seq) {
        order[slot] = it;
    }
}

fn pill_item(u: &mut Ui, it: u8, x: f32, y: f32, h: f32, k: f32, pal: &Pal) {
    let fgc = pal.fg.a(0.9);
    match it {
        0 => {
            u.icon(Ic::PartlyCloudy, 15.0 * k, Rc::new(x, y, 16.0 * k, h), fgc);
            u.text("13°", 12.5 * k, 600, x + 19.0 * k, y, 26.0 * k, h, Al::L, fgc);
        }
        1 => u.text("CPU 8%  RAM 46%", 11.5 * k, 600, x, y, 112.0 * k, h, Al::L, fgc),
        2 => u.icon(Ic::Wifi, 15.0 * k, Rc::new(x, y, 16.0 * k, h), fgc),
        3 => u.icon(Ic::Bluetooth, 14.0 * k, Rc::new(x, y, 15.0 * k, h), fgc),
        4 => u.icon(Ic::Battery, 15.0 * k, Rc::new(x, y, 16.0 * k, h), fgc),
        _ => u.text("IT", 12.0 * k, 700, x, y, 20.0 * k, h, Al::L, pal.fg.a(0.85)),
    }
}

fn quick_item(u: &mut Ui, it: u8, x: f32, y: f32, h: f32, k: f32, pal: &Pal) {
    let fgc = pal.fg;
    let cell = |i: f32| Rc::new(x + i * 32.0 * k, y, 32.0 * k, h);
    match it {
        0 => {
            u.icon(Ic::Prev, 14.0 * k, cell(0.0), fgc);
            u.icon(Ic::Pause, 16.0 * k, cell(1.0), fgc);
            u.icon(Ic::Next, 14.0 * k, cell(2.0), fgc);
        }
        1 => u.icon(Ic::Volume, 15.0 * k, cell(0.0), fgc),
        2 => u.icon(Ic::Wifi, 14.0 * k, cell(0.0), fgc),
        3 => u.icon(Ic::Bluetooth, 14.0 * k, cell(0.0), fgc),
        4 => u.text("IT", 12.0 * k, 700, x, y, 34.0 * k, h, Al::C, fgc),
        5 => u.icon(Ic::Mic, 14.0 * k, cell(0.0), fgc),
        6 => u.icon(Ic::Apps, 13.0 * k, cell(0.0), fgc),
        7 => u.icon(Ic::Headphones, 14.0 * k, cell(0.0), fgc),
        8 => u.icon(Ic::PartlyCloudy, 15.0 * k, cell(0.0), fgc),
        9 => u.icon(Ic::Cpu, 14.0 * k, cell(0.0), fgc),
        10 => u.icon(Ic::Timer, 14.0 * k, cell(0.0), fgc),
        11 => u.icon(Ic::Translate, 14.0 * k, cell(0.0), fgc),
        cfg::IT_SOUND => u.icon(Ic::Pad, 14.0 * k, cell(0.0), fgc),
        cfg::IT_CLIP => u.icon(Ic::Clip, 14.0 * k, cell(0.0), fgc),
        _ => u.icon(Ic::Pen, 14.0 * k, cell(0.0), fgc),
    }
}

impl Settings {
    fn accent_col(&self) -> Col {
        accent_of(&self.c)
    }
}

fn accent_of(c: &Cfg) -> Col {
    {
        if c.accent == ACCENT_CUSTOM {
            theme::col(c.accent_rgb, 1.0)
        } else if c.accent > 0 {
            let (r, g, b) = ACCENTS[(c.accent - 1) as usize].1;
            Col(r, g, b, 1.0)
        } else {
            let (r, g, b) = sys::windows_accent();
            Col(r, g, b, 1.0)
        }
    }
}

impl Settings {

    /// Posizioni degli elementi di una striscia; se uno è trascinato segue il mouse e gli
    /// altri gli fanno spazio. Ritorna (elemento, x, larghezza, trascinato).
    fn strip(&mut self, u: &Ui, list: u8, items: &[(u8, f32)], x0: f32) -> Vec<(u8, f32, f32, bool)> {
        let total: f32 = items.iter().map(|i| i.1).sum();
        let dragged = self.drag.as_ref().filter(|d| d.list == list && d.moved).and_then(|d| items.iter().find(|i| i.0 == d.item).map(|i| (i.0, i.1, d.grab)));
        let mut out = Vec::new();
        match dragged {
            None => {
                let mut x = x0;
                for &(it, w) in items {
                    out.push((it, x, w, false));
                    x += w;
                }
            }
            Some((d, dw, grab)) => {
                let dx = (u.mouse.0 - grab).clamp(x0 - 12.0, x0 + total - dw + 12.0);
                let rest: Vec<(u8, f32)> = items.iter().filter(|i| i.0 != d).cloned().collect();
                let mut target = 0;
                let mut x = x0;
                for (i, &(_, w)) in rest.iter().enumerate() {
                    if x + w / 2.0 < dx + dw / 2.0 {
                        target = i + 1;
                    }
                    x += w;
                }
                self.drag_target = target;
                let mut x = x0;
                for (i, &(it, w)) in rest.iter().enumerate() {
                    if i == target {
                        x += dw;
                    }
                    out.push((it, x, w, false));
                    x += w;
                }
                out.push((d, dx, dw, true));
            }
        }
        out
    }

    /// Anteprima dell'isola col tema e il carattere scelti: a riposo e coi controlli rapidi.
    /// Elementi della modalità scelta, nel suo ordine: (nome, icona, acceso).
    fn mode_items(&self) -> Vec<(&'static str, Ic, bool)> {
        let c = &self.c;
        match self.imode {
            0 => c.pill_order.iter().map(|&p| (PILL_ITEMS[p as usize], PILL_IC[p as usize], c.pill_on(p))).collect(),
            1 => c.quick_order.iter().map(|&it| (ITEMS[it as usize], ITEM_IC[it as usize], c.quick_on(it))).collect(),
            _ => c.panel_order.iter().map(|&it| (ITEMS[it as usize], ITEM_IC[it as usize], c.panel_on(it))).collect(),
        }
    }

    /// Ordine della modalità scelta.
    fn mode_order(c: &mut Cfg, m: u8) -> &mut [u8] {
        match m {
            0 => &mut c.pill_order[..],
            1 => &mut c.quick_order[..],
            _ => &mut c.panel_order[..],
        }
    }

    /// Una scheda: icona, nome e, se è mostrata, il suo numero nell'ordine.
    fn card(u: &mut Ui, r: Rc, id: u32, name: &str, ic: Ic, num: Option<usize>, lifted: bool) {
        let a = u.accent;
        let on = num.is_some();
        let hv = u.hover(id);
        let g = u.g();
        if on {
            g.fill_rr(r, 16.0, Col(a.0, a.1, a.2, 0.16 + 0.06 * hv));
            g.stroke_rr(r.inset(0.5, 0.5), 15.5, Col(a.0, a.1, a.2, 0.45), 1.0);
        } else {
            g.fill_rr(r, 16.0, Col(1.0, 1.0, 1.0, 0.035 + 0.04 * hv));
            g.stroke_rr(r.inset(0.5, 0.5), 15.5, LINE, 1.0);
        }
        if lifted {
            g.stroke_rr(r.inset(1.0, 1.0), 15.0, a, 2.0);
        }
        let cy = r.y + r.h / 2.0;
        g.circle(r.x + 30.0, cy, 17.0, if on { a } else { Col(1.0, 1.0, 1.0, 0.08) });
        u.icon(ic, 16.0, Rc::new(r.x + 13.0, cy - 17.0, 34.0, 34.0), if on { on_accent(a) } else { MUTED });
        let right = if on { 34.0 } else { 12.0 };
        let tw = r.w - 58.0 - right;
        let th = u.wrap_h(name, 13.0, 500, tw);
        u.wrap(name, 13.0, 500, r.x + 58.0, cy - th / 2.0, tw, if on { FG } else { MUTED });
        if let Some(n) = num {
            // numero nell'ordine, in alto a destra
            let b = Rc::new(r.x + r.w - 30.0, cy - 11.0, 22.0, 22.0);
            u.g().fill_rr(b, 11.0, Col(1.0, 1.0, 1.0, 0.1));
            u.text(&(n + 1).to_string(), 11.5, 700, b.x, b.y, b.w, b.h, Al::C, FG);
        }
        u.zone(r, id);
    }

    /// Le schede della modalità scelta: prima quelle mostrate, numerate nel loro ordine (si
    /// trascinano), poi quelle nascoste (si toccano per aggiungerle in fondo).
    fn draw_cards(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let items = self.mode_items();
        let vis: Vec<usize> = (0..items.len()).filter(|&i| items[i].2).collect();
        let hid: Vec<usize> = (0..items.len()).filter(|&i| !items[i].2).collect();
        let cw = (w - CARD_GAP * (COLS as f32 - 1.0)) / COLS as f32;
        let lifted = self.gdrag.filter(|d| d.3).map(|d| d.0);
        let cell = |k: usize, y: f32| Rc::new(x + (k % COLS) as f32 * (cw + CARD_GAP), y + (k / COLS) as f32 * (CARD_H + CARD_GAP), cw, CARD_H);
        let grid_h = |n: usize| if n == 0 { 0.0 } else { n.div_ceil(COLS) as f32 * (CARD_H + CARD_GAP) - CARD_GAP };

        u.text("MOSTRATI, IN QUEST'ORDINE", 11.0, 700, x + 2.0, y, w, 18.0, Al::L, MUTED);
        u.text("Trascina per spostare · tocca per nascondere", 11.5, 400, x, y, w - 2.0, 18.0, Al::R, MUTED.a(0.8));
        y += 26.0;
        self.grid = (x, y, cw, vis.len());
        for (k, &i) in vis.iter().enumerate() {
            let (name, ic, _) = items[i];
            Self::card(u, cell(k, y), G_CARD + i as u32, name, ic, Some(k), lifted == Some(i));
        }
        if vis.is_empty() {
            u.card(Rc::new(x, y, w, CARD_H));
            u.text("Niente: tocca una scheda qui sotto per mostrarla", 13.0, 500, x, y, w, CARD_H, Al::C, MUTED);
            y += CARD_H;
        }
        y += grid_h(vis.len()) + 22.0;
        if !hid.is_empty() {
            u.text("NASCOSTI", 11.0, 700, x + 2.0, y, w, 18.0, Al::L, MUTED);
            u.text("Tocca per mostrare", 11.5, 400, x, y, w - 2.0, 18.0, Al::R, MUTED.a(0.8));
            y += 26.0;
            for (k, &i) in hid.iter().enumerate() {
                let (name, ic, _) = items[i];
                Self::card(u, cell(k, y), G_CARD + i as u32, name, ic, None, false);
            }
            y += grid_h(hid.len()) + 22.0;
        }
        y + 12.0
    }

    /// Tocco su una scheda: mostrata → nascosta (in fondo), nascosta → mostrata (dopo l'ultima).
    fn card_toggle(&mut self, pos: usize) {
        let m = self.imode;
        self.set(|c| {
            let on_at = |c: &Cfg, p: usize| -> bool {
                match m {
                    0 => c.pill_on(c.pill_order[p]),
                    1 => c.quick_on(c.quick_order[p]),
                    _ => c.panel_on(c.panel_order[p]),
                }
            };
            let n = Self::mode_order(c, m).len();
            if pos >= n {
                return;
            }
            let was_on = on_at(c, pos);
            let it = Self::mode_order(c, m)[pos];
            match m {
                0 => c.set_pill_on(it, !was_on),
                1 => c.quick_show ^= 1 << it,
                _ => c.panel_show ^= 1 << it,
            }
            // posto nuovo: in fondo ai mostrati (o in fondo a tutto se si nasconde)
            let last_on = (0..n).filter(|&p| p != pos && on_at(c, p)).max();
            let to = if was_on { n - 1 } else { last_on.map(|p| if p > pos { p } else { p + 1 }).unwrap_or(0) };
            move_to(Self::mode_order(c, m), pos, to.min(n - 1));
        });
    }

    /// Trascinamento di una scheda mostrata: le altre si spostano subito, si salva al rilascio.
    fn card_drag(&mut self, id: u32, phase: u8, u: &mut Ui) -> bool {
        let pos = (id - G_CARD) as usize;
        match phase {
            0 => {
                let shown = self.mode_items().get(pos).map(|i| i.2).unwrap_or(false);
                self.gdrag = shown.then_some((pos, u.mouse.0, u.mouse.1, false));
                false
            }
            1 => {
                let Some((cur, x0, y0, moved)) = self.gdrag else { return false };
                let moved = moved || (u.mouse.0 - x0).abs() > 5.0 || (u.mouse.1 - y0).abs() > 5.0;
                if !moved {
                    return false;
                }
                let (gx, gy, cw, n) = self.grid;
                let col = (((u.mouse.0 - gx) / (cw + CARD_GAP)).floor().max(0.0) as usize).min(COLS - 1);
                let row = ((u.mouse.1 - gy) / (CARD_H + CARD_GAP)).floor().max(0.0) as usize;
                let k = (row * COLS + col).min(n.saturating_sub(1));
                // posizione nell'ordine della k-esima scheda mostrata
                let vis: Vec<usize> = self.mode_items().iter().enumerate().filter(|(_, i)| i.2).map(|(p, _)| p).collect();
                let to = vis.get(k).copied().unwrap_or(cur);
                if to != cur {
                    let m = self.imode;
                    move_to(Self::mode_order(&mut self.c, m), cur, to);
                }
                self.gdrag = Some((to, x0, y0, true));
                true
            }
            _ => {
                let Some((_, _, _, moved)) = self.gdrag.take() else { return false };
                if moved {
                    cfg::save(&self.c);
                    notify();
                }
                moved
            }
        }
    }

    fn island_preview(&mut self, u: &mut Ui, pv: Rc) {
        let c = self.c;
        let mut pal = theme::of(&c);
        if c.glass {
            // vetro: velo del colore scelto, testo come nell'isola vera
            pal = theme::glass_pal(c.glass_text == 2);
            pal.bg = if c.glass_tint_on { theme::col(c.glass_tint, c.glass_tint_a as f32 / 100.0) } else { Col(1.0, 1.0, 1.0, 0.16) };
            pal.ink = Col::WHITE;
        }
        let a = self.accent_col();
        wallpaper(u, pv);
        u.g().set_family(Some(&self.font));
        let k = [0.88, 1.0, 1.15][c.island_size.min(2) as usize] * 1.1;
        if self.imode == 2 {
            self.panel_preview(u, pv, &pal, a);
            u.g().set_family(None);
            return;
        }
        u.text("Trascina nell'anteprima o tra le schede per cambiare l'ordine", 11.5, 500, pv.x, pv.y + pv.h - 26.0, pv.w, 18.0, Al::C, Col(1.0, 1.0, 1.0, 0.8));
        if self.imode == 0 {
        // --- isola a riposo
        let items: Vec<(u8, f32)> = c.pill_order.iter().filter(|&&it| c.pill_on(it)).map(|&it| (it, [46.0, 112.0, 24.0, 22.0, 24.0, 26.0][it as usize] * k)).collect();
        let eq_w = if c.show_eq { 26.0 } else { 0.0 };
        let left = (10.0 + 30.0 + 48.0 + eq_w) * k;
        let right: f32 = items.iter().map(|i| i.1).sum::<f32>() + if items.is_empty() { 0.0 } else { 12.0 * k };
        let w = left + right + 10.0 * k;
        let h = 36.0 * k;
        let r = Rc::new(pv.cx() - w / 2.0, pv.y + (pv.h - 26.0 - h) / 2.0, w, h);
        u.g().fill_rr(r, h / 2.0, pal.bg);
        u.g().stroke_rr(r.inset(0.5, 0.5), h / 2.0 - 0.5, pal.ink.a(0.08), 1.0);
        let mut x = r.x + 10.0 * k;
        u.g().fill_rr(Rc::new(x, r.y + (h - 22.0 * k) / 2.0, 22.0 * k, 22.0 * k), 7.0 * k, a);
        u.icon(Ic::Music, 12.0 * k, Rc::new(x, r.y, 22.0 * k, h), on_accent(a));
        x += 30.0 * k;
        u.text("12:30", 14.0 * k, 600, x, r.y, 44.0 * k, h, Al::C, pal.fg);
        x += 48.0 * k;
        if c.show_eq {
            for (i, f) in [0.55f32, 0.95, 0.7, 0.8].iter().enumerate() {
                let bh = 14.0 * k * f;
                u.g().fill_rr(Rc::new(x + i as f32 * 5.0 * k, r.y + h / 2.0 + 7.0 * k - bh, 3.0 * k, bh), 1.5, a);
            }
            x += eq_w * k;
        }
        if !items.is_empty() {
            u.g().fill_rr(Rc::new(x + 2.0 * k, r.y + h / 2.0 - 7.0 * k, 1.0, 14.0 * k), 0.0, pal.ink.a(0.18));
            x += 12.0 * k;
        }
        let laid = self.strip(u, 0, &items, x);
        for &(it, ix, iw, dragged) in laid.iter() {
            let cell = Rc::new(ix, r.y + 3.0, iw, h - 6.0);
            if dragged {
                u.g().fill_rr(cell.inset(-3.0, 0.0), 10.0, Col(pal.bg.0, pal.bg.1, pal.bg.2, 1.0));
                u.g().stroke_rr(cell.inset(-3.0, 0.0), 10.0, a, 1.5);
            } else if u.hot == Some(D_PILL + it as u32) && self.drag.is_none() {
                u.g().fill_rr(cell, 8.0, pal.ink.a(0.08));
            }
            pill_item(u, it, ix, r.y, h, k, &pal);
            self.parts.push((0, it, ix, iw));
            u.zone(cell, D_PILL + it as u32);
        }
        u.g().set_family(None);
        return;
        }

        // --- controlli rapidi (mouse sopra)
        let qitems: Vec<(u8, f32)> = c
            .quick_order
            .iter()
            .filter(|&&it| c.quick_on(it))
            .map(|&it| (it, if it == 0 { 96.0 } else if it == 4 { 34.0 } else { 32.0 } * k))
            .collect();
        let qh = 44.0 * k;
        let qleft = (12.0 + 30.0 + 60.0) * k;
        let qw = qleft + qitems.iter().map(|i| i.1).sum::<f32>() + (34.0 + 12.0) * k;
        let qr = Rc::new(pv.cx() - qw.min(pv.w - 16.0) / 2.0, pv.y + (pv.h - 26.0 - qh) / 2.0, qw.min(pv.w - 16.0), qh);
        u.g().fill_rr(qr, qh / 2.0, pal.bg);
        u.g().stroke_rr(qr.inset(0.5, 0.5), qh / 2.0 - 0.5, pal.ink.a(0.08), 1.0);
        let mut x = qr.x + 12.0 * k;
        u.g().fill_rr(Rc::new(x, qr.y + (qh - 24.0 * k) / 2.0, 24.0 * k, 24.0 * k), 7.0 * k, a);
        u.icon(Ic::Music, 13.0 * k, Rc::new(x, qr.y, 24.0 * k, qh), on_accent(a));
        x += 30.0 * k;
        u.text("12:30", 14.0 * k, 600, x, qr.y, 46.0 * k, qh, Al::C, pal.fg);
        x += 60.0 * k;
        let laid = self.strip(u, 1, &qitems, x);
        let mut end = x;
        for &(it, ix, iw, dragged) in laid.iter() {
            let cell = Rc::new(ix, qr.y + 4.0, iw, qh - 8.0);
            if dragged {
                u.g().fill_rr(cell.inset(-3.0, 0.0), 12.0, Col(pal.bg.0, pal.bg.1, pal.bg.2, 1.0));
                u.g().stroke_rr(cell.inset(-3.0, 0.0), 12.0, a, 1.5);
            } else if u.hot == Some(D_QUICK + it as u32) && self.drag.is_none() {
                u.g().fill_rr(cell, 10.0, pal.ink.a(0.08));
            }
            // le stesse capsule dell'isola vera
            let cw = iw - 4.0 * k;
            u.g().fill_rr(Rc::new(ix + 2.0 * k, qr.y + (qh - 28.0 * k) / 2.0, cw, 28.0 * k), 14.0 * k, pal.ink.a(0.10));
            quick_item(u, it, ix, qr.y, qh, k, &pal);
            self.parts.push((1, it, ix, iw));
            u.zone(cell, D_QUICK + it as u32);
            end = end.max(ix + iw);
        }
        u.icon(Ic::Chevron, 15.0 * k, Rc::new(end + 2.0 * k, qr.y, 30.0 * k, qh), pal.fg);
        u.g().set_family(None);
    }

    /// Altezza dell'anteprima: l'isola piena è un pannello, più alto.
    fn pv_h(&self) -> f32 {
        if self.imode == 2 {
            let (head, body) = self.panel_parts();
            let _ = head;
            (60.0 + body.iter().map(|&it| panel_block_h(it) + 6.0).sum::<f32>() + 30.0).max(150.0)
        } else {
            130.0
        }
    }

    /// Elementi visibili del pannello: quelli in alto (chip accanto all'ora) e quelli sotto.
    fn panel_parts(&self) -> (Vec<u8>, Vec<u8>) {
        let c = &self.c;
        let vis: Vec<u8> = c.panel_order.iter().copied().filter(|&it| c.panel_on(it)).collect();
        let head = vis.iter().copied().filter(|&it| is_head(it)).collect();
        let body = vis.iter().copied().filter(|&it| !is_head(it)).collect();
        (head, body)
    }

    /// Il pannello che si apre al clic, in piccolo: ora e chip in alto, poi i widget in ordine.
    fn panel_preview(&mut self, u: &mut Ui, pv: Rc, pal: &Pal, a: Col) {
        let (head, body) = self.panel_parts();
        let pw = 300.0;
        let ph = pv.h - 20.0;
        let r = Rc::new(pv.cx() - pw / 2.0, pv.y + 10.0, pw, ph);
        u.g().fill_rr(r, 22.0, pal.bg);
        u.g().stroke_rr(r.inset(0.5, 0.5), 21.5, pal.ink.a(0.08), 1.0);
        let x0 = r.x + 14.0;
        let iw = pw - 28.0;
        // intestazione
        u.text("12:30", 17.0, 700, x0, r.y + 10.0, 70.0, 24.0, Al::L, pal.fg);
        u.text("Domenica", 9.5, 500, x0, r.y + 32.0, 70.0, 12.0, Al::L, pal.muted);
        let mut cx = r.x + pw - 14.0;
        for &it in head.iter().rev() {
            let cw = if it == cfg::IT_DRAW || it == cfg::IT_LANG { 26.0 } else { 52.0 };
            cx -= cw;
            let cr = Rc::new(cx, r.y + 14.0, cw, 22.0);
            u.g().fill_rr(cr, 11.0, pal.card);
            u.icon(item_icon(it), 11.0, Rc::new(cr.x + 4.0, cr.y, 18.0, cr.h), pal.fg.a(0.85));
            if cw > 30.0 {
                u.g().fill_rr(Rc::new(cr.x + 24.0, cr.y + 9.0, cw - 32.0, 4.0), 2.0, pal.fg.a(0.25));
            }
            cx -= 5.0;
        }
        // widget, uno sotto l'altro
        let mut y = r.y + 54.0;
        for (n, &it) in body.iter().enumerate() {
            let bh = panel_block_h(it);
            let br = Rc::new(x0, y, iw, bh);
            u.g().fill_rr(br, 12.0, pal.card);
            u.icon(item_icon(it), 12.0, Rc::new(br.x + 8.0, br.y, 18.0, bh.min(30.0)), a);
            u.text(ITEMS[it as usize], 11.0, 600, br.x + 32.0, br.y, iw - 60.0, bh.min(30.0), Al::L, pal.fg.a(0.9));
            u.text(&format!("{}", n + 1), 10.0, 700, br.x + iw - 28.0, br.y, 20.0, bh.min(30.0), Al::R, pal.muted);
            y += bh + 6.0;
        }
        if body.is_empty() && head.is_empty() {
            u.text("Niente da mostrare", 12.0, 500, r.x, r.y, pw, ph, Al::C, pal.muted);
        }
    }

    fn on_drag(&mut self, id: u32, phase: u8, u: &mut Ui) -> bool {
        if (G_CARD..G_CARD + 16).contains(&id) {
            return self.card_drag(id, phase, u);
        }
        if (V_SL..V_SL + 5).contains(&id) {
            let i = (id - V_SL) as usize;
            let (bx, bw) = self.vbars[i];
            let f = ((u.mouse.0 - bx) / bw).clamp(0.0, 1.0);
            let mut v = self.vset;
            match i {
                0 => v.pitch = ((f * 24.0 - 12.0) * 2.0).round() / 2.0,
                1 => v.formant = ((f * 24.0 - 12.0) * 2.0).round() / 2.0,
                2 => v.radio = (f * 20.0).round() / 20.0,
                3 => v.echo = (f * 20.0).round() / 20.0,
                _ => v.gain = (f * 24.0 - 12.0).round(),
            }
            v.on = true;
            if v != self.vset {
                self.vset = v;
                crate::voice::set(&v);
            }
            if phase == 2 {
                notify();
            }
            return true;
        }
        // cursori dei colori e dell'opacità
        if id == GL_OPA {
            let (bx, bw) = self.gopa_bar;
            let f = ((u.mouse.0 - bx) / bw).clamp(0.0, 1.0);
            let o = (10.0 + f * 80.0).round() as u8;
            if o != self.c.glass_tint_a {
                self.set(|c| c.glass_tint_a = o);
            }
            return true;
        }
        if (C_HUE..=C_VAL).contains(&id) || id == C_OPA {
            let (bx, bw) = if id == C_OPA { self.opa_bar } else { self.bars };
            let f = ((u.mouse.0 - bx) / bw).clamp(0.0, 1.0);
            if phase < 2 {
                match id {
                    C_HUE => self.hsv.0 = f.min(0.999),
                    C_SAT => self.hsv.1 = f,
                    C_VAL => self.hsv.2 = f,
                    _ => {
                        let o = (40.0 + f * 60.0).round() as u8;
                        if o != self.c.opacity {
                            self.set(|c| c.opacity = o);
                        }
                        return true;
                    }
                }
                self.apply_pick();
            }
            return true;
        }
        let list = if (D_PILL..D_PILL + 7).contains(&id) {
            0
        } else if (D_QUICK..D_QUICK + cfg::N_ITEMS as u32).contains(&id) {
            1
        } else {
            return false;
        };
        let item = (id - if list == 0 { D_PILL } else { D_QUICK }) as u8;
        match phase {
            0 => {
                let px = self.parts.iter().find(|p| p.0 == list && p.1 == item).map(|p| p.2).unwrap_or(u.mouse.0);
                self.drag = Some(Drag { list, item, grab: u.mouse.0 - px, x0: u.mouse.0, moved: false });
                false
            }
            1 => {
                if let Some(d) = &mut self.drag {
                    if !d.moved && (u.mouse.0 - d.x0).abs() > 4.0 {
                        d.moved = true;
                    }
                    return d.moved;
                }
                false
            }
            _ => {
                let Some(d) = self.drag.take() else { return false };
                if !d.moved {
                    return false;
                }
                let target = self.drag_target;
                self.set(|c| {
                    if d.list == 0 {
                        let on: Vec<bool> = (0..6u8).map(|it| c.pill_on(it)).collect();
                        reorder(&mut c.pill_order, |it| on[it as usize], d.item, target);
                    } else {
                        let show = c.quick_show;
                        reorder(&mut c.quick_order, |it| show & (1 << it) != 0, d.item, target);
                    }
                });
                true
            }
        }
    }

    // ---------- pagina Tema ----------

    fn section(u: &mut Ui, t: &str, x: f32, y: f32, w: f32) -> f32 {
        mark(t, Rc::new(x - 6.0, y - 4.0, w + 12.0, 26.0));
        u.text(t, 11.0, 700, x + 2.0, y, w, 18.0, Al::L, MUTED);
        y + 24.0
    }

    fn draw_theme(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let a = u.accent;
        let cur = Def::current("");
        // --- temi: tre di base e quelli salvati
        y = Self::section(u, "TEMA", x, y, w);
        // (id, nome, colori, scelto, elimina, accento, carattere)
        let mut tiles: Vec<(u32, String, Pal, bool, Option<u32>, Col, String)> = Vec::new();
        for t in 0..3u8 {
            let mut c = self.c;
            c.theme = t;
            tiles.push((TH_TILE + t as u32, theme::NAMES[t as usize].to_string(), theme::of(&c), self.c.theme == t, None, a, self.font.clone()));
        }
        for (i, d) in self.saved.iter().enumerate().take(40) {
            let mut c = self.c;
            d.apply(&mut c);
            tiles.push((TH_PRESET + i as u32, d.name.clone(), theme::of(&c), d.same_look(&cur), Some(TH_PDEL + i as u32), accent_of(&c), d.font.clone()));
        }
        let cols = 3usize;
        let tw = (w - 12.0 * (cols as f32 - 1.0)) / cols as f32;
        let th = 92.0;
        for (i, (id, name, pal, sel, del, ta, tf)) in tiles.iter().enumerate() {
            let tx = x + (i % cols) as f32 * (tw + 12.0);
            let ty = y + (i / cols) as f32 * (th + 12.0);
            let r = Rc::new(tx, ty, tw, th);
            let hv = u.hover(*id);
            u.card(r);
            if hv > 0.01 {
                u.g().fill_rr(r, 12.0, Col(1.0, 1.0, 1.0, 0.04 * hv));
            }
            // isola in miniatura coi colori del tema, su un finto desktop
            let wall = Rc::new(tx + 10.0, ty + 10.0, tw - 20.0, 46.0);
            u.g().fill_rr(wall, 8.0, if pal.light { Col(0.55, 0.62, 0.75, 1.0) } else { Col(0.22, 0.26, 0.36, 1.0) });
            let pr = Rc::new(wall.cx() - 52.0, wall.y + 11.0, 104.0, 24.0);
            u.g().fill_rr(pr, 12.0, pal.bg);
            u.g().fill_rr(Rc::new(pr.x + 7.0, pr.y + 5.0, 14.0, 14.0), 4.0, *ta);
            u.g().set_family(Some(tf));
            u.text("12:30", 10.5, 600, pr.x + 24.0, pr.y, 40.0, 24.0, Al::C, pal.fg);
            u.g().set_family(None);
            u.g().fill_rr(Rc::new(pr.x + 70.0, pr.y + 9.0, 24.0, 6.0), 3.0, ta.a(0.8));
            u.text(name, 13.0, 600, tx + 12.0, ty + 62.0, tw - 44.0, 22.0, Al::L, FG);
            if *sel {
                u.g().stroke_rr(r.inset(1.0, 1.0), 11.0, a, 2.0);
                u.icon(Ic::Check, 14.0, Rc::new(tx + tw - 30.0, ty + 62.0, 20.0, 22.0), a);
            }
            u.zone(r, *id);
            if let Some(del) = del {
                if u.hot == Some(*id) || u.hot == Some(*del) {
                    let dr = Rc::new(tx + tw - 30.0, ty + 14.0, 22.0, 22.0);
                    u.g().circle(dr.cx(), dr.y + dr.h / 2.0, 11.0, Col(0.0, 0.0, 0.0, 0.6));
                    u.icon(Ic::Close, 11.0, dr, Col(1.0, 1.0, 1.0, 1.0));
                    u.zone(dr, *del);
                }
            }
        }
        y += ((tiles.len() + cols - 1) / cols) as f32 * (th + 12.0) + 14.0;

        // --- colori del tema personalizzato
        if self.c.theme == 2 {
            y = Self::section(u, "COLORI", x, y, w);
            let rows: [(&str, u32); 3] = [("Sfondo dell'isola", self.c.c_bg), ("Testo e icone", self.c.c_fg), ("Riquadri del pannello", self.c.c_card)];
            let ph = if matches!(self.pick, Some(0..=2)) { PICK_H } else { 0.0 };
            let card = Rc::new(x, y, w, rows.len() as f32 * 56.0 + ph);
            u.card(card);
            let mut ry = y;
            for (i, (t, v)) in rows.iter().enumerate() {
                if i > 0 {
                    u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
                }
                self.color_row(u, C_ROW + i as u32, t, *v, x, ry, w);
                ry += 56.0;
                if self.pick == Some(i as u8) {
                    self.picker(u, x, ry, w);
                    ry += PICK_H;
                }
            }
            y += card.h + 26.0;
        }

        // --- colore d'accento
        y = Self::section(u, "COLORE D'ACCENTO", x, y, w);
        let ph = if self.pick == Some(3) { PICK_H } else { 0.0 };
        u.card(Rc::new(x, y, w, 64.0 + ph));
        let cy = y + 32.0;
        // riga centrata nel riquadro
        let row_w = 80.0 + ACCENTS.len() as f32 * 40.0;
        let mut cx = x + (w - row_w) / 2.0 + 14.0;
        let (wr, wg, wb) = sys::windows_accent();
        let sel = self.c.accent;
        u.swatch(SW, cx, cy, Col(wr, wg, wb, 1.0), sel == 0, Some("W"));
        cx += 30.0;
        u.g().fill_rr(Rc::new(cx - 6.0, cy - 12.0, 1.0, 24.0), 0.0, LINE);
        cx += 18.0;
        for (i, (_, (r, g, b))) in ACCENTS.iter().enumerate() {
            u.swatch(SW + 1 + i as u32, cx, cy, Col(*r, *g, *b, 1.0), sel as usize == i + 1, None);
            cx += 40.0;
        }
        u.g().fill_rr(Rc::new(cx - 14.0, cy - 12.0, 1.0, 24.0), 0.0, LINE);
        cx += 4.0;
        u.swatch(SW + ACCENT_CUSTOM as u32, cx, cy, theme::col(self.c.accent_rgb, 1.0), sel == ACCENT_CUSTOM, if sel == ACCENT_CUSTOM { None } else { Some("+") });
        let name = match u.hot {
            Some(SW) => Some("Come Windows"),
            Some(id) if id > SW && id <= SW + ACCENTS.len() as u32 => Some(ACCENTS[(id - SW - 1) as usize].0),
            Some(id) if id == SW + ACCENT_CUSTOM as u32 => Some("Personalizzato"),
            _ => None,
        };
        if let Some(n) = name {
            // il nome del colore accanto al titolo, così non copre i pallini
            u.text(n, 11.5, 600, x, y - 26.0, w - 2.0, 18.0, Al::R, MUTED);
        }
        if self.pick == Some(3) {
            self.picker(u, x, y + 64.0, w);
        }
        y += 64.0 + ph + 26.0;

        // --- sfondo: pieno (con opacità) o vetro liquido
        y = self.draw_material(u, x, y, w);

        // --- carattere
        y = self.draw_fonts(u, x, y, w);

        // --- salva e condividi
        y = Self::section(u, "SALVA E CONDIVIDI", x, y, w);
        let name_h = if self.naming { 62.0 } else { 0.0 };
        let msg_h = if self.msg.is_empty() { 0.0 } else { 30.0 };
        let card = Rc::new(x, y, w, 62.0 + 48.0 + name_h + msg_h);
        u.card(card);
        let mut ry = y;
        if self.naming {
            let field = Rc::new(x + 16.0, ry + 14.0, w - 32.0 - 200.0, 34.0);
            let nm = self.name.clone();
            self.text_field(u, field, N_FIELD, &nm, "Nome del tema", self.focus == Focus::Name);
            let bw = 90.0;
            u.button(N_OK, Rc::new(x + w - 16.0 - bw * 2.0 - 8.0, ry + 14.0, bw, 34.0), "Salva", true, !self.name.trim().is_empty());
            u.button(N_CANCEL, Rc::new(x + w - 16.0 - bw, ry + 14.0, bw, 34.0), "Annulla", false, true);
            ry += 62.0;
            u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
        }
        let row1: [(u32, &str, bool); 3] = [(B_SAVE, "Salva", true), (B_EXPORT, "Esporta file…", false), (B_IMPORT, "Importa file…", false)];
        let row2: [(u32, &str, bool); 2] = [(B_COPY, "Copia codice", false), (B_PASTE, "Incolla codice", false)];
        for (i, row) in [&row1[..], &row2[..]].iter().enumerate() {
            let mut bx = x + 16.0;
            let by = ry + 14.0 + i as f32 * 48.0;
            for &(id, l, primary) in row.iter() {
                let bw = u.measure(l, 14.0, 500) + 36.0;
                u.button(id, Rc::new(bx, by, bw, 34.0), l, primary, true);
                bx += bw + 8.0;
            }
            if i == 1 {
                u.text("Il codice è una riga di testo: mandalo a chi vuoi", 12.0, 400, bx + 6.0, by, x + w - bx - 22.0, 34.0, Al::L, MUTED);
            }
        }
        ry += 62.0 + 48.0;
        if !self.msg.is_empty() {
            let m = self.msg.clone();
            u.text(&m, 12.5, 600, x + 18.0, ry, w - 36.0, 22.0, Al::L, a);
        }
        y += card.h + 26.0;
        y
    }

    fn draw_material(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let a = u.accent;
        let rh = 64.0;
        let line = |u: &mut Ui, yy: f32| u.g().fill_rr(Rc::new(x + 16.0, yy, w - 32.0, 1.0), 0.0, LINE);
        y = Self::section(u, "SFONDO", x, y, w);
        let glass = self.c.glass;
        let ph = if glass && self.pick == Some(4) { PICK_H } else { 0.0 };
        let n_rows = if glass { 5.0 + if self.c.glass_tint_on { 1.0 } else { 0.0 } } else { 2.0 };
        let card = Rc::new(x, y, w, rh * n_rows + ph);
        u.card(card);
        let mut ry = y;
        Self::seg_row(u, GL_MAT, x, ry, w, rh, "Materiale", &["Pieno", "Liquid glass"], glass as usize);
        ry += rh;
        line(u, ry);
        if !glass {
            u.text("Opacità", 14.0, 500, x + 18.0, ry + 12.0, 200.0, 20.0, Al::L, FG);
            u.text("Sotto il 100% si intravede il desktop", 12.5, 400, x + 18.0, ry + 33.0, 300.0, 18.0, Al::L, MUTED);
            let bx = x + w - 18.0 - 52.0 - 200.0;
            let bar = Rc::new(bx, ry + 29.0, 200.0, 6.0);
            self.opa_bar = (bar.x, bar.w);
            let f = (self.c.opacity as f32 - 40.0) / 60.0;
            u.g().fill_rr(bar, 3.0, Col(1.0, 1.0, 1.0, 0.12));
            u.g().fill_rr(Rc::new(bar.x, bar.y, bar.w * f, bar.h), 3.0, a);
            u.g().circle(bar.x + bar.w * f, bar.y + bar.h / 2.0, 8.0, Col(1.0, 1.0, 1.0, 1.0));
            u.zone(Rc::new(bar.x - 10.0, ry + 12.0, bar.w + 20.0, 40.0), C_OPA);
            u.text(&format!("{}%", self.c.opacity), 13.0, 600, x + w - 18.0 - 44.0, ry, 44.0, rh, Al::R, FG);
            return y + card.h + 26.0;
        }
        // colore del vetro: nessuno (trasparente), pronti, scelto
        u.text("Colore del vetro", 14.0, 500, x + 18.0, ry, 160.0, rh, Al::L, FG);
        let cy = ry + rh / 2.0;
        let n = GLASS_COLS.len() as f32 + 2.0;
        let mut cx = x + w - 18.0 - 15.0 - (n - 1.0) * 34.0;
        let on = self.c.glass_tint_on;
        u.swatch(GL_SW, cx, cy, Col(1.0, 1.0, 1.0, 0.10), !on, Some("—"));
        cx += 34.0;
        for (i, (_, v)) in GLASS_COLS.iter().enumerate() {
            u.swatch(GL_SW + 1 + i as u32, cx, cy, theme::col(*v, 1.0), on && self.c.glass_tint == *v, None);
            cx += 34.0;
        }
        let custom = on && !GLASS_COLS.iter().any(|(_, v)| *v == self.c.glass_tint);
        let last = GL_SW + 1 + GLASS_COLS.len() as u32;
        u.swatch(last, cx, cy, theme::col(self.c.glass_tint, 1.0), custom, if custom { None } else { Some("+") });
        let name = match u.hot {
            Some(GL_SW) => Some("Nessuno: vetro trasparente"),
            Some(id) if id > GL_SW && id < last => Some(GLASS_COLS[(id - GL_SW - 1) as usize].0),
            Some(id) if id == last => Some("Personalizzato"),
            _ => None,
        };
        if let Some(nm) = name {
            u.text(nm, 11.5, 600, x, y - 26.0, w - 2.0, 18.0, Al::R, MUTED);
        }
        ry += rh;
        if self.pick == Some(4) {
            self.picker(u, x, ry, w);
            ry += PICK_H;
        }
        if on {
            line(u, ry);
            u.text("Intensità del colore", 14.0, 500, x + 18.0, ry, 200.0, rh, Al::L, FG);
            let bx = x + w - 18.0 - 52.0 - 200.0;
            let bar = Rc::new(bx, ry + 29.0, 200.0, 6.0);
            self.gopa_bar = (bar.x, bar.w);
            let f = (self.c.glass_tint_a as f32 - 10.0) / 80.0;
            u.g().fill_rr(bar, 3.0, Col(1.0, 1.0, 1.0, 0.12));
            u.g().fill_rr(Rc::new(bar.x, bar.y, bar.w * f, bar.h), 3.0, theme::col(self.c.glass_tint, 1.0));
            u.g().circle(bar.x + bar.w * f, bar.y + bar.h / 2.0, 8.0, Col(1.0, 1.0, 1.0, 1.0));
            u.zone(Rc::new(bar.x - 10.0, ry + 12.0, bar.w + 20.0, 40.0), GL_OPA);
            u.text(&format!("{}%", self.c.glass_tint_a), 13.0, 600, x + w - 18.0 - 44.0, ry, 44.0, rh, Al::R, FG);
            ry += rh;
        }
        line(u, ry);
        Self::seg_row(u, GL_BLUR, x, ry, w, rh, "Sfocatura", &["Leggera", "Media", "Forte"], self.c.glass_blur as usize);
        ry += rh;
        line(u, ry);
        Self::seg_row(u, GL_LENS, x, ry, w, rh, "Effetto lente", &["Lieve", "Normale", "Forte"], self.c.glass_lens as usize);
        ry += rh;
        line(u, ry);
        Self::seg_row(u, GL_TEXT, x, ry, w, rh, "Testo", &["Automatico", "Chiaro", "Scuro"], self.c.glass_text as usize);
        y += card.h + 10.0;
        let hint = "Vale per l'isola e la barra delle applicazioni. Il vetro piega e sfoca quello che c'è dietro, i riflessi sui bordi seguono il mouse e con «Automatico» il testo diventa chiaro o scuro da solo per restare leggibile. Con «Invisibilità nelle condivisioni» (Generale) il vetro è sempre dal vivo; senza, isola e barra restano visibili nelle dirette e il vetro si aggiorna quando cambia quello che c'è dietro.";
        let hh = u.wrap_h(hint, 12.0, 400, w - 4.0);
        u.wrap(hint, 12.0, 400, x + 2.0, y, w - 4.0, MUTED);
        y + hh + 26.0
    }

    fn glass_click(&mut self, n: u32) {
        let last = GL_SW + 1 + GLASS_COLS.len() as u32;
        match n {
            n if (GL_MAT..GL_MAT + 2).contains(&n) => {
                self.pick = None;
                self.set(|c| c.glass = n == GL_MAT + 1);
            }
            GL_SW => {
                self.pick = None;
                self.set(|c| c.glass_tint_on = false);
            }
            n if n > GL_SW && n < last => {
                self.pick = None;
                let v = GLASS_COLS[(n - GL_SW - 1) as usize].1;
                self.set(|c| {
                    c.glass_tint_on = true;
                    c.glass_tint = v;
                });
            }
            n if n == last => {
                self.set(|c| c.glass_tint_on = true);
                self.open_pick(4);
            }
            n if (GL_BLUR..GL_BLUR + 3).contains(&n) => self.set(|c| c.glass_blur = (n - GL_BLUR) as u8),
            n if (GL_LENS..GL_LENS + 3).contains(&n) => self.set(|c| c.glass_lens = (n - GL_LENS) as u8),
            n if (GL_TEXT..GL_TEXT + 3).contains(&n) => self.set(|c| c.glass_text = (n - GL_TEXT) as u8),
            _ => {}
        }
    }

    fn color_row(&mut self, u: &mut Ui, id: u32, t: &str, v: u32, x: f32, y: f32, w: f32) {
        if u.hot == Some(id) {
            u.g().fill_rr(Rc::new(x + 4.0, y + 4.0, w - 8.0, 48.0), 10.0, Col(1.0, 1.0, 1.0, 0.04));
        }
        let c = theme::col(v, 1.0);
        u.g().circle(x + 32.0, y + 28.0, 12.0, c);
        u.g().stroke_rr(Rc::new(x + 20.0, y + 16.0, 24.0, 24.0), 12.0, Col(1.0, 1.0, 1.0, 0.25), 1.0);
        u.text(t, 14.0, 500, x + 56.0, y, w - 200.0, 56.0, Al::L, FG);
        u.text(&format!("#{v:06X}"), 13.0, 600, x + w - 160.0, y, 110.0, 56.0, Al::R, MUTED);
        u.icon(Ic::Chevron, 14.0, Rc::new(x + w - 40.0, y, 24.0, 56.0), MUTED);
        u.zone(Rc::new(x, y, w, 56.0), id);
    }

    fn text_field(&self, u: &mut Ui, r: Rc, id: u32, text: &str, hint: &str, focused: bool) {
        u.g().fill_rr(r, 8.0, Col(0.0, 0.0, 0.0, 0.25));
        u.g().stroke_rr(r.inset(0.5, 0.5), 7.5, if focused { u.accent.a(0.8) } else { LINE }, 1.0);
        let tx = r.x + 12.0;
        if text.is_empty() {
            u.text(hint, 13.5, 400, tx, r.y, r.w - 20.0, r.h, Al::L, MUTED.a(0.8));
        } else {
            u.text(text, 13.5, 400, tx, r.y, r.w - 20.0, r.h, Al::L, FG);
        }
        if focused {
            let tw = if text.is_empty() { 0.0 } else { u.measure(text, 13.5, 400) + 1.0 };
            u.g().fill_rr(Rc::new((tx + tw).min(r.x + r.w - 8.0), r.y + (r.h - 16.0) / 2.0, 1.5, 16.0), 0.0, FG);
        }
        u.zone(r, id);
    }

    /// Selettore: tonalità, saturazione, luminosità, codice esadecimale e colori pronti.
    fn picker(&mut self, u: &mut Ui, x: f32, y: f32, w: f32) {
        u.g().fill_rr(Rc::new(x + 16.0, y, w - 32.0, 1.0), 0.0, LINE);
        let (h, s, v) = self.hsv;
        let bx = x + 130.0;
        let bw = w - 130.0 - 30.0;
        self.bars = (bx, bw);
        let labels = ["Tonalità", "Saturazione", "Luminosità"];
        for (i, id) in [C_HUE, C_SAT, C_VAL].into_iter().enumerate() {
            let cy = y + 26.0 + i as f32 * 32.0;
            u.text(labels[i], 12.5, 500, x + 20.0, cy - 10.0, 105.0, 20.0, Al::L, MUTED);
            let n = 48;
            let seg = bw / n as f32;
            if u.g().push_clip(Rc::new(bx, cy - 7.0, bw, 14.0), 7.0, 1.0) {
                for k in 0..n {
                    let f = (k as f32 + 0.5) / n as f32;
                    let c = match i {
                        0 => hsv_to_col(f, 1.0, 1.0),
                        1 => hsv_to_col(h, f, v.max(0.15)),
                        _ => hsv_to_col(h, s, f),
                    };
                    u.g().fill_rr(Rc::new(bx + k as f32 * seg - 0.5, cy - 7.0, seg + 1.0, 14.0), 0.0, c);
                }
                u.g().pop_clip();
            }
            let f = [h, s, v][i];
            let kx = bx + bw * f;
            u.g().circle(kx, cy, 9.0, Col(1.0, 1.0, 1.0, 1.0));
            u.g().circle(kx, cy, 6.5, if i == 0 { hsv_to_col(h, 1.0, 1.0) } else { hsv_to_col(h, s, v) });
            u.zone(Rc::new(bx - 10.0, cy - 14.0, bw + 20.0, 28.0), id);
        }
        // riga: codice e colori pronti
        let ry = y + 26.0 + 3.0 * 32.0 - 6.0;
        u.text("Codice", 12.5, 500, x + 20.0, ry, 105.0, 30.0, Al::L, MUTED);
        let hx = if self.focus == Focus::Hex { self.hex.clone() } else { format!("{:06X}", theme::to_hex(hsv_to_col(h, s, v))) };
        let field = Rc::new(bx, ry, 110.0, 30.0);
        self.text_field(u, field, C_HEX, &format!("#{hx}"), "", self.focus == Focus::Hex);
        let mut cx = bx + 110.0 + 26.0;
        for (i, qc) in QUICK_COLS.iter().enumerate() {
            if cx > x + w - 30.0 {
                break;
            }
            let c = theme::col(*qc, 1.0);
            let id = C_QUICK + i as u32;
            let rad = if u.hot == Some(id) { 11.0 } else { 10.0 };
            u.g().circle(cx, ry + 15.0, rad, c);
            u.g().stroke_rr(Rc::new(cx - rad, ry + 15.0 - rad, rad * 2.0, rad * 2.0), rad, Col(1.0, 1.0, 1.0, 0.22), 1.0);
            u.zone(Rc::new(cx - 12.0, ry + 3.0, 24.0, 24.0), id);
            cx += 28.0;
        }
    }

    fn open_pick(&mut self, which: u8) {
        if self.pick == Some(which) {
            self.pick = None;
            return;
        }
        let v = match which {
            0 => self.c.c_bg,
            1 => self.c.c_fg,
            2 => self.c.c_card,
            4 => self.c.glass_tint,
            _ => self.c.accent_rgb,
        };
        self.pick = Some(which);
        self.hsv = col_to_hsv(theme::col(v, 1.0));
        self.focus = Focus::Font;
    }

    fn apply_pick(&mut self) {
        let v = theme::to_hex(hsv_to_col(self.hsv.0, self.hsv.1, self.hsv.2));
        self.set_pick_rgb(v);
    }

    fn set_pick_rgb(&mut self, v: u32) {
        match self.pick {
            Some(0) => self.set(|c| c.c_bg = v),
            Some(1) => self.set(|c| c.c_fg = v),
            Some(2) => self.set(|c| c.c_card = v),
            Some(4) => self.set(|c| {
                c.glass_tint_on = true;
                c.glass_tint = v
            }),
            Some(_) => self.set(|c| {
                c.accent = ACCENT_CUSTOM;
                c.accent_rgb = v
            }),
            None => {}
        }
    }

    fn font_list(&self) -> Vec<String> {
        let q = self.font_q.trim().to_lowercase();
        if q.is_empty() {
            FONT_HINTS.iter().filter(|f| self.fonts.iter().any(|g| g == *f)).map(|f| f.to_string()).collect()
        } else {
            self.fonts.iter().filter(|f| f.to_lowercase().contains(&q)).cloned().collect()
        }
    }

    fn draw_fonts(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        if self.fonts.is_empty() {
            self.fonts = u.g().font_families();
        }
        y = Self::section(u, "CARATTERE", x, y, w);
        let mut list = self.font_list();
        let total = list.len();
        list.truncate(8);
        let rows = 1 + list.len();
        let more = total > list.len();
        let card = Rc::new(x, y, w, 62.0 + rows as f32 * 44.0 + if more { 26.0 } else { 0.0 } + 8.0);
        u.card(card);
        let field = Rc::new(x + 16.0, y + 14.0, w - 32.0, 34.0);
        let hint = format!("Scrivi per cercare tra {} caratteri installati", self.fonts.len());
        let q = self.font_q.clone();
        self.text_field(u, field, F_FIELD, &q, &hint, self.focus == Focus::Font);
        let mut ry = y + 62.0;
        let all: Vec<(String, String)> = std::iter::once((cfg::DEFAULT_FONT.to_string(), "Predefinito (Segoe UI Variable)".to_string())).chain(list.into_iter().map(|f| (f.clone(), f))).collect();
        for (i, (fam, label)) in all.iter().enumerate() {
            let id = F_ROW + i as u32;
            let r = Rc::new(x + 8.0, ry, w - 16.0, 42.0);
            if u.hot == Some(id) {
                u.g().fill_rr(r, 8.0, Col(1.0, 1.0, 1.0, 0.06));
            }
            u.g().set_family(Some(fam));
            u.text(label, 15.0, 500, r.x + 12.0, r.y, r.w - 170.0, r.h, Al::L, FG);
            u.text("Aa 12:30", 14.0, 600, r.x + r.w - 150.0, r.y, 100.0, r.h, Al::R, MUTED);
            u.g().set_family(None);
            if *fam == self.font {
                u.icon(Ic::Check, 15.0, Rc::new(r.x + r.w - 34.0, r.y, 22.0, r.h), u.accent);
            }
            u.zone(r, id);
            ry += 44.0;
        }
        if more {
            u.text(&format!("Altri {}: scrivi di più per restringere", total - 8), 12.0, 400, x + 20.0, ry, w - 40.0, 22.0, Al::L, MUTED);
        }
        y + card.h + 26.0
    }

    fn font_at(&self, i: usize) -> Option<String> {
        if i == 0 {
            return Some(cfg::DEFAULT_FONT.to_string());
        }
        self.font_list().get(i - 1).cloned()
    }

    fn set_font(&mut self, f: &str) {
        cfg::set_font(f);
        self.font = cfg::font();
        notify();
    }

    /// Applica un tema salvato o importato.
    fn use_def(&mut self, d: &Def) {
        let d = d.clone();
        if !d.font.is_empty() {
            cfg::set_font(&d.font);
            self.font = cfg::font();
        }
        self.pick = None;
        self.set(|c| d.apply(c));
    }

    /// Salva un tema importato tra i preset (nome libero) e lo applica.
    fn import(&mut self, text: &str) {
        match Def::decode(text) {
            Some(mut d) => {
                let base = d.name.clone();
                let mut n = 2;
                while self.saved.iter().any(|s| s.name == d.name && !s.same_look(&d)) {
                    d.name = format!("{base} {n}");
                    n += 1;
                }
                theme::save_preset(&d);
                self.saved = theme::saved();
                self.use_def(&d);
                self.msg = format!("Tema «{}» importato e applicato", d.name);
            }
            None => self.msg = "Non è un codice tema valido (deve cominciare con DITEMA1)".into(),
        }
    }

    /// Nome del preset che corrisponde all'aspetto attuale, se c'è.
    fn current_name(&self) -> Option<String> {
        let cur = Def::current("");
        self.saved.iter().find(|d| d.same_look(&cur)).map(|d| d.name.clone())
    }

    fn theme_click(&mut self, id: u32, u: &mut Ui) {
        match id {
            n if (TH_TILE..TH_TILE + 3).contains(&n) => {
                let t = (n - TH_TILE) as u8;
                if t == 2 && self.c.theme != 2 {
                    // il personalizzato parte dai colori del tema attuale
                    let p = theme::of(&self.c);
                    let base = Col(p.bg.0, p.bg.1, p.bg.2, 1.0);
                    let (bgv, fgv, cardv) = (theme::to_hex(base), theme::to_hex(p.fg), theme::to_hex(over(p.card, base)));
                    self.set(|c| {
                        c.c_bg = bgv;
                        c.c_fg = fgv;
                        c.c_card = cardv;
                    });
                }
                self.pick = None;
                self.set(|c| c.theme = t);
            }
            n if (TH_PRESET..TH_PRESET + 40).contains(&n) => {
                if let Some(d) = self.saved.get((n - TH_PRESET) as usize).cloned() {
                    self.use_def(&d);
                    self.msg = format!("Tema «{}» applicato", d.name);
                }
            }
            n if (TH_PDEL..TH_PDEL + 40).contains(&n) => {
                if let Some(d) = self.saved.get((n - TH_PDEL) as usize) {
                    theme::delete_preset(&d.name);
                    self.msg = format!("Tema «{}» eliminato", d.name);
                    self.saved = theme::saved();
                }
            }
            n if (C_ROW..C_ROW + 3).contains(&n) => self.open_pick((n - C_ROW) as u8),
            C_HEX => {
                self.focus = Focus::Hex;
                self.hex.clear();
            }
            n if (C_QUICK..C_QUICK + QUICK_COLS.len() as u32).contains(&n) => {
                let v = QUICK_COLS[(n - C_QUICK) as usize];
                self.hsv = col_to_hsv(theme::col(v, 1.0));
                self.set_pick_rgb(v);
            }
            F_FIELD => self.focus = Focus::Font,
            n if (F_ROW..F_ROW + 9).contains(&n) => {
                if let Some(f) = self.font_at((n - F_ROW) as usize) {
                    self.set_font(&f);
                }
            }
            B_SAVE => {
                self.naming = true;
                self.focus = Focus::Name;
                self.name = self.current_name().unwrap_or_default();
            }
            N_FIELD => self.focus = Focus::Name,
            N_OK => self.save_named(),
            N_CANCEL => {
                self.naming = false;
                self.focus = Focus::Font;
            }
            B_COPY => {
                let name = self.current_name().unwrap_or_else(|| "Il mio tema".into());
                sys::set_clipboard_text(&Def::current(&name).encode());
                self.msg = "Codice copiato negli appunti: incollalo a chi vuoi".into();
            }
            B_PASTE => match sys::clipboard_text() {
                Some(t) => self.import(&t),
                None => self.msg = "Negli appunti non c'è testo".into(),
            },
            B_EXPORT => {
                let name = self.current_name().unwrap_or_else(|| "Il mio tema".into());
                if let Some(path) = sys::theme_file_dialog(u.hwnd, true, &name) {
                    let text = format!("{}\r\n", Def::current(&name).encode());
                    self.msg = match std::fs::write(&path, text) {
                        Ok(_) => format!("Esportato in {}", path.display()),
                        Err(_) => "Non riesco a scrivere il file".into(),
                    };
                }
            }
            B_IMPORT => {
                if let Some(path) = sys::theme_file_dialog(u.hwnd, false, "") {
                    match std::fs::read(&path) {
                        Ok(b) => self.import(&String::from_utf8_lossy(&b)),
                        Err(_) => self.msg = "Non riesco a leggere il file".into(),
                    }
                }
            }
            _ => {}
        }
    }

    fn save_named(&mut self) {
        let name: String = self.name.trim().chars().filter(|c| *c != '|').take(40).collect();
        if name.is_empty() {
            return;
        }
        theme::save_preset(&Def::current(&name));
        self.saved = theme::saved();
        self.naming = false;
        self.focus = Focus::Font;
        self.msg = format!("Tema «{name}» salvato");
    }

    fn theme_char(&mut self, ch: char, u: &mut Ui) -> bool {
        let paste = || sys::clipboard_text().unwrap_or_default().replace(['\r', '\n'], " ");
        match self.focus {
            Focus::Name => match ch {
                '\u{8}' => {
                    self.name.pop();
                }
                '\r' => self.save_named(),
                '\u{1b}' => {
                    self.naming = false;
                    self.focus = Focus::Font;
                }
                '\u{16}' => self.name += &paste(),
                c if !c.is_control() && c != '|' && self.name.chars().count() < 40 => self.name.push(c),
                _ => return false,
            },
            Focus::Hex => match ch {
                '\u{8}' => {
                    self.hex.pop();
                }
                '\r' | '\u{1b}' => self.focus = Focus::Font,
                '\u{16}' => {
                    let t: String = paste().chars().filter(|c| c.is_ascii_hexdigit()).take(6).collect();
                    self.hex = t.to_uppercase();
                }
                c if c.is_ascii_hexdigit() && self.hex.len() < 6 => self.hex.push(c.to_ascii_uppercase()),
                _ => return false,
            },
            Focus::Font => match ch {
                '\u{8}' => {
                    self.font_q.pop();
                }
                '\r' => {
                    if let Some(f) = self.font_at(1) {
                        self.set_font(&f);
                    }
                }
                '\u{1b}' => {
                    if self.font_q.is_empty() {
                        return false;
                    }
                    self.font_q.clear();
                }
                '\u{16}' => self.font_q += &paste(),
                c if !c.is_control() && self.font_q.chars().count() < 40 => self.font_q.push(c),
                _ => return false,
            },
        }
        // codice completo: applicalo subito
        if self.focus == Focus::Hex && self.hex.len() == 6 {
            if let Ok(v) = u32::from_str_radix(&self.hex, 16) {
                self.hsv = col_to_hsv(theme::col(v, 1.0));
                self.set_pick_rgb(v);
            }
        }
        u.redraw();
        true
    }
}

// ---------- pagina Voce ----------

/// Valore leggibile di un cursore della voce.
fn vlabel(i: usize, v: &crate::voice::Set) -> String {
    let st = |x: f32| {
        if x.abs() < 0.05 {
            "0".to_string()
        } else {
            let t = if x.fract().abs() < 0.01 { format!("{:+.0}", x) } else { format!("{:+.1}", x).replace('.', ",") };
            t.replace('-', "−")
        }
    };
    match i {
        0 => st(v.pitch),
        1 => st(v.formant),
        2 => format!("{:.0}%", v.radio * 100.0),
        3 => format!("{:.0}%", v.echo * 100.0),
        _ => {
            if v.gain.abs() < 0.5 {
                "0 dB".into()
            } else {
                format!("{:+.0} dB", v.gain).replace('-', "−")
            }
        }
    }
}

impl Settings {
    fn voice_toggle(&mut self, i: usize) {
        if self.vbusy.is_some() {
            return;
        }
        let Some(m) = self.vmics.get(i) else { return };
        let arg = format!("{} {}", if m.installed { "--voice-remove" } else { "--voice-install" }, m.id);
        let (tx, rx) = std::sync::mpsc::channel();
        self.vbusy = Some((m.id.clone(), rx));
        self.vmsg = "Un attimo… l'audio si ferma per un paio di secondi".into();
        std::thread::spawn(move || {
            let _ = tx.send(sys::run_elevated(&arg));
        });
    }

    fn voice_apply(&mut self, v: crate::voice::Set) {
        self.vset = v;
        crate::voice::set(&v);
        notify();
    }

    fn sound_click(&mut self, id: u32, u: &mut Ui) {
        use crate::soundboard as sb;
        match id {
            n if (SB_PLAY..SB_PLAY + 24).contains(&n) => sb::remote_play((n - SB_PLAY) as usize),
            n if (SB_KEY..SB_KEY + 24).contains(&n) => {
                let i = (n - SB_KEY) as usize;
                self.sbind = if self.sbind == Some(i) { None } else { Some(i) };
            }
            n if (SB_DEL..SB_DEL + 24).contains(&n) => {
                let i = (n - SB_DEL) as usize;
                if i < self.sounds.len() {
                    self.sounds.remove(i);
                    self.sbind = None;
                    sb::save(&self.sounds);
                    notify();
                }
            }
            SB_ADD => {
                if self.sounds.len() >= sb::MAX_SOUNDS {
                    self.smsg = "Hai già il numero massimo di suoni".into();
                } else if let Some(p) = sys::sound_file_dialog(u.hwnd) {
                    let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Suono".into());
                    let name: String = name.chars().take(24).collect();
                    self.sounds.push(sb::Sound { name, path: p.to_string_lossy().into_owned(), mods: 0, vk: 0 });
                    self.smsg.clear();
                    sb::save(&self.sounds);
                    notify();
                }
            }
            SB_STOP => sb::remote_stop(),
            n if (SB_VOL..SB_VOL + 4).contains(&n) => {
                sb::set_volume([25, 50, 75, 100][(n - SB_VOL) as usize]);
            }
            SB_HEAR => sb::set_hear(!sb::hear()),
            _ => {}
        }
        u.redraw();
    }

    /// Scelta del tasto di un suono: la prossima combinazione premuta.
    fn sound_key(&mut self, vk: u32) -> bool {
        let Some(i) = self.sbind else { return false };
        // da soli i tasti di controllo non bastano: si aspetta il resto
        if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0x14 | 0x90 | 0x91) {
            return true;
        }
        let down = |k: i32| unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(k) } < 0;
        let mut mods = 0u32;
        if down(0x11) {
            mods |= 0x2;
        }
        if down(0x12) {
            mods |= 0x1;
        }
        if down(0x10) {
            mods |= 0x4;
        }
        if down(0x5B) || down(0x5C) {
            mods |= 0x8;
        }
        match vk {
            0x1B => {}
            0x08 | 0x2E => {
                if let Some(s) = self.sounds.get_mut(i) {
                    s.vk = 0;
                    s.mods = 0;
                }
            }
            _ => {
                // lo stesso tasto su un altro suono si toglie di là
                for (k, s) in self.sounds.iter_mut().enumerate() {
                    if k != i && s.vk == vk && s.mods == mods {
                        s.vk = 0;
                        s.mods = 0;
                    }
                }
                if let Some(s) = self.sounds.get_mut(i) {
                    s.vk = vk;
                    s.mods = mods;
                }
            }
        }
        self.sbind = None;
        crate::soundboard::save(&self.sounds);
        notify();
        true
    }

    fn draw_sounds(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        use crate::soundboard as sb;
        let a = u.accent;
        let info = "I suoni entrano nel microfono che ha il cambia voce attivo (scheda Cambia voce), anche con le regolazioni spente: li sente chi ti ascolta su Discord e nei giochi.";
        let ih = u.wrap_h(info, 12.5, 400, w - 4.0);
        u.wrap(info, 12.5, 400, x + 2.0, y, w - 4.0, MUTED);
        y += ih + 14.0;
        // elenco
        let rh = 56.0;
        let n = self.sounds.len();
        let msg_h = if self.smsg.is_empty() { 0.0 } else { 36.0 };
        let card = Rc::new(x, y, w, (n.max(1) as f32) * rh + 60.0 + msg_h);
        u.card(card);
        if n == 0 {
            u.text("Nessun suono: aggiungine uno", 14.0, 500, x + 18.0, y, w - 36.0, rh, Al::L, MUTED);
        }
        let right = x + w - 18.0;
        let sounds = self.sounds.clone();
        for (i, s) in sounds.iter().enumerate() {
            let ry = y + i as f32 * rh;
            if i > 0 {
                u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
            }
            u.button(SB_PLAY + i as u32, Rc::new(x + 14.0, ry + 11.0, 64.0, 34.0), "Prova", false, true);
            // nome
            let del = Rc::new(right - 30.0, ry + 13.0, 30.0, 30.0);
            let kw = 150.0;
            let kr = Rc::new(del.x - 10.0 - kw, ry + 11.0, kw, 34.0);
            u.text(&s.name, 14.0, 500, x + 92.0, ry, kr.x - x - 100.0, rh, Al::L, FG);
            // tasto
            let binding = self.sbind == Some(i);
            let lbl = if binding { "Premi i tasti…".to_string() } else if s.vk == 0 { "Scegli tasto".to_string() } else { sb::key_name(s.mods, s.vk) };
            u.button(SB_KEY + i as u32, kr, &lbl, binding, true);
            let dh = u.hover(SB_DEL + i as u32);
            if dh > 0.01 {
                u.g().fill_rr(del, 15.0, Col(1.0, 1.0, 1.0, 0.08 * dh));
            }
            u.icon(Ic::Close, 11.0, del, MUTED);
            u.zone(del, SB_DEL + i as u32);
        }
        let by = y + (n.max(1) as f32) * rh;
        u.g().fill_rr(Rc::new(x + 16.0, by, w - 32.0, 1.0), 0.0, LINE);
        let bw = (w - 36.0 - 10.0) / 2.0;
        u.button(SB_ADD, Rc::new(x + 18.0, by + 12.0, bw, 36.0), "Aggiungi suono…", true, n < sb::MAX_SOUNDS);
        u.button(SB_STOP, Rc::new(x + 18.0 + bw + 10.0, by + 12.0, bw, 36.0), "Ferma i suoni", false, n > 0);
        if !self.smsg.is_empty() {
            let m = self.smsg.clone();
            u.text(&m, 12.5, 500, x + 18.0, by + 60.0, w - 36.0, 30.0, Al::L, a);
        }
        y += card.h + 12.0;
        if self.sbind.is_some() {
            u.text("Premi la combinazione (es. Ctrl+Alt+1). Esc annulla, Canc toglie il tasto.", 12.0, 400, x, y, w, 18.0, Al::C, a);
        } else {
            u.text("I tasti funzionano ovunque, anche nei giochi.", 12.0, 400, x, y, w, 18.0, Al::C, MUTED);
        }
        y += 18.0 + 20.0;
        // volume e ascolto
        let vol = sb::volume();
        let sel = match vol {
            0..=37 => 0,
            38..=62 => 1,
            63..=87 => 2,
            _ => 3,
        };
        let card = Rc::new(x, y, w, 64.0 * 2.0);
        u.card(card);
        u.text("Volume dei suoni", 14.0, 500, x + 18.0, y, 200.0, 64.0, Al::L, FG);
        let sw = 4.0 * 80.0;
        u.segmented(SB_VOL, Rc::new(right - sw, y + 16.0, sw, 32.0), &["25%", "50%", "75%", "100%"], sel);
        u.g().fill_rr(Rc::new(x + 16.0, y + 64.0, w - 32.0, 1.0), 0.0, LINE);
        u.text("Ascolto in cuffia", 14.0, 500, x + 18.0, y + 64.0 + 12.0, w - 120.0, 20.0, Al::L, FG);
        u.text("I suoni suonano anche nelle tue cuffie", 12.5, 400, x + 18.0, y + 64.0 + 33.0, w - 120.0, 18.0, Al::L, MUTED);
        u.toggle(SB_HEAR, right, y + 64.0 + 32.0, sb::hear());
        y + card.h + 26.0
    }

    // ---------- clip ----------

    fn clip_click(&mut self, id: u32, u: &mut Ui) {
        use crate::clip as cl;
        let mut o = cl::opts();
        match id {
            CL_ON => o.on = !o.on,
            CL_KEY => {
                self.cbind = !self.cbind;
                u.redraw();
                return;
            }
            CL_DIR => {
                cl::open_folder();
                return;
            }
            CL_SYS => o.sys = !o.sys,
            CL_MIC => o.mic = !o.mic,
            n if (CL_SECS..CL_SECS + 5).contains(&n) => o.secs = cl::SECS[(n - CL_SECS) as usize],
            n if (CL_RES..CL_RES + 3).contains(&n) => o.res = (n - CL_RES) as u8,
            n if (CL_FPS..CL_FPS + 2).contains(&n) => o.fps = [30, 60][(n - CL_FPS) as usize],
            n if (CL_Q..CL_Q + 4).contains(&n) => o.q = (n - CL_Q) as u8,
            n if (CL_AQ..CL_AQ + 4).contains(&n) => o.aq = (n - CL_AQ) as u8,
            _ => return,
        }
        cl::save_opts(&o);
        notify();
        u.redraw();
    }

    /// Scelta del tasto per salvare: la prossima combinazione premuta.
    fn clip_key(&mut self, vk: u32) -> bool {
        if !self.cbind {
            return false;
        }
        if matches!(vk, 0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0xA0..=0xA5 | 0x14 | 0x90 | 0x91) {
            return true;
        }
        let down = |k: i32| unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(k) } < 0;
        let mut mods = 0u32;
        if down(0x11) {
            mods |= 0x2;
        }
        if down(0x12) {
            mods |= 0x1;
        }
        if down(0x10) {
            mods |= 0x4;
        }
        if down(0x5B) || down(0x5C) {
            mods |= 0x8;
        }
        let mut o = crate::clip::opts();
        match vk {
            0x1B => {}
            0x08 | 0x2E => {
                o.vk = 0;
                o.mods = 0;
            }
            _ => {
                o.vk = vk;
                o.mods = mods;
            }
        }
        self.cbind = false;
        crate::clip::save_opts(&o);
        notify();
        true
    }

    /// Riga di una scheda: nome a sinistra, scelte a destra.
    #[allow(clippy::too_many_arguments)]
    fn seg_row(u: &mut Ui, id: u32, x: f32, y: f32, w: f32, rh: f32, label: &str, opts: &[&str], sel: usize) {
        mark(label, Rc::new(x, y, w, rh));
        let sw = (opts.len() as f32 * opt_w(u, opts, 76.0)).min(w - 36.0 - 170.0);
        u.text(label, 14.0, 500, x + 18.0, y, w - sw - 40.0, rh, Al::L, FG);
        u.segmented(id, Rc::new(x + w - 18.0 - sw, y + (rh - 32.0) / 2.0, sw, 32.0), opts, sel);
    }

    fn draw_clips(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        use crate::clip as cl;
        let o = cl::opts();
        let a = u.accent;
        let info = "Le clip tengono sempre pronti gli ultimi secondi dello schermo, con l'audio: premi il tasto e li trovi in un video nella cartella Video\\ClaylandUI. La compressione la fa la scheda video, quindi il PC quasi non se ne accorge.";
        let ih = u.wrap_h(info, 12.5, 400, w - 4.0);
        u.wrap(info, 12.5, 400, x + 2.0, y, w - 4.0, MUTED);
        y += ih + 14.0;
        let rh = 64.0;
        let right = x + w - 18.0;
        let line = |u: &mut Ui, yy: f32| u.g().fill_rr(Rc::new(x + 16.0, yy, w - 32.0, 1.0), 0.0, LINE);
        // accese, tasto, durata
        let card = Rc::new(x, y, w, rh * 3.0);
        u.card(card);
        u.text("Clip attive", 14.0, 500, x + 18.0, y + 12.0, w - 120.0, 20.0, Al::L, FG);
        u.text("Registrano in sottofondo, pronte da salvare", 12.5, 400, x + 18.0, y + 33.0, w - 120.0, 18.0, Al::L, MUTED);
        u.toggle(CL_ON, right, y + rh / 2.0, o.on);
        line(u, y + rh);
        let lbl = if self.cbind {
            "Premi i tasti…".to_string()
        } else if o.vk == 0 {
            "Scegli tasto".to_string()
        } else {
            crate::soundboard::key_name(o.mods, o.vk)
        };
        u.text("Tasto di salvataggio", 14.0, 500, x + 18.0, y + rh, 220.0, rh, Al::L, FG);
        u.button(CL_KEY, Rc::new(right - 170.0, y + rh + 15.0, 170.0, 34.0), &lbl, self.cbind, true);
        line(u, y + rh * 2.0);
        let secs = cl::SECS.iter().position(|&s| s == o.secs).unwrap_or(1);
        Self::seg_row(u, CL_SECS, x, y + rh * 2.0, w, rh, "Durata", &["15 s", "30 s", "1 min", "2 min", "5 min"], secs);
        y += card.h + 12.0;
        if self.cbind {
            u.text("Premi la combinazione (es. Alt+F10). Esc annulla, Canc toglie il tasto.", 12.0, 400, x, y, w, 18.0, Al::C, a);
        } else {
            u.text("Il tasto funziona ovunque, anche nei giochi a schermo intero.", 12.0, 400, x, y, w, 18.0, Al::C, MUTED);
        }
        y += 18.0 + 22.0;
        // video
        y = Self::section(u, "VIDEO", x, y, w);
        let card = Rc::new(x, y, w, rh * 3.0);
        u.card(card);
        Self::seg_row(u, CL_RES, x, y, w, rh, "Risoluzione", &["Schermo", "1080p", "720p"], o.res as usize);
        line(u, y + rh);
        Self::seg_row(u, CL_FPS, x, y + rh, w, rh, "Fotogrammi", &["30 fps", "60 fps"], (o.fps == 60) as usize);
        line(u, y + rh * 2.0);
        Self::seg_row(u, CL_Q, x, y + rh * 2.0, w, rh, "Qualità video", &["Bassa", "Media", "Alta", "Massima"], o.q as usize);
        y += card.h + 22.0;
        // audio
        y = Self::section(u, "AUDIO", x, y, w);
        let card = Rc::new(x, y, w, rh * 3.0);
        u.card(card);
        u.text("Audio del PC", 14.0, 500, x + 18.0, y + 12.0, w - 120.0, 20.0, Al::L, FG);
        u.text("Giochi, musica, chiamate: quello che senti", 12.5, 400, x + 18.0, y + 33.0, w - 120.0, 18.0, Al::L, MUTED);
        u.toggle(CL_SYS, right, y + rh / 2.0, o.sys);
        line(u, y + rh);
        u.text("Microfono", 14.0, 500, x + 18.0, y + rh + 12.0, w - 120.0, 20.0, Al::L, FG);
        u.text("La tua voce, con il cambia voce e la soundboard", 12.5, 400, x + 18.0, y + rh + 33.0, w - 120.0, 18.0, Al::L, MUTED);
        u.toggle(CL_MIC, right, y + rh + rh / 2.0, o.mic);
        line(u, y + rh * 2.0);
        Self::seg_row(u, CL_AQ, x, y + rh * 2.0, w, rh, "Qualità audio", &["96 kbps", "128 kbps", "160 kbps", "192 kbps"], o.aq as usize);
        y += card.h + 16.0;
        // peso e cartella
        let mb = cl::clip_mb(&o).max(1.0);
        u.text(&format!("Una clip pesa circa {} MB", mb.round() as u32), 12.5, 400, x + 2.0, y, w - 200.0, 36.0, Al::L, MUTED);
        u.button(CL_DIR, Rc::new(x + w - 170.0, y, 170.0, 36.0), "Apri cartella", false, true);
        y + 36.0 + 26.0
    }

    fn voice_click(&mut self, id: u32) {
        let builtin = crate::voice::PRESETS.len() as u32;
        match id {
            V_DISCORD => sys::open_uri("discord://-/settings/voice"),
            V_LISTEN => {
                if crate::listen::active() {
                    crate::listen::stop();
                    self.vlisten = false;
                } else {
                    let mic = self.vmics.iter().find(|m| m.installed).map(|m| m.id.clone());
                    crate::listen::start(mic);
                    self.vlisten = true;
                }
            }
            V_ON => {
                let v = crate::voice::Set { on: !self.vset.on, ..self.vset };
                self.voice_apply(v);
            }
            V_ROBOT => {
                let v = crate::voice::Set { robot: !self.vset.robot, on: true, ..self.vset };
                self.voice_apply(v);
            }
            V_RESET => self.voice_apply(crate::voice::Set { on: self.vset.on, ..Default::default() }),
            V_SAVE | V_NAME => {
                self.vnaming = true;
            }
            V_NCANCEL => self.vnaming = false,
            V_NOK => {
                let name = self.vname.trim().to_string();
                if !name.is_empty() {
                    crate::voice::save_preset(&name, &self.vset);
                    self.vsaved = crate::voice::saved();
                    self.vname.clear();
                    self.vnaming = false;
                }
            }
            n if (V_PRESET..V_PRESET + builtin).contains(&n) => {
                let p = crate::voice::PRESETS[(n - V_PRESET) as usize].1;
                self.voice_apply(p);
            }
            n if (V_PRESET + builtin..V_PRESET + 40).contains(&n) => {
                if let Some((_, p)) = self.vsaved.get((n - V_PRESET - builtin) as usize) {
                    let p = crate::voice::Set { on: true, ..*p };
                    self.voice_apply(p);
                }
            }
            n if (V_PDEL..V_PDEL + 40).contains(&n) => {
                if let Some((name, _)) = self.vsaved.get((n - V_PDEL) as usize) {
                    crate::voice::delete_preset(name);
                    self.vsaved = crate::voice::saved();
                }
            }
            _ => {}
        }
    }

    fn draw_voice(&mut self, u: &mut Ui, x: f32, mut y: f32, w: f32) -> f32 {
        let a = u.accent;
        if !crate::voice::available() {
            u.card(Rc::new(x, y, w, 64.0));
            u.text("Questa versione non include il cambia voce", 14.0, 500, x + 18.0, y, w - 36.0, 64.0, Al::L, FG);
            return y + 90.0;
        }
        let v = self.vset;
        let mic = self.vmics.iter().find(|m| m.installed).map(|m| if m.device.is_empty() { m.name.clone() } else { m.device.clone() });

        // --- interruttore generale
        u.card(Rc::new(x, y, w, 64.0));
        u.text(if v.on && mic.is_some() { "Attivo" } else { "Spento" }, 14.0, 500, x + 18.0, y + 12.0, w - 120.0, 20.0, Al::L, FG);
        let (sub, sc) = match (&mic, v.on) {
            (None, _) => ("Prima attivalo su un microfono, qui sotto".to_string(), MUTED),
            (Some(_), false) => ("Spento: senti la tua voce normale".to_string(), MUTED),
            (Some(m), true) if self.vuse => (format!("In uso adesso su {m}"), a),
            (Some(m), true) => (format!("Pronto su {m}"), MUTED),
        };
        u.text(&sub, 12.5, 400, x + 18.0, y + 33.0, w - 120.0, 18.0, Al::L, sc);
        u.toggle(V_ON, x + w - 18.0, y + 32.0, v.on);
        y += 64.0 + 12.0;

        // --- ascoltati: la voce cambiata nelle cuffie, per provarla
        u.card(Rc::new(x, y, w, 64.0));
        u.text("Ascolto di prova", 14.0, 500, x + 18.0, y + 12.0, w - 120.0, 20.0, Al::L, FG);
        let (sub, sc) = if self.vlisten && !(v.on && mic.is_some()) {
            ("Ora senti la voce normale: accendi il cambia voce qui sopra", a)
        } else if self.vlisten {
            ("Senti nelle cuffie la voce come la sentono gli altri", a)
        } else {
            ("Prova la voce nelle cuffie. Usa le cuffie: con le casse fischia", MUTED)
        };
        u.text(sub, 12.5, 400, x + 18.0, y + 33.0, w - 120.0, 18.0, Al::L, sc);
        u.toggle(V_LISTEN, x + w - 18.0, y + 32.0, self.vlisten);
        y += 64.0 + 26.0;

        // --- voci
        y = Self::section(u, "VOCI", x, y, w);
        let mut tiles: Vec<(u32, String, bool, Option<u32>)> = crate::voice::PRESETS.iter().enumerate().map(|(i, (n, p))| (V_PRESET + i as u32, n.to_string(), p.same(&v), None)).collect();
        for (i, (n, p)) in self.vsaved.iter().enumerate() {
            tiles.push((V_PRESET + crate::voice::PRESETS.len() as u32 + i as u32, n.clone(), p.same(&v), Some(V_PDEL + i as u32)));
        }
        // griglia a 4 colonne uguali, l'ultima riga centrata
        const COLS: usize = 4;
        let th = 36.0;
        let gap = 10.0;
        let tw = (w - gap * (COLS as f32 - 1.0)) / COLS as f32;
        let n = tiles.len();
        for (k, (id, name, sel, del)) in tiles.iter().enumerate() {
            let (row, col) = (k / COLS, k % COLS);
            let in_row = (n - row * COLS).min(COLS) as f32;
            let cx = x + (w - in_row * tw - (in_row - 1.0) * gap) / 2.0 + col as f32 * (tw + gap);
            let r = Rc::new(cx, y + row as f32 * (th + gap), tw, th);
            let hv = u.hover(*id);
            if *sel {
                u.g().fill_rr(r, th / 2.0, a);
                u.text(name, 13.5, 600, r.x, r.y, r.w - if del.is_some() { 20.0 } else { 0.0 }, th, Al::C, on_accent(a));
            } else {
                u.g().fill_rr(r, th / 2.0, Col(1.0, 1.0, 1.0, 0.06 + 0.05 * hv));
                u.text(name, 13.5, 600, r.x, r.y, r.w - if del.is_some() { 20.0 } else { 0.0 }, th, Al::C, FG);
            }
            u.zone(r, *id);
            if let Some(d) = del {
                let xr = Rc::new(r.x + r.w - 32.0, r.y + 4.0, 28.0, 28.0);
                let dh = u.hover(*d);
                if dh > 0.01 {
                    u.g().fill_rr(xr, 14.0, Col(0.0, 0.0, 0.0, 0.2 * dh));
                }
                u.icon(Ic::Close, 10.0, xr, if *sel { on_accent(a) } else { MUTED });
                u.zone(xr, *d);
            }
        }
        y += n.div_ceil(COLS) as f32 * (th + gap) - gap + 26.0;

        // --- regolazioni
        y = Self::section(u, "REGOLAZIONI", x, y, w);
        let rows: [(&str, &str, f32); 5] = [
            ("Tono", "Più grave o più acuta", (v.pitch + 12.0) / 24.0),
            ("Timbro", "Gola più grande o più piccola", (v.formant + 12.0) / 24.0),
            ("Radio", "Suono da walkie-talkie", v.radio),
            ("Eco", "Come in una stanza vuota", v.echo),
            ("Volume", "", (v.gain + 12.0) / 24.0),
        ];
        let rh = 58.0;
        let card = Rc::new(x, y, w, rh * 6.0 + 62.0);
        u.card(card);
        for (i, (t, d, f)) in rows.iter().enumerate() {
            let ry = y + i as f32 * rh;
            if i > 0 {
                u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
            }
            if d.is_empty() {
                u.text(t, 14.0, 500, x + 18.0, ry, 200.0, rh, Al::L, FG);
            } else {
                u.text(t, 14.0, 500, x + 18.0, ry + 10.0, 200.0, 20.0, Al::L, FG);
                u.text(d, 12.0, 400, x + 18.0, ry + 30.0, 230.0, 17.0, Al::L, MUTED);
            }
            let bw = (w - 18.0 - 70.0 - 250.0).max(160.0);
            let bar = Rc::new(x + w - 18.0 - 70.0 - bw, ry + rh / 2.0 - 3.0, bw, 6.0);
            self.vbars[i] = (bar.x, bar.w);
            u.g().fill_rr(bar, 3.0, Col(1.0, 1.0, 1.0, 0.12));
            let center = i < 2 || i == 4;
            if center {
                // parte dal centro: a sinistra meno, a destra più
                let (l, r) = if *f < 0.5 { (*f, 0.5) } else { (0.5, *f) };
                u.g().fill_rr(Rc::new(bar.x + bar.w * l, bar.y, bar.w * (r - l), bar.h), 3.0, a);
                u.g().fill_rr(Rc::new(bar.x + bar.w / 2.0 - 1.0, bar.y - 4.0, 2.0, bar.h + 8.0), 1.0, Col(1.0, 1.0, 1.0, 0.25));
            } else {
                u.g().fill_rr(Rc::new(bar.x, bar.y, bar.w * f, bar.h), 3.0, a);
            }
            u.g().circle(bar.x + bar.w * f, bar.y + 3.0, 8.0, Col(1.0, 1.0, 1.0, 1.0));
            u.zone(Rc::new(bar.x - 10.0, ry + 8.0, bar.w + 20.0, rh - 16.0), V_SL + i as u32);
            u.text(&vlabel(i, &v), 13.0, 600, x + w - 18.0 - 60.0, ry, 60.0, rh, Al::R, FG);
        }
        let ry = y + 5.0 * rh;
        u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
        u.text("Robot", 14.0, 500, x + 18.0, ry + 10.0, 200.0, 20.0, Al::L, FG);
        u.text("Voce metallica su una nota sola", 12.0, 400, x + 18.0, ry + 30.0, 260.0, 17.0, Al::L, MUTED);
        u.toggle(V_ROBOT, x + w - 18.0, ry + rh / 2.0, v.robot);
        // azioni
        let by = y + 6.0 * rh + 12.0;
        u.g().fill_rr(Rc::new(x + 16.0, by - 12.0, w - 32.0, 1.0), 0.0, LINE);
        if self.vnaming {
            let fw = (w - 36.0 - 200.0).max(160.0);
            self.text_field(u, Rc::new(x + 18.0, by, fw, 36.0), V_NAME, &self.vname.clone(), "Nome della voce", true);
            u.button(V_NOK, Rc::new(x + 18.0 + fw + 10.0, by, 90.0, 36.0), "Salva", true, !self.vname.trim().is_empty());
            u.button(V_NCANCEL, Rc::new(x + 18.0 + fw + 108.0, by, 90.0, 36.0), "Annulla", false, true);
        } else {
            // due pulsanti uguali che riempiono la riga
            let bw = (w - 36.0 - 10.0) / 2.0;
            u.button(V_SAVE, Rc::new(x + 18.0, by, bw, 36.0), "Salva come nuova voce", false, true);
            u.button(V_RESET, Rc::new(x + 18.0 + bw + 10.0, by, bw, 36.0), "Azzera", false, !v.same(&Default::default()));
        }
        y += card.h + 26.0;

        // --- microfoni
        y = Self::section(u, "MICROFONO", x, y, w);
        let n = self.vmics.len().max(1);
        let msg_h = if self.vmsg.is_empty() { 0.0 } else { 40.0 };
        let card = Rc::new(x, y, w, n as f32 * 64.0 + msg_h);
        u.card(card);
        if self.vmics.is_empty() {
            u.text("Nessun microfono collegato", 14.0, 500, x + 18.0, y, w - 36.0, 64.0, Al::L, MUTED);
        }
        let right = x + w - 18.0;
        let mics = self.vmics.clone();
        for (i, m) in mics.iter().enumerate() {
            let ry = y + i as f32 * 64.0;
            if i > 0 {
                u.g().fill_rr(Rc::new(x + 16.0, ry, w - 32.0, 1.0), 0.0, LINE);
            }
            u.icon(Ic::Mic, 18.0, Rc::new(x + 16.0, ry, 22.0, 64.0), if m.installed { a } else { FG });
            let title = if m.device.is_empty() { m.name.clone() } else { m.device.clone() };
            let mut sub = Vec::new();
            if m.default {
                sub.push("Predefinito");
            }
            sub.push(if m.installed { "Cambio voce attivo" } else { "Voce normale" });
            let busy = self.vbusy.as_ref().is_some_and(|b| b.0 == m.id);
            let lbl = if busy { "Un attimo…" } else if m.installed { "Togli" } else { "Attiva" };
            let bw = u.measure(lbl, 14.0, 500) + 40.0;
            u.text(&title, 14.0, 500, x + 50.0, ry + 12.0, w - bw - 90.0, 20.0, Al::L, FG);
            u.text(&sub.join(" · "), 12.5, 400, x + 50.0, ry + 33.0, w - bw - 90.0, 18.0, Al::L, if m.installed { a } else { MUTED });
            u.button(V_MIC + i as u32, Rc::new(right - bw, ry + 15.0, bw, 34.0), lbl, !m.installed, self.vbusy.is_none());
        }
        if !self.vmsg.is_empty() {
            let m = self.vmsg.clone();
            u.g().fill_rr(Rc::new(x + 16.0, y + n as f32 * 64.0, w - 32.0, 1.0), 0.0, LINE);
            u.text(&m, 12.5, 500, x + 18.0, y + n as f32 * 64.0, w - 36.0, 40.0, Al::L, a);
        }
        y += card.h + 12.0;
        let note = "Vale per tutte le app: Discord, giochi, Teams. \"Togli\" rimette il microfono com'era.";
        u.text(note, 12.0, 400, x, y, w, 18.0, Al::C, MUTED);
        y += 18.0 + 26.0;

        // --- Discord: un'opzione sua salta gli effetti del microfono e va spenta a mano
        y = Self::section(u, "DISCORD", x, y, w);
        let t1 = "Su Discord apri Voce e video › Avanzate e spegni \"Bypass System Audio Input Processing\" (in italiano \"Ignora l'elaborazione audio di sistema\"), poi chiudi e riapri Discord.";
        let t2 = "Discord conserva questa opzione in un suo archivio che l'app non può cambiare senza rischiare di rovinarlo: il pulsante ti porta direttamente alla pagina giusta.";
        let tw = w - 36.0;
        let h1 = u.wrap_h(t1, 13.0, 500, tw);
        let h2 = u.wrap_h(t2, 12.0, 400, tw);
        let ch = 16.0 + h1 + 8.0 + h2 + 14.0 + 36.0 + 16.0;
        u.card(Rc::new(x, y, w, ch));
        u.wrap(t1, 13.0, 500, x + 18.0, y + 16.0, tw, FG);
        u.wrap(t2, 12.0, 400, x + 18.0, y + 16.0 + h1 + 8.0, tw, MUTED);
        let bw = u.measure("Apri le impostazioni voce di Discord", 14.0, 500) + 40.0;
        u.button(V_DISCORD, Rc::new(x + 18.0, y + ch - 16.0 - 36.0, bw, 36.0), "Apri le impostazioni voce di Discord", true, true);
        y + ch + 26.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(title: &str, words: &str) -> Hit {
        Hit { page: 1, tab: 0, group: String::new(), title: title.into(), words: plain(&format!("{title} {words}")) }
    }

    #[test]
    fn ricerca_senza_accenti_e_prima_il_nome() {
        let all = [hit("Sfondo", "opacità vetro"), hit("Opacità", ""), hit("Colore del vetro", "opacità")];
        let r = matches(&all, "OPACITA");
        assert_eq!(r[0].title, "Opacità");
        assert_eq!(r.len(), 3);
        assert_eq!(matches(&all, "vetro col").len(), 1);
        assert!(matches(&all, "  ").is_empty());
    }

    #[test]
    fn ogni_voce_della_ricerca_ha_una_pagina() {
        for (p, tab, _, t, _) in EXTRA {
            assert!(ORDER.contains(&p), "{t}");
            assert!(tab == 0 || p == 5, "{t}");
        }
        assert_eq!(PAGES.len(), ORDER.len());
    }
}
