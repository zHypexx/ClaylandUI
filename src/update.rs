//! Aggiornamenti da GitHub: le versioni pubblicate come "release" della repo, con il file
//! ClaylandUI.exe allegato. Si può installare qualsiasi versione dalla 1.7.0 in poi (la prima che
//! sa aggiornarsi da sola), anche per tornare indietro e poi riaggiornare.
//!
//! Sicurezza: si scarica solo da github.com di questa repo, il file deve avere la grandezza e
//! l'impronta SHA-256 dichiarate da GitHub, e deve essere un programma di Windows. Poi lo si
//! avvia con `--install`, come un aggiornamento fatto a mano.
use std::path::PathBuf;

use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Storage::Streams::DataReader;
use windows::Web::Http::HttpClient;

/// Repo con le versioni pubblicate.
pub const REPO: &str = "zHypexx/ClaylandUI";
/// Prima versione che sa aggiornarsi: non si può tornare più indietro di così.
pub const FIRST: (u32, u32, u32) = (1, 7, 0);
/// Il file allegato a ogni versione.
const ASSET: &str = "ClaylandUI.exe";

#[derive(Clone)]
pub struct Release {
    pub ver: (u32, u32, u32),
    /// giorno di pubblicazione (gg/mm/aaaa)
    pub date: String,
    url: String,
    size: u64,
    sha256: String,
}

pub fn ver_str(v: (u32, u32, u32)) -> String {
    format!("{}.{}.{}", v.0, v.1, v.2)
}

pub fn current() -> (u32, u32, u32) {
    parse_ver(env!("CARGO_PKG_VERSION")).unwrap_or((0, 0, 0))
}

fn parse_ver(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let mut it = s.split('.').map(|p| p.parse::<u32>().ok());
    let v = (it.next()??, it.next()??, it.next().flatten().unwrap_or(0));
    Some(v)
}

/// Versioni pubblicate che si possono installare, dalla più nuova.
pub fn list() -> Result<Vec<Release>, String> {
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=100");
    let body = crate::weather::http_get(&url).ok_or_else(|| "GitHub non risponde: connessione assente o repository privata".to_string())?;
    parse_list(&body)
}

fn parse_list(body: &str) -> Result<Vec<Release>, String> {
    let j = crate::weather::Json::parse(body).ok_or_else(|| "Risposta di GitHub non valida".to_string())?;
    let crate::weather::Json::Arr(items) = j else { return Err("Risposta di GitHub non valida".into()) };
    let prefix = format!("https://github.com/{REPO}/releases/download/");
    let mut out = Vec::new();
    for r in items {
        let flag = |k: &str| matches!(r.get(k), Some(crate::weather::Json::Bool(true)));
        if flag("draft") || flag("prerelease") {
            continue;
        }
        let tag = r.get("tag_name").and_then(|v| v.str()).unwrap_or_default();
        let Some(ver) = parse_ver(&tag) else { continue };
        if ver < FIRST {
            continue;
        }
        let Some(crate::weather::Json::Arr(assets)) = r.get("assets") else { continue };
        let Some(a) = assets.iter().find(|a| a.get("name").and_then(|v| v.str()).is_some_and(|n| n.eq_ignore_ascii_case(ASSET))) else { continue };
        let url = a.get("browser_download_url").and_then(|v| v.str()).unwrap_or_default();
        let size = a.get("size").and_then(|v| v.num()).unwrap_or(0.0) as u64;
        let sha256 = a.get("digest").and_then(|v| v.str()).and_then(|d| d.strip_prefix("sha256:").map(|h| h.to_ascii_lowercase())).unwrap_or_default();
        // solo file di questa repo, con grandezza e impronta da controllare
        if !url.starts_with(&prefix) || size == 0 || sha256.len() != 64 {
            continue;
        }
        let pub_at = r.get("published_at").and_then(|v| v.str()).unwrap_or_default();
        let date = match (pub_at.get(0..4), pub_at.get(5..7), pub_at.get(8..10)) {
            (Some(y), Some(m), Some(d)) => format!("{d}/{m}/{y}"),
            _ => String::new(),
        };
        out.push(Release { ver, date, url, size, sha256 });
    }
    out.sort_by(|a, b| b.ver.cmp(&a.ver));
    out.dedup_by(|a, b| a.ver == b.ver);
    Ok(out)
}

fn download(r: &Release) -> Result<PathBuf, String> {
    let fail = || format!("Download della versione {} non riuscito", ver_str(r.ver));
    let bytes = fetch(&r.url).ok_or_else(fail)?;
    if bytes.len() as u64 != r.size || !bytes.starts_with(b"MZ") {
        return Err(format!("{}: file incompleto", fail()));
    }
    if sha256_hex(&bytes).as_deref() != Some(r.sha256.as_str()) {
        return Err(format!("La versione {} non ha passato il controllo dell'integrità: non la installo", ver_str(r.ver)));
    }
    let dir = std::env::temp_dir().join("ClaylandUI-aggiornamento");
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("ClaylandUI-{}.exe", ver_str(r.ver)));
    std::fs::write(&path, &bytes).map_err(|e| format!("{}: {e}", fail()))?;
    Ok(path)
}

