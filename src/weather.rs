//! Meteo dall'Istituto meteorologico norvegese (MET Norway, api.met.no: gratuito, mondiale,
//! senza account) e ricerca delle città con OpenStreetMap (Nominatim). Ricevono solo le
//! coordinate / il nome della città. Aggiornato ogni 30 minuti in un thread a parte.

use std::sync::Mutex;
use std::thread::Thread;
use std::time::Duration;

use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Web::Http::HttpClient;

use crate::svg::Ic;
use crate::sys;

#[derive(Clone, Debug, Default)]
pub struct Weather {
    pub city: String,
    pub temp: f32,
    pub code: i32,
    pub day: bool,
    pub max: f32,
    pub min: f32,
    /// prossimi giorni: (nome breve, codice, max, min)
    pub days: Vec<(String, i32, f32, f32)>,
}

#[derive(Clone, Debug)]
pub struct City {
    pub name: String,
    pub detail: String,
    pub lat: f64,
    pub lon: f64,
}

static LAST: Mutex<Option<Weather>> = Mutex::new(None);
static FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// L'ultimo tentativo di scaricare il meteo non è riuscito.
pub fn failed() -> bool {
    FAILED.load(std::sync::atomic::Ordering::Relaxed)
}
static THREAD: Mutex<Option<Thread>> = Mutex::new(None);

pub fn get() -> Option<Weather> {
    LAST.lock().unwrap().clone()
}

/// Città salvata: (nome, latitudine, longitudine).
pub fn city() -> Option<(String, f64, f64)> {
    let name = sys::setting("WeatherCity")?;
    let lat = sys::setting("WeatherLat")?.parse().ok()?;
    let lon = sys::setting("WeatherLon")?.parse().ok()?;
    Some((name, lat, lon))
}

pub fn set_city(c: &City) {
    sys::set_setting("WeatherCity", &c.name);
    sys::set_setting("WeatherLat", &c.lat.to_string());
    sys::set_setting("WeatherLon", &c.lon.to_string());
}

/// Avvia il thread del meteo (una volta).
pub fn start() {
    // solo per le prove: dati finti per vedere l'aspetto senza rete
    if std::env::var("DI_FAKE_WEATHER").is_ok() {
        let d = |n: &str, c, a, b| (n.to_string(), c, a, b);
        *LAST.lock().unwrap() = Some(Weather {
            city: "Roma".into(),
            temp: 12.6,
            code: 2,
            day: true,
            max: 14.3,
            min: 1.9,
            days: vec![d("Dom", 80, 14.0, 0.5), d("Lun", 45, 15.0, 4.5), d("Mar", 3, 14.0, 2.1), d("Mer", 0, 13.7, 2.0)],
        });
        return;
    }
    let mut t = THREAD.lock().unwrap();
    if t.is_some() {
        return;
    }
    let h = std::thread::Builder::new()
        .name("meteo".into())
        .spawn(|| unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
            loop {
                let c = crate::cfg::get();
                let mut wait = Duration::from_secs(30 * 60);
                if c.pill_weather || c.panel_on(crate::cfg::IT_WEATHER) || c.quick_on(crate::cfg::IT_WEATHER) {
                    match city() {
                        Some((name, lat, lon)) => match fetch(&name, lat, lon) {
                            Some(w) => {
                                FAILED.store(false, std::sync::atomic::Ordering::Relaxed);
                                *LAST.lock().unwrap() = Some(w);
                                crate::post(crate::Ev::Weather);
                            }
                            // niente rete: si riprova fra poco
                            None => {
                                wait = Duration::from_secs(120);
                                if !failed() {
                                    FAILED.store(true, std::sync::atomic::Ordering::Relaxed);
                                    crate::post(crate::Ev::Weather);
                                }
                            }
                        },
                        None => {
                            *LAST.lock().unwrap() = None;
                            crate::post(crate::Ev::Weather);
                        }
                    }
                }
                std::thread::park_timeout(wait);
            }
        })
        .ok();
    *t = h.map(|h| h.thread().clone());
}

