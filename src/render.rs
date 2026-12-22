// Fabrique une nouvelle vidéo à partir de morceaux de clips : partage et montage.
// Décodage et recadrage sur la carte graphique, texte posé par Windows, puis encodage.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Once;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::IDXGISurface1;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::core::{HSTRING, Interface, Result, w};

use crate::encode::{AAC_FRAME, AacEncoder, RATE, VideoEncoder, fail, sample_bytes};
use crate::mp4;
use crate::packet::{Codec, MIX, Packet, SEC, VideoFormat};
use crate::screen::{Gpu, Scaler, texture};
use crate::voice::soft;

/// Hauteur du texte par rapport à l'image.
pub const TEXT: f32 = 0.085;
const GIF_SECS: f64 = 30.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Place {
    Top,
    Middle,
    Bottom,
}

/// Un morceau de clip dans un montage. Les temps sont en secondes dans le clip d'origine.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub id: String,
    pub from: f64,
    pub to: f64,
    pub speed: f64,
    pub zoom: f64,
    pub x: f64, // centre du zoom, de 0 à 1
    pub y: f64,
    pub volume: f64,
    pub text: String,
    pub place: Place,
}

impl Piece {
    pub fn new(id: &str, from: f64, to: f64) -> Self {
        Self { id: id.into(), from, to, speed: 1.0, zoom: 1.0, x: 0.5, y: 0.5, volume: 1.0, text: String::new(), place: Place::Bottom }
    }

    /// Durée une fois la vitesse appliquée.
    pub fn secs(&self) -> f64 {
        ((self.to - self.from) / self.speed).max(0.0)
    }

