//! Motore della voce: cambia tono (pitch) e timbro (formanti) in modo indipendente.
//!
//! Vocoder di fase a finestre sovrapposte: per ogni blocco si separa lo spettro in
//! "inviluppo" (il timbro, cioè le formanti della bocca/gola) ed "eccitazione" (le corde vocali).
//! L'eccitazione viene spostata del rapporto di tono, l'inviluppo del rapporto di timbro:
//! così una voce può diventare più grave *e* più "grande", non solo più lenta o veloce.
//!
//! Tutta la memoria è riservata in `Voice::new`: `tick` non alloca mai (gira nel thread audio).
use std::f32::consts::PI;

/// Regolazioni della voce. Tutto a zero = voce originale.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Params {
    /// tono in semitoni (−12..12)
    pub pitch: f32,
    /// timbro in semitoni (−12..12): negativo = gola più grande, positivo = più piccola
    pub formant: f32,
    /// voce metallica su una nota fissa
    pub robot: bool,
    /// quanto suona "da radio" (0..1)
    pub radio: f32,
    /// eco (0..1)
    pub echo: f32,
    /// volume in dB (−12..12)
    pub gain: f32,
}

impl Params {
    fn vocoder(&self) -> bool {
        self.robot || self.pitch.abs() > 0.01 || self.formant.abs() > 0.01
    }
    pub fn neutral(&self) -> bool {
        !self.vocoder() && self.radio < 0.005 && self.echo < 0.005 && self.gain.abs() < 0.05
    }
}

const fn pr(pitch: f32, formant: f32, robot: bool, radio: f32, echo: f32) -> Params {
    Params { pitch, formant, robot, radio, echo, gain: 0.0 }
}

/// Voci pronte.
pub const PRESETS: [(&str, Params); 7] = [
    ("Profonda", pr(-5.0, -2.5, false, 0.0, 0.0)),
    ("Acuta", pr(5.0, 2.5, false, 0.0, 0.0)),
    ("Bambino", pr(8.0, 4.5, false, 0.0, 0.0)),
    ("Gigante", pr(-9.0, -5.0, false, 0.0, 0.15)),
    ("Robot", pr(0.0, -0.5, true, 0.0, 0.0)),
    ("Radio", pr(0.0, 0.0, false, 1.0, 0.0)),
    ("Caverna", pr(-2.0, -1.0, false, 0.0, 0.7)),
];

fn ratio(st: f32) -> f32 {
    (st / 12.0).exp2()
}

/// Filtro biquadratico (forma diretta I trasposta).
#[derive(Clone, Copy, Default)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    z1: f32,
    z2: f32,
}

impl Biquad {
    fn new(sr: f32, f: f32, q: f32, high: bool) -> Biquad {
        let w = 2.0 * PI * f / sr;
        let (s, c) = w.sin_cos();
        let al = s / (2.0 * q);
        let a0 = 1.0 + al;
        let (b0, b1, b2) = if high { ((1.0 + c) / 2.0, -(1.0 + c), (1.0 + c) / 2.0) } else { ((1.0 - c) / 2.0, 1.0 - c, (1.0 - c) / 2.0) };
        Biquad { b0: b0 / a0, b1: b1 / a0, b2: b2 / a0, a1: -2.0 * c / a0, a2: (1.0 - al) / a0, z1: 0.0, z2: 0.0 }
    }
    #[inline]
    fn run(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.z1;
        self.z1 = self.b1 * x - self.a1 * y + self.z2;
        self.z2 = self.b2 * x - self.a2 * y;
        y
    }
}

/// FFT complessa radix-2, tabelle precalcolate.
struct Fft {
    n: usize,
    cos: Vec<f32>,
    sin: Vec<f32>,
    rev: Vec<u32>,
}

