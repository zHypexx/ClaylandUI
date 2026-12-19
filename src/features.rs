//! Elenco delle funzionalità (Impostazioni › Funzionalità), letto da FUNZIONALITA.md: un solo
//! elenco per la repo e per il programma.

/// Gruppi: titolo e voci (nome, descrizione).
pub fn groups() -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in include_str!("../FUNZIONALITA.md").lines() {
        let l = line.trim();
        if let Some(t) = l.strip_prefix("## ") {
            out.push((t.trim().to_string(), Vec::new()));
        } else if let Some(item) = l.strip_prefix("- ") {
            let Some(g) = out.last_mut() else { continue };
            // "**Nome**: descrizione" (anche più nomi in grassetto nella stessa voce)
            let (name, desc) = match item.split_once("**: ") {
                Some((n, d)) => (n.replace("**", ""), d.to_string()),
                None => (item.replace("**", ""), String::new()),
            };
            let desc = desc.replace("**", "");
            let desc = desc.trim();
            // prima lettera maiuscola
            let mut ch = desc.chars();
            let desc = match ch.next() {
                Some(f) => f.to_uppercase().collect::<String>() + ch.as_str(),
                None => String::new(),
            };
            g.1.push((name.trim().to_string(), desc));
        }
    }
    out
}