    /// Un montage relu sur le disque ne doit pas pouvoir casser le rendu.
    pub fn sane(&self) -> bool {
        self.from >= 0.0 && self.to > self.from && (0.1..=8.0).contains(&self.speed) && (1.0..=8.0).contains(&self.zoom)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Shape {
    Original,
    Vertical,
    Square,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    H264,
    H265,
    Gif,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub limit_mb: u32, // 0 : pas de limite
    pub shape: Shape,
    pub fill: bool, // coupe les côtés au lieu de mettre des bandes noires
    pub kind: Kind,
}

impl Default for Options {
    fn default() -> Self {
        Self { limit_mb: 20, shape: Shape::Original, fill: true, kind: Kind::H264 }
    }
}

/// Avancement, lu par la fenêtre.
#[derive(Default)]
pub struct Job {
    pub done: AtomicU32, // sur 1000
    pub cancel: AtomicBool,
    pub over: AtomicBool,
}

pub struct Setup {
    pub gpu: String,
    pub screen: String,
    pub hardware: bool,
    pub volumes: [f64; 3], // jeu, voix, Discord
}

struct Plan<'a> {
    pieces: &'a [(PathBuf, Piece)],
    format: VideoFormat,
    fill: bool,
    volumes: [f64; 3],
}

/// Partie de l'image gardée. `fill` : au format de sortie, sinon image entière ; puis le zoom.
pub fn crop(src: (u32, u32), out: (u32, u32), fill: bool, p: &Piece) -> RECT {
    let (sw, sh) = (src.0 as f64, src.1 as f64);
    let (mut w, mut h) = (sw, sh);
    if fill {
        let k = out.0 as f64 / out.1 as f64;
        if sw / sh > k { w = sh * k } else { h = sw / k }
    }
    let even = |v: f64, max: u32| ((v / p.zoom.max(1.0) / 2.0).round() as i32 * 2).clamp(2, max as i32 & !1);
    let (w, h) = (even(w, src.0), even(h, src.1));
    let start = |c: f64, len: i32, max: u32| (((c * max as f64) as i32 - len / 2).clamp(0, max as i32 - len)) & !1;
    let (x, y) = (start(p.x, w, src.0), start(p.y, h, src.1));
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// Débit qui tient dans la limite, son compris. `None` : trop long pour cette taille.
fn budget(bytes: u64, secs: f64) -> Option<u32> {
    let v = bytes as f64 * 8.0 * 0.95 / secs.max(0.1) - 165_000.0;
    (v >= 200_000.0).then_some(v.min(40e6) as u32)
}

/// Petit côté et images par seconde qui restent propres à ce débit.
fn quality(bitrate: u32, codec: Codec) -> (u32, u32) {
    match bitrate as f64 * if codec == Codec::H265 { 1.5 } else { 1.0 } {
        b if b >= 5e6 => (1080, 60),
        b if b >= 2.2e6 => (720, 60),
        b if b >= 1.2e6 => (720, 30),
        b if b >= 6e5 => (480, 30),
        _ => (360, 30),
    }
}

fn dims(shape: Shape, src: (u32, u32), short: u32) -> (u32, u32) {
    let even = |v: f64| (v / 2.0).round() as u32 * 2;
    let s = short as f64;
    match shape {
        Shape::Vertical => (even(s), even(s * 16.0 / 9.0)),
        Shape::Square => (even(s), even(s)),
        Shape::Original if src.0 >= src.1 => (even(s * src.0 as f64 / src.1 as f64), even(s)),
        Shape::Original => (even(s), even(s * src.1 as f64 / src.0 as f64)),
    }
}

/// Fabrique le fichier `dst`. Bloquant : à lancer dans son propre thread.
pub fn render(pieces: &[(PathBuf, Piece)], o: &Options, set: &Setup, dst: &Path, job: &Job) -> Result<()> {
    let r = render_inner(pieces, o, set, dst, job);
    if r.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    r
}

fn render_inner(pieces: &[(PathBuf, Piece)], o: &Options, set: &Setup, dst: &Path, job: &Job) -> Result<()> {
    // Rien au-delà de la vraie fin de chaque clip, sinon l'image resterait figée.
    let mut list = pieces.to_vec();
    for (path, p) in &mut list {
        p.to = p.to.min(mp4::duration(path)? as f64 / SEC as f64);
        if !p.sane() {
            return Err(fail("Un morceau du montage est vide : retire-le, ou allonge-le"));
        }
    }
    let pieces = &list[..];
    let secs: f64 = pieces.iter().map(|p| p.1.secs()).sum();
    let (first, _) = pieces.first().ok_or_else(|| fail("Le montage est vide"))?;
    let gpu = Gpu::open(&set.gpu, &set.screen)?;
    let (src, src_fps) = Frames::open(&gpu, first, 0)?.about()?;
    let limit = if o.limit_mb == 0 { u64::MAX } else { o.limit_mb as u64 * 1_000_000 };
    let codec = if o.kind == Kind::H265 { Codec::H265 } else { Codec::H264 };
    let small = src.0.min(src.1);
    let run = |out: (u32, u32), fps: u32, bitrate: u32, to: &Path| {
        let format = VideoFormat { codec, w: out.0, h: out.1, fps, bitrate, header: vec![] };
        let plan = Plan { pieces, format, fill: o.fill && o.shape != Shape::Original, volumes: set.volumes };
        match encode(&gpu, &plan, set.hardware, to, job) {
            // Carte graphique occupée ou incapable : le processeur prend le relais.
            Err(_) if set.hardware && !job.cancel.load(Ordering::Relaxed) => encode(&gpu, &plan, false, to, job),
            r => r,
        }
    };
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());

    if o.kind == Kind::Gif {
        if secs > GIF_SECS {
            return Err(fail("Un GIF fait 30 secondes au plus : raccourcis ta sélection"));
        }
        let fps = if secs <= 6.0 { 20 } else { 10 }; // durées exactes en centièmes, l'unité des GIF
        let tmp = dst.with_extension("gif.mp4");
        for short in [270, 200, 144] {
            let r = run(dims(o.shape, src, short.min(small)), fps, 6_000_000, &tmp).and_then(|_| gif(&tmp, dst, fps, job));
            let _ = std::fs::remove_file(&tmp);
            r?;
            if size(dst) <= limit {
                return Ok(());
            }
        }
        return Err(fail("Ce GIF dépasse la limite : raccourcis-le, ou choisis la vidéo"));
    }

    let mut bitrate = if limit == u64::MAX {
        let (w, h) = dims(o.shape, src, small);
        (w as f64 * h as f64 * src_fps.min(60) as f64 * if codec == Codec::H265 { 0.08 } else { 0.13 }) as u32
    } else {
        budget(limit, secs).ok_or_else(|| fail("Trop long pour cette taille : raccourcis, ou choisis une limite plus grande"))?
    };
    let (short, fps) = if limit == u64::MAX { (small, 60) } else { quality(bitrate, codec) };
    let (out, fps) = (dims(o.shape, src, short.min(small)), fps.min(src_fps));
    // Inutile de gaspiller de la place sur une petite image.
    bitrate = bitrate.min((out.0 as f64 * out.1 as f64 * fps as f64 * 0.2) as u32).max(200_000);
    for _ in 0..3 {
        run(out, fps, bitrate, dst)?;
        let len = size(dst);
        if len <= limit {
            return Ok(());
        }
        bitrate = (bitrate as f64 * limit as f64 / len as f64 * 0.92) as u32; // l'encodeur a dépassé
    }
    Err(fail("Impossible de tenir dans cette taille : raccourcis, ou choisis une limite plus grande"))
}

fn gif(src: &Path, dst: &Path, fps: u32, job: &Job) -> Result<()> {
    use image::codecs::gif::{GifEncoder, Repeat};
    let bad = |e: &dyn std::fmt::Display| fail(&format!("GIF non écrit : {e}"));
    let file = std::fs::File::create(dst).map_err(|e| bad(&e))?;
    let mut enc = GifEncoder::new_with_speed(std::io::BufWriter::new(file), 10);
    enc.set_repeat(Repeat::Infinite).map_err(|e| bad(&e))?;
    let mut r = Ok(());
    mp4::frames(src, 0, |img| {
        let delay = image::Delay::from_numer_denom_ms(1000 / fps, 1);
        r = enc.encode_frame(image::Frame::from_parts(image::DynamicImage::ImageRgb8(img).to_rgba8(), 0, 0, delay)).map_err(|e| bad(&e));
        if job.cancel.load(Ordering::Relaxed) {
            r = Err(fail("Annulé"));
        }
        r.is_ok()
    })?;
    r
}

/// Images d'un clip, lues dans l'ordre et gardées sur la carte graphique.
struct Frames {
    r: IMFSourceReader,
    id: u32,
    size: (u32, u32),
    next: Option<(i64, IMFSample)>,
    end: bool,
}

impl Frames {
    fn open(gpu: &Gpu, path: &Path, from: i64) -> Result<Self> {
        unsafe {
            let mut a = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &gpu.manager)?;
            a.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
            let r = MFCreateSourceReaderFromURL(&HSTRING::from(path), &a)?;
            let id = mp4::streams(&r)?.into_iter().find(|s| s.1).ok_or_else(|| fail("Pas d'image dans ce fichier"))?.0;
            r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            r.SetStreamSelection(id, true)?;
            let want = MFCreateMediaType()?;
            want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_ARGB32)?;
            r.SetCurrentMediaType(id, None, &want)?;
            let size = r.GetCurrentMediaType(id)?.GetUINT64(&MF_MT_FRAME_SIZE)?;
            mp4::seek(&r, from)?;
            Ok(Self { r, id, size: ((size >> 32) as u32, size as u32), next: None, end: false })
        }
    }

    /// Taille et images par seconde.
    fn about(&self) -> Result<((u32, u32), u32)> {
        let rate = unsafe { self.r.GetNativeMediaType(self.id, 0)?.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or(30 << 32 | 1) };
        let fps = ((rate >> 32) as f64 / (rate as u32).max(1) as f64).round() as u32;
        Ok((self.size, fps.clamp(10, 60)))
    }

    /// L'image à montrer à l'instant `t`, si elle a changé.
    fn at(&mut self, t: i64) -> Result<Option<IMFSample>> {
        let mut show = None;
        loop {
            if self.next.as_ref().is_some_and(|n| n.0 <= t) {
                show = self.next.take().map(|n| n.1);
            }
            if self.next.is_some() || self.end {
                return Ok(show);
            }
            let (mut flags, mut pts, mut s) = (0, 0, None);
            unsafe { self.r.ReadSample(self.id, 0, None, Some(&mut flags), Some(&mut pts), Some(&mut s))? };
            self.end = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if let Some(s) = s {
                self.next = Some((pts, s));
            }
        }
    }
}

