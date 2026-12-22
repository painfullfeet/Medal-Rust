// Fichiers MP4 : écriture, découpe sans perte, miniature.

use std::path::Path;

use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::core::{GUID, HSTRING, Interface, Result};

use crate::encode::{aac_type, fail, sample_from, video_type};
use crate::packet::{CHAT, MIC, MIX, PC, Packet, VIDEO, VideoFormat};

const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const FIRST_VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

fn sink(path: &Path) -> Result<IMFSinkWriter> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 2)?;
        let a = a.unwrap();
        a.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        a.SetGUID(&MF_TRANSCODE_CONTAINERTYPE, &MFTranscodeContainerType_MPEG4)?;
        MFCreateSinkWriterFromURL(&HSTRING::from(path), None, &a)
    }
}

// En cas d'échec, pas de fichier à moitié écrit qui traîne dans la bibliothèque.
fn clean_on_error<T>(path: &Path, r: Result<T>) -> Result<T> {
    if r.is_err() {
        let _ = std::fs::remove_file(path);
    }
    r
}

/// Écrit la vidéo et les pistes son. Rend la durée en unités de 100 ns.
pub fn write(path: &Path, format: &VideoFormat, packets: impl Iterator<Item = Packet>) -> Result<i64> {
    write_tracks(path, format, &[MIX, PC, MIC, CHAT], packets)
}

/// Pareil, avec seulement les premières pistes son.
pub fn write_tracks(path: &Path, format: &VideoFormat, tracks: &[u8], packets: impl Iterator<Item = Packet>) -> Result<i64> {
    clean_on_error(path, write_inner(path, format, tracks, packets))
}

fn write_inner(path: &Path, format: &VideoFormat, tracks: &[u8], packets: impl Iterator<Item = Packet>) -> Result<i64> {
    unsafe {
        let w = sink(path)?;
        let v = video_type(format)?;
        w.AddStream(&v)?; // l'ordre donne les numéros : VIDEO, MIX, PC, MIC, CHAT
        w.SetInputMediaType(VIDEO as u32, &v, None)?;
        for &t in tracks {
            let a = aac_type()?;
            w.AddStream(&a)?;
            w.SetInputMediaType(t as u32, &a, None)?;
        }
        w.BeginWriting()?;
        let (mut base, mut end) = (None, 0);
        for p in packets {
            if base.is_none() && !(p.track == VIDEO && p.key) {
                continue;
            }
            let t = p.pts - *base.get_or_insert(p.pts);
            if t < 0 {
                continue;
            }
            let s = sample_from(&p.data, t, p.dur)?;
            if p.key {
                s.SetUINT32(&MFSampleExtension_CleanPoint, 1)?;
            }
            w.WriteSample(p.track as u32, &s)?;
            if p.track == VIDEO {
                end = t + p.dur;
            }
        }
        if base.is_none() {
            return Err(fail("Aucune image à écrire"));
        }
        w.Finalize()?;
        Ok(end)
    }
}

fn reader(path: &Path, convert: bool) -> Result<IMFSourceReader> {
    unsafe {
        let mut a = None;
        MFCreateAttributes(&mut a, 1)?;
        let a = a.unwrap();
        if convert {
            a.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)?;
        }
        MFCreateSourceReaderFromURL(&HSTRING::from(path), &a)
    }
}

/// Durée en unités de 100 ns.
pub fn duration(path: &Path) -> Result<i64> {
    duration_of(&reader(path, false)?)
}

fn duration_of(r: &IMFSourceReader) -> Result<i64> {
    let v = unsafe { r.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)? };
    Ok(u64::try_from(&v)? as i64)
}

pub fn seek(r: &IMFSourceReader, t: i64) -> Result<()> {
    unsafe { r.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(t)) }
}

/// Pistes dans l'ordre du fichier : (numéro pour Windows, est-ce la vidéo).
/// Windows énumère les pistes d'un MP4 à l'envers, identifiants compris (vérifié par `--essai pistes`).
pub fn streams(r: &IMFSourceReader) -> Result<Vec<(u32, bool)>> {
    unsafe {
        let mut raw = std::ptr::null_mut();
        r.GetServiceForStream(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &GUID::zeroed(), &IMFMediaSource::IID, &mut raw)?;
        let desc = IMFMediaSource::from_raw(raw).CreatePresentationDescriptor()?;
        let mut list = Vec::new();
        for i in (0..desc.GetStreamDescriptorCount()?).rev() {
            let (mut on, mut d) = (Default::default(), None);
            desc.GetStreamDescriptorByIndex(i, &mut on, &mut d)?;
            let d = d.ok_or_else(|| fail("Piste illisible"))?;
            let video = d.GetMediaTypeHandler()?.GetMajorType()? == MFMediaType_Video;
            list.push((i, video));
        }
        Ok(list)
    }
}

pub fn audio_tracks(path: &Path) -> usize {
    let list = reader(path, false).and_then(|r| streams(&r)).unwrap_or_default();
    list.iter().filter(|s| !s.1).count()
}