/// Aggiorna subito (città o impostazioni cambiate).
pub fn refresh() {
    if let Some(t) = THREAD.lock().unwrap().as_ref() {
        t.unpark();
    }
}

pub fn http_get(url: &str) -> Option<String> {
    let client = HttpClient::new().ok()?;
    // i servizi chiedono che l'app si presenti
    if let Ok(h) = client.DefaultRequestHeaders() {
        if let Ok(ua) = h.UserAgent() {
            let _ = ua.TryParseAdd(&HSTRING::from(concat!("ClaylandUI/", env!("CARGO_PKG_VERSION"), " (Windows desktop widget)")));
        }
    }
    let uri = Uri::CreateUri(&HSTRING::from(url)).ok()?;
    let s = client.GetStringAsync(&uri).ok()?.get().ok()?;
    Some(s.to_string())
}

pub fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => o.push(b as char),
            _ => o += &format!("%{b:02X}"),
        }
    }
    o
}

/// Cerca una città per nome (dalla finestra Impostazioni, fuori dal thread dell'interfaccia).
pub fn search(q: &str) -> Option<Vec<City>> {
    let url = format!(
        "https://nominatim.openstreetmap.org/search?q={}&format=jsonv2&limit=6&addressdetails=1&accept-language=it&featureType=settlement",
        enc(q.trim())
    );
    let j = Json::parse(&http_get(&url)?)?;
    let mut out: Vec<City> = Vec::new();
    if let Json::Arr(list) = j {
        for r in list {
            let name = r.get("name").and_then(|v| v.str()).unwrap_or_default();
            let a = r.get("address");
            let part = |k: &str| a.and_then(|a| a.get(k)).and_then(|v| v.str());
            let detail = [part("state").or_else(|| part("county")), part("country")].into_iter().flatten().collect::<Vec<_>>().join(", ");
            let num = |k: &str| r.get(k).and_then(|v| v.str()).and_then(|s| s.parse::<f64>().ok());
            if let (Some(lat), Some(lon)) = (num("lat"), num("lon")) {
                if !name.is_empty() && !out.iter().any(|c| c.name == name && c.detail == detail) {
                    out.push(City { name, detail, lat, lon });
                }
            }
        }
    }
    Some(out)
}

/// Codice MET ("partlycloudy_day", "lightrainshowers_night"…) → codice WMO usato per icone e testi.
fn met_code(sym: &str) -> (i32, bool) {
    let day = !sym.ends_with("_night");
    let b = sym.split('_').next().unwrap_or("");
    let code = if b.contains("thunder") {
        95
    } else if b.contains("snow") {
        71
    } else if b.contains("sleet") {
        66
    } else if b.starts_with("heavyrain") {
        65
    } else if b.contains("rain") {
        if b.contains("showers") { 80 } else { 61 }
    } else if b == "fog" {
        45
    } else if b == "cloudy" {
        3
    } else if b == "partlycloudy" {
        2
    } else if b == "fair" {
        1
    } else {
        0
    };
    (code, day)
}

/// Giorni dal 1970-01-01 per una data (e viceversa): servono per dividere le previsioni per giorno.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

/// "2026-12-13T09:00:00Z" → secondi unix.
fn parse_time(t: &str) -> Option<i64> {
    let n: Vec<i64> = t.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect();
    if n.len() < 5 {
        return None;
    }
    Some(days_from_civil(n[0], n[1], n[2]) * 86400 + n[3] * 3600 + n[4] * 60)
}

/// Differenza fra ora locale del PC e UTC, in secondi.
fn local_offset() -> i64 {
    unsafe {
        use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
        let (l, u) = (GetLocalTime(), GetSystemTime());
        let f = |t: windows::Win32::Foundation::SYSTEMTIME| days_from_civil(t.wYear as i64, t.wMonth as i64, t.wDay as i64) * 86400 + t.wHour as i64 * 3600 + t.wMinute as i64 * 60;
        let d = f(l) - f(u);
        (d as f64 / 900.0).round() as i64 * 900
    }
}