/// Scarica un file (segue i reindirizzamenti di GitHub verso i suoi server dei file).
fn fetch(url: &str) -> Option<Vec<u8>> {
    (|| -> windows::core::Result<Vec<u8>> {
        let client = HttpClient::new()?;
        if let Ok(h) = client.DefaultRequestHeaders() {
            if let Ok(ua) = h.UserAgent() {
                let _ = ua.TryParseAdd(&HSTRING::from(concat!("ClaylandUI/", env!("CARGO_PKG_VERSION"), " (Windows desktop widget)")));
            }
        }
        let uri = Uri::CreateUri(&HSTRING::from(url))?;
        let buf = client.GetBufferAsync(&uri)?.get()?;
        let n = buf.Length()? as usize;
        let rd = DataReader::FromBuffer(&buf)?;
        let mut v = vec![0u8; n];
        rd.ReadBytes(&mut v)?;
        Ok(v)
    })()
    .ok()
}

fn sha256_hex(data: &[u8]) -> Option<String> {
    use windows::Win32::Security::Cryptography::{BCryptHash, BCRYPT_SHA256_ALG_HANDLE};
    let mut out = [0u8; 32];
    let st = unsafe { BCryptHash(BCRYPT_SHA256_ALG_HANDLE, None, data, &mut out) };
    if st.is_err() {
        return None;
    }
    Some(out.iter().map(|b| format!("{b:02x}")).collect())
}

/// Scarica, controlla e installa la versione (ClaylandUI si chiude e riparte con quella).
pub fn install(r: &Release) -> Result<(), String> {
    let path = download(r)?;
    std::process::Command::new(&path).arg("--install").spawn().map_err(|e| format!("Installazione non partita: {e}"))?;
    Ok(())
}

/// Nell'isola: se "Aggiornamenti automatici" è acceso, controlla poco dopo l'avvio e poi ogni 6 ore,
/// e installa solo versioni più nuove di quella in uso.
pub fn start_auto() {
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(90));
        loop {
            if crate::cfg::get().auto_update && crate::sys::installed_mode().is_some() {
                if let Ok(l) = list() {
                    if let Some(top) = l.first().filter(|r| r.ver > current()) {
                        let _ = install(top);
                    }
                }
            }
            std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versioni() {
        assert_eq!(parse_ver("v1.7.0"), Some((1, 7, 0)));
        assert_eq!(parse_ver("1.10.2"), Some((1, 10, 2)));
        assert_eq!(parse_ver("1.8"), Some((1, 8, 0)));
        assert_eq!(parse_ver("prova"), None);
    }

    #[test]
    fn impronta() {
        assert_eq!(sha256_hex(b"abc").as_deref(), Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"));
    }

    /// Scarica davvero un file pubblicato su GitHub e ne controlla grandezza e impronta
    /// (`cargo test -- --ignored`, serve la rete).
    #[test]
    #[ignore]
    fn scarica_da_github() {
        let b = fetch("https://github.com/BurntSushi/ripgrep/releases/download/16.0.0/ripgrep-16.0.0-x86_64-pc-windows-msvc.zip").expect("download");
        assert_eq!(b.len(), 1782487);
        assert_eq!(sha256_hex(&b).as_deref(), Some("f418ae83e63046a94a7b5f3a44bf3a169f66e689164856ecee02547131c73931"));
    }

    #[test]
    fn elenco() {
        let h = "a".repeat(64);
        let asset = |tag: &str| format!(r#"{{"name":"ClaylandUI.exe","size":10,"digest":"sha256:{h}","browser_download_url":"https://github.com/{REPO}/releases/download/{tag}/ClaylandUI.exe"}}"#);
        let body = format!(
            r#"[
            {{"tag_name":"v1.6.9","draft":false,"prerelease":false,"published_at":"2026-12-01T10:00:00Z","assets":[{}]}},
            {{"tag_name":"v1.7.0","draft":false,"prerelease":false,"published_at":"2026-12-19T10:00:00Z","assets":[{}]}},
            {{"tag_name":"v1.8.0","draft":true,"prerelease":false,"published_at":"2026-12-20T10:00:00Z","assets":[{}]}},
            {{"tag_name":"v1.7.2","draft":false,"prerelease":false,"published_at":"2026-12-21T10:00:00Z","assets":[{}]}},
            {{"tag_name":"v1.7.1","draft":false,"prerelease":false,"published_at":"2026-12-20T10:00:00Z","assets":[{{"name":"ClaylandUI.exe","size":10,"digest":"sha256:{h}","browser_download_url":"https://github.com/altro/repo/releases/download/v1.7.1/ClaylandUI.exe"}}]}}
        ]"#,
            asset("v1.6.9"),
            asset("v1.7.0"),
            asset("v1.8.0"),
            asset("v1.7.2")
        );
        let l = parse_list(&body).unwrap();
        // niente versioni prima della 1.7.0, bozze o file da altre repo; dalla più nuova
        let v: Vec<_> = l.iter().map(|r| r.ver).collect();
        assert_eq!(v, vec![(1, 7, 2), (1, 7, 0)]);
        assert_eq!(l[0].date, "21/12/2026");
    }
}
