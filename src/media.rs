//! Media in riproduzione (controlli multimediali di Windows / SMTC). Gira nel thread di lavoro.

use std::sync::Arc;

use windows::Foundation::{EventRegistrationToken, TypedEventHandler};
use windows::Media::Control::*;
use windows::Storage::Streams::DataReader;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;

use crate::{job, post, Ev, Job};

pub const ART_PX: u32 = 96;

pub struct Art {
    pub px: Vec<u8>,
    pub accent: (f32, f32, f32),
}

#[derive(Clone, Default)]
pub struct MediaState {
    pub present: bool,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub pos: f64,
    pub dur: f64,
    /// istante (secondi unix) in cui `pos` era valida
    pub at: f64,
    pub can_prev: bool,
    pub can_next: bool,
    pub art: Option<Arc<Art>>,
    /// tutte le fonti (app/schede che riproducono): (nome app, titolo, in riproduzione, scelta, copertina)
    pub sources: Vec<(String, String, bool, bool, Option<Arc<Art>>)>,
    pub can_shuffle: bool,
    pub shuffle: bool,
    pub can_repeat: bool,
    /// 0 no, 1 brano, 2 elenco
    pub repeat: u8,
    pub can_seek: bool,
    /// inizio della linea del tempo (per saltare a una posizione)
    pub start: f64,
}

impl MediaState {
    pub fn same_visible(&self, o: &MediaState) -> bool {
        self.present == o.present
            && self.title == o.title
            && self.artist == o.artist
            && self.playing == o.playing
            && self.can_prev == o.can_prev
            && self.can_next == o.can_next
            && self.sources.len() == o.sources.len()
            && self.sources.iter().zip(&o.sources).all(|(a, b)| {
                a.0 == b.0 && a.1 == b.1 && a.2 == b.2 && a.3 == b.3 && a.4.as_ref().map(Arc::as_ptr) == b.4.as_ref().map(Arc::as_ptr)
            })
            && self.can_shuffle == o.can_shuffle
            && self.shuffle == o.shuffle
            && self.can_repeat == o.can_repeat
            && self.repeat == o.repeat
            && match (&self.art, &o.art) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    pub fn position_now(&self) -> f64 {
        let mut p = self.pos;
        if self.playing {
            p += crate::sys::unix_now() - self.at;
        }
        if self.dur > 0.0 {
            p = p.clamp(0.0, self.dur);
        }
        p.max(0.0)
    }
}

type Session = GlobalSystemMediaTransportControlsSession;

pub struct Media {
    mgr: Option<GlobalSystemMediaTransportControlsSessionManager>,
    sessions: Vec<(Session, [EventRegistrationToken; 3])>,
    art_key: String,
    art: Option<Arc<Art>>,
    art_tries: u32,
    wic: Option<IWICImagingFactory>,
    /// fonte scelta dall'utente: indice nell'elenco più recente e la sua chiave (app + titolo)
    selected: Option<String>,
    names: std::collections::HashMap<String, String>,
    /// copertine delle altre fonti: chiave → (tentativi, copertina)
    src_art: std::collections::HashMap<String, (u8, Option<Arc<Art>>)>,
}

impl Media {
    pub fn new() -> Media {
        Media { mgr: None, sessions: Vec::new(), art_key: String::new(), art: None, art_tries: 0, wic: None, selected: None, names: Default::default(), src_art: Default::default() }
    }

    pub fn init(&mut self) {
        let Ok(op) = GlobalSystemMediaTransportControlsSessionManager::RequestAsync() else { return };
        let Ok(mgr) = op.get() else { return };
        let _ = mgr.SessionsChanged(&TypedEventHandler::<GlobalSystemMediaTransportControlsSessionManager, SessionsChangedEventArgs>::new(|_, _| {
            job(Job::MediaRebind);
            Ok(())
        }));
        let _ = mgr.CurrentSessionChanged(&TypedEventHandler::<GlobalSystemMediaTransportControlsSessionManager, CurrentSessionChangedEventArgs>::new(|_, _| {
            job(Job::MediaRebind);
            Ok(())
        }));
        self.mgr = Some(mgr);
        self.wic = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
        self.rebind();
    }

