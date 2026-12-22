// Écho : le micro capte le son du casque ou des enceintes. On apprend comment ce son
// lui arrive (filtre adaptatif NLMS, calculé à 16 kHz pour rester léger), puis on le retire.

use std::collections::VecDeque;

const TAPS: usize = 1024; // 64 ms à 16 kHz
const HALF: usize = 24;
/// Retard ajouté, en échantillons à 48 kHz : un filtre à l'aller, un au retour.
pub const DELAY: usize = 2 * HALF;

/// Passe-bas à 7 kHz, pour passer de 48 à 16 kHz et revenir.
fn low_pass() -> [f32; 2 * HALF + 1] {
    let mut h = [0.0; 2 * HALF + 1];
    for (i, v) in h.iter_mut().enumerate() {
        let x = i as f32 - HALF as f32;
        let sinc = if x == 0.0 { 1.0 } else { (std::f32::consts::PI * x * 7.0 / 24.0).sin() / (std::f32::consts::PI * x * 7.0 / 24.0) };
        *v = sinc * (0.5 + 0.5 * (std::f32::consts::PI * x / (HALF as f32 + 1.0)).cos());
    }
    let sum: f32 = h.iter().sum();
    h.map(|v| v / sum)
}

/// Derniers échantillons, toujours lisibles d'un bloc.
struct History {
    buf: Vec<f32>,
    len: usize,
}

impl History {
    fn new(len: usize) -> Self {
        Self { buf: vec![0.0; len], len }
    }

    fn push(&mut self, v: f32) {
        if self.buf.len() == self.len * 9 {
            self.buf.drain(..self.len * 8);
        }
        self.buf.push(v);
    }

    fn last(&self) -> &[f32] {
        &self.buf[self.buf.len() - self.len..]
    }
}

// Écrit par blocs de 8 pour que le compilateur calcule plusieurs valeurs à la fois.
fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut sum = [0.0f32; 8];
    for (x, y) in a.chunks_exact(8).zip(b.chunks_exact(8)) {
        for i in 0..8 {
            sum[i] += x[i] * y[i];
        }
    }
    let rest: f32 = a.chunks_exact(8).remainder().iter().zip(b.chunks_exact(8).remainder()).map(|(x, y)| x * y).sum();
    sum.iter().sum::<f32>() + rest
}

pub struct Echo {
    shape: [f32; 2 * HALF + 1],
    far: History,  // son du PC, 48 kHz
    near: History, // micro, 48 kHz
    line: History, // son du PC, 16 kHz
    up: History,   // écho estimé, remis à 48 kHz
    late: VecDeque<f32>,
    path: Vec<f32>, // comment le son du PC arrive au micro
    phase: usize,
    energy: (f32, f32), // micro avant et après, lissés
    raw: f32,
}

impl Echo {
    pub fn new() -> Self {
        Self {
            shape: low_pass(),
            far: History::new(2 * HALF + 1),
            near: History::new(2 * HALF + 1),
            line: History::new(TAPS),
            up: History::new(2 * HALF + 1),
            late: std::iter::repeat_n(0.0, DELAY).collect(),
            path: vec![0.0; TAPS],
            phase: 0,
            energy: (0.0, 0.0),
            raw: 0.0,
        }
    }

    /// Un échantillon du micro et le son du PC au même instant. Rend le micro sans l'écho.
    pub fn next(&mut self, mic: f32, pc: f32) -> f32 {
        self.far.push(pc);
        self.near.push(mic);
        self.late.push_back(mic);
        let mut guess = 0.0;
        if self.phase == 0 {
            guess = self.step() * 3.0;
        }
        self.phase = (self.phase + 1) % 3;
        self.up.push(guess);
        self.raw = self.late.pop_front().unwrap_or(0.0);
        self.raw - dot(self.up.last(), &self.shape)
    }

    // Un pas à 16 kHz : estime l'écho puis corrige le filtre.
    fn step(&mut self) -> f32 {
        let near = dot(self.near.last(), &self.shape);
        self.line.push(dot(self.far.last(), &self.shape));
        let x = self.line.last();
        let power = dot(x, x);
        if power < TAPS as f32 * 1e-7 {
            self.energy = (self.energy.0 * 0.999, self.energy.1 * 0.999);
            return 0.0; // PC silencieux : rien à retirer, rien à apprendre
        }
        let guess = dot(x, &self.path);
        let err = near - guess;
        self.energy.0 += (near * near - self.energy.0) * 0.004;
        self.energy.1 += (err * err - self.energy.1) * 0.004;
        // Quand tu parles, le micro dépasse largement l'écho possible : on arrête d'apprendre.
        let mean = power / TAPS as f32;
        let talking = self.energy.0 > mean * 0.02 || near * near > mean * 0.1;
        if !talking {
            let k = 0.6 * err / (power + TAPS as f32 * 1e-6);
            self.path.iter_mut().zip(x).for_each(|(p, x)| *p += k * x);
        }
        // Un mauvais filtre ne doit jamais ajouter de bruit.
        if self.energy.1 > self.energy.0 * 1.5 {
            self.path.iter_mut().for_each(|p| *p *= 0.999);
            return 0.0;
        }
        guess
    }

    /// Le micro tel quel, avec le même retard.
    pub fn raw(&self) -> f32 {
        self.raw
    }

    /// Part du micro expliquée par le son du PC, entre 0 et 1.
    pub fn share(&self) -> f32 {
        if self.energy.0 < 1e-10 { 0.0 } else { (1.0 - self.energy.1 / self.energy.0).clamp(0.0, 1.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_is_learned_and_voice_stays() {
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 16) as f32 / 65536.0 - 0.5
        };
        // Son du PC sans aigus, comme de la musique ; l'écho arrive 41 ms plus tard, 25 fois plus faible.
        let mut low = [0.0f32; 3];
        let pc: Vec<f32> = (0..48_000 * 6)
            .map(|_| {
                low[0] += (noise() - low[0]) * 0.2;
                low[1] += (low[0] - low[1]) * 0.2;
                low[2] += (low[1] - low[2]) * 0.2;
                low[2] * 2.0
            })
            .collect();
        let voice = |i: usize| if i > 48_000 * 5 { (i as f32 * 0.04).sin() * 0.2 } else { 0.0 };
        let mut e = Echo::new();
        let (mut before, mut after, mut kept) = (0.0, 0.0, 0.0);
        for i in 2_000..pc.len() {
            let mic = pc[i - 1_990] * 0.04 + voice(i);
            let out = e.next(mic, pc[i]);
            if (48_000 * 4..48_000 * 5).contains(&i) {
                before += mic * mic;
                after += out * out;
            } else if i > 48_000 * 5 + 4_800 {
                kept += (out - voice(i - DELAY)).powi(2);
            }
        }
        assert!(after < before / 20.0, "écho restant : {after} sur {before}");
        assert!(kept < before / 2.0, "voix abîmée : {kept} sur {before}");
    }
}
