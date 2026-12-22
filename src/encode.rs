// Encodeurs Media Foundation : vidéo (carte graphique ou processeur) et son AAC.

use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{E_FAIL, LUID};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
use windows::Win32::System::Variant::VARIANT;
use windows::core::{Error, GUID, Interface, Result};

use crate::packet::{Codec, Packet, SEC, VIDEO, VideoFormat};
use crate::screen::Gpu;

pub const RATE: u32 = 48_000;
pub const AAC_FRAME: usize = 1024;
const AAC_BYTES_PER_SEC: u32 = 20_000; // 160 kbit/s

pub fn fail(msg: &str) -> Error {
    Error::new(E_FAIL, msg)
}

pub fn pack(hi: u32, lo: u32) -> u64 {
    (hi as u64) << 32 | lo as u64
}

/// À appeler dans chaque thread qui utilise Media Foundation.
pub fn init_thread() {
    use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

pub fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::H265 => MFVideoFormat_HEVC,
    }
}

/// Description Media Foundation de la vidéo encodée.
pub fn video_type(f: &VideoFormat) -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        t.SetGUID(&MF_MT_SUBTYPE, &subtype(f.codec))?;
        t.SetUINT32(&MF_MT_AVG_BITRATE, f.bitrate)?;
        t.SetUINT64(&MF_MT_FRAME_SIZE, pack(f.w, f.h))?;
        t.SetUINT64(&MF_MT_FRAME_RATE, pack(f.fps, 1))?;
        t.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        t.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        t.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        t.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        if f.codec == Codec::H264 {
            t.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High.0 as u32)?;
        }
        if !f.header.is_empty() {
            t.SetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &f.header)?;
        }
        Ok(t)
    }
}

/// Description du son AAC 48 kHz stéréo, toujours la même.
pub fn aac_type() -> Result<IMFMediaType> {
    unsafe {
        let t = MFCreateMediaType()?;
        t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
        t.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
        t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
        t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
        t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
        t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, AAC_BYTES_PER_SEC)?;
        t.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 1)?;
        t.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
        t.SetUINT32(&MF_MT_AAC_AUDIO_PROFILE_LEVEL_INDICATION, 0x29)?;
        // Fin de HEAACWAVEINFO + AudioSpecificConfig (AAC-LC, 48 kHz, 2 canaux).
        t.SetBlob(&MF_MT_USER_DATA, &[0, 0, 0x29, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x11, 0x90])?;
        Ok(t)
    }
}

pub fn sample_from(data: &[u8], pts: i64, dur: i64) -> Result<IMFSample> {
    unsafe {
        let buf = MFCreateMemoryBuffer(data.len() as u32)?;
        let mut ptr = std::ptr::null_mut();
        buf.Lock(&mut ptr, None, None)?;
        std::ptr::copy_nonoverlapping(data.as_ptr(), ptr, data.len());
        buf.Unlock()?;
        buf.SetCurrentLength(data.len() as u32)?;
        let s = MFCreateSample()?;
        s.AddBuffer(&buf)?;
        s.SetSampleTime(pts)?;
        s.SetSampleDuration(dur)?;
        Ok(s)
    }
}

pub fn sample_bytes(s: &IMFSample) -> Result<Vec<u8>> {
    unsafe {
        let buf = s.ConvertToContiguousBuffer()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
        buf.Lock(&mut ptr, None, Some(&mut len))?;
        let v = std::slice::from_raw_parts(ptr, len as usize).to_vec();
        buf.Unlock()?;
        Ok(v)
    }
}

/// Un appel à ProcessOutput. `None` : l'encodeur attend d'autres images.
fn pull(mft: &IMFTransform) -> Result<Option<IMFSample>> {
    unsafe {
        let info = mft.GetOutputStreamInfo(0)?;
        let provides = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let own = if info.dwFlags & provides as u32 == 0 {
            let s = MFCreateSample()?;
            s.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(1 << 16))?)?;
            Some(s)
        } else {
            None
        };
        let mut out = [MFT_OUTPUT_DATA_BUFFER { pSample: ManuallyDrop::new(own), ..Default::default() }];
        let mut status = 0;
        let r = mft.ProcessOutput(0, &mut out, &mut status);
        let sample = ManuallyDrop::take(&mut out[0].pSample);
        ManuallyDrop::drop(&mut out[0].pEvents);
        match r {
            Ok(()) => Ok(sample),
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                mft.SetOutputType(0, &mft.GetOutputAvailableType(0, 0)?, 0)?;
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
}

