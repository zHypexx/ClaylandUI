//! Installazione a passi, in una finestra quadrata:
//! Benvenuto → Per chi → Opzioni → Riepilogo → installazione → fatto.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::core::w;
use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

use crate::gfx::*;
use crate::svg::Ic;
use crate::sys;
use crate::ui::*;

const W: f32 = 600.0;
const H: f32 = 600.0;
const PAD: f32 = 40.0;

const ID_ME: u32 = 1;
const ID_ALL: u32 = 2;
const ID_AUTO: u32 = 3;
const ID_DOCK: u32 = 4;
const ID_DESK: u32 = 5;
const ID_NEXT: u32 = 10;
const ID_BACK: u32 = 11;
const ID_TRY: u32 = 12;
const ID_DONE: u32 = 13;
const ID_RETRY: u32 = 14;
const ID_CLOSE: u32 = 15;

#[derive(PartialEq, Clone, Copy, PartialOrd)]
enum Page {
    Welcome,
    Who,
    Options,
    Summary,
    Working,
    Done,
    Failed,
}

const STEPS: [(Page, &str); 4] = [(Page::Welcome, "Benvenuto"), (Page::Who, "Per chi"), (Page::Options, "Opzioni"), (Page::Summary, "Riepilogo")];

struct Setup {
    page: Page,
    changed: Instant,
    forward: bool,
    all: bool,
    autostart: bool,
    dock: bool,
    desktop: bool,
    update: Option<bool>,
    result: Arc<Mutex<Option<Result<(), String>>>>,
    error: String,
    choice: Arc<Mutex<sys::Choice>>,
}

/// Mostra l'installazione. Restituisce Run se l'utente vuole provarla senza installare.
pub fn run() -> sys::Choice {
    let update = sys::installed_mode();
    let choice = Arc::new(Mutex::new(sys::Choice::Quit));
    let page = match std::env::var("DI_SETUP_PAGE").ok().as_deref() {
        Some("1") => Page::Who,
        Some("2") => Page::Options,
        Some("3") => Page::Summary,
        Some("4") => Page::Done,
        _ => Page::Welcome,
    };
    let s = Setup {
        page,
        changed: Instant::now() - std::time::Duration::from_secs(5),
        forward: true,
        all: update.unwrap_or(false),
        autostart: true,
        dock: crate::cfg::get().dock,
        desktop: false,
        update,
        result: Arc::new(Mutex::new(None)),
        error: String::new(),
        choice: choice.clone(),
    };
    crate::ui::run(w!("ClaylandUISetup"), Box::new(s));
    let c = std::mem::replace(&mut *choice.lock().unwrap(), sys::Choice::Quit);
    c
}

impl Setup {
    fn go(&mut self, p: Page) {
        self.forward = p > self.page;
        self.page = p;
        self.changed = Instant::now();
    }

