//! Temi dell'isola (scuro, chiaro, personalizzato): colori calcolati dalle impostazioni e
//! tenuti in una piccola cache per thread, così leggerli a ogni disegno non costa nulla.
//! Qui anche il "codice tema" per salvare, esportare e importare i preset.
use std::cell::Cell;

use crate::cfg::{self, Cfg, ACCENTS, ACCENT_CUSTOM};
use crate::gfx::Col;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pal {
    /// sfondo dell'isola (con l'opacità scelta)
    pub bg: Col,
    pub fg: Col,
    pub muted: Col,
    /// riquadri dentro il pannello
    pub card: Col,
    /// colore per veli e bordi (bianco sui temi scuri, nero su quelli chiari)
    pub ink: Col,
    /// sfondo di barra e anteprime (senza opacità)
    pub panel: Col,
    pub light: bool,
}

pub const NAMES: [&str; 3] = ["Scuro", "Chiaro", "Personalizzato"];

pub fn col(v: u32, a: f32) -> Col {
    let (r, g, b) = cfg::rgb3(v);
    Col(r, g, b, a)
}

pub fn to_hex(c: Col) -> u32 {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (q(c.0) << 16) | (q(c.1) << 8) | q(c.2)
}

fn lum(c: Col) -> f32 {
    0.299 * c.0 + 0.587 * c.1 + 0.114 * c.2
}

/// Colori di un tema.
pub fn of(c: &Cfg) -> Pal {
    let op = c.opacity.clamp(40, 100) as f32 / 100.0;
    match c.theme {
        1 => {
            let fg = Col(0.078, 0.078, 0.09, 1.0);
            Pal { bg: Col(0.957, 0.957, 0.965, op), fg, muted: fg.a(0.55), card: Col(0.0, 0.0, 0.0, 0.055), ink: Col(0.0, 0.0, 0.0, 1.0), panel: Col(0.95, 0.95, 0.96, 1.0), light: true }
        }
        2 => {
            let bg = col(c.c_bg, op);
            let fg = col(c.c_fg, 1.0);
            let light = lum(bg) > 0.55;
            let ink = if light { Col(0.0, 0.0, 0.0, 1.0) } else { Col(1.0, 1.0, 1.0, 1.0) };
            Pal { bg, fg, muted: fg.a(0.58), card: col(c.c_card, 0.92), ink, panel: col(c.c_bg, 1.0), light }
        }
        _ => {
            let fg = Col(0.961, 0.961, 0.969, 1.0);
            Pal { bg: Col(0.0, 0.0, 0.0, op), fg, muted: fg.a(0.55), card: Col(1.0, 1.0, 1.0, 0.08), ink: Col(1.0, 1.0, 1.0, 1.0), panel: Col(0.094, 0.094, 0.106, 1.0), light: false }
        }
    }
}

thread_local! {
    static CACHE: Cell<(u32, u64, Option<Pal>)> = const { Cell::new((0, 0, None)) };
}

