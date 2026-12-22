// Petite notif en haut à gauche de l'écran, par-dessus le jeu. Elle laisse passer
// les clics, ne prend jamais le focus et n'apparaît pas dans les vidéos.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Result, w};

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Wait,
    Saved,
    Record,
    Stopped,
    Error,
}

struct Note {
    kind: Kind,
    title: String,
    detail: String,
}

const ENTER: f32 = 0.18;
const LEAVE: f32 = 0.22;

pub fn show(kind: Kind, title: impl Into<String>, detail: impl Into<String>) {
    static TX: OnceLock<Sender<Note>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel();
        std::thread::spawn(move || run(rx));
        tx
    });
    let _ = tx.send(Note { kind, title: title.into(), detail: detail.into() });
}

fn run(rx: Receiver<Note>) {
    // La fenêtre n'existe que le temps de la notif : rien ne tourne le reste du temps.
    while let Ok(first) = rx.recv() {
        if let Err(e) = unsafe { one(first, &rx) } {
            eprintln!("Notif impossible : {e}");
        }
    }
}

unsafe fn one(mut note: Note, rx: &Receiver<Note>) -> Result<()> {
    unsafe {
        let style = WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
        let h = CreateWindowExW(style, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1, 1, None, None, None, None)?;
        if std::env::var_os("NOTIF_VISIBLE").is_none() {
            // Refusé : la notif se verrait seulement dans les vidéos, ce n'est pas grave.
            if let Err(e) = SetWindowDisplayAffinity(h, WDA_EXCLUDEFROMCAPTURE) {
                eprintln!("Notif visible dans les vidéos : {e}");
            }
        }
        // Transparente seulement maintenant : Windows refuse la protection sur une fenêtre qui l'est déjà.
        SetWindowLongW(h, GWL_EXSTYLE, (style | WS_EX_LAYERED).0 as i32);
        let scale = GetDpiForSystem() as f32 / 96.0;
        let mut card = Card::new(&note, scale)?;
        let _ = ShowWindow(h, SW_SHOWNOACTIVATE);
        let (born, mut until) = (Instant::now(), Instant::now() + hold(note.kind));
        loop {
            while let Ok(n) = rx.try_recv() {
                note = n;
                card = Card::new(&note, scale)?;
                until = Instant::now() + hold(note.kind);
            }
            let ease = |x: f32| 1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3);
            let enter = ease(born.elapsed().as_secs_f32() / ENTER);
            let left = Instant::now().saturating_duration_since(until).as_secs_f32() / LEAVE;
            card.present(h, 20.0 - 28.0 * (1.0 - enter), 20.0, scale, enter * (1.0 - left.min(1.0)))?;
            if left >= 1.0 {
                break;
            }
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            let moving = enter < 1.0 || left > 0.0;
            std::thread::sleep(Duration::from_millis(if moving { 12 } else { 50 }));
        }
        DestroyWindow(h)
    }
}

fn hold(k: Kind) -> Duration {
    Duration::from_millis(match k {
        Kind::Error => 6000,
        Kind::Wait => 8000, // remplacée dès que le clip est écrit
        _ => 2600,
    })
}

/// Image de la notif, dessinée une fois puis seulement déplacée.
struct Card {
    dc: HDC,
    bmp: HBITMAP,
    size: SIZE,
}