fn fetch(name: &str, lat: f64, lon: f64) -> Option<Weather> {
    // MET chiede al massimo 4 decimali
    let url = format!("https://api.met.no/weatherapi/locationforecast/2.0/compact?lat={lat:.4}&lon={lon:.4}");
    let j = Json::parse(&http_get(&url)?)?;
    let Some(Json::Arr(ts)) = j.get("properties").and_then(|p| p.get("timeseries")) else { return None };
    let off = local_offset();
    let sym_of = |d: &Json, k: &str| d.get(k).and_then(|x| x.get("summary")).and_then(|x| x.get("symbol_code")).and_then(|x| x.str());
    let first = ts.first()?.get("data")?;
    let temp = first.get("instant")?.get("details")?.get("air_temperature")?.num()? as f32;
    let (code, day) = met_code(&sym_of(first, "next_1_hours").or_else(|| sym_of(first, "next_6_hours")).unwrap_or_default());
    // per giorno locale: minima, massima e il tempo di mezzogiorno
    let mut days: Vec<(i64, f32, f32, Option<(i64, String)>)> = Vec::new();
    for e in ts {
        let (Some(t), Some(d)) = (e.get("time").and_then(|x| x.str()).and_then(|x| parse_time(&x)), e.get("data")) else { continue };
        let Some(tv) = d.get("instant").and_then(|x| x.get("details")).and_then(|x| x.get("air_temperature")).and_then(|x| x.num()) else { continue };
        let local = t + off;
        let dn = local.div_euclid(86400);
        let hour = local.rem_euclid(86400) / 3600;
        if days.last().map(|x| x.0) != Some(dn) {
            days.push((dn, tv as f32, tv as f32, None));
        }
        let last = days.last_mut().unwrap();
        last.1 = last.1.max(tv as f32);
        last.2 = last.2.min(tv as f32);
        if let Some(sym) = sym_of(d, "next_6_hours").or_else(|| sym_of(d, "next_1_hours")) {
            let dist = (hour - 12).abs();
            if last.3.as_ref().map(|x| dist < x.0).unwrap_or(true) {
                last.3 = Some((dist, sym));
            }
        }
    }
    let (max, min) = days.first().map(|d| (d.1, d.2)).unwrap_or((temp, temp));
    let mut list = Vec::new();
    for d in days.iter().skip(1) {
        let Some((_, sym)) = &d.3 else { continue };
        let (y, m, dd) = civil_from_days(d.0);
        list.push((weekday(&format!("{y}-{m:02}-{dd:02}")), met_code(sym).0, d.1, d.2));
        if list.len() == 5 {
            break;
        }
    }
    Some(Weather { city: name.to_string(), temp, code, day, max: max.max(temp), min: min.min(temp), days: list })
}

/// "2026-12-14" → "Lun" (algoritmo di Sakamoto).
fn weekday(date: &str) -> String {
    let p: Vec<i32> = date.split('-').filter_map(|x| x.parse().ok()).collect();
    if p.len() != 3 {
        return String::new();
    }
    let (mut y, m, d) = (p[0], p[1], p[2]);
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    if m < 3 {
        y -= 1;
    }
    let w = (y + y / 4 - y / 100 + y / 400 + t[(m - 1) as usize] + d) % 7;
    ["Dom", "Lun", "Mar", "Mer", "Gio", "Ven", "Sab"][w as usize].to_string()
}

/// Descrizione breve del tempo (codici WMO).
pub fn describe(code: i32) -> &'static str {
    match code {
        0 => "Sereno",
        1 => "Poco nuvoloso",
        2 => "Parz. nuvoloso",
        3 => "Coperto",
        45 | 48 => "Nebbia",
        51..=57 => "Pioviggine",
        61 | 63 | 80 | 81 => "Pioggia",
        65 | 82 => "Pioggia forte",
        66 | 67 => "Pioggia gelata",
        71..=77 | 85 | 86 => "Neve",
        95..=99 => "Temporale",
        _ => "—",
    }
}

