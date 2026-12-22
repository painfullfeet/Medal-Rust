// Voix du micro : coupe les graves, enlève le bruit (RNNoise) et ramène la voix à un volume constant.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};

use nnnoiseless::DenoiseState;

use crate::echo::{self, Echo};

const FRAME: usize = DenoiseState::FRAME_SIZE; // 10 ms à 48 kHz
/// Retard du traitement, en échantillons : le micro est lu avec cette avance pour rester calé.
pub const LEAD: usize = 2 * FRAME + echo::DELAY;
const TARGET: f32 = 0.14; // volume moyen visé pour la voix, environ -17 dB
const MAX_GAIN: f32 = 24.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceConfig {
    pub denoise: bool,
    pub level: bool,
    pub duck: bool,
    pub volume: f32,
}

/// Réglages lus en direct par le son, sans couper l'enregistrement.
pub static CONFIG: Mutex<VoiceConfig> = Mutex::new(VoiceConfig { denoise: true, level: true, duck: true, volume: 1.0 });

static LEVEL: AtomicU32 = AtomicU32::new(0);

/// Volume actuel de la voix après traitement, entre 0 et 1 (pour l'indicateur des réglages).
pub fn level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

pub struct Voice {
    echo: Echo,
    state: Box<DenoiseState<'static>>,
    pass: [f32; 2],              // mémoire du filtre des graves : entrée, sortie
    last: [f32; FRAME],          // morceau précédent, pour garder le même retard sans RNNoise
    input: Vec<f32>,
    output: VecDeque<[f32; 2]>, // voix, présence de la voix (0 à 1)
    heard: f32,                  // volume moyen de la voix brute
    gain: f32,
    speech: f32,
}

impl Voice {
    pub fn new() -> Self {
        Self {
            echo: Echo::new(),
            state: DenoiseState::new(),
            pass: [0.0; 2],
            last: [0.0; FRAME],
            input: Vec::new(),
            output: std::iter::repeat_n([0.0; 2], FRAME).collect(),
            heard: 0.0,
            gain: 1.0,
            speech: 0.0,
        }
    }

    /// Rend autant d'échantillons qu'il en reçoit : (voix, présence de la voix).
    /// `pc` est ce que le PC joue au même instant : il sert à retirer l'écho du micro.
    pub fn process(&mut self, sound: &[[f32; 2]], pc: &[[f32; 2]], cfg: VoiceConfig) -> Vec<[f32; 2]> {
        for (i, s) in sound.iter().enumerate() {
            let far = pc.get(i).map_or(0.0, |p| (p[0] + p[1]) / 2.0);
            let clean = self.echo.next((s[0] + s[1]) / 2.0, far);
            let x = if cfg.denoise { clean } else { self.echo.raw() };
            // Sous 80 Hz il n'y a que des chocs de bureau et du ronflement.
            let y = 0.9896 * (self.pass[1] + x - self.pass[0]);
            self.pass = [x, y];
            self.input.push(y * 32768.0);
            if self.input.len() == FRAME {
                self.frame(cfg);
            }
        }
        let n = sound.len().min(self.output.len());
        self.output.drain(..n).collect()
    }

    fn frame(&mut self, cfg: VoiceConfig) {
        let mut clean = [0.0f32; FRAME];
        let voice = self.state.process_frame(&mut clean, &self.input);
        if !cfg.denoise {
            clean = self.last;
        }
        self.last.copy_from_slice(&self.input);
        self.input.clear();

        let rms = (clean.iter().map(|v| v * v).sum::<f32>() / FRAME as f32).sqrt() / 32768.0;
        // Le son du casque contient souvent des voix : ce n'est pas toi qui parles.
        let echo = cfg.denoise && self.echo.share() > 0.5;
        let talking = voice > 0.6 && rms > 0.0004 && !echo;
        let before = (self.gain, self.speech);
        if talking {
            self.heard = if self.heard == 0.0 { rms } else { self.heard + (rms - self.heard) * 0.05 };
            let want = (TARGET / self.heard).clamp(0.25, MAX_GAIN);
            // Baisse vite pour ne pas saturer, monte doucement pour ne pas pomper.
            self.gain += (want - self.gain) * if want < self.gain { 0.3 } else { 0.08 };
        }
        if !cfg.level {
            self.gain = 1.0;
        }
        self.speech += (talking as u8 as f32 - self.speech) * if talking { 0.5 } else { 0.04 };

        let mut loud = 0.0f32;
        for (i, v) in clean.iter().enumerate() {
            let t = i as f32 / FRAME as f32;
            let gain = before.0 + (self.gain - before.0) * t;
            let speech = before.1 + (self.speech - before.1) * t;
            // Entre deux phrases, on baisse ce qui reste (souffle, clavier).
            let rest = if cfg.denoise { 0.06 + 0.94 * speech.sqrt() } else { 1.0 };
            let y = soft(v / 32768.0 * gain * rest * cfg.volume);
            loud = loud.max(y.abs());
            self.output.push_back([y, speech]);
        }
        LEVEL.store(loud.to_bits(), Ordering::Relaxed);
    }
}

/// Arrondit les pointes au lieu de les couper net : jamais au-delà de 1.
pub fn soft(x: f32) -> f32 {
    const KNEE: f32 = 0.7;
    let a = x.abs();
    if a <= KNEE { x } else { (KNEE + (1.0 - KNEE) * ((a - KNEE) / (1.0 - KNEE)).tanh()).copysign(x) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_is_exactly_lead() {
        let cfg = VoiceConfig { denoise: false, level: false, duck: false, volume: 1.0 };
        let mut sound = vec![[0.0; 2]; 6000];
        sound[1500] = [0.5; 2];
        let mut v = Voice::new();
        let out: Vec<_> = sound.chunks(1024).flat_map(|c| v.process(c, &[], cfg)).collect();
        assert_eq!(out.len(), sound.len());
        let top = (0..out.len()).max_by(|a, b| out[*a][0].total_cmp(&out[*b][0])).unwrap();
        assert_eq!(top, 1500 + LEAD);
    }

    #[test]
    fn steady_noise_is_removed_and_nothing_clips() {
        let cfg = VoiceConfig { denoise: true, level: true, duck: true, volume: 2.0 };
        let mut seed = 1u32;
        let noise: Vec<[f32; 2]> = (0..48_000 * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                [(seed >> 16) as f32 / 65536.0 * 0.04 - 0.02; 2]
            })
            .collect();
        let mut v = Voice::new();
        let out: Vec<_> = noise.chunks(1024).flat_map(|c| v.process(c, &[], cfg)).collect();
        let rms = |s: &[[f32; 2]]| (s.iter().map(|v| v[0] * v[0]).sum::<f32>() / s.len() as f32).sqrt();
        assert!(rms(&out[96_000..]) < rms(&noise[96_000..]) / 10.0, "bruit restant {}", rms(&out[96_000..]));
        assert!(soft(50.0) <= 1.0 && soft(-50.0) >= -1.0 && soft(0.5) == 0.5);
    }
}
