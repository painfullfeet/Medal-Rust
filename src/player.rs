// Lecture d'un clip : Media Foundation décode l'image et joue le son,
// on récupère chaque image pour l'afficher dans l'interface.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eframe::egui::{Color32, ColorImage};
use windows::Win32::Foundation::{RECT, S_OK};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::core::{BSTR, IUnknown, Interface, Result, implement};

use crate::screen::{create_device, device_manager, texture};

const READY: u32 = 1;
const FAILED: u32 = 2;

#[implement(IMFMediaEngineNotify)]
struct Notify(Arc<AtomicU32>);

impl IMFMediaEngineNotify_Impl for Notify_Impl {
    fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
        if event == MF_MEDIA_ENGINE_EVENT_LOADEDDATA.0 as u32 {
            self.0.store(READY, Ordering::Relaxed);
        } else if event == MF_MEDIA_ENGINE_EVENT_ERROR.0 as u32 {
            self.0.store(FAILED, Ordering::Relaxed);
        }
        Ok(())
    }
}

pub struct Player {
    engine: IMFMediaEngine,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    state: Arc<AtomicU32>,
    track: u32,
    chosen: u32, // piste réellement jouée, 0 tant que rien n'est réglé
    textures: Option<(ID3D11Texture2D, ID3D11Texture2D, u32, u32)>, // (dessin, lecture, largeur, hauteur)
}

impl Player {
    pub fn open(path: &Path) -> Result<Self> {
        unsafe {
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            let (device, context) = create_device(None)?;
            let state = Arc::new(AtomicU32::new(0));
            let notify: IMFMediaEngineNotify = Notify(state.clone()).into();
            let mut a = None;
            MFCreateAttributes(&mut a, 3)?;
            let a = a.unwrap();
            a.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify.cast::<IUnknown>()?)?;
            a.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &device_manager(&device)?)?;
            a.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32)?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(0, &a)?;
            engine.SetSource(&BSTR::from(path.to_string_lossy().as_ref()))?;
            Ok(Self { engine, device, context, state, track: 1, chosen: 0, textures: None })
        }
    }

    pub fn failed(&self) -> bool {
        self.state.load(Ordering::Relaxed) == FAILED
    }

    pub fn ready(&self) -> bool {
        self.state.load(Ordering::Relaxed) == READY
    }

    /// Nouvelle image à afficher, s'il y en a une.
    pub fn frame(&mut self) -> Result<Option<ColorImage>> {
        if !self.ready() {
            return Ok(None);
        }
        if self.chosen != self.track {
            // Sans ça, Windows joue la dernière piste : le micro tout seul.
            self.chosen = self.track;
            self.choose_audio(self.track)?;
        }
        unsafe {
            // Appel direct : S_FALSE (« rien de neuf ») serait sinon pris pour un succès.
            let mut pts = 0;
            let hr = (Interface::vtable(&self.engine).OnVideoStreamTick)(self.engine.as_raw(), &mut pts);
            if hr != S_OK {
                return Ok(None);
            }
            if self.textures.is_none() {
                let (mut w, mut h) = (0, 0);
                self.engine.GetNativeVideoSize(Some(&mut w), Some(&mut h))?;
                let bind = (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32;
                let draw = texture(&self.device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, bind, 0, false)?;
                let read = texture(&self.device, w, h, DXGI_FORMAT_B8G8R8A8_UNORM, 0, 0, true)?;
                self.textures = Some((draw, read, w, h));
            }
            let (draw, read, w, h) = self.textures.as_ref().unwrap();
            let all = RECT { left: 0, top: 0, right: *w as i32, bottom: *h as i32 };
            self.engine.TransferVideoFrame(draw, None, &all, None)?;
            self.context.CopyResource(read, draw);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(read, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut pixels = Vec::with_capacity((w * h) as usize);
            for y in 0..*h as usize {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize);
                let row = std::slice::from_raw_parts(row, *w as usize * 4);
                pixels.extend(row.chunks_exact(4).map(|p| Color32::from_rgb(p[2], p[1], p[0])));
            }
            self.context.Unmap(read, 0);
            Ok(Some(ColorImage::new([*w as usize, *h as usize], pixels)))
        }
    }

    /// Pistes actives. Numérotation propre à ce lecteur : 0 pour l'image, puis le son.
    pub fn active(&self) -> Vec<bool> {
        let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() else { return vec![] };
        let n = unsafe { ex.GetNumberOfStreams().unwrap_or(0) };
        (0..n).map(|i| unsafe { ex.GetStreamSelection(i) }.is_ok_and(|b| b.as_bool())).collect()
    }

    /// Une piste son jouée seule, à côté du lecteur principal.
    pub fn follow(&mut self, main: &Player, speed: f64) {
        if !self.ready() {
            return;
        }
        if self.chosen != self.track {
            self.chosen = self.track;
            let _ = self.choose_audio(self.track);
            if let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() {
                let _ = unsafe { ex.SetStreamSelection(0, false).and_then(|_| ex.ApplyStreamSelections()) };
            }
            self.set_speed(speed);
        }
        if main.paused() {
            return if self.paused() { } else { self.pause() };
        }
        if (self.time() - main.time()).abs() > 0.08 {
            self.seek(main.time());
        }
        if self.paused() {
            self.play();
        }
    }

    /// Ne garde que l'image et une piste son.
    pub fn choose_audio(&self, track: u32) -> Result<()> {
        let ex: IMFMediaEngineEx = self.engine.cast()?;
        unsafe {
            for i in 1..ex.GetNumberOfStreams()? {
                ex.SetStreamSelection(i, i == track)?;
            }
            ex.ApplyStreamSelections()
        }
    }

    pub fn duration(&self) -> f64 {
        let d = unsafe { self.engine.GetDuration() };
        if d.is_finite() { d } else { 0.0 }
    }

    pub fn time(&self) -> f64 {
        unsafe { self.engine.GetCurrentTime() }
    }

    pub fn seek(&self, t: f64) {
        let _ = unsafe { self.engine.SetCurrentTime(t.clamp(0.0, self.duration())) };
    }

    pub fn paused(&self) -> bool {
        unsafe { self.engine.IsPaused().as_bool() || self.engine.IsEnded().as_bool() }
    }

    pub fn play(&self) {
        let _ = unsafe { self.engine.Play() };
    }

    pub fn pause(&self) {
        let _ = unsafe { self.engine.Pause() };
    }

    pub fn set_volume(&self, v: f64) {
        let _ = unsafe { self.engine.SetVolume(v) };
    }

    /// Piste son à jouer : 1 le mélange, 2 le PC, 3 le micro. Prise en compte à l'image suivante.
    pub fn set_track(&mut self, track: u32) {
        self.track = track;
    }

    pub fn set_speed(&self, v: f64) {
        unsafe {
            let _ = self.engine.SetDefaultPlaybackRate(v);
            let _ = self.engine.SetPlaybackRate(v);
        }
    }

    /// Avance ou recule d'une image, en pause.
    pub fn step(&self, forward: bool) {
        self.pause();
        if let Ok(ex) = self.engine.cast::<IMFMediaEngineEx>() {
            let _ = unsafe { ex.FrameStep(forward) };
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = unsafe { self.engine.Shutdown() };
    }
}