/// Une piste son en 48 kHz stéréo, lue au fur et à mesure.
struct Sound {
    r: IMFSourceReader,
    id: u32,
    gain: f32,
    buf: VecDeque<[f32; 2]>,
    at: Option<i64>, // numéro de l'échantillon au début de `buf`
    end: bool,
}

impl Sound {
    /// Pistes à mélanger : la piste complète, ou chacune si leurs volumes sont réglés.
    fn open(path: &Path, from: i64, volumes: [f64; 3], all: f64) -> Result<Vec<Self>> {
        unsafe {
            let list = mp4::streams(&MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?)?;
            let audio: Vec<u32> = list.iter().filter(|s| !s.1).map(|s| s.0).collect();
            let pick: Vec<(u32, f64)> = if audio.len() >= 3 && volumes.iter().any(|v| *v < 0.995) {
                audio[1..].iter().copied().zip(volumes).collect()
            } else {
                audio.first().map(|a| (*a, 1.0)).into_iter().collect()
            };
            pick.into_iter()
                .filter(|p| p.1 * all > 0.0)
                .map(|(id, v)| {
                    let r = MFCreateSourceReaderFromURL(&HSTRING::from(path), None)?;
                    r.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
                    r.SetStreamSelection(id, true)?;
                    let t = MFCreateMediaType()?;
                    t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                    t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
                    t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
                    t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
                    r.SetCurrentMediaType(id, None, &t)?;
                    mp4::seek(&r, from)?;
                    // Au carré, comme dans le lecteur.
                    Ok(Self { r, id, gain: (v * v * all * all) as f32, buf: VecDeque::new(), at: None, end: false })
                })
                .collect()
        }
    }