    fn start(&mut self) {
        self.go(Page::Working);
        *self.result.lock().unwrap() = None;
        let (all, autostart, desktop) = (self.all, self.autostart, self.desktop);
        let res = self.result.clone();
        std::thread::spawn(move || {
            let _ = unsafe { windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED) };
            let r = if all {
                let mut args = String::from("--install-all");
                if autostart {
                    args += " --autostart";
                }
                if desktop {
                    args += " --desktop";
                }
                match sys::run_elevated(&args) {
                    Ok(0) => {
                        // niente doppioni: via l'eventuale installazione "solo per me"
                        sys::remove_user_install();
                        Ok(())
                    }
                    Ok(c) => Err(format!("L'installazione non è riuscita (codice {c}).")),
                    Err(None) => Err("Serve il permesso di amministratore per installare per tutti gli utenti. Puoi anche tornare indietro e scegliere \"Solo per me\".".into()),
                    Err(Some(e)) => Err(format!("Non riesco ad avviare l'installazione: {e}")),
                }
            } else {
                sys::install_files(false, autostart, desktop)
            };
            *res.lock().unwrap() = Some(r);
        });
    }

    fn finish(&mut self) {
        let mut c = crate::cfg::get();
        c.dock = self.dock;
        crate::cfg::save(&c);
        sys::launch_installed(self.all);
    }

    /// Passi in alto: pallini numerati collegati da una linea.
    fn draw_steps(&self, u: &mut Ui) {
        let cur = STEPS.iter().position(|(p, _)| *p == self.page).unwrap_or(3);
        let n = STEPS.len();
        let span = W - 2.0 * PAD - 60.0;
        let x0 = PAD + 30.0;
        let y = 34.0;
        let a = u.accent;
        for i in 0..n - 1 {
            let xa = x0 + span * i as f32 / (n - 1) as f32;
            let xb = x0 + span * (i + 1) as f32 / (n - 1) as f32;
            let c = if i < cur { a } else { Col(1.0, 1.0, 1.0, 0.12) };
            u.g().fill_rr(Rc::new(xa + 14.0, y - 1.0, xb - xa - 28.0, 2.0), 1.0, c);
        }
        for (i, (_, label)) in STEPS.iter().enumerate() {
            let cx = x0 + span * i as f32 / (n - 1) as f32;
            let done = i < cur;
            let on = i == cur;
            if on {
                u.g().circle(cx, y, 14.0, Col(a.0, a.1, a.2, 0.25));
            }
            u.g().circle(cx, y, 11.0, if done || on { a } else { Col(1.0, 1.0, 1.0, 0.1) });
            if done {
                u.icon(Ic::Check, 13.0, Rc::new(cx - 7.0, y - 7.0, 14.0, 14.0), on_accent(a));
            } else {
                u.text(&(i + 1).to_string(), 11.5, 700, cx - 11.0, y - 11.0, 22.0, 22.0, Al::C, if on { on_accent(a) } else { MUTED });
            }
            u.text(label, 11.5, if on { 700 } else { 500 }, cx - 50.0, y + 16.0, 100.0, 18.0, Al::C, if on { FG } else { MUTED });
        }
    }

    fn header(&self, u: &mut Ui, y: f32, title: &str, sub: &str) {
        u.text(title, 24.0, 700, PAD, y, W - 2.0 * PAD, 34.0, Al::L, FG);
        let h = u.wrap_h(sub, 13.5, 400, W - 2.0 * PAD);
        u.wrap(sub, 13.5, 400, PAD, y + 40.0, W - 2.0 * PAD, MUTED);
        let _ = h;
    }

    fn footer(&mut self, u: &mut Ui, back: bool, next: &str, shield: bool) {
        let by = H - 72.0;
        u.g().fill_rr(Rc::new(0.0, by - 20.0, W, 1.0), 0.0, LINE);
        if back {
            u.button(ID_BACK, Rc::new(PAD, by, 120.0, 40.0), "Indietro", false, true);
        } else {
            u.button(ID_TRY, Rc::new(PAD, by, 200.0, 40.0), "Prova senza installare", false, true);
        }
        let bw = (u.measure(next, 14.0, 600) + 56.0 + if shield { 22.0 } else { 0.0 }).max(130.0);
        let br = Rc::new(W - PAD - bw, by, bw, 40.0);
        u.button(ID_NEXT, br, next, true, true);
        if shield {
            u.icon(Ic::Shield, 15.0, Rc::new(br.x + 20.0, br.y, 16.0, br.h), on_accent(u.accent));
        }
    }

    fn draw_page(&mut self, u: &mut Ui) {
        let top = 96.0;
        match self.page {
            Page::Welcome => {
                u.island_logo(W / 2.0, top + 26.0, 1.45);
                let t = if self.update.is_some() { "Aggiorna ClaylandUI" } else { "Ti diamo il benvenuto" };
                u.text(t, 26.0, 700, 0.0, top + 112.0, W, 36.0, Al::C, FG);
                let lines: [&str; 2] = match self.update {
                    Some(_) => ["È già installata su questo PC: in pochi passi la aggiorni", "a questa versione, tenendo le tue impostazioni."],
                    None => ["Un'isola in cima allo schermo con musica, volume, rete,", "Bluetooth e app in background. E, se vuoi, una barra nuova."],
                };
                for (i, l) in lines.iter().enumerate() {
                    u.text(l, 14.0, 400, 0.0, top + 158.0 + i as f32 * 22.0, W, 22.0, Al::C, MUTED);
                }
                let h = 44.0;
                // tre punti di forza
                let y = top + 172.0 + h + 18.0;
                let feats = [(Ic::Music, "Musica e volume"), (Ic::Bluetooth, "Rete e Bluetooth"), (Ic::Taskbar, "Barra nuova")];
                let fw = (W - 2.0 * PAD - 24.0) / 3.0;
                for (i, (ic, l)) in feats.iter().enumerate() {
                    let r = Rc::new(PAD + i as f32 * (fw + 12.0), y, fw, 78.0);
                    u.card(r);
                    u.icon(*ic, 22.0, Rc::new(r.x, r.y + 12.0, r.w, 28.0), u.accent);
                    u.text(l, 12.5, 600, r.x, r.y + 46.0, r.w, 20.0, Al::C, FG);
                }
                self.footer(u, false, "Inizia", false);
            }
            Page::Who => {
                self.header(u, top, "Per chi la installi?", "Puoi installarla solo nel tuo account oppure per tutti gli account di questo PC.");
                let all = self.all;
                let cw = W - 2.0 * PAD;
                u.choice_card(ID_ME, Rc::new(PAD, top + 86.0, cw, 96.0), Ic::User, "Solo per me", "Nel tuo account. Non servono permessi di amministratore.", !all);
                u.choice_card(ID_ALL, Rc::new(PAD, top + 194.0, cw, 96.0), Ic::Users, "Per tutti gli utenti", "Per ogni account del PC. Windows chiederà il permesso di amministratore.", all);
                let path = sys::install_dir_for(all);
                u.icon(Ic::Computer, 14.0, Rc::new(PAD + 2.0, top + 304.0, 16.0, 18.0), MUTED);
                u.text(&format!("Cartella: {}", path.display()), 12.0, 400, PAD + 24.0, top + 304.0, cw - 24.0, 18.0, Al::L, MUTED);
                if self.update == Some(true) && !all {
                    u.text("C'è già un'installazione per tutti gli utenti: resterà anche quella.", 12.0, 600, PAD, top + 328.0, cw, 18.0, Al::L, Col(0.98, 0.8, 0.27, 1.0));
                }
                self.footer(u, true, "Avanti", false);
            }
            Page::Options => {
                self.header(u, top, "Scegli le opzioni", "Potrai cambiarle quando vuoi dalle Impostazioni.");
                let rows: [(u32, Ic, &str, &str, bool); 3] = [
                    (ID_AUTO, Ic::Pill, "Avvio con Windows", "Parte da sola all'accensione del PC", self.autostart),
                    (ID_DOCK, Ic::Taskbar, "Barra delle applicazioni", "Al posto di quella di Windows, in basso al centro", self.dock),
                    (ID_DESK, Ic::Computer, "Collegamento sul desktop", "Un'icona per aprire le Impostazioni dal desktop", self.desktop),
                ];
                let w = W - 2.0 * PAD;
                for (i, (id, ic, title, desc, on)) in rows.iter().enumerate() {
                    let r = Rc::new(PAD, top + 86.0 + i as f32 * 80.0, w, 68.0);
                    let hv = u.hover(*id + 100);
                    u.card(r);
                    if hv > 0.0 {
                        u.g().fill_rr(r, 10.0, Col(1.0, 1.0, 1.0, 0.03 * hv));
                    }
                    let ib = Rc::new(r.x + 16.0, r.y + 16.0, 36.0, 36.0);
                    u.g().fill_rr(ib, 10.0, Col(1.0, 1.0, 1.0, 0.07));
                    u.icon(*ic, 19.0, ib, if *on { u.accent } else { FG.a(0.85) });
                    u.text(title, 14.5, 600, r.x + 66.0, r.y + 14.0, w - 150.0, 20.0, Al::L, FG);
                    u.text(desc, 12.5, 400, r.x + 66.0, r.y + 36.0, w - 150.0, 18.0, Al::L, MUTED);
                    u.zone(Rc::new(r.x, r.y, r.w - 70.0, r.h), *id + 100);
                    u.toggle(*id, r.x + r.w - 18.0, r.y + r.h / 2.0, *on);
                }
                self.footer(u, true, "Avanti", false);
            }
            Page::Summary => {
                let verb = if self.update.is_some() { "aggiornare" } else { "installare" };
                self.header(u, top, "Tutto pronto", &format!("Controlla le scelte e premi \"{}\".", if self.update.is_some() { "Aggiorna" } else { "Installa" }));
                let _ = verb;
                let yes = |b: bool| if b { "Sì" } else { "No" };
                let path = sys::install_dir_for(self.all).display().to_string();
                let rows: [(Ic, &str, String); 5] = [
                    (if self.all { Ic::Users } else { Ic::User }, "Installata per", if self.all { "Tutti gli utenti".into() } else { "Solo per me".into() }),
                    (Ic::Computer, "Cartella", path),
                    (Ic::Pill, "Avvio con Windows", yes(self.autostart).into()),
                    (Ic::Taskbar, "Barra delle applicazioni", yes(self.dock).into()),
                    (Ic::Computer, "Collegamento sul desktop", yes(self.desktop).into()),
                ];
                let w = W - 2.0 * PAD;
                let card = Rc::new(PAD, top + 86.0, w, rows.len() as f32 * 48.0);
                u.card(card);
                for (i, (ic, k, v)) in rows.iter().enumerate() {
                    let y = card.y + i as f32 * 48.0;
                    if i > 0 {
                        u.g().fill_rr(Rc::new(card.x + 16.0, y, w - 32.0, 1.0), 0.0, LINE);
                    }
                    u.icon(*ic, 16.0, Rc::new(card.x + 16.0, y, 20.0, 48.0), MUTED);
                    u.text(k, 13.5, 500, card.x + 48.0, y, 190.0, 48.0, Al::L, MUTED);
                    u.text(v, 13.5, 600, card.x + 230.0, y, w - 246.0, 48.0, Al::R, FG);
                }
                let label = if self.update.is_some() { "Aggiorna" } else { "Installa" };
                self.footer(u, true, label, self.all);
            }
            Page::Working => {
                u.island_logo(W / 2.0, 170.0, 1.3);
                u.text("Installazione in corso…", 22.0, 700, 0.0, 250.0, W, 34.0, Al::C, FG);
                let msg = if self.all { "Se Windows chiede il permesso di amministratore, rispondi Sì." } else { "Ci vuole solo un attimo." };
                u.text(msg, 13.5, 400, 0.0, 286.0, W, 22.0, Al::C, MUTED);
                let bar = Rc::new(120.0, 336.0, W - 240.0, 6.0);
                u.g().fill_rr(bar, 3.0, Col(1.0, 1.0, 1.0, 0.1));
                let p = (u.t * 0.8).fract();
                let seg = bar.w * 0.3;
                let x0 = bar.x - seg + p * (bar.w + seg);
                let (a, b) = (x0.max(bar.x), (x0 + seg).min(bar.x + bar.w));
                if b > a {
                    u.g().fill_rr(Rc::new(a, bar.y, b - a, bar.h), 3.0, u.accent);
                }
                u.keep_animating();
            }
            Page::Done => {
                let cx = W / 2.0;
                let c = Rc::new(cx - 38.0, 130.0, 76.0, 76.0);
                u.g().circle(cx, c.y + 38.0, 50.0, Col(u.accent.0, u.accent.1, u.accent.2, 0.15));
                u.g().circle(cx, c.y + 38.0, 38.0, u.accent);
                u.icon(Ic::Check, 42.0, c, on_accent(u.accent));
                let t = if self.update.is_some() { "Aggiornamento completato" } else { "Installazione completata" };
                u.text(t, 24.0, 700, 0.0, 240.0, W, 34.0, Al::C, FG);
                let mut y = 288.0;
                for line in ["L'isola è già in cima allo schermo.", "Per personalizzarla: tasto destro sull'isola > Impostazioni,", "oppure cerca \"Impostazioni ClaylandUI\" nel menu Start."] {
                    u.text(line, 13.5, 400, 0.0, y, W, 22.0, Al::C, MUTED);
                    y += 22.0;
                }
                u.button(ID_DONE, Rc::new(cx - 70.0, H - 72.0, 140.0, 40.0), "Fine", true, true);
            }
            Page::Failed => {
                let cx = W / 2.0;
                u.g().circle(cx, 168.0, 38.0, Col(0.97, 0.44, 0.44, 1.0));
                u.text("!", 42.0, 700, cx - 38.0, 130.0, 76.0, 76.0, Al::C, Col::WHITE);
                u.text("Installazione non riuscita", 24.0, 700, 0.0, 240.0, W, 34.0, Al::C, FG);
                let tw = W - 2.0 * PAD - 40.0;
                let e = self.error.clone();
                let ew = u.measure(&e, 13.5, 400).min(tw);
                u.wrap(&e, 13.5, 400, cx - ew / 2.0, 288.0, tw, MUTED);
                u.button(ID_CLOSE, Rc::new(cx - 150.0, H - 72.0, 140.0, 40.0), "Chiudi", false, true);
                u.button(ID_RETRY, Rc::new(cx + 10.0, H - 72.0, 140.0, 40.0), "Riprova", true, true);
            }
        }
    }
}