impl Drop for Card {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteDC(self.dc);
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

impl Card {
    unsafe fn new(n: &Note, k: f32) -> Result<Self> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let font = |size: f32, weight: i32, name| {
                let h = -(size * k).round() as i32;
                CreateFontW(h, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, name)
            };
            let fonts = [font(17.0, 600, w!("Bahnschrift")), font(13.0, 400, w!("Segoe UI")), font(17.0, 400, w!("Segoe MDL2 Assets"))];
            let wide = |s: &str, f: HFONT| {
                SelectObject(dc, f.into());
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(dc, &utf16(s), &mut size);
                size.cx
            };
            let text = wide(&n.title, fonts[0]).max(wide(&n.detail, fonts[1])).min((420.0 * k) as i32);
            let left = (58.0 * k) as i32;
            let size = SIZE { cx: left + text + (20.0 * k) as i32, cy: (58.0 * k) as i32 };

            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: size.cx,
                    biHeight: -size.cy,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            SelectObject(dc, bmp.into());
            let card = Self { dc, bmp, size };
            let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size.cx * size.cy) as usize);

            let (back, line, round) = ([25.0, 25.0, 29.0], [57.0, 57.0, 67.0], 14.0 * k);
            let (color, glyph): ([f32; 3], &str) = match n.kind {
                Kind::Wait => ([236.0, 236.0, 241.0], "\u{E8C6}"),
                Kind::Saved => ([134.0, 199.0, 155.0], "\u{E73E}"),
                Kind::Record => ([240.0, 113.0, 120.0], "\u{E7C8}"),
                Kind::Stopped => ([162.0, 162.0, 174.0], "\u{E71A}"),
                Kind::Error => ([240.0, 113.0, 120.0], "\u{E783}"),
            };
            let (w, h) = (size.cx as f32, size.cy as f32);
            let mid = (h / 2.0, h / 2.0);
            // Distance au bord du rectangle arrondi : négative à l'intérieur.
            let edge = |x: f32, y: f32| {
                let (qx, qy) = ((x - w / 2.0).abs() - w / 2.0 + round, (y - h / 2.0).abs() - h / 2.0 + round);
                qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - round
            };
            let at = |i: usize| ((i % size.cx as usize) as f32 + 0.5, (i / size.cx as usize) as f32 + 0.5);
            for (i, p) in pixels.iter_mut().enumerate() {
                let (x, y) = at(i);
                let border = (edge(x, y) + 1.5).clamp(0.0, 1.0);
                let disc = (18.0 * k - (x - mid.0).hypot(y - mid.1) + 0.5).clamp(0.0, 1.0);
                let c = |j: usize| {
                    let base = back[j] + (line[j] - back[j]) * border;
                    (base + (color[j] - base) * disc) as u32
                };
                *p = c(0) << 16 | c(1) << 8 | c(2);
            }

            SetBkMode(dc, TRANSPARENT);
            let write = |s: &str, f: HFONT, rgb: u32, mut r: RECT, flags| {
                SelectObject(dc, f.into());
                SetTextColor(dc, COLORREF(rgb));
                DrawTextW(dc, &mut utf16(s), &mut r, flags | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX);
            };
            let px = |v: f32| (v * k) as i32;
            write(glyph, fonts[2], 0x001B1717, RECT { left: 0, top: 0, right: size.cy, bottom: size.cy }, DT_CENTER);
            let row = |top: f32, bottom: f32| RECT { left, top: px(top), right: left + text, bottom: px(bottom) };
            if n.detail.is_empty() {
                write(&n.title, fonts[0], 0x00F5F2F2, row(0.0, 58.0), DT_END_ELLIPSIS);
            } else {
                write(&n.title, fonts[0], 0x00F5F2F2, row(9.0, 32.0), DT_END_ELLIPSIS);
                write(&n.detail, fonts[1], 0x00AEA2A2, row(30.0, 50.0), DT_END_ELLIPSIS);
            }
            let _ = GdiFlush();
            fonts.iter().for_each(|f| {
                let _ = DeleteObject((*f).into());
            });

            // GDI ne connaît pas la transparence : on découpe les coins arrondis après coup.
            for (i, p) in pixels.iter_mut().enumerate() {
                let (x, y) = at(i);
                let a = (0.5 - edge(x, y)).clamp(0.0, 1.0);
                let c = |s: u32| ((*p >> s & 255) as f32 * a) as u32;
                *p = ((a * 255.0) as u32) << 24 | c(16) << 16 | c(8) << 8 | c(0);
            }
            Ok(card)
        }
    }

    unsafe fn present(&self, h: HWND, x: f32, y: f32, k: f32, alpha: f32) -> Result<()> {
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (alpha.clamp(0.0, 1.0) * 255.0) as u8,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let at = POINT { x: (x * k) as i32, y: (y * k) as i32 };
        let zero = POINT::default();
        unsafe { UpdateLayeredWindow(h, None, Some(&at), Some(&self.size), Some(self.dc), Some(&zero), COLORREF(0), Some(&blend), ULW_ALPHA) }
    }
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}
