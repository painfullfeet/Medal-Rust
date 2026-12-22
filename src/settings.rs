// Réglages, profils de qualité et sauvegarde.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::packet::Codec;
use crate::sound::Style;
use crate::voice::VoiceConfig;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Profile {
    Low,
    Standard,
    High,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Theme {
    Dark,
    Midnight,
    Night,
    Light,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    White,
    Blue,
    Violet,
    Green,
    Rust,
}

pub const THEMES: [(Theme, &str); 4] = [(Theme::Dark, "Sombre"), (Theme::Midnight, "Minuit"), (Theme::Night, "Nuit"), (Theme::Light, "Clair")];
pub const ACCENTS: [(Accent, &str); 5] =
    [(Accent::White, "Neutre"), (Accent::Blue, "Bleu"), (Accent::Violet, "Violet"), (Accent::Green, "Vert"), (Accent::Rust, "Rouille")];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub profile: Profile,
    // Valeurs du profil « Personnalisé ».
    pub height: u32,
    pub fps: u32,
    pub mbps: u32,
    pub gpu_encoder: bool,
    pub gpu: String, // vide = automatique
    pub screen: String, // vide = écran principal
    pub codec: Codec,
    pub clip_secs: u32,
    pub key_clip: u16,
    pub key_long: u16,
    pub buffering: bool,
    pub sound_pc: bool,
    pub sound_mic: bool,
    pub split_chat: bool, // Discord sur sa propre piste
    pub mic: String, // identifiant Windows, vide = micro par défaut
    pub denoise: bool,
    pub voice_level: bool, // ramène la voix à un volume constant
    pub voice_volume: f32,
    pub duck: bool, // baisse le jeu quand on parle
    pub beep: bool,
    pub sound: Style,
    pub notif: bool,
    // Lecteur : retrouvés à chaque clip.
    pub volume: f64,
    pub volumes: [f64; 3], // jeu, ma voix, Discord
    pub muted: bool,
    pub speed: f64,
    pub looping: bool,
    pub limit_gb: u32,
    pub share: crate::render::Options,
    pub theme: Theme,
    pub accent: Accent,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            profile: Profile::Custom,
            height: 720,
            fps: 30,
            mbps: 7,
            gpu_encoder: true,
            gpu: String::new(),
            screen: String::new(),
            codec: Codec::H264,
            clip_secs: 60,
            key_clip: 0x77, // F8
            key_long: 0x13, // PAUSE
            buffering: true,
            sound_pc: true,
            sound_mic: true,
            split_chat: true,
            mic: String::new(),
            denoise: true,
            voice_level: true,
            voice_volume: 1.0,
            duck: true,
            beep: true,
            sound: Style::Crystal,
            notif: true,
            volume: 0.8,
            volumes: [1.0; 3],
            muted: false,
            speed: 1.0,
            looping: false,
            limit_gb: 20,
            share: Default::default(),
            theme: Theme::Dark,
            accent: Accent::White,
        }
    }
}

pub const HEIGHTS: [(u32, &str); 5] =
    [(360, "Basse (360p)"), (480, "Moyenne (480p)"), (720, "Haute (720p)"), (1080, "Très haute (1080p)"), (1440, "Maximale (1440p)")];
pub const FPS: [u32; 4] = [24, 30, 60, 120];
pub const MBPS: [u32; 9] = [2, 4, 7, 10, 15, 20, 30, 40, 50];
pub const CLIP_SECS: [(u32, &str); 6] =
    [(15, "15 secondes"), (30, "30 secondes"), (60, "1 minute"), (120, "2 minutes"), (180, "3 minutes"), (300, "5 minutes")];

/// Hauteur, images par seconde et débit réellement utilisés.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Quality {
    pub height: u32,
    pub fps: u32,
    pub mbps: u32,
}

impl Settings {
    pub fn quality(&self) -> Quality {
        let (height, fps, mbps) = match self.profile {
            Profile::Low => (360, 24, 2),
            Profile::Standard => (720, 60, 10),
            Profile::High => (1080, 60, 20),
            Profile::Custom => (self.height, self.fps, self.mbps),
        };
        Quality { height, fps, mbps }
    }

    pub fn voice(&self) -> VoiceConfig {
        VoiceConfig { denoise: self.denoise, level: self.voice_level, duck: self.duck, volume: self.voice_volume }
    }

    /// Vrai si le changement oblige à relancer l'encodeur (et donc à vider la mémoire).
    pub fn needs_restart(&self, other: &Self) -> bool {
        (self.quality(), self.gpu_encoder, &self.gpu, self.codec, &self.screen)
            != (other.quality(), other.gpu_encoder, &other.gpu, other.codec, &other.screen)
    }

    pub fn load(path: &Path) -> Self {
        let mut s: Self = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        // Un fichier modifié à la main ne doit pas casser l'encodeur.
        s.height = s.height.clamp(144, 2160);
        s.fps = s.fps.clamp(10, 120);
        s.mbps = s.mbps.clamp(1, 100);
        s.clip_secs = s.clip_secs.clamp(5, 300);
        s.limit_gb = s.limit_gb.max(1);
        s.voice_volume = s.voice_volume.clamp(0.0, 3.0);
        s.volume = s.volume.clamp(0.0, 1.0);
        s.volumes = s.volumes.map(|v| v.clamp(0.0, 1.0));
        s.speed = s.speed.clamp(0.25, 2.0);
        s
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, &serde_json::to_vec_pretty(self)?)
    }
}

/// Remplace le fichier d'un coup : une coupure ne laisse jamais un fichier à moitié écrit.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, path)
}

/// Taille de sortie : garde les proportions, jamais plus grand que l'écran, toujours pair.
pub fn output_size(src_w: u32, src_h: u32, height: u32) -> (u32, u32) {
    let h = height.min(src_h);
    let w = (src_w as u64 * h as u64 / src_h.max(1) as u64) as u32;
    (((w + 1) & !1).max(2), ((h + 1) & !1).max(2))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_match_the_request() {
        let mut s = Settings::default();
        assert_eq!(s.quality(), Quality { height: 720, fps: 30, mbps: 7 });
        s.profile = Profile::Low;
        assert_eq!((s.quality().height, s.quality().fps), (360, 24));
        s.profile = Profile::High;
        assert_eq!((s.quality().height, s.quality().fps), (1080, 60));
    }

    #[test]
    fn size_keeps_ratio_and_is_even() {
        assert_eq!(output_size(1920, 1080, 720), (1280, 720));
        assert_eq!(output_size(1920, 1080, 480), (854, 480));
        assert_eq!(output_size(801, 601, 1080), (802, 602));
    }

    #[test]
    fn bad_file_gives_defaults_and_values_are_bounded() {
        let p = std::env::temp_dir().join(format!("reglages_{}.json", std::process::id()));
        std::fs::write(&p, "{cassé").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        std::fs::write(&p, r#"{"fps": 9000}"#).unwrap();
        assert_eq!(Settings::load(&p).fps, 120);
        std::fs::remove_file(&p).unwrap();
    }
}