    /// Échantillon à une position qui ne fait qu'avancer ; silence hors du clip.
    fn sample(&mut self, pos: f64) -> Result<[f32; 2]> {
        let i = pos.floor() as i64;
        while !self.end && self.at.is_none_or(|a| i + 1 >= a + self.buf.len() as i64) {
            let (mut flags, mut t, mut s) = (0, 0, None);
            unsafe { self.r.ReadSample(self.id, 0, None, Some(&mut flags), Some(&mut t), Some(&mut s))? };
            self.end = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
            if let Some(s) = s {
                self.at.get_or_insert((t as i128 * RATE as i128 / SEC as i128) as i64);
                let f = |b: &[u8]| f32::from_le_bytes(b.try_into().unwrap());
                self.buf.extend(sample_bytes(&s)?.chunks_exact(8).map(|c| [f(&c[..4]), f(&c[4..])]));
            }
            // Ce qui est passé ne sert plus.
            let old = (i - self.at.unwrap_or(i)).clamp(0, self.buf.len() as i64);
            self.buf.drain(..old as usize);
            self.at = self.at.map(|a| a + old);
        }
        let get = |k: i64| usize::try_from(k - self.at.unwrap_or(0)).ok().and_then(|k| self.buf.get(k)).copied().unwrap_or_default();
        let (a, b, k) = (get(i), get(i + 1), (pos - i as f64) as f32);
        Ok([0, 1].map(|c| (a[c] + (b[c] - a[c]) * k) * self.gain))
    }
}

/// Le morceau en cours de rendu.
struct Open {
    frames: Frames,
    sounds: Vec<Sound>,
    tex: ID3D11Texture2D,
    scaler: Scaler,
    area: RECT,
}

struct Run<'a> {
    gpu: &'a Gpu,
    plan: &'a Plan<'a>,
    enc: VideoEncoder,
    aac: AacEncoder,
    open: Option<Open>,
    piece: usize,
    start: f64, // début du morceau dans la vidéo finie
    image: i64,
    images: i64,
    pcm: Vec<[f32; 2]>,
    blocks: i64, // blocs de son déjà encodés
    out: Vec<Packet>,
}