impl Fft {
    fn new(n: usize) -> Fft {
        let bits = n.trailing_zeros();
        let rev = (0..n as u32).map(|i| i.reverse_bits() >> (32 - bits)).collect();
        let cos = (0..n / 2).map(|i| (2.0 * std::f64::consts::PI * i as f64 / n as f64).cos() as f32).collect();
        let sin = (0..n / 2).map(|i| (2.0 * std::f64::consts::PI * i as f64 / n as f64).sin() as f32).collect();
        Fft { n, cos, sin, rev }
    }
    /// inverse = false: e^{-i}; true: e^{+i}. Nessuna normalizzazione.
    fn run(&self, re: &mut [f32], im: &mut [f32], inverse: bool) {
        let n = self.n;
        for i in 0..n {
            let j = self.rev[i] as usize;
            if j > i {
                re.swap(i, j);
                im.swap(i, j);
            }
        }
        let sg = if inverse { 1.0 } else { -1.0 };
        let mut len = 2;
        while len <= n {
            let half = len / 2;
            let step = n / len;
            let mut start = 0;
            while start < n {
                for k in 0..half {
                    let (c, s) = (self.cos[k * step], sg * self.sin[k * step]);
                    let a = start + k;
                    let b = a + half;
                    let tr = re[b] * c - im[b] * s;
                    let ti = re[b] * s + im[b] * c;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
                start += len;
            }
            len <<= 1;
        }
    }
}

pub struct Voice {
    sr: f32,
    n: usize,
    hop: usize,
    osamp: usize,
    fft: Fft,
    win: Vec<f32>,
    in_fifo: Vec<f32>,
    out_fifo: Vec<f32>,
    accum: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
    last_phase: Vec<f32>,
    sum_phase: Vec<f32>,
    mag: Vec<f32>,
    freq: Vec<f32>,
    env: Vec<f32>,
    tmp: Vec<f32>,
    syn_mag: Vec<f32>,
    syn_freq: Vec<f32>,
    rover: usize,
    norm: f32,
    p: Params,
    radio: [Biquad; 4],
    /// eco: linea di ritardo
    echo: Vec<f32>,
    echo_pos: usize,
    echo_len: usize,
    /// dissolvenza all'attivazione, per evitare clic
    fade: f32,
    /// guadagno che riporta l'energia del blocco a quella originale (liscio)
    gain: f32,
    /// livello medio di ingresso e uscita (per il controllo automatico del volume)
    lvl_in: f32,
    lvl_out: f32,
    agc: f32,
    agc_k: f32,
}

impl Voice {
    pub fn new(sr: f32) -> Voice {
        let n = if sr > 50000.0 { 2048 } else { 1024 };
        let osamp = 4;
        let hop = n / osamp;
        let bins = n / 2 + 1;
        let win: Vec<f32> = (0..n).map(|k| 0.5 - 0.5 * (2.0 * PI * k as f32 / n as f32).cos()).collect();
        // normalizzazione della sovrapposizione: somma media delle finestre²
        let ola = (0..hop).map(|o| (0..osamp).map(|k| win[k * hop + o] * win[k * hop + o]).sum::<f32>()).sum::<f32>() / hop as f32;
        Voice {
            sr,
            n,
            hop,
            osamp,
            fft: Fft::new(n),
            win,
            in_fifo: vec![0.0; n],
            out_fifo: vec![0.0; n],
            accum: vec![0.0; 2 * n],
            re: vec![0.0; n],
            im: vec![0.0; n],
            last_phase: vec![0.0; bins],
            sum_phase: vec![0.0; bins],
            mag: vec![0.0; bins],
            freq: vec![0.0; bins],
            env: vec![0.0; bins],
            tmp: vec![0.0; bins],
            syn_mag: vec![0.0; bins],
            syn_freq: vec![0.0; bins],
            rover: n - hop,
            norm: 1.0 / (n as f32 * ola),
            p: Params::default(),
            radio: [Biquad::default(); 4],
            echo: vec![0.0; (sr * 0.2) as usize + 1],
            echo_pos: 0,
            echo_len: (sr * 0.19) as usize,
            fade: 0.0,
            gain: 1.0,
            lvl_in: 0.0,
            lvl_out: 0.0,
            agc: 1.0,
            // costante di tempo ~0,4 s
            agc_k: 1.0 / (0.4 * sr),
        }
    }

