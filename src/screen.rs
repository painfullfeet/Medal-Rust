// Capture de l'écran principal (DXGI), curseur, mise à l'échelle sur la carte graphique.

use std::mem::ManuallyDrop;
use std::time::{Duration, Instant};

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Media::MediaFoundation::{IMFDXGIDeviceManager, MFCreateDXGIDeviceManager};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result};

use crate::encode::fail;

fn name(wide: &[u16]) -> String {
    String::from_utf16_lossy(wide).trim_end_matches('\0').to_string()
}

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub manager: IMFDXGIDeviceManager,
    pub luid: LUID,
    output: IDXGIOutput1,
    pub origin: (i32, i32), // coin de l'écran filmé, dans le bureau de Windows
}

struct Screen {
    output: IDXGIOutput1,
    h: isize,
    id: String,
    area: RECT,
}

impl Screen {
    fn primary(&self) -> bool {
        self.area.left == 0 && self.area.top == 0 // toujours vrai pour l'écran principal de Windows
    }
}

fn adapters() -> Result<Vec<(IDXGIAdapter1, String, Vec<Screen>)>> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut list = Vec::new();
        for i in 0.. {
            let Ok(a) = factory.EnumAdapters1(i) else { break };
            let d = a.GetDesc1()?;
            if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
                continue;
            }
            let screens = (0..).map_while(|j| a.EnumOutputs(j).ok()).filter_map(|o| {
                let d = o.GetDesc().ok()?;
                Some(Screen { output: o.cast().ok()?, h: d.Monitor.0 as isize, id: name(&d.DeviceName), area: d.DesktopCoordinates })
            });
            let screens = screens.collect();
            list.push((a, name(&d.Description), screens));
        }
        Ok(list)
    }
}

/// Cartes utilisables. ponytail: seulement celles qui ont un écran ; une autre carte
/// demanderait de copier chaque image par le processeur.
pub fn gpu_names() -> Vec<String> {
    adapters().unwrap_or_default().into_iter().filter(|a| !a.2.is_empty()).map(|a| a.1).collect()
}

pub struct Monitor {
    pub h: isize,
    pub id: String, // vide pour l'écran principal
    pub name: String,
    pub size: String,
    pub area: RECT,
}

/// Écrans branchés, le principal d'abord.
pub fn monitors() -> Vec<Monitor> {
    let mut all: Vec<Screen> = adapters().unwrap_or_default().into_iter().flat_map(|a| a.2).collect();
    all.sort_by_key(|s| !s.primary());
    let make = |(i, s): (usize, Screen)| {
        let main = s.primary();
        let size = format!("{} x {}", s.area.right - s.area.left, s.area.bottom - s.area.top);
        let name = format!("Écran {}{}", i + 1, if main { ", principal" } else { "" });
        Monitor { h: s.h, id: if main { String::new() } else { s.id }, name, size, area: s.area }
    };
    all.into_iter().enumerate().map(make).collect()
}

/// (identifiant, nom lisible) pour les réglages.
pub fn screens() -> Vec<(String, String)> {
    monitors().into_iter().map(|m| (m.id, format!("{} ({})", m.name, m.size))).collect()
}