pub fn icon(code: i32, day: bool) -> Ic {
    match code {
        0 => {
            if day {
                Ic::Sun
            } else {
                Ic::Moon
            }
        }
        1 | 2 => Ic::PartlyCloudy,
        3 => Ic::Cloud,
        45 | 48 => Ic::Fog,
        51..=67 | 80..=82 => Ic::Rain,
        71..=77 | 85 | 86 => Ic::Snow,
        95..=99 => Ic::Storm,
        _ => Ic::Cloud,
    }
}

// ---------- JSON minimo ----------

#[derive(Debug, Clone)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Obj(v) => v.iter().find(|(kk, _)| kk == k).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            Json::Num(n) => Some(*n),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<String> {
        match self {
            Json::Str(s) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn parse(s: &str) -> Option<Json> {
        let b: Vec<char> = s.chars().collect();
        let mut i = 0;
        let v = value(&b, &mut i)?;
        Some(v)
    }
}

fn ws(b: &[char], i: &mut usize) {
    while *i < b.len() && b[*i].is_whitespace() {
        *i += 1;
    }
}

fn value(b: &[char], i: &mut usize) -> Option<Json> {
    ws(b, i);
    match *b.get(*i)? {
        '{' => {
            *i += 1;
            let mut v = Vec::new();
            loop {
                ws(b, i);
                if *b.get(*i)? == '}' {
                    *i += 1;
                    break;
                }
                let Json::Str(k) = string(b, i)? else { return None };
                ws(b, i);
                if *b.get(*i)? != ':' {
                    return None;
                }
                *i += 1;
                let x = value(b, i)?;
                v.push((k, x));
                ws(b, i);
                match *b.get(*i)? {
                    ',' => *i += 1,
                    '}' => {
                        *i += 1;
                        break;
                    }
                    _ => return None,
                }
            }
            Some(Json::Obj(v))
        }
        '[' => {
            *i += 1;
            let mut v = Vec::new();
            loop {
                ws(b, i);
                if *b.get(*i)? == ']' {
                    *i += 1;
                    break;
                }
                v.push(value(b, i)?);
                ws(b, i);
                match *b.get(*i)? {
                    ',' => *i += 1,
                    ']' => {
                        *i += 1;
                        break;
                    }
                    _ => return None,
                }
            }
            Some(Json::Arr(v))
        }
        '"' => string(b, i),
        't' => {
            *i += 4;
            Some(Json::Bool(true))
        }
        'f' => {
            *i += 5;
            Some(Json::Bool(false))
        }
        'n' => {
            *i += 4;
            Some(Json::Null)
        }
        _ => {
            let st = *i;
            while *i < b.len() && matches!(b[*i], '-' | '+' | '.' | 'e' | 'E' | '0'..='9') {
                *i += 1;
            }
            b[st..*i].iter().collect::<String>().parse().ok().map(Json::Num)
        }
    }
}

fn string(b: &[char], i: &mut usize) -> Option<Json> {
    if *b.get(*i)? != '"' {
        return None;
    }
    *i += 1;
    let mut s = String::new();
    loop {
        let c = *b.get(*i)?;
        *i += 1;
        match c {
            '"' => break,
            '\\' => {
                let e = *b.get(*i)?;
                *i += 1;
                match e {
                    'n' => s.push('\n'),
                    't' => s.push('\t'),
                    'u' => {
                        let h: String = b.get(*i..*i + 4)?.iter().collect();
                        *i += 4;
                        if let Some(ch) = u32::from_str_radix(&h, 16).ok().and_then(char::from_u32) {
                            s.push(ch);
                        }
                    }
                    other => s.push(other),
                }
            }
            c => s.push(c),
        }
    }
    Some(Json::Str(s))
}


#[cfg(test)]
mod prova {
    #[test]
    fn meteo_e_ricerca() {
        unsafe {
            let _ = windows::Win32::System::WinRT::RoInitialize(windows::Win32::System::WinRT::RO_INIT_MULTITHREADED);
        }
        let w = super::fetch("Roma", 41.8919, 12.5113);
        println!("PROVA {w:?}");
        let c = super::search("Napoli");
        println!("PROVA {c:?}");
        assert!(w.is_some() && c.map(|v| !v.is_empty()).unwrap_or(false));
    }
}