fn find_encoder(codec: Codec, hardware: bool, luid: LUID) -> Result<IMFTransform> {
    unsafe {
        let output = MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
        let mut attrs = None;
        let flags = if hardware {
            MFCreateAttributes(&mut attrs, 1)?;
            let raw = std::slice::from_raw_parts((&luid as *const LUID).cast::<u8>(), size_of::<LUID>());
            attrs.as_ref().unwrap().SetBlob(&MFT_ENUM_ADAPTER_LUID, raw)?;
            MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER
        } else {
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER
        };
        let (mut list, mut n) = (std::ptr::null_mut(), 0);
        MFTEnum2(MFT_CATEGORY_VIDEO_ENCODER, flags, None, Some(&output), attrs.as_ref(), &mut list, &mut n)?;
        let mut found = Vec::new();
        if !list.is_null() {
            found.extend((0..n as usize).filter_map(|i| std::ptr::read(list.add(i))));
            CoTaskMemFree(Some(list.cast()));
        }
        let first = found.first().ok_or_else(|| {
            fail(match (codec, hardware) {
                (Codec::H265, _) => "H265 n'est pas disponible avec cet encodeur : choisis H264, ou l'autre encodeur",
                (_, true) => "Pas d'encodeur sur cette carte graphique : choisis CPU",
                _ => "Aucun encodeur H264 trouvé",
            })
        })?;
        first.ActivateObject()
    }
}

pub struct VideoEncoder {
    mft: IMFTransform,
    events: Option<IMFMediaEventGenerator>, // seulement pour la carte graphique
    staging: Option<ID3D11Texture2D>,       // seulement pour le processeur
    need: u32,
    done: bool, // déjà vidé
    pub format: VideoFormat,
}

impl VideoEncoder {
    pub fn new(gpu: &Gpu, format: VideoFormat, hardware: bool) -> Result<Self> {
        let gop = (format.fps / 2).max(1); // deux images complètes par seconde
        Self::with_gop(gpu, format, hardware, gop)
    }

    pub fn with_gop(gpu: &Gpu, format: VideoFormat, hardware: bool, gop: u32) -> Result<Self> {
        unsafe {
            let mft = find_encoder(format.codec, hardware, gpu.luid)?;
            if hardware {
                mft.GetAttributes()?.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;
                mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, gpu.manager.as_raw() as usize)?;
            }
            let api: Option<ICodecAPI> = mft.cast().ok();
            // Certains encodeurs refusent certaines options : on garde alors leur valeur par défaut.
            let set = |id: &GUID, v: VARIANT| {
                if let Some(a) = &api {
                    let _ = a.SetValue(id, &v);
                }
            };
            set(&CODECAPI_AVEncCommonRateControlMode, VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32));
            set(&CODECAPI_AVEncCommonMeanBitRate, VARIANT::from(format.bitrate));
            set(&CODECAPI_AVLowLatencyMode, VARIANT::from(true));

            // Certaines cartes ne lisent l'écart des images complètes qu'ici, avant le choix du format.
            set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop));
            let output = video_type(&format)?;
            output.SetUINT32(&MF_MT_MAX_KEYFRAME_SPACING, gop)?;
            mft.SetOutputType(0, &output, 0)?;
            let input = video_type(&VideoFormat { header: vec![], ..format.clone() })?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            let _ = input.DeleteItem(&MF_MT_MPEG2_PROFILE);
            let _ = input.DeleteItem(&MF_MT_AVG_BITRATE);
            mft.SetInputType(0, &input, 0)?;

            set(&CODECAPI_AVEncMPVGOPSize, VARIANT::from(gop));
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, VARIANT::from(0u32));

            let staging = if hardware { None } else { Some(gpu.nv12(format.w, format.h, true)?) };
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;
            let events = if hardware { Some(mft.cast()?) } else { None };
            Ok(Self { mft, events, staging, need: 0, done: false, format })
        }
    }

    pub fn encode(&mut self, gpu: &Gpu, tex: &ID3D11Texture2D, pts: i64, out: &mut Vec<Packet>) -> Result<()> {
        let dur = SEC / self.format.fps as i64;
        let sample = match &self.staging {
            None => unsafe {
                let buf = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, tex, 0, false)?;
                buf.SetCurrentLength(self.format.w * self.format.h * 3 / 2)?;
                let s = MFCreateSample()?;
                s.AddBuffer(&buf)?;
                s.SetSampleTime(pts)?;
                s.SetSampleDuration(dur)?;
                s
            },
            Some(st) => sample_from(&gpu.read_nv12(tex, st, self.format.w, self.format.h)?, pts, dur)?,
        };
        if self.events.is_some() {
            let limit = Instant::now() + Duration::from_millis(500);
            self.pump(out)?;
            while self.need == 0 {
                if Instant::now() > limit {
                    return Err(fail("L'encodeur de la carte graphique ne répond plus"));
                }
                std::thread::sleep(Duration::from_millis(1));
                self.pump(out)?;
            }
            self.need -= 1;
            unsafe { self.mft.ProcessInput(0, &sample, 0)? };
            self.pump(out)
        } else {
            unsafe { self.mft.ProcessInput(0, &sample, 0)? };
            while let Some(s) = pull(&self.mft)? {
                self.emit(s, out)?;
            }
            Ok(())
        }
    }

    // Lit les événements en attente sans bloquer.
    fn pump(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        let Some(events) = self.events.clone() else { return Ok(()) };
        loop {
            let ev = match unsafe { events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(ev) => ev,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e),
            };
            let kind = MF_EVENT_TYPE(unsafe { ev.GetType()? } as i32);
            if kind == METransformNeedInput {
                self.need += 1;
            } else if kind == METransformHaveOutput
                && let Some(s) = pull(&self.mft)?
            {
                self.emit(s, out)?;
            }
        }
    }

    fn emit(&mut self, s: IMFSample, out: &mut Vec<Packet>) -> Result<()> {
        unsafe {
            if self.format.header.is_empty() {
                self.format.header = self.read_header();
            }
            out.push(Packet {
                track: VIDEO,
                pts: s.GetSampleTime()?,
                dur: s.GetSampleDuration().unwrap_or(SEC / self.format.fps as i64),
                key: s.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) == 1,
                data: sample_bytes(&s)?.into(),
            });
        }
        Ok(())
    }

    fn read_header(&self) -> Vec<u8> {
        unsafe {
            let Ok(t) = self.mft.GetOutputCurrentType(0) else { return vec![] };
            let Ok(n) = t.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return vec![] };
            let mut v = vec![0; n as usize];
            if t.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut v, None).is_err() {
                v.clear();
            }
            v
        }
    }
}