    pub fn rebind(&mut self) {
        for (s, t) in self.sessions.drain(..) {
            let _ = s.RemoveMediaPropertiesChanged(t[0]);
            let _ = s.RemovePlaybackInfoChanged(t[1]);
            let _ = s.RemoveTimelinePropertiesChanged(t[2]);
        }
        let Some(mgr) = &self.mgr else { return };
        if let Ok(list) = mgr.GetSessions() {
            for s in list {
                let t0 = s
                    .MediaPropertiesChanged(&TypedEventHandler::<Session, MediaPropertiesChangedEventArgs>::new(|_, _| {
                        job(Job::MediaRefresh);
                        Ok(())
                    }))
                    .unwrap_or_default();
                let t1 = s
                    .PlaybackInfoChanged(&TypedEventHandler::<Session, PlaybackInfoChangedEventArgs>::new(|_, _| {
                        job(Job::MediaRefresh);
                        Ok(())
                    }))
                    .unwrap_or_default();
                let t2 = s
                    .TimelinePropertiesChanged(&TypedEventHandler::<Session, TimelinePropertiesChangedEventArgs>::new(|_, _| {
                        job(Job::MediaRefresh);
                        Ok(())
                    }))
                    .unwrap_or_default();
                self.sessions.push((s, [t0, t1, t2]));
            }
        }
        self.refresh();
    }

    fn key_of(s: &Session) -> String {
        let app = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
        let title = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()).and_then(|p| p.Title()).map(|h| h.to_string()).unwrap_or_default();
        format!("{app}\u{1}{title}")
    }

    /// L'utente sceglie una fonte (indice nell'elenco `sources`).
    pub fn select(&mut self, i: usize) {
        if let Some((s, _)) = self.sessions.get(i) {
            self.selected = Some(Self::key_of(s));
        }
        self.refresh();
    }

    fn app_name(&mut self, aumid: &str) -> String {
        if let Some(n) = self.names.get(aumid) {
            return n.clone();
        }
        let n = crate::dock::apps_folder_name(aumid).unwrap_or_else(|| {
            let base = aumid.rsplit(['\\', '!']).next().unwrap_or(aumid);
            let base = base.strip_suffix(".exe").or_else(|| base.strip_suffix(".EXE")).unwrap_or(base);
            let mut c = base.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        });
        self.names.insert(aumid.to_string(), n.clone());
        n
    }