/// Photo réduite d'une zone de l'écran, pour l'aperçu.
pub fn snapshot(area: RECT, width: i32) -> Option<eframe::egui::ColorImage> {
    use windows::Win32::Graphics::Gdi::*;
    let (w, h) = (area.right - area.left, area.bottom - area.top);
    if w <= 0 || h <= 0 {
        return None;
    }
    let height = width * h / w;
    let mut raw = vec![0u8; (width * height * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let dc = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(dc, bmp.into());
        SetStretchBltMode(dc, HALFTONE);
        let ok = StretchBlt(dc, 0, 0, width, height, Some(screen), area.left, area.top, w, h, SRCCOPY).as_bool();
        SelectObject(dc, old);
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // de haut en bas
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let lines = GetDIBits(dc, bmp, 0, height as u32, Some(raw.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(dc);
        ReleaseDC(None, screen);
        if !ok || lines != height {
            return None;
        }
    }
    let rgb: Vec<u8> = raw.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    Some(eframe::egui::ColorImage::from_rgb([width as usize, height as usize], &rgb))
}

impl Gpu {
    /// Ouvre la carte de l'écran voulu ; s'il est débranché, celle de l'écran principal.
    pub fn open(wanted: &str, screen: &str) -> Result<Self> {
        let mut list = adapters()?;
        let known = !screen.is_empty() && list.iter().any(|a| a.2.iter().any(|s| s.id == screen));
        list.iter_mut().for_each(|a| a.2.retain(|s| if known { s.id == screen } else { s.primary() }));
        list.retain(|a| !a.2.is_empty());
        let i = list.iter().position(|a| a.1 == wanted).unwrap_or(0);
        if list.is_empty() {
            return Err(fail("Aucun écran trouvé"));
        }
        let (adapter, _, mut found) = list.swap_remove(i);
        let s = found.swap_remove(0);
        let (device, context) = create_device(Some(&adapter))?;
        let manager = device_manager(&device)?;
        let luid = unsafe { adapter.GetDesc1()?.AdapterLuid };
        Ok(Self { device, context, manager, luid, output: s.output, origin: (s.area.left, s.area.top) })
    }

    pub fn nv12(&self, w: u32, h: u32, staging: bool) -> Result<ID3D11Texture2D> {
        let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
        texture(&self.device, w, h, DXGI_FORMAT_NV12, if staging { 0 } else { bind }, 0, staging)
    }

    /// Copie l'image en mémoire normale, pour l'encodeur du processeur.
    pub fn read_nv12(&self, tex: &ID3D11Texture2D, staging: &ID3D11Texture2D, w: u32, h: u32) -> Result<Vec<u8>> {
        unsafe {
            self.context.CopyResource(staging, tex);
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
            let mut v = Vec::with_capacity((w * h * 3 / 2) as usize);
            for y in 0..(h * 3 / 2) as usize {
                let row = (m.pData as *const u8).add(y * m.RowPitch as usize);
                v.extend_from_slice(std::slice::from_raw_parts(row, w as usize));
            }
            self.context.Unmap(staging, 0);
            Ok(v)
        }
    }
}

pub fn create_device(adapter: Option<&IDXGIAdapter1>) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    unsafe {
        let (mut device, mut context) = (None, None);
        let adapter: Option<IDXGIAdapter> = adapter.map(|a| a.cast()).transpose()?;
        let kind = if adapter.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
        D3D11CreateDevice(
            adapter.as_ref(),
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
        let device: ID3D11Device = device.unwrap();
        // Media Foundation utilise la carte depuis ses propres threads.
        let _ = device.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
        Ok((device, context.unwrap()))
    }
}

pub fn device_manager(device: &ID3D11Device) -> Result<IMFDXGIDeviceManager> {
    unsafe {
        let (mut token, mut manager) = (0, None);
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager: IMFDXGIDeviceManager = manager.unwrap();
        manager.ResetDevice(device, token)?;
        Ok(manager)
    }
}

pub fn texture(
    device: &ID3D11Device,
    w: u32,
    h: u32,
    format: DXGI_FORMAT,
    bind: u32,
    misc: u32,
    staging: bool,
) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if staging { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: bind,
        CPUAccessFlags: if staging { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        MiscFlags: misc,
    };
    let mut t = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut t))? };
    Ok(t.unwrap())
}

/// La dernière image connue de l'écran, avec le curseur dessiné dessus.
pub struct Grabber {
    dup: Option<IDXGIOutputDuplication>,
    retry: Instant,
    clean: Option<ID3D11Texture2D>,
    composed: Option<ID3D11Texture2D>,
    pub size: (u32, u32),
}

impl Grabber {
    pub fn new() -> Self {
        Self { dup: None, retry: Instant::now(), clean: None, composed: None, size: (0, 0) }
    }