thread_local! {
    /// sopra il vetro: Some(testo scuro?) mentre si disegna una finestra di vetro
    static GLASS: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Prima di disegnare sopra il vetro (Some: testo scuro o chiaro); None per tornare al tema.
pub fn set_glass(dark_text: Option<bool>) {
    GLASS.with(|g| g.set(dark_text));
}

/// Colori sopra il vetro: niente sfondo (lo fa il vetro), testo e veli scelti per la leggibilità.
pub fn glass_pal(dark_text: bool) -> Pal {
    if dark_text {
        let fg = Col(0.06, 0.06, 0.07, 1.0);
        Pal { bg: Col(1.0, 1.0, 1.0, 0.0), fg, muted: fg.a(0.62), card: Col(0.0, 0.0, 0.0, 0.07), ink: Col(0.0, 0.0, 0.0, 1.0), panel: Col(0.95, 0.95, 0.96, 1.0), light: true }
    } else {
        let fg = Col(0.98, 0.98, 0.99, 1.0);
        Pal { bg: Col(0.0, 0.0, 0.0, 0.0), fg, muted: fg.a(0.66), card: Col(1.0, 1.0, 1.0, 0.11), ink: Col(1.0, 1.0, 1.0, 1.0), panel: Col(0.094, 0.094, 0.106, 1.0), light: false }
    }
}

/// Colori del tema in uso.
pub fn pal() -> Pal {
    if let Some(dt) = GLASS.with(|g| g.get()) {
        return glass_pal(dt);
    }
    let g = cfg::generation();
    let sid = cfg::scope_id();
    CACHE.with(|c| {
        if let (cg, cs, Some(p)) = c.get() {
            if cg == g && cs == sid {
                return p;
            }
        }
        let p = of(&cfg::get());
        c.set((g, sid, Some(p)));
        p
    })
}

pub fn bg() -> Col {
    pal().bg
}
pub fn fg() -> Col {
    pal().fg
}
pub fn muted() -> Col {
    pal().muted
}
pub fn card() -> Col {
    pal().card
}
pub fn ink() -> Col {
    pal().ink
}
pub fn panel() -> Col {
    pal().panel
}

/// Un tema salvato o condiviso.
#[derive(Clone, PartialEq, Debug)]
pub struct Def {
    pub name: String,
    pub theme: u8,
    pub c_bg: u32,
    pub c_fg: u32,
    pub c_card: u32,
    pub opacity: u8,
    pub accent: u8,
    pub accent_rgb: u32,
    pub font: String,
}

const MAGIC: &str = "DITEMA1";

impl Def {
    pub fn current(name: &str) -> Def {
        let c = cfg::get();
        Def {
            name: name.to_string(),
            theme: c.theme,
            c_bg: c.c_bg,
            c_fg: c.c_fg,
            c_card: c.c_card,
            opacity: c.opacity,
            accent: c.accent,
            accent_rgb: c.accent_rgb,
            font: cfg::font(),
        }
    }

    /// Stessi colori e carattere (il nome non conta).
    pub fn same_look(&self, o: &Def) -> bool {
        let custom = self.theme == 2;
        self.theme == o.theme
            && self.opacity == o.opacity
            && self.accent == o.accent
            && (self.accent != ACCENT_CUSTOM || self.accent_rgb == o.accent_rgb)
            && (!custom || (self.c_bg == o.c_bg && self.c_fg == o.c_fg && self.c_card == o.c_card))
            && self.font == o.font
    }

    /// Codice di una riga, da copiare o salvare in un file .ditema.
    pub fn encode(&self) -> String {
        let clean = |s: &str| s.replace(['|', '\r', '\n'], " ").trim().to_string();
        let acc = if self.accent == ACCENT_CUSTOM { format!("#{:06x}", self.accent_rgb) } else { self.accent.to_string() };
        format!("{MAGIC}|{}|{}|{:06x}|{}|{:06x}|{:06x}|{acc}|{}", clean(&self.name), self.theme, self.c_bg, self.opacity, self.c_fg, self.c_card, clean(&self.font))
    }

    /// Legge un codice (anche dentro un testo più lungo).
    pub fn decode(text: &str) -> Option<Def> {
        let start = text.find(MAGIC)?;
        let line = text[start..].lines().next()?;
        let p: Vec<&str> = line.split('|').collect();
        if p.len() < 9 {
            return None;
        }
        let hx = |s: &str| u32::from_str_radix(s.trim().trim_start_matches('#'), 16).ok().filter(|v| *v <= 0xffffff);
        let (accent, accent_rgb) = if let Some(h) = p[7].trim().strip_prefix('#') {
            (ACCENT_CUSTOM, hx(h)?)
        } else {
            (p[7].trim().parse::<u8>().ok().filter(|a| *a <= ACCENTS.len() as u8)?, 0x61a5ff)
        };
        let name: String = p[1].trim().chars().take(40).collect();
        Some(Def {
            name: if name.is_empty() { "Tema".into() } else { name },
            theme: p[2].trim().parse::<u8>().ok().filter(|t| *t <= 2)?,
            c_bg: hx(p[3])?,
            opacity: p[4].trim().parse::<u8>().ok()?.clamp(40, 100),
            c_fg: hx(p[5])?,
            c_card: hx(p[6])?,
            accent,
            accent_rgb,
            font: p[8].trim().chars().take(80).collect(),
        })
    }

    /// Applica il tema alle impostazioni (il carattere va salvato a parte con cfg::set_font).
    pub fn apply(&self, c: &mut Cfg) {
        c.theme = self.theme;
        c.c_bg = self.c_bg;
        c.c_fg = self.c_fg;
        c.c_card = self.c_card;
        c.opacity = self.opacity;
        c.accent = self.accent;
        if self.accent == ACCENT_CUSTOM {
            c.accent_rgb = self.accent_rgb;
        }
    }
}

/// Temi salvati dall'utente (nel registro, valori "Tema:<nome>").
pub fn saved() -> Vec<Def> {
    let mut v: Vec<Def> = crate::sys::settings_with_prefix("Tema:").into_iter().filter_map(|(_, code)| Def::decode(&code)).collect();
    v.sort_by_key(|d| d.name.to_lowercase());
    v
}

pub fn save_preset(d: &Def) {
    crate::sys::set_setting(&format!("Tema:{}", d.name), &d.encode());
}

pub fn delete_preset(name: &str) {
    crate::sys::delete_setting(&format!("Tema:{name}"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codice_andata_e_ritorno() {
        let d = Def { name: "Notte | blu".into(), theme: 2, c_bg: 0x101830, c_fg: 0xeeeeff, c_card: 0x202a48, opacity: 85, accent: ACCENT_CUSTOM, accent_rgb: 0xff8800, font: "Bahnschrift".into() };
        let code = d.encode();
        let back = Def::decode(&format!("Ecco il mio tema:\r\n{code}\r\nciao")).unwrap();
        assert_eq!(back.name, "Notte   blu");
        assert!(back.same_look(&d));
        assert!(Def::decode("DITEMA1|x|9|0|0|0|0|0|f").is_none());
        let d2 = Def { accent: 3, ..d.clone() };
        assert_eq!(Def::decode(&d2.encode()).unwrap().accent, 3);
    }
}
