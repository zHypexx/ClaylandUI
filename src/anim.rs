//! Molle per animazioni fluide e un po' elastiche, calcolate sul tempo reale (non sui frame).

#[derive(Clone, Copy)]
pub struct Spring {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    stiffness: f32,
    damping: f32,
}

/// Scorrimento a tempo fisso: ogni nuovo obiettivo si raggiunge in `dur` secondi, partendo con la
/// velocità che c'era (niente strappi) e fermandosi netto alla fine, senza la "coda" lunga di una
/// molla, che all'ultimo si muove di un pixel ogni tanto e sembra andare a scatti.
#[derive(Clone, Copy)]
pub struct Glide {
    pub pos: f32,
    pub vel: f32,
    pub target: f32,
    from: f32,
    to: f32,
    v0: f32,
    t: f32,
    dur: f32,
}

impl Glide {
    pub fn new(v: f32, dur: f32) -> Glide {
        Glide { pos: v, vel: 0.0, target: v, from: v, to: v, v0: 0.0, t: dur, dur }
    }

    pub fn step(&mut self, dt: f32) {
        if self.target != self.to {
            // nuovo obiettivo (es. un altro scatto della rotellina): si riparte da dove si è
            self.from = self.pos;
            self.v0 = self.vel;
            self.to = self.target;
            self.t = 0.0;
        }
        if self.t >= self.dur {
            self.pos = self.to;
            self.vel = 0.0;
            return;
        }
        self.t = (self.t + dt.min(0.05)).min(self.dur);
        let d = self.dur;
        let u = self.t / d;
        let (u2, u3) = (u * u, u * u * u);
        // curva di Hermite: parte da (from, v0), arriva a (to, 0)
        let h00 = 2.0 * u3 - 3.0 * u2 + 1.0;
        let h10 = u3 - 2.0 * u2 + u;
        let h01 = -2.0 * u3 + 3.0 * u2;
        self.pos = h00 * self.from + h10 * d * self.v0 + h01 * self.to;
        let d00 = 6.0 * u2 - 6.0 * u;
        let d10 = 3.0 * u2 - 4.0 * u + 1.0;
        let d01 = -6.0 * u2 + 6.0 * u;
        self.vel = (d00 * self.from + d10 * d * self.v0 + d01 * self.to) / d;
    }

    pub fn settled(&self) -> bool {
        self.target == self.to && self.t >= self.dur
    }

    pub fn snap(&mut self) {
        self.pos = self.target;
        self.to = self.target;
        self.from = self.target;
        self.vel = 0.0;
        self.t = self.dur;
    }
}

impl Spring {
    pub fn new(v: f32, stiffness: f32, bounce: f32) -> Spring {
        // bounce 0 = criticamente smorzata; 0.2 = leggero rimbalzo
        let damping = 2.0 * stiffness.sqrt() * (1.0 - bounce);
        Spring { pos: v, vel: 0.0, target: v, stiffness, damping }
    }

    pub fn step(&mut self, dt: f32) {
        // passi piccoli e fissi: stabile anche se un frame arriva in ritardo
        let mut t = dt.min(0.05);
        while t > 0.0 {
            let h = t.min(1.0 / 240.0);
            let a = -self.stiffness * (self.pos - self.target) - self.damping * self.vel;
            self.vel += a * h;
            self.pos += self.vel * h;
            t -= h;
        }
    }

    pub fn settled(&self) -> bool {
        (self.pos - self.target).abs() < 0.05 && self.vel.abs() < 0.5
    }

    /// Cambia la "molla" senza toccare posizione e velocità.
    pub fn tune(&mut self, stiffness: f32, bounce: f32) {
        self.stiffness = stiffness;
        self.damping = 2.0 * stiffness.sqrt() * (1.0 - bounce);
    }

    pub fn snap(&mut self) {
        self.pos = self.target;
        self.vel = 0.0;
    }
}

/// Valore che va linearmente verso un obiettivo (per le dissolvenze).
#[derive(Clone, Copy)]
pub struct Fade {
    pub v: f32,
    pub target: f32,
    pub speed: f32,
    pub delay: f32,
}

impl Fade {
    pub fn new(v: f32, speed: f32) -> Fade {
        Fade { v, target: v, speed, delay: 0.0 }
    }
    pub fn go(&mut self, target: f32, delay: f32) {
        self.target = target;
        self.delay = delay;
    }
    pub fn step(&mut self, dt: f32) {
        if self.delay > 0.0 {
            self.delay -= dt;
            return;
        }
        let d = self.target - self.v;
        let s = self.speed * dt;
        if d.abs() <= s {
            self.v = self.target;
        } else {
            self.v += s * d.signum();
        }
    }
    pub fn settled(&self) -> bool {
        self.v == self.target
    }
}

/// Curva morbida per le dissolvenze.
pub fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