    /// Va chercher l'image la plus récente. Pendant un changement d'écran
    /// (plein écran, UAC), l'ancienne est répétée et la capture se relance seule.
    pub fn refresh(&mut self, gpu: &Gpu) -> Result<()> {
        if self.dup.is_none() && Instant::now() >= self.retry {
            self.retry = Instant::now() + Duration::from_millis(250);
            self.dup = unsafe { gpu.output.DuplicateOutput(&gpu.device).ok() };
        }
        if let Some(dup) = self.dup.clone() {
            // Au premier passage il faut attendre l'image, ensuite jamais.
            let wait = if self.clean.is_none() { 200 } else { 0 };
            match self.acquire(gpu, &dup, wait) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {}
                Err(_) => {
                    self.dup = None;
                    unsafe { gpu.device.GetDeviceRemovedReason()? }; // carte réinitialisée : tout relancer
                }
            }
        }
        if let (Some(clean), Some(composed)) = (&self.clean, &self.composed) {
            unsafe { gpu.context.CopyResource(composed, clean) };
            draw_cursor(composed, gpu.origin);
        }
        Ok(())
    }

    /// La capture ne répond plus (un écran immobile, lui, répond).
    pub fn lost(&self) -> bool {
        self.dup.is_none()
    }

    /// Oublie tout : la carte graphique va être rouverte.
    pub fn lose(&mut self) {
        *self = Self::new();
    }

    /// `None` tant qu'aucune image n'est arrivée.
    pub fn image(&self) -> Option<&ID3D11Texture2D> {
        self.composed.as_ref()
    }

    fn acquire(&mut self, gpu: &Gpu, dup: &IDXGIOutputDuplication, wait: u32) -> Result<()> {
        unsafe {
            let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            dup.AcquireNextFrame(wait, &mut info, &mut res)?;
            let r = (|| {
                if info.LastPresentTime == 0 && self.clean.is_some() {
                    return Ok(()); // seul le curseur a bougé
                }
                let tex: ID3D11Texture2D = res.unwrap().cast()?;
                let mut d = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut d);
                if self.clean.is_none() || self.size != (d.Width, d.Height) {
                    let make = |misc| {
                        let bind = D3D11_BIND_RENDER_TARGET.0 as u32;
                        texture(&gpu.device, d.Width, d.Height, d.Format, bind, misc, false)
                    };
                    self.clean = Some(make(0)?);
                    self.composed = Some(make(D3D11_RESOURCE_MISC_GDI_COMPATIBLE.0 as u32)?);
                    self.size = (d.Width, d.Height);
                }
                gpu.context.CopyResource(self.clean.as_ref().unwrap(), &tex);
                Ok(())
            })();
            let _ = dup.ReleaseFrame();
            r
        }
    }
}

/// Faux quand Windows cache le bureau : PC verrouillé, question de sécurité.
pub fn desktop_visible() -> bool {
    use windows::Win32::System::StationsAndDesktops::*;
    unsafe {
        let d = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS);
        d.map(|d| CloseDesktop(d)).is_ok()
    }
}

// DXGI ne met pas le curseur dans l'image : on le dessine nous-mêmes s'il est visible.
fn draw_cursor(tex: &ID3D11Texture2D, origin: (i32, i32)) {
    unsafe {
        let mut ci = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ..Default::default() };
        if GetCursorInfo(&mut ci).is_err() || ci.flags != CURSOR_SHOWING {
            return;
        }
        let mut icon = ICONINFO::default();
        if GetIconInfo(ci.hCursor.into(), &mut icon).is_err() {
            return;
        }
        let _ = DeleteObject(icon.hbmMask.into());
        let _ = DeleteObject(icon.hbmColor.into());
        let Ok(surface) = tex.cast::<IDXGISurface1>() else { return };
        let Ok(dc) = surface.GetDC(false) else { return };
        let (x, y) = (ci.ptScreenPos.x - origin.0 - icon.xHotspot as i32, ci.ptScreenPos.y - origin.1 - icon.yHotspot as i32);
        let _ = DrawIconEx(dc, x, y, ci.hCursor.into(), 0, 0, 0, None, DI_NORMAL);
        let _ = surface.ReleaseDC(None);
    }
}

/// Une seule fenêtre, même cachée derrière une autre. Rien n'est injecté dans le jeu.
pub struct WindowGrab {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    device: IDirect3DDevice,
    tex: Option<ID3D11Texture2D>,
    asked: SizeInt32,
    pub size: (u32, u32),
}

impl WindowGrab {
    /// `h` : une fenêtre, ou un écran entier si `monitor`.
    pub fn new(gpu: &Gpu, h: isize, monitor: bool) -> Result<Self> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::System::WinRT::Direct3D11::CreateDirect3D11DeviceFromDXGIDevice;
        use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
        let make: IGraphicsCaptureItemInterop = windows::core::factory::<GraphicsCaptureItem, _>()?;
        let item: GraphicsCaptureItem = unsafe {
            if monitor { make.CreateForMonitor(windows::Win32::Graphics::Gdi::HMONITOR(h as _))? } else { make.CreateForWindow(HWND(h as _))? }
        };
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&gpu.device.cast::<IDXGIDevice>()?)? }.cast()?;
        let asked = item.Size()?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, asked)?;
        let session = pool.CreateCaptureSession(&item)?;
        let _ = session.SetIsBorderRequired(false); // Windows 10 garde son liseré jaune, hors de la vidéo
        session.StartCapture()?;
        Ok(Self { pool, session, device, tex: None, asked, size: (0, 0) })
    }

    /// La dernière image connue de la fenêtre.
    pub fn image(&mut self, gpu: &Gpu) -> Result<Option<&ID3D11Texture2D>> {
        use windows::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
        let mut last = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            last = Some(f);
        }
        if let Some(f) = last {
            let src: ID3D11Texture2D = unsafe { f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()? };
            let mut d = D3D11_TEXTURE2D_DESC::default();
            unsafe { src.GetDesc(&mut d) };
            if self.tex.is_none() || self.size != (d.Width, d.Height) {
                self.tex = Some(texture(&gpu.device, d.Width, d.Height, d.Format, D3D11_BIND_RENDER_TARGET.0 as u32, 0, false)?);
                self.size = (d.Width, d.Height);
            }
            unsafe { gpu.context.CopyResource(self.tex.as_ref().unwrap(), &src) };
            let now = f.ContentSize()?;
            if now != self.asked && now.Width > 0 && now.Height > 0 {
                self.asked = now;
                self.pool.Recreate(&self.device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, now)?;
            }
        }
        Ok(self.tex.as_ref())
    }
}