impl VideoEncoder {
    /// Fin de la vidéo : récupère les dernières images encore dans l'encodeur.
    pub fn finish(&mut self, out: &mut Vec<Packet>) -> Result<()> {
        if self.events.is_none() {
            unsafe { self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0)? };
            while let Some(s) = pull(&self.mft)? {
                self.emit(s, out)?;
            }
            return Ok(());
        }
        let mut last = Vec::new();
        self.drain(&mut last);
        self.done = true;
        last.into_iter().try_for_each(|s| self.emit(s, out))
    }

    // L'encodeur de la carte graphique travaille dans ses propres threads : le libérer
    // avant qu'il ait fini fait planter tout le programme.
    fn drain(&self, last: &mut Vec<IMFSample>) {
        let Some(events) = self.events.as_ref().filter(|_| !self.done) else { return };
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
            if self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0).is_err() {
                return;
            }
            let limit = Instant::now() + Duration::from_millis(500);
            while Instant::now() < limit {
                match events.GetEvent(MF_EVENT_FLAG_NO_WAIT).and_then(|e| e.GetType()) {
                    Ok(t) if t == METransformDrainComplete.0 as u32 => return,
                    Ok(t) if t == METransformHaveOutput.0 as u32 => last.extend(pull(&self.mft).ok().flatten()),
                    Ok(_) => {}
                    Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => std::thread::sleep(Duration::from_millis(1)),
                    Err(_) => return,
                }
            }
        }
    }
}

impl Drop for VideoEncoder {
    fn drop(&mut self) {
        self.drain(&mut Vec::new());
        unsafe {
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            if let Ok(s) = self.mft.cast::<IMFShutdown>() {
                let _ = s.Shutdown();
            }
        }
    }
}

pub struct AacEncoder {
    mft: IMFTransform,
    track: u8,
}

impl AacEncoder {
    pub fn new(track: u8) -> Result<Self> {
        unsafe {
            let mft: IMFTransform = CoCreateInstance(&AACMFTEncoder, None, CLSCTX_INPROC_SERVER)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, RATE)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            mft.SetInputType(0, &input, 0)?;
            let output = aac_type()?;
            output.DeleteItem(&MF_MT_USER_DATA)?;
            mft.SetOutputType(0, &output, 0)?;
            mft.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { mft, track })
        }
    }

    /// `frames` : échantillons stéréo entre -1 et 1.
    pub fn encode(&mut self, frames: &[[f32; 2]], pts: i64, out: &mut Vec<Packet>) -> Result<()> {
        let pcm: Vec<u8> =
            frames.iter().flatten().flat_map(|s| ((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes()).collect();
        let dur = frames.len() as i64 * SEC / RATE as i64;
        unsafe {
            self.mft.ProcessInput(0, &sample_from(&pcm, pts, dur)?, 0)?;
            while let Some(s) = pull(&self.mft)? {
                out.push(Packet {
                    track: self.track,
                    pts: s.GetSampleTime()?,
                    dur: s.GetSampleDuration().unwrap_or(dur),
                    key: true,
                    data: sample_bytes(&s)?.into(),
                });
            }
        }
        Ok(())
    }
}