impl Run<'_> {
    fn step(&mut self) -> Result<()> {
        let f = &self.plan.format;
        let (out, fps) = ((f.w, f.h), f.fps as i64);
        let t = self.image as f64 / fps as f64;
        while self.piece + 1 < self.plan.pieces.len() && t >= self.start + self.plan.pieces[self.piece].1.secs() - 1e-6 {
            self.start += self.plan.pieces[self.piece].1.secs();
            self.piece += 1;
            self.open = None;
        }
        let (path, p) = &self.plan.pieces[self.piece];
        let ticks = |s: f64| (s * SEC as f64) as i64;
        if self.open.is_none() {
            let frames = Frames::open(self.gpu, path, ticks(p.from))?;
            let (w, h) = frames.size;
            let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
            self.open = Some(Open {
                sounds: Sound::open(path, ticks(p.from), self.plan.volumes, p.volume)?,
                tex: texture(&self.gpu.device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, bind, D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32, false)?,
                scaler: Scaler::new(self.gpu, (w, h), out, fps as u32)?,
                area: crop((w, h), out, self.plan.fill, p),
                frames,
            });
        }
        let o = self.open.as_mut().unwrap();
        let at = |s: f64| p.from + (s - self.start) * p.speed;
        // 2 ms de tolérance : les temps du fichier sont arrondis.
        if let Some(s) = o.frames.at(ticks(at(t) + 0.002))? {
            upload(self.gpu, &s, &o.tex, o.frames.size)?;
            if !p.text.trim().is_empty() {
                draw_text(&o.tex, o.area, &p.text, p.place)?;
            }
        }
        let tex = o.scaler.scale(&o.tex, o.area)?;
        self.enc.encode(self.gpu, tex, self.image * SEC / fps, &mut self.out)?;

        let edge = |n: i64| n * RATE as i64 / fps;
        for i in edge(self.image)..edge(self.image + 1) {
            let pos = at(i as f64 / RATE as f64) * RATE as f64;
            let mut v = [0.0; 2];
            for s in &mut o.sounds {
                let x = s.sample(pos)?;
                v = [v[0] + x[0], v[1] + x[1]];
            }
            self.pcm.push(v.map(soft));
        }
        self.image += 1;
        if self.image == self.images {
            self.enc.finish(&mut self.out)?;
            self.pcm.resize(self.pcm.len().div_ceil(AAC_FRAME) * AAC_FRAME, [0.0; 2]);
        }
        while self.pcm.len() >= AAC_FRAME {
            let block: Vec<_> = self.pcm.drain(..AAC_FRAME).collect();
            self.aac.encode(&block, self.blocks * AAC_FRAME as i64 * SEC / RATE as i64, &mut self.out)?;
            self.blocks += 1;
        }
        Ok(())
    }
}

fn encode(gpu: &Gpu, plan: &Plan, hardware: bool, dst: &Path, job: &Job) -> Result<()> {
    let secs: f64 = plan.pieces.iter().map(|p| p.1.secs()).sum();
    let mut run = Run {
        gpu,
        plan,
        // Une image complète toutes les deux secondes : bien plus léger que pour la mémoire de F8.
        enc: VideoEncoder::with_gop(gpu, plan.format.clone(), hardware, plan.format.fps * 2)?,
        aac: AacEncoder::new(MIX)?,
        open: None,
        piece: 0,
        start: 0.0,
        image: 0,
        images: ((secs * plan.format.fps as f64).round() as i64).max(1),
        pcm: Vec::new(),
        blocks: 0,
        out: Vec::new(),
    };
    // Le fichier a besoin de l'en-tête, connu à la première image encodée.
    while run.enc.format.header.is_empty() && run.image < run.images {
        run.step()?;
    }
    let format = run.enc.format.clone();
    let mut error = None;
    let mut ready = VecDeque::new();
    let packets = std::iter::from_fn(|| {
        loop {
            ready.extend(run.out.drain(..));
            if let Some(p) = ready.pop_front() {
                return Some(p);
            }
            if run.image >= run.images {
                return None;
            }
            job.done.store((run.image * 1000 / run.images) as u32, Ordering::Relaxed);
            let r = if job.cancel.load(Ordering::Relaxed) { Err(fail("Annulé")) } else { run.step() };
            if let Err(e) = r {
                error = Some(e);
                return None;
            }
        }
    });
    let r = mp4::write_tracks(dst, &format, &[MIX], packets);
    error.map_or(r.map(|_| ()), Err)
}

fn upload(gpu: &Gpu, s: &IMFSample, tex: &ID3D11Texture2D, size: (u32, u32)) -> Result<()> {
    unsafe {
        let area = D3D11_BOX { left: 0, top: 0, front: 0, right: size.0, bottom: size.1, back: 1 };
        if let Ok(b) = s.GetBufferByIndex(0)?.cast::<IMFDXGIBuffer>() {
            let mut raw = std::ptr::null_mut();
            b.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
            let src = ID3D11Texture2D::from_raw(raw);
            gpu.context.CopySubresourceRegion(tex, 0, 0, 0, 0, &src, b.GetSubresourceIndex()?, Some(&area));
        } else {
            let b = sample_bytes(s)?;
            if b.len() < size.0 as usize * size.1 as usize * 4 {
                return Err(fail("Image illisible"));
            }
            gpu.context.UpdateSubresource(tex, 0, Some(&area), b.as_ptr().cast(), size.0 * 4, 0);
        }
        Ok(())
    }
}