impl Drop for WindowGrab {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// Réduit, recadre et convertit l'image pour l'encodeur, sans passer par le processeur.
pub struct Scaler {
    video: ID3D11VideoDevice,
    ctx: ID3D11VideoContext,
    proc_: ID3D11VideoProcessor,
    list: ID3D11VideoProcessorEnumerator,
    input: (u32, u32),
    out: (u32, u32),
    pool: Vec<(ID3D11Texture2D, ID3D11VideoProcessorOutputView)>,
    next: usize,
}

impl Scaler {
    pub fn new(gpu: &Gpu, input: (u32, u32), out: (u32, u32), fps: u32) -> Result<Self> {
        unsafe {
            let video: ID3D11VideoDevice = gpu.device.cast()?;
            let ctx: ID3D11VideoContext = gpu.context.cast()?;
            let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
            let list = video.CreateVideoProcessorEnumerator(&D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: rate,
                InputWidth: input.0,
                InputHeight: input.1,
                OutputFrameRate: rate,
                OutputWidth: out.0,
                OutputHeight: out.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            })?;
            let proc_ = video.CreateVideoProcessor(&list, 0)?;
            ctx.VideoProcessorSetStreamFrameFormat(&proc_, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            // Entrée : RVB complet. Sortie : BT.709, plage 16-235.
            let rgb = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 2 << 4 };
            let yuv = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 2 | 1 << 4 };
            ctx.VideoProcessorSetStreamColorSpace(&proc_, 0, &rgb);
            ctx.VideoProcessorSetOutputColorSpace(&proc_, &yuv);
            // Plusieurs images d'avance : l'encodeur peut encore lire les précédentes.
            let mut pool = Vec::new();
            for _ in 0..8 {
                let t = gpu.nv12(out.0, out.1, false)?;
                let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                    ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                    ..Default::default()
                };
                let mut v = None;
                video.CreateVideoProcessorOutputView(&t, &list, &desc, Some(&mut v))?;
                pool.push((t, v.unwrap()));
            }
            Ok(Self { video, ctx, proc_, list, input, out, pool, next: 0 })
        }
    }

    pub fn fits(&self, input: (u32, u32)) -> bool {
        self.input == input
    }

    pub fn scale(&mut self, src: &ID3D11Texture2D, area: RECT) -> Result<&ID3D11Texture2D> {
        unsafe {
            let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            let mut view = None;
            self.video.CreateVideoProcessorInputView(src, &self.list, &desc, Some(&mut view))?;
            let dest = fit(((area.right - area.left) as u32, (area.bottom - area.top) as u32), self.out);
            self.ctx.VideoProcessorSetStreamSourceRect(&self.proc_, 0, true, Some(&area));
            self.ctx.VideoProcessorSetStreamDestRect(&self.proc_, 0, true, Some(&dest));
            let mut stream = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(view),
                ..Default::default()
            }];
            self.next = (self.next + 1) % self.pool.len();
            let (tex, out) = &self.pool[self.next];
            let r = self.ctx.VideoProcessorBlt(&self.proc_, out, 0, &stream);
            ManuallyDrop::drop(&mut stream[0].pInputSurface);
            r?;
            Ok(tex)
        }
    }
}

/// Place l'image au centre sans la déformer (bandes noires si la fenêtre change de forme).
fn fit(src: (u32, u32), out: (u32, u32)) -> RECT {
    let k = (out.0 as f64 / src.0 as f64).min(out.1 as f64 / src.1 as f64);
    let (w, h) = ((src.0 as f64 * k).round() as i32, (src.1 as f64 * k).round() as i32);
    let (x, y) = ((out.0 as i32 - w) / 2, (out.1 as i32 - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_centers_without_stretching() {
        assert_eq!(fit((1920, 1080), (1280, 720)), RECT { left: 0, top: 0, right: 1280, bottom: 720 });
        assert_eq!(fit((500, 500), (1280, 720)), RECT { left: 280, top: 0, right: 1000, bottom: 720 });
    }
}
