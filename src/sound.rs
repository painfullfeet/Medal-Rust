// Sons des raccourcis, fabriqués par l'appli : aucun fichier à livrer, aucun droit d'auteur.

use std::f32::consts::TAU;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
use windows::core::PCWSTR;

const RATE: usize = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    Crystal,
    Drop,
    Shutter,
    Arcade,
}

pub const STYLES: [(Style, &str); 4] =
    [(Style::Crystal, "Cristal"), (Style::Drop, "Goutte"), (Style::Shutter, "Photo"), (Style::Arcade, "Arcade")];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Cue {
    Clip,
    Start,
    Stop,
}

pub fn play(style: Style, cue: Cue) {
    // PlaySound lit la mémoire pendant qu'il joue : les sons restent donc en place jusqu'à la fin.
    static SOUNDS: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    let all = SOUNDS.get_or_init(|| {
        STYLES.iter().flat_map(|s| [Cue::Clip, Cue::Start, Cue::Stop].map(|c| wav(&render(s.0, c)))).collect()
    });
    let data = &all[style as usize * 3 + cue as usize];
    let _ = unsafe { PlaySoundW(PCWSTR(data.as_ptr().cast()), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT) };
}

fn render(style: Style, cue: Cue) -> Vec<f32> {
    // (note en Hz, départ en secondes, force)
    let notes: &[(f32, f32, f32)] = match (style, cue) {
        (Style::Shutter, Cue::Clip) => &[(1.0, 0.0, 1.0), (0.7, 0.075, 0.8)],
        (Style::Shutter, Cue::Start) => &[(1.3, 0.0, 1.0)],
        (Style::Shutter, Cue::Stop) => &[(0.7, 0.0, 1.0)],
        (_, Cue::Clip) => &[(783.99, 0.0, 0.7), (1174.66, 0.07, 0.85), (1567.98, 0.14, 1.0)],
        (_, Cue::Start) => &[(523.25, 0.0, 0.8), (783.99, 0.11, 1.0)],
        (_, Cue::Stop) => &[(783.99, 0.0, 0.9), (523.25, 0.11, 0.9)],
    };
    let mut out = vec![0.0f32; RATE * 7 / 10];
    let mut seed = 1u32;
    for &(f, at, force) in notes {
        for (i, v) in out[(at * RATE as f32) as usize..].iter_mut().enumerate() {
            let t = i as f32 / RATE as f32;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let hiss = (seed >> 16) as f32 / 32768.0 - 1.0;
            let wave = |k: f32| (TAU * f * k * t).sin();
            let y = match style {
                Style::Crystal => {
                    (TAU * f * t + 1.1 * (-14.0 * t).exp() * wave(3.5)).sin() * (-9.0 * t).exp() + 0.18 * wave(2.0) * (-14.0 * t).exp()
                }
                Style::Drop => (TAU * f * 0.6 * (t + 0.018 * (1.0 - (-45.0 * t).exp()))).sin() * (-17.0 * t).exp(),
                Style::Shutter => hiss * (-190.0 * t).exp() * 0.8 + (TAU * 190.0 * f * t).sin() * (-55.0 * t).exp(),
                Style::Arcade => (wave(1.0) + wave(3.0) / 3.0 + wave(5.0) / 5.0) * (-15.0 * t).exp(),
            };
            *v += y * force * (t / 0.003).min(1.0);
        }
    }
    // Léger écho, puis fin en douceur et même volume pour tous.
    for i in RATE * 9 / 100..out.len() {
        out[i] += out[i - RATE * 9 / 100] * 0.22;
    }
    let (n, top) = (out.len(), out.iter().fold(0.0f32, |m, v| m.max(v.abs())));
    out.iter_mut().enumerate().for_each(|(i, v)| *v *= 0.32 / top * ((n - i) as f32 / 4800.0).min(1.0));
    out
}

fn wav(sound: &[f32]) -> Vec<u8> {
    let bytes = sound.len() as u32 * 2;
    let mut v = Vec::with_capacity(bytes as usize + 44);
    v.extend(b"RIFF");
    v.extend((bytes + 36).to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend([1u16, 1].iter().flat_map(|x| x.to_le_bytes())); // entiers, une voie
    v.extend([RATE as u32, RATE as u32 * 2].iter().flat_map(|x| x.to_le_bytes()));
    v.extend([2u16, 16].iter().flat_map(|x| x.to_le_bytes()));
    v.extend(b"data");
    v.extend(bytes.to_le_bytes());
    v.extend(sound.iter().flat_map(|s| ((s * 32767.0) as i16).to_le_bytes()));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_clean() {
        for (i, (s, _)) in STYLES.iter().enumerate() {
            assert_eq!(*s as usize, i, "la table des sons suit l'ordre des styles");
            for c in [Cue::Clip, Cue::Start, Cue::Stop] {
                let v = render(*s, c);
                assert!(v.iter().all(|x| x.is_finite() && x.abs() < 0.33) && v[0].abs() < 0.01 && v[v.len() - 1].abs() < 0.01);
                assert_eq!(wav(&v).len(), v.len() * 2 + 44);
            }
        }
    }
}
