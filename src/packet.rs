// Paquets déjà encodés, tampon en mémoire (F8) et fichier temporaire (enregistrement long).
// Le temps est compté partout en unités de 100 ns.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub const SEC: i64 = 10_000_000;

pub const VIDEO: u8 = 0;
pub const MIX: u8 = 1; // PC + micro : la piste que tous les lecteurs lisent
pub const PC: u8 = 2;
pub const MIC: u8 = 3;
pub const CHAT: u8 = 4; // Discord seul

#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub track: u8,
    pub pts: i64,
    pub dur: i64,
    pub key: bool,
    pub data: Arc<[u8]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Codec {
    H264,
    H265,
}

/// Ce qu'il faut savoir pour écrire la vidéo dans un fichier.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoFormat {
    pub codec: Codec,
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    pub bitrate: u32,
    pub header: Vec<u8>, // SPS/PPS donnés par l'encodeur
}

/// Les dernières secondes, prêtes à être sauvées.
#[derive(Default)]
pub struct Ring {
    packets: VecDeque<Packet>,
    bytes: usize,
}

impl Ring {
    pub fn push(&mut self, p: Packet, keep: i64) {
        let newest = p.pts;
        self.bytes += p.data.len();
        self.packets.push_back(p);
        // On garde toujours une image complète avant la limite, sinon le clip commencerait trop tard.
        while let Some(second) = self.packets.iter().filter(|p| p.track == VIDEO && p.key).nth(1).map(|p| p.pts) {
            if second > newest - keep {
                break;
            }
            while let Some(f) = self.packets.front() {
                if f.track == VIDEO && f.pts >= second {
                    break;
                }
                self.bytes -= f.data.len();
                self.packets.pop_front();
            }
        }
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn span(&self) -> i64 {
        let mut v = self.packets.iter().filter(|p| p.track == VIDEO);
        match (v.next(), self.packets.iter().rev().find(|p| p.track == VIDEO)) {
            (Some(a), Some(b)) => b.pts + b.dur - a.pts,
            _ => 0,
        }
    }

    /// Les paquets de [end - len, end], en partant d'une image complète.
    pub fn cut(&self, end: i64, len: i64) -> Vec<Packet> {
        let keys = || self.packets.iter().filter(|p| p.track == VIDEO && p.key && p.pts < end);
        let Some(start) = keys().rfind(|p| p.pts <= end - len).or(keys().next()).map(|p| p.pts) else {
            return Vec::new();
        };
        self.packets.iter().filter(|p| p.pts >= start && p.pts < end).cloned().collect()
    }

    /// Depuis la dernière image complète : le début d'un enregistrement long.
    pub fn since_last_key(&self) -> Vec<Packet> {
        self.cut(i64::MAX, 0)
    }
}

/// Écrit au fil de l'eau. Relisible même si l'app s'est arrêtée au milieu.
pub struct Spool(BufWriter<File>);

impl Spool {
    pub fn create(path: &Path, format: &VideoFormat) -> io::Result<Self> {
        let mut w = BufWriter::with_capacity(1 << 20, File::create(path)?);
        let head = serde_json::to_vec(format)?;
        w.write_all(&(head.len() as u32).to_le_bytes())?;
        w.write_all(&head)?;
        Ok(Self(w))
    }

    pub fn push(&mut self, p: &Packet) -> io::Result<()> {
        self.0.write_all(&[p.track, p.key as u8])?;
        self.0.write_all(&p.pts.to_le_bytes())?;
        self.0.write_all(&p.dur.to_le_bytes())?;
        self.0.write_all(&(p.data.len() as u32).to_le_bytes())?;
        self.0.write_all(&p.data)
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.0.flush()
    }
}

pub struct SpoolReader(BufReader<File>);

pub fn open_spool(path: &Path) -> io::Result<(VideoFormat, SpoolReader)> {
    let mut r = BufReader::with_capacity(1 << 20, File::open(path)?);
    let n = read_u32(&mut r)?;
    if n > 1 << 20 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut head = vec![0; n as usize];
    r.read_exact(&mut head)?;
    Ok((serde_json::from_slice(&head)?, SpoolReader(r)))
}

fn read_u32(r: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

impl Iterator for SpoolReader {
    type Item = Packet;

    // Une fin coupée net (plantage) termine simplement la lecture.
    fn next(&mut self) -> Option<Packet> {
        let mut head = [0; 18];
        self.0.read_exact(&mut head).ok()?;
        let n = read_u32(&mut self.0).ok()?;
        if head[0] > CHAT || n > 1 << 28 {
            return None;
        }
        let mut data = vec![0; n as usize];
        self.0.read_exact(&mut data).ok()?;
        Some(Packet {
            track: head[0],
            key: head[1] == 1,
            pts: i64::from_le_bytes(head[2..10].try_into().unwrap()),
            dur: i64::from_le_bytes(head[10..18].try_into().unwrap()),
            data: data.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(sec: i64, frame: i64) -> Packet {
        Packet { track: VIDEO, pts: sec * SEC + frame * SEC / 10, dur: SEC / 10, key: frame == 0, data: vec![0; 10].into() }
    }

    fn ring(secs: i64, keep: i64) -> Ring {
        let mut r = Ring::default();
        for s in 0..secs {
            for f in 0..10 {
                r.push(video(s, f), keep * SEC);
                r.push(Packet { track: MIX, ..video(s, f) }, keep * SEC);
            }
        }
        r
    }

    #[test]
    fn ring_keeps_requested_length_and_starts_on_key() {
        let r = ring(100, 60);
        assert!(r.span() >= 60 * SEC && r.span() <= 62 * SEC, "{}", r.span());
        assert!(r.bytes() < 62 * 20 * 10);
        let clip = r.cut(100 * SEC, 60 * SEC);
        assert!(clip[0].key && clip[0].track == VIDEO);
        assert_eq!(clip[0].pts, 40 * SEC);
        assert!(clip.iter().any(|p| p.track == MIX));
    }

    #[test]
    fn ring_gives_short_clip_when_just_started() {
        let clip = ring(3, 60).cut(3 * SEC, 60 * SEC);
        assert_eq!(clip.iter().filter(|p| p.track == VIDEO).count(), 30);
        assert!(Ring::default().cut(SEC, SEC).is_empty());
    }

    #[test]
    fn long_recording_starts_on_last_key() {
        let p = ring(5, 60).since_last_key();
        assert_eq!((p[0].pts, p[0].key), (4 * SEC, true));
    }

    #[test]
    fn spool_survives_a_crash() {
        let path = std::env::temp_dir().join(format!("spool_{}.part", std::process::id()));
        let fmt = VideoFormat { codec: Codec::H264, w: 1280, h: 720, fps: 30, bitrate: 7_000_000, header: vec![1, 2] };
        let mut s = Spool::create(&path, &fmt).unwrap();
        for f in 0..3 {
            s.push(&video(0, f)).unwrap();
        }
        s.finish().unwrap();
        let full = std::fs::read(&path).unwrap();
        std::fs::write(&path, &full[..full.len() - 4]).unwrap(); // dernier paquet coupé
        let (f, r) = open_spool(&path).unwrap();
        let got: Vec<_> = r.collect();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(f, fmt);
        assert_eq!(got, vec![video(0, 0), video(0, 1)]);
    }
}
