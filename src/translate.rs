//! Traduttore: riconosce la lingua sul PC (servizio linguistico di Windows, senza Internet) e
//! traduce con MyMemory (gratuito, senza account): riceve solo il testo da tradurre.

/// Lingue proposte (codice, nome).
pub const LANGS: [(&str, &str); 16] = [
    ("it", "Italiano"),
    ("en", "Inglese"),
    ("es", "Spagnolo"),
    ("fr", "Francese"),
    ("de", "Tedesco"),
    ("pt", "Portoghese"),
    ("ro", "Rumeno"),
    ("pl", "Polacco"),
    ("nl", "Olandese"),
    ("ru", "Russo"),
    ("uk", "Ucraino"),
    ("tr", "Turco"),
    ("ar", "Arabo"),
    ("zh", "Cinese"),
    ("ja", "Giapponese"),
    ("ko", "Coreano"),
];

pub fn name(code: &str) -> &'static str {
    LANGS.iter().find(|l| l.0 == code).map(|l| l.1).unwrap_or("Altra lingua")
}

/// Lingua del testo, se Windows la riconosce tra quelle proposte.
pub fn detect(text: &str) -> Option<&'static str> {
    use windows::core::*;
    use windows::Win32::Globalization::*;
    if text.trim().chars().count() < 3 {
        return None;
    }
    unsafe {
        let guid = ELS_GUID_LANGUAGE_DETECTION;
        let opts = MAPPING_ENUM_OPTIONS { Size: std::mem::size_of::<MAPPING_ENUM_OPTIONS>(), pGuid: &guid as *const GUID as *mut GUID, ..Default::default() };
        let mut svc: *mut MAPPING_SERVICE_INFO = std::ptr::null_mut();
        let mut n = 0u32;
        MappingGetServices(Some(&opts), &mut svc, &mut n).ok()?;
        if svc.is_null() || n == 0 {
            return None;
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        let mut bag = MAPPING_PROPERTY_BAG { Size: std::mem::size_of::<MAPPING_PROPERTY_BAG>(), ..Default::default() };
        let mut found = None;
        if MappingRecognizeText(svc, &w, 0, None, &mut bag).is_ok() {
            if bag.dwRangesCount > 0 && !bag.prgResultRanges.is_null() {
                let r = &*bag.prgResultRanges;
                // elenco di lingue "xx\0yy\0\0", dalla più probabile
                let data = r.pData as *const u16;
                let len = (r.dwDataSize as usize) / 2;
                if !data.is_null() && len > 0 {
                    let all = String::from_utf16_lossy(std::slice::from_raw_parts(data, len));
                    for tag in all.split('\0').filter(|t| !t.is_empty()) {
                        let code = tag.split('-').next().unwrap_or("").to_lowercase();
                        if let Some(l) = LANGS.iter().find(|l| l.0 == code) {
                            found = Some(l.0);
                            break;
                        }
                    }
                }
            }
            let _ = MappingFreePropertyBag(&bag);
        }
        let _ = MappingFreeServices(svc);
        found
    }
}

/// Traduce (in un thread a parte: aspetta la rete).
pub fn translate(text: &str, from: &str, to: &str) -> std::result::Result<String, String> {
    let t: String = text.trim().chars().take(480).collect();
    if t.is_empty() {
        return Ok(String::new());
    }
    if from == to {
        return Ok(t);
    }
    // solo traduzione automatica: i suggerimenti degli utenti a volte sono sbagliati
    let url = format!("https://api.mymemory.translated.net/get?q={}&langpair={from}|{to}&mt=1&onlyprivate=1", crate::weather::enc(&t));
    let body = crate::weather::http_get(&url).ok_or("Servizio non raggiungibile")?;
    let j = crate::weather::Json::parse(&body).ok_or("Risposta non valida")?;
    let status = j.get("responseStatus").and_then(|v| v.num().or_else(|| v.str().and_then(|s| s.parse().ok()))).unwrap_or(0.0);
    let out = j.get("responseData").and_then(|d| d.get("translatedText")).and_then(|v| v.str()).unwrap_or_default();
    if status as i32 == 429 || out.contains("MYMEMORY WARNING") {
        return Err("Limite giornaliero raggiunto: riprova domani".into());
    }
    if status as i32 != 200 || out.is_empty() {
        return Err("Traduzione non riuscita".into());
    }
    Ok(unescape(&out))
}

/// MyMemory a volte restituisce entità HTML (&#39; ecc.).
fn unescape(s: &str) -> String {
    s.replace("&#39;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore] // usa la rete: cargo test -- --ignored traduzione
    fn traduzione() {
        let det = super::detect("Good morning, how are you today? I hope everything is fine.");
        println!("riconosciuta: {det:?}");
        assert_eq!(det, Some("en"));
        assert_eq!(super::detect("Buongiorno, come stai oggi? Spero che vada tutto bene."), Some("it"));
        let t = super::translate("Good morning, how are you?", "en", "it");
        println!("{t:?}");
        assert!(t.unwrap().to_lowercase().contains("come st"));
        let t = super::translate("Oggi c'è bel tempo, quindi andiamo al parco.", "it", "en");
        println!("{t:?}");
        assert!(t.unwrap().to_lowercase().contains("park"));
    }
}