/// Texte blanc bordé de noir, lisible sur n'importe quel jeu.
fn draw_text(tex: &ID3D11Texture2D, area: RECT, text: &str, place: Place) -> Result<()> {
    static FONT: Once = Once::new();
    unsafe {
        FONT.call_once(|| {
            let (b, mut n) = (crate::ui::style::BOLD, 0u32);
            AddFontMemResourceEx(b.as_ptr().cast(), b.len() as u32, None, &mut n);
        });
        let surface: IDXGISurface1 = tex.cast()?;
        let dc = surface.GetDC(false)?;
        let height = area.bottom - area.top;
        let px = (height as f32 * TEXT) as i32;
        let font = CreateFontW(
            -px, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
            ANTIALIASED_QUALITY, 0, w!("Outfit"),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        let mut line: Vec<u16> = text.trim().encode_utf16().collect();
        let style = DT_CENTER | DT_WORDBREAK | DT_NOPREFIX;
        let side = (area.right - area.left) / 20;
        let full = RECT { left: area.left + side, right: area.right - side, ..area };
        let mut need = full;
        DrawTextW(dc, &mut line, &mut need, style | DT_CALCRECT);
        let (tall, gap) = (need.bottom - need.top, height / 16);
        let top = match place {
            Place::Top => area.top + gap,
            Place::Middle => area.top + (height - tall) / 2,
            Place::Bottom => area.bottom - gap - tall,
        };
        let edge = (px / 16).max(1);
        let around = [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)];
        let steps = around.map(|(x, y)| (x * edge, y * edge, 0)).into_iter().chain([(0, 0, 0xFFFFFF)]);
        for (x, y, color) in steps {
            SetTextColor(dc, COLORREF(color));
            let mut r = RECT { left: full.left + x, right: full.right + x, top: top + y, bottom: top + y + tall };
            DrawTextW(dc, &mut line, &mut r, style | DT_NOCLIP);
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());
        surface.ReleaseDC(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crop_stays_inside() {
        let mut p = Piece::new("a", 0.0, 1.0);
        let size = |r: RECT| (r.right - r.left, r.bottom - r.top);
        assert_eq!(size(crop((1920, 1080), (1920, 1080), false, &p)), (1920, 1080));
        // Vertical plein cadre : toute la hauteur, au milieu.
        let r = crop((1920, 1080), (1080, 1920), true, &p);
        assert_eq!(size(r), (608, 1080));
        assert!((r.left - 656).abs() <= 2);
        // Un zoom dans un coin ne sort jamais de l'image.
        (p.zoom, p.x, p.y) = (2.0, 1.0, 0.0);
        let r = crop((1366, 768), (1366, 768), false, &p);
        assert!(r.top == 0 && r.right <= 1366 && r.right >= 1364 && size(r) == (684, 384), "{r:?}");
    }

    #[test]
    fn sizes_fit_the_limit() {
        // 60 s dans 20 Mo : 720p, et le total reste sous la limite.
        let b = budget(20_000_000, 60.0).unwrap();
        assert!((b as f64 + 160_000.0) * 60.0 / 8.0 < 20e6);
        assert_eq!(quality(b, Codec::H264).0, 720);
        assert!(budget(20_000_000, 3600.0).is_none());
        assert_eq!(dims(Shape::Vertical, (1920, 1080), 1080), (1080, 1920));
        assert_eq!(dims(Shape::Original, (1366, 768), 480), (854, 480));
    }

    #[test]
    fn speed_changes_length() {
        let p = Piece { speed: 0.5, ..Piece::new("a", 2.0, 4.0) };
        assert_eq!(p.secs(), 4.0);
        assert!(p.sane() && !Piece { speed: 0.0, ..p.clone() }.sane() && !Piece { to: 1.0, ..p }.sane());
    }
}