    /// Ritardo introdotto, in campioni (0 se tono e timbro sono invariati).
    pub fn latency(&self) -> usize {
        if self.p.vocoder() {
            self.n - self.hop
        } else {
            0
        }
    }

    pub fn rate(&self) -> f32 {
        self.sr
    }

    pub fn params(&self) -> Params {
        self.p
    }

    /// Nuove regolazioni (nessuna allocazione). Si azzera lo stato solo quando si accende o
    /// spegne la parte che cambia tono e timbro: muovere un cursore non fa clic.
    pub fn set_params(&mut self, p: Params) {
        if p == self.p {
            return;
        }
        let was = self.p.vocoder() || !self.p.neutral();
        let restart = p.vocoder() != self.p.vocoder() || (!was && !p.neutral());
        self.p = p;
        if restart {
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        for v in [&mut self.in_fifo, &mut self.out_fifo, &mut self.accum, &mut self.last_phase, &mut self.sum_phase] {
            v.iter_mut().for_each(|x| *x = 0.0);
        }
        self.rover = self.n - self.hop;
        let sr = self.sr;
        self.radio = [Biquad::new(sr, 320.0, 0.707, true), Biquad::new(sr, 320.0, 0.707, true), Biquad::new(sr, 3200.0, 0.707, false), Biquad::new(sr, 3200.0, 0.707, false)];
        self.echo.iter_mut().for_each(|x| *x = 0.0);
        self.echo_pos = 0;
        self.fade = 0.0;
        self.gain = 1.0;
        self.lvl_in = 0.0;
        self.lvl_out = 0.0;
        self.agc = 1.0;
    }

    pub fn active(&self) -> bool {
        !self.p.neutral()
    }

    /// Elabora un campione.
    #[inline]
    pub fn tick(&mut self, x: f32) -> f32 {
        let p = self.p;
        if p.neutral() {
            return x;
        }
        if self.fade < 1.0 {
            self.fade = (self.fade + 1.0 / (0.03 * self.sr)).min(1.0);
        }
        let mut y = if p.vocoder() { self.shift(x, p) } else { x };
        if p.radio > 0.005 {
            let mut r = y;
            for f in self.radio.iter_mut() {
                r = f.run(r);
            }
            // distorsione morbida da altoparlantino
            let r = (r * 4.0).tanh() * 0.42;
            y += (r - y) * p.radio;
        }
        if p.echo > 0.005 {
            let d = self.echo[self.echo_pos];
            self.echo[self.echo_pos] = y + d * (0.2 + 0.4 * p.echo);
            self.echo_pos += 1;
            if self.echo_pos >= self.echo_len {
                self.echo_pos = 0;
            }
            y += d * 0.45 * p.echo;
        }
        if p.gain.abs() >= 0.05 {
            y *= (p.gain / 20.0 * std::f32::consts::LOG2_10).exp2();
        }
        y * self.fade
    }

    /// Tono e timbro (vocoder di fase).
    #[inline]
    fn shift(&mut self, x: f32, p: Params) -> f32 {
        let lat = self.n - self.hop;
        self.in_fifo[self.rover] = x;
        let y = self.out_fifo[self.rover - lat];
        self.rover += 1;
        if self.rover >= self.n {
            self.rover = lat;
            self.frame(p);
            // aggiorna il volume automatico una volta per blocco (costa poco)
            if self.lvl_out > 1e-10 && self.lvl_in > 1e-10 {
                let t = (self.lvl_in / self.lvl_out).sqrt().clamp(0.25, 8.0);
                self.agc += (t - self.agc) * 0.15;
            }
        }
        let k = self.agc_k;
        self.lvl_in += (x * x - self.lvl_in) * k;
        self.lvl_out += (y * y - self.lvl_out) * k;
        y * self.agc
    }

    fn frame(&mut self, p: Params) {
        let (pitch_r, formant_r) = (ratio(p.pitch), ratio(p.formant));
        let n = self.n;
        let half = n / 2;
        let hop = self.hop;
        let osamp = self.osamp as f32;
        let bin_hz = self.sr / n as f32;
        let expct = 2.0 * PI * hop as f32 / n as f32;
        for k in 0..n {
            self.re[k] = self.in_fifo[k] * self.win[k];
            self.im[k] = 0.0;
        }
        self.fft.run(&mut self.re, &mut self.im, false);
        // analisi: ampiezza e frequenza vera di ogni banda
        for k in 0..=half {
            let (r, i) = (self.re[k], self.im[k]);
            let mag = (r * r + i * i).sqrt();
            let ph = i.atan2(r);
            let mut d = ph - self.last_phase[k];
            self.last_phase[k] = ph;
            d -= k as f32 * expct;
            d -= 2.0 * PI * (d / (2.0 * PI)).round();
            self.mag[k] = mag;
            self.freq[k] = (k as f32 + d * osamp / (2.0 * PI)) * bin_hz;
        }
        // inviluppo (timbro): media mobile in scala logaritmica, larghezza ~ due armoniche
        let w = ((300.0 / bin_hz).ceil() as usize).max(2);
        for k in 0..=half {
            self.tmp[k] = fast_ln(self.mag[k] + 1e-9);
        }
        for pass in 0..2 {
            let (src, dst) = if pass == 0 { (&self.tmp, &mut self.env) } else { (&self.env, &mut self.tmp) };
            let mut acc = 0.0f32;
            let mut cnt = 0usize;
            // finestra scorrevole [k-w, k+w]
            for j in 0..=w.min(half) {
                acc += src[j];
                cnt += 1;
            }
            for k in 0..=half {
                dst[k] = acc / cnt as f32;
                let add = k + w + 1;
                if add <= half {
                    acc += src[add];
                    cnt += 1;
                }
                if k >= w {
                    acc -= src[k - w];
                    cnt -= 1;
                }
            }
        }
        // ora tmp = log-inviluppo liscio; env = inviluppo lineare
        for k in 0..=half {
            self.env[k] = fast_exp(self.tmp[k]);
        }
        // sintesi: eccitazione spostata di "pitch", inviluppo spostato di "formant"
        self.syn_mag.iter_mut().for_each(|v| *v = 0.0);
        self.syn_freq.iter_mut().for_each(|v| *v = 0.0);
        if p.robot {
            for k in 0..=half {
                self.syn_mag[k] = self.mag[k] / self.env[k];
            }
        } else {
            for k in 0..=half {
                let idx = (k as f32 * pitch_r).round() as usize;
                if idx <= half {
                    self.syn_mag[idx] += self.mag[k] / self.env[k];
                    self.syn_freq[idx] = self.freq[k] * pitch_r;
                }
            }
        }
        let mut e_in = 0.0f32;
        let mut e_out = 0.0f32;
        for k in 0..=half {
            e_in += self.mag[k] * self.mag[k];
        }
        for k in 0..=half {
            let src = k as f32 / formant_r;
            let i0 = src as usize;
            let e = if i0 < half {
                let f = src - i0 as f32;
                // interpolazione nel dominio logaritmico: formanti più naturali
                fast_exp(self.tmp[i0] * (1.0 - f) + self.tmp[i0 + 1] * f)
            } else {
                0.0
            };
            let mag = self.syn_mag[k] * e;
            e_out += mag * mag;
            let ph = if p.robot {
                // fase ferma: la voce diventa una nota fissa (sr / hop), metallica
                0.0
            } else {
                let mut d = self.syn_freq[k] / bin_hz - k as f32;
                d = 2.0 * PI * d / osamp;
                d += k as f32 * expct;
                self.sum_phase[k] += d;
                // tiene la fase piccola: niente perdita di precisione nel tempo
                self.sum_phase[k] -= 2.0 * PI * (self.sum_phase[k] / (2.0 * PI)).round();
                self.sum_phase[k]
            };
            let (s, c) = ph.sin_cos();
            self.re[k] = mag * c;
            self.im[k] = mag * s;
        }
        // stesso volume dell'originale: guadagno per blocco, ammorbidito
        let target = if e_out > 1e-12 { (e_in / e_out).sqrt().clamp(0.25, 4.0) } else { self.gain };
        self.gain += (target - self.gain) * 0.3;
        let g = self.gain;
        for k in 0..=half {
            self.re[k] *= g;
            self.im[k] *= g;
        }
        // simmetria hermitiana: uscita reale
        for k in half + 1..n {
            self.re[k] = self.re[n - k];
            self.im[k] = -self.im[n - k];
        }
        self.fft.run(&mut self.re, &mut self.im, true);
        let norm = self.norm;
        for k in 0..n {
            self.accum[k] += self.win[k] * self.re[k] * norm;
        }
        self.out_fifo[..hop].copy_from_slice(&self.accum[..hop]);
        self.accum.copy_within(hop..2 * n, 0);
        for v in &mut self.accum[2 * n - hop..] {
            *v = 0.0;
        }
        self.in_fifo.copy_within(hop..n, 0);
    }
}

/// ln veloce (errore ~1e-4): basta per l'inviluppo.
#[inline]
fn fast_ln(x: f32) -> f32 {
    let bits = x.to_bits();
    let e = ((bits >> 23) & 0xff) as f32 - 127.0;
    let m = f32::from_bits((bits & 0x007f_ffff) | 0x3f80_0000) - 1.0;
    // ln(1+m) su [0,1)
    let p = m * (0.999_747_2 + m * (-0.491_486_15 + m * (0.287_088_7 + m * (-0.130_918_8 + m * 0.030_549_08))));
    e * std::f32::consts::LN_2 + p
}

/// exp veloce (errore relativo ~1e-4).
#[inline]
fn fast_exp(x: f32) -> f32 {
    let x = x.clamp(-80.0, 80.0);
    let t = x * std::f32::consts::LOG2_E;
    let i = t.floor();
    let f = t - i;
    // 2^f su [0,1)
    let p = 1.0 + f * (0.693_147_2 + f * (0.240_226_5 + f * (0.055_504_11 + f * (0.009_618_13 + f * 0.001_333_55))));
    f32::from_bits(((i as i32 + 127) as u32) << 23) * p
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vocale sintetica: impulsi glottali a `f0` filtrati da tre formanti (A: 700, 1220, 2600 Hz).
    fn vowel(sr: f32, f0: f32, secs: f32) -> Vec<f32> {
        let n = (sr * secs) as usize;
        let mut src = vec![0.0f32; n];
        let mut ph = 0.0f32;
        for (i, s) in src.iter_mut().enumerate() {
            let vib = 1.0 + 0.01 * (2.0 * PI * 5.0 * i as f32 / sr).sin();
            ph += f0 * vib / sr;
            if ph >= 1.0 {
                ph -= 1.0;
                *s = 1.0;
            }
        }
        let mut out = vec![0.0f32; n];
        for (f, bw, g) in [(700.0f32, 110.0f32, 1.0f32), (1220.0, 120.0, 0.5), (2600.0, 160.0, 0.25)] {
            let r = (-PI * bw / sr).exp();
            let a1 = -2.0 * r * (2.0 * PI * f / sr).cos();
            let a2 = r * r;
            let (mut y1, mut y2) = (0.0f32, 0.0f32);
            for i in 0..n {
                let y = src[i] - a1 * y1 - a2 * y2;
                y2 = y1;
                y1 = y;
                out[i] += g * y * (1.0 - r);
            }
        }
        let peak = out.iter().fold(0.0f32, |m, v| m.max(v.abs()));
        out.iter().map(|v| v / peak * 0.5).collect()
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    /// Frequenza fondamentale per autocorrelazione (60-600 Hz).
    fn f0(x: &[f32], sr: f32) -> f32 {
        let (lo, hi) = ((sr / 600.0) as usize, (sr / 60.0) as usize);
        let e0: f32 = x.iter().map(|v| v * v).sum();
        let mut best = (0usize, 0.0f32);
        let mut r = vec![0.0f32; hi + 2];
        for lag in lo..=hi + 1 {
            r[lag] = x[..x.len() - lag].iter().zip(&x[lag..]).map(|(a, b)| a * b).sum::<f32>() / e0;
        }
        // primo picco forte (evita gli errori d'ottava)
        let max = r[lo..=hi].iter().cloned().fold(0.0, f32::max);
        for lag in lo + 1..=hi {
            if r[lag] > r[lag - 1] && r[lag] >= r[lag + 1] && r[lag] > 0.8 * max {
                best = (lag, r[lag]);
                break;
            }
        }
        sr / best.0 as f32
    }

    /// Centroide spettrale (Hz): sale/scende con le formanti.
    fn centroid(x: &[f32], sr: f32) -> f32 {
        let n = 4096;
        let fft = Fft::new(n);
        let (mut num, mut den) = (0.0f64, 0.0f64);
        let mut start = 0;
        while start + n <= x.len() {
            let mut re: Vec<f32> = (0..n).map(|k| x[start + k] * (0.5 - 0.5 * (2.0 * PI * k as f32 / n as f32).cos())).collect();
            let mut im = vec![0.0; n];
            fft.run(&mut re, &mut im, false);
            for k in 1..n / 2 {
                let m = (re[k] * re[k] + im[k] * im[k]).sqrt() as f64;
                num += m * k as f64 * sr as f64 / n as f64;
                den += m;
            }
            start += n;
        }
        (num / den) as f32
    }

    fn run(preset: u32, x: &[f32], sr: f32) -> Vec<f32> {
        let mut v = Voice::new(sr);
        if preset > 0 {
            v.set_params(PRESETS[preset as usize - 1].1);
        }
        x.iter().map(|&s| v.tick(s)).collect()
    }

    fn name(preset: u32) -> &'static str {
        PRESETS[preset as usize - 1].0
    }

    fn save_wav(path: &str, x: &[f32], sr: u32) {
        let mut b = Vec::new();
        let data = x.len() as u32 * 2;
        b.extend_from_slice(b"RIFF");
        b.extend_from_slice(&(36 + data).to_le_bytes());
        b.extend_from_slice(b"WAVEfmt ");
        b.extend_from_slice(&16u32.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&sr.to_le_bytes());
        b.extend_from_slice(&(sr * 2).to_le_bytes());
        b.extend_from_slice(&2u16.to_le_bytes());
        b.extend_from_slice(&16u16.to_le_bytes());
        b.extend_from_slice(b"data");
        b.extend_from_slice(&data.to_le_bytes());
        for v in x {
            b.extend_from_slice(&((v.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
        }
        let _ = std::fs::write(path, b);
    }

    #[test]
    fn matematica_veloce() {
        for i in 1..2000 {
            let x = i as f32 * 0.37e-3 * (i as f32);
            assert!((fast_ln(x) - x.ln()).abs() < 2e-3, "ln {x}");
            let y = (i as f32 - 1000.0) * 0.02;
            assert!((fast_exp(y) / y.exp() - 1.0).abs() < 2e-3, "exp {y}");
        }
    }

    #[test]
    fn spento_identico() {
        let x = vowel(48000.0, 120.0, 0.5);
        assert_eq!(run(0, &x, 48000.0), x);
    }

    #[test]
    fn tono_timbro_volume() {
        for sr in [44100.0f32, 48000.0, 96000.0] {
            let x = vowel(sr, 130.0, 2.0);
            let skip = (sr * 0.3) as usize;
            let (f_in, c_in, r_in) = (f0(&x[skip..], sr), centroid(&x[skip..], sr), rms(&x[skip..]));
            for preset in 1..=4u32 {
                let p = PRESETS[preset as usize - 1].1;
                let p = Params { pitch: ratio(p.pitch), formant: ratio(p.formant), ..p };
                let y = run(preset, &x, sr);
                assert!(y.iter().all(|v| v.is_finite()));
                let y = &y[skip..];
                let (f_out, c_out, r_out) = (f0(y, sr), centroid(y, sr), rms(y));
                let fr = f_out / f_in;
                let cr = c_out / c_in;
                println!("{sr} {}: tono {:.3} (voluto {:.2})  timbro {:.3} (voluto {:.2})  volume {:.2}", name(preset), fr, p.pitch, cr, p.formant, r_out / r_in);
                assert!((fr / p.pitch - 1.0).abs() < 0.06, "tono sbagliato");
                // il centroide segue le formanti (non esattamente: conta anche il tono)
                assert!((cr - 1.0).signum() == (p.formant - 1.0).signum(), "timbro nella direzione sbagliata");
                // Gigante ha anche un po' d'eco
                assert!((0.7..1.5).contains(&(r_out / r_in)), "volume fuori scala");
                if sr == 48000.0 {
                    let dir = std::env::var("DI_WAV_DIR").unwrap_or_default();
                    if !dir.is_empty() {
                        save_wav(&format!("{dir}/{}.wav", name(preset)), y, sr as u32);
                    }
                }
            }
            for preset in 5..=7u32 {
                let y = run(preset, &x, sr);
                assert!(y.iter().all(|v| v.is_finite() && v.abs() <= 2.0));
                let r = rms(&y[skip..]) / r_in;
                println!("{sr} {}: volume {:.2}", name(preset), r);
                assert!((0.5..2.0).contains(&r));
            }
            if sr == 48000.0 {
                let y = run(5, &x, sr);
                let f = f0(&y[skip..], sr);
                println!("robot: nota {f:.0} Hz");
                let dir = std::env::var("DI_WAV_DIR").unwrap_or_default();
                if !dir.is_empty() {
                    save_wav(&format!("{dir}/Originale.wav"), &x[skip..], sr as u32);
                    save_wav(&format!("{dir}/Robot.wav"), &y[skip..], sr as u32);
                    save_wav(&format!("{dir}/Radio.wav"), &run(6, &x, sr)[skip..], sr as u32);
                    save_wav(&format!("{dir}/Caverna.wav"), &run(7, &x, sr)[skip..], sr as u32);
                }
            }
        }
    }

    /// Muovere il cursore del tono mentre si parla: niente salti né valori strani.
    #[test]
    fn cursori_dal_vivo() {
        let sr = 48000.0;
        let x = vowel(sr, 140.0, 3.0);
        let mut v = Voice::new(sr);
        let mut out = Vec::new();
        for (i, &s) in x.iter().enumerate() {
            if i % 4800 == 0 {
                let t = i as f32 / x.len() as f32;
                v.set_params(Params { pitch: -8.0 + 16.0 * t, formant: 4.0 - 8.0 * t, radio: t, echo: 1.0 - t, gain: 3.0, robot: false });
            }
            out.push(v.tick(s));
        }
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 4.0));
        // spegnendo tutto torna identico
        v.set_params(Params::default());
        assert_eq!(v.tick(0.25), 0.25);
    }

    #[test]
    fn velocita() {
        let sr = 48000.0;
        let x = vowel(sr, 120.0, 10.0);
        let mut v = Voice::new(sr);
        v.set_params(Params { echo: 0.5, radio: 0.5, ..PRESETS[3].1 });
        let t = std::time::Instant::now();
        let mut acc = 0.0;
        for &s in &x {
            acc += v.tick(s);
        }
        let el = t.elapsed().as_secs_f64();
        println!("10 s di audio in {:.1} ms ({:.2}% di un core) {acc}", el * 1000.0, el / 10.0 * 100.0);
    }
}