impl Screen for Setup {
    fn size(&self) -> (f32, f32) {
        (W, H)
    }

    fn title(&self) -> String {
        if self.update.is_some() { "Aggiorna ClaylandUI" } else { "Installa ClaylandUI" }.into()
    }

    fn tick(&mut self, u: &mut Ui) {
        if self.page != Page::Working {
            return;
        }
        let r = self.result.lock().unwrap().take();
        match r {
            Some(Ok(())) => {
                self.finish();
                self.go(Page::Done);
                u.redraw();
            }
            Some(Err(e)) => {
                self.error = e;
                self.go(Page::Failed);
                u.redraw();
            }
            None => {}
        }
    }

    fn click(&mut self, id: u32, u: &mut Ui) {
        match id {
            ID_ME => self.all = false,
            ID_ALL => self.all = true,
            ID_AUTO | 103 => self.autostart = !self.autostart,
            ID_DOCK | 104 => self.dock = !self.dock,
            ID_DESK | 105 => self.desktop = !self.desktop,
            ID_NEXT => match self.page {
                Page::Welcome => self.go(Page::Who),
                Page::Who => self.go(Page::Options),
                Page::Options => self.go(Page::Summary),
                Page::Summary => self.start(),
                _ => {}
            },
            ID_BACK => match self.page {
                Page::Who => self.go(Page::Welcome),
                Page::Options => self.go(Page::Who),
                Page::Summary => self.go(Page::Options),
                _ => {}
            },
            ID_RETRY => self.go(Page::Who),
            ID_TRY => {
                *self.choice.lock().unwrap() = sys::Choice::Run;
                unsafe {
                    let _ = DestroyWindow(u.hwnd);
                }
            }
            ID_DONE | ID_CLOSE => unsafe {
                let _ = DestroyWindow(u.hwnd);
            },
            _ => {}
        }
        u.redraw();
    }

    fn draw(&mut self, u: &mut Ui) {
        if self.page <= Page::Summary {
            self.draw_steps(u);
        }
        // passaggio fra i passi: il contenuto scivola ed entra in dissolvenza
        let t = (self.changed.elapsed().as_secs_f32() / 0.28).min(1.0);
        let e = 1.0 - (1.0 - t).powi(3);
        let dx = (1.0 - e) * if self.forward { 28.0 } else { -28.0 };
        let layered = t < 1.0 && u.g().push_clip(Rc::new(-100.0, 70.0, W + 200.0, H), 0.0, e);
        if layered {
            unsafe {
                u.g().dc.SetTransform(&windows::Foundation::Numerics::Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: dx, M32: 0.0 });
            }
            u.keep_animating();
        }
        self.draw_page(u);
        if layered {
            unsafe {
                u.g().dc.SetTransform(&windows::Foundation::Numerics::Matrix3x2 { M11: 1.0, M12: 0.0, M21: 0.0, M22: 1.0, M31: 0.0, M32: 0.0 });
            }
            u.g().pop_clip();
        }
    }
}