    /// La sessione da mostrare: quella scelta dall'utente, poi quella che sta suonando,
    /// altrimenti quella "attuale" di Windows.
    fn pick(&self) -> Option<Session> {
        if let Some(k) = &self.selected {
            if let Some((s, _)) = self.sessions.iter().find(|(s, _)| &Self::key_of(s) == k) {
                return Some(s.clone());
            }
            // stessa app con un altro brano: la si tiene
            let app = k.split('\u{1}').next().unwrap_or("");
            if let Some((s, _)) = self.sessions.iter().find(|(s, _)| s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default() == app) {
                return Some(s.clone());
            }
        }
        for (s, _) in &self.sessions {
            if let Ok(info) = s.GetPlaybackInfo() {
                if info.PlaybackStatus().ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing) {
                    return Some(s.clone());
                }
            }
        }
        if let Some(m) = &self.mgr {
            if let Ok(s) = m.GetCurrentSession() {
                return Some(s);
            }
        }
        self.sessions.first().map(|(s, _)| s.clone())
    }

    pub fn cmd(&self, c: u8) {
        if let Some(s) = self.pick() {
            let info = s.GetPlaybackInfo().ok();
            let _ = match c {
                0 => s.TryTogglePlayPauseAsync().map(|_| ()),
                1 => s.TrySkipNextAsync().map(|_| ()),
                3 => {
                    let cur = info.as_ref().and_then(|i| i.IsShuffleActive().ok()).and_then(|r| r.Value().ok()).unwrap_or(false);
                    s.TryChangeShuffleActiveAsync(!cur).map(|_| ())
                }
                4 => {
                    use windows::Media::MediaPlaybackAutoRepeatMode as R;
                    let cur = info.as_ref().and_then(|i| i.AutoRepeatMode().ok()).and_then(|r| r.Value().ok()).unwrap_or(R::None);
                    // spento → tutto l'elenco → solo il brano → spento
                    let next = if cur == R::None { R::List } else if cur == R::List { R::Track } else { R::None };
                    s.TryChangeAutoRepeatModeAsync(next).map(|_| ())
                }
                _ => s.TrySkipPreviousAsync().map(|_| ()),
            };
        }
    }

    pub fn seek(&self, pos: f64) {
        if let Some(s) = self.pick() {
            let start = s.GetTimelineProperties().and_then(|t| t.StartTime()).map(|d| d.Duration).unwrap_or(0);
            let _ = s.TryChangePlaybackPositionAsync(start + (pos * 1e7) as i64);
        }
    }

    /// Copertina di un'altra fonte (una volta per brano, qualche tentativo se l'app la dà in ritardo).
    fn source_art(&mut self, s: &Session, key: &str) -> Option<Arc<Art>> {
        if let Some((tries, art)) = self.src_art.get(key) {
            if art.is_some() || *tries >= 3 {
                return art.clone();
            }
        }
        let art = s
            .TryGetMediaPropertiesAsync()
            .and_then(|op| op.get())
            .and_then(|p| p.Thumbnail())
            .ok()
            .and_then(|r| self.load_art(&r))
            .map(Arc::new);
        let e = self.src_art.entry(key.to_string()).or_insert((0, None));
        e.0 += 1;
        e.1 = art.clone();
        art
    }

    pub fn refresh(&mut self) {
        let mut st = MediaState::default();
        if let Some(s) = self.pick() {
            if let Ok(props) = s.TryGetMediaPropertiesAsync().and_then(|op| op.get()) {
                st.title = props.Title().map(|h| h.to_string()).unwrap_or_default();
                st.artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
                if st.artist.is_empty() {
                    st.artist = props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default();
                }
                let app = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
                let key = format!("{app}\u{1}{}\u{1}{}", st.title, st.artist);
                if key != self.art_key {
                    self.art_key = key;
                    self.art = None;
                    self.art_tries = 0;
                }
                if self.art.is_none() && self.art_tries < 4 {
                    self.art_tries += 1;
                    if let Ok(r) = props.Thumbnail() {
                        self.art = self.load_art(&r).map(Arc::new);
                    }
                }
                st.art = self.art.clone();
            }
            if let Ok(info) = s.GetPlaybackInfo() {
                st.playing = info.PlaybackStatus().ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                if let Ok(c) = info.Controls() {
                    st.can_next = c.IsNextEnabled().unwrap_or(false);
                    st.can_prev = c.IsPreviousEnabled().unwrap_or(false);
                    st.can_shuffle = c.IsShuffleEnabled().unwrap_or(false);
                    st.can_repeat = c.IsRepeatEnabled().unwrap_or(false);
                    st.can_seek = c.IsPlaybackPositionEnabled().unwrap_or(false);
                }
                st.shuffle = info.IsShuffleActive().ok().and_then(|r| r.Value().ok()).unwrap_or(false);
                use windows::Media::MediaPlaybackAutoRepeatMode as R;
                st.repeat = match info.AutoRepeatMode().ok().and_then(|r| r.Value().ok()) {
                    Some(R::Track) => 1,
                    Some(R::List) => 2,
                    _ => 0,
                };
            }
            if let Ok(t) = s.GetTimelineProperties() {
                let pos = t.Position().map(|d| d.Duration).unwrap_or(0) as f64 / 1e7;
                let start = t.StartTime().map(|d| d.Duration).unwrap_or(0) as f64 / 1e7;
                let end = t.EndTime().map(|d| d.Duration).unwrap_or(0) as f64 / 1e7;
                st.dur = (end - start).max(0.0);
                st.pos = (pos - start).max(0.0);
                let upd = t.LastUpdatedTime().map(|d| d.UniversalTime).unwrap_or(0);
                st.at = if upd > 0 { (upd - 116_444_736_000_000_000) as f64 / 1e7 } else { crate::sys::unix_now() };
            }
            st.present = !st.title.is_empty();
            // elenco delle fonti, per passare dall'una all'altra
            if self.sessions.len() > 1 {
                let cur = s.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
                let cur_key = Self::key_of(&s);
                let list: Vec<(String, String, bool)> = self
                    .sessions
                    .iter()
                    .map(|(x, _)| {
                        let app = x.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default();
                        let playing = x.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok() == Some(GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing);
                        (app, Self::key_of(x), playing)
                    })
                    .collect();
                let sess: Vec<Session> = self.sessions.iter().map(|(x, _)| x.clone()).collect();
                for ((app, key, playing), sx) in list.into_iter().zip(sess) {
                    let title = key.split('\u{1}').nth(1).unwrap_or("").to_string();
                    let name = self.app_name(&app);
                    let sel = key == cur_key || (app == cur && key == cur_key);
                    let art = if sel { st.art.clone() } else { self.source_art(&sx, &key) };
                    st.sources.push((name, title, playing, sel, art));
                }
                // dimentica le copertine di brani che non ci sono più
                let live: std::collections::HashSet<String> = self.sessions.iter().map(|(x, _)| Self::key_of(x)).collect();
                self.src_art.retain(|k, _| live.contains(k));
            }
        }
        post(Ev::Media(st));
    }

    fn load_art(&self, r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<Art> {
        let stream = r.OpenReadAsync().ok()?.get().ok()?;
        let size = stream.Size().ok()? as u32;
        if size == 0 || size > 8_000_000 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream).ok()?;
        reader.LoadAsync(size).ok()?.get().ok()?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        self.decode(&bytes)
    }

    /// Decodifica, ritaglia al centro un quadrato e lo scala a ART_PX (BGRA premoltiplicato).
    fn decode(&self, bytes: &[u8]) -> Option<Art> {
        let wic = self.wic.as_ref()?;
        unsafe {
            let stream = wic.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let dec = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            let frame = dec.GetFrame(0).ok()?;
            let (mut w, mut h) = (0u32, 0u32);
            frame.GetSize(&mut w, &mut h).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            let side = w.min(h);
            let sw = (w as u64 * ART_PX as u64 / side as u64).max(ART_PX as u64) as u32;
            let sh = (h as u64 * ART_PX as u64 / side as u64).max(ART_PX as u64) as u32;
            let scaler = wic.CreateBitmapScaler().ok()?;
            scaler.Initialize(&frame, sw, sh, WICBitmapInterpolationModeFant).ok()?;
            let clip = wic.CreateBitmapClipper().ok()?;
            let rect = WICRect { X: ((sw - ART_PX) / 2) as i32, Y: ((sh - ART_PX) / 2) as i32, Width: ART_PX as i32, Height: ART_PX as i32 };
            clip.Initialize(&scaler, &rect).ok()?;
            let conv = wic.CreateFormatConverter().ok()?;
            conv.Initialize(&clip, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
            let mut px = vec![0u8; (ART_PX * ART_PX * 4) as usize];
            conv.CopyPixels(std::ptr::null(), ART_PX * 4, &mut px).ok()?;
            let accent = accent_of(&px);
            Some(Art { px, accent })
        }
    }
}

/// Colore dominante "vivo" della copertina, per barra di avanzamento ed equalizzatore.
fn accent_of(px: &[u8]) -> (f32, f32, f32) {
    let (mut r, mut g, mut b, mut wsum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for p in px.chunks_exact(16) {
        let (pb, pg, pr) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
        let mx = pr.max(pg).max(pb);
        let mn = pr.min(pg).min(pb);
        let sat = if mx > 0.0 { (mx - mn) / mx } else { 0.0 };
        let w = sat * sat * mx + 0.002;
        r += pr * w;
        g += pg * w;
        b += pb * w;
        wsum += w;
    }
    let (mut r, mut g, mut b) = (r / wsum, g / wsum, b / wsum);
    let mx = r.max(g).max(b);
    let mn = r.min(g).min(b);
    if mx < 0.05 || (mx - mn) / mx.max(0.001) < 0.18 {
        return (0.92, 0.92, 0.95);
    }
    // porta la luminosità a un livello ben visibile sul nero
    let k = 0.95 / mx;
    r = (r * k).min(1.0);
    g = (g * k).min(1.0);
    b = (b * k).min(1.0);
    (r, g, b)
}