/// Copie [start, end] dans un nouveau fichier, sans réencoder. Le début recule
/// jusqu'à l'image complète précédente (deux par seconde dans nos clips).
/// Sans la voix, il ne reste que la piste du PC.
pub fn trim(src: &Path, dst: &Path, start: i64, end: i64, voice: bool) -> Result<i64> {
    clean_on_error(dst, trim_inner(src, dst, start, end, voice))
}

fn trim_inner(src: &Path, dst: &Path, start: i64, end: i64, voice: bool) -> Result<i64> {
    unsafe {
        let r = reader(src, false)?;
        let all = streams(&r)?;
        let video = all.iter().find(|s| s.1).ok_or_else(|| fail("Pas d'image dans ce fichier"))?.0;
        let mut audio: Vec<u32> = all.iter().filter(|s| !s.1).map(|s| s.0).collect();
        if !voice {
            if audio.len() < 3 {
                return Err(fail("Ce clip n'a pas de piste sans la voix"));
            }
            audio = vec![audio[PC as usize - 1]];
        }
        let w = sink(dst)?;
        r.SetStreamSelection(ALL, false)?;
        let mut map = Vec::new();
        for id in std::iter::once(video).chain(audio) {
            r.SetStreamSelection(id, true)?;
            let t = r.GetNativeMediaType(id, 0)?;
            r.SetCurrentMediaType(id, None, &t)?;
            let out = w.AddStream(&t)?;
            w.SetInputMediaType(out, &t, None)?;
            map.push((id, out, 0i64)); // instant déjà lu, i64::MAX quand la piste est finie
        }
        w.BeginWriting()?;
        seek(&r, start)?;

        let (mut base, mut last) = (None, 0);
        while map.iter().any(|m| m.2 != i64::MAX) {
            // La première image fixe le zéro du nouveau clip, on la lit donc en premier.
            // Ensuite on avance toujours sur la piste la plus en retard.
            let ask = if base.is_none() { video } else { map.iter().min_by_key(|m| m.2).unwrap().0 };
            let (mut from, mut flags, mut t, mut s) = (0, 0, 0, None);
            r.ReadSample(ask, 0, Some(&mut from), Some(&mut flags), Some(&mut t), Some(&mut s))?;
            let m = map.iter_mut().find(|m| m.0 == ask).unwrap();
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 || (s.is_some() && t >= end) {
                m.2 = i64::MAX;
                if base.is_none() {
                    return Err(fail("La partie choisie est vide"));
                }
                continue;
            }
            let Some(s) = s else { continue };
            m.2 = t;
            let b = *base.get_or_insert(t);
            if t < b {
                continue;
            }
            s.SetSampleTime(t - b)?;
            // Le fichier garde aussi l'ordre de décodage : même décalage, sinon la durée est fausse.
            if let Ok(d) = s.GetUINT64(&MFSampleExtension_DecodeTimestamp) {
                s.SetUINT64(&MFSampleExtension_DecodeTimestamp, (d as i64 - b) as u64)?;
            }
            w.WriteSample(m.1, &s)?;
            if ask == video {
                last = t - b + s.GetSampleDuration().unwrap_or(0);
            }
        }
        w.Finalize()?;
        Ok(last)
    }
}

/// Une image du clip, en RVB.
pub fn frame_at(path: &Path, t: i64) -> Result<image::RgbImage> {
    let mut first = None;
    frames(path, t, |i| {
        first = Some(i);
        false
    })?;
    first.ok_or_else(|| fail("Aucune image trouvée"))
}

/// Donne chaque image à partir de `t`, tant que `each` rend vrai.
pub fn frames(path: &Path, t: i64, mut each: impl FnMut(image::RgbImage) -> bool) -> Result<()> {
    unsafe {
        let r = reader(path, true)?;
        r.SetStreamSelection(ALL, false)?;
        r.SetStreamSelection(FIRST_VIDEO, true)?;
        let want = MFCreateMediaType()?;
        want.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        want.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        r.SetCurrentMediaType(FIRST_VIDEO, None, &want)?;
        seek(&r, t)?;
        loop {
            let (mut flags, mut s) = (0, None);
            r.ReadSample(FIRST_VIDEO, 0, None, Some(&mut flags), None, Some(&mut s))?;
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
            let Some(s) = s else { continue };
            let ty = r.GetCurrentMediaType(FIRST_VIDEO)?;
            let size = ty.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            let stride = ty.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w as i32 * 4, |v| v as i32);
            let raw = crate::encode::sample_bytes(&s)?;
            let step = stride.unsigned_abs() as usize;
            if raw.len() < step * h {
                return Err(fail("Image illisible"));
            }
            let mut rgb = Vec::with_capacity(w * h * 3);
            for y in 0..h {
                let y = if stride < 0 { h - 1 - y } else { y };
                rgb.extend(raw[y * step..y * step + w * 4].chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]));
            }
            if !each(image::RgbImage::from_raw(w as u32, h as u32, rgb).unwrap()) {
                return Ok(());
            }
        }
    }
}
