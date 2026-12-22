// Icône près de l'heure. Elle a son propre fil : elle répond même quand la fenêtre est cachée.

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, Result, w};

use crate::engine::{Cmd, Status, lock};
use crate::install::NAME;
use crate::packet::SEC;

pub const CLASS: PCWSTR = w!("MedalRustIcone");
pub const OPEN: u32 = WM_APP + 1;
pub const QUIT: u32 = WM_APP + 2;
const HIDE: u32 = WM_APP + 3;
const ICON: u32 = WM_APP + 4;
const TICK: usize = 1;
const LATER: usize = 2;

pub static QUITTING: AtomicBool = AtomicBool::new(false);
static WINDOW: AtomicIsize = AtomicIsize::new(0);
static LINK: OnceLock<(Sender<Cmd>, Arc<Mutex<Status>>)> = OnceLock::new();
static STATE: Mutex<(u8, String)> = Mutex::new((255, String::new()));

pub fn start(tx: Sender<Cmd>, status: Arc<Mutex<Status>>, hidden: bool) {
    let _ = LINK.set((tx, status));
    std::thread::spawn(move || {
        if let Err(e) = unsafe { run(hidden) } {
            eprintln!("Icône impossible : {e}"); // la croix quitte alors vraiment l'appli
        }
        WINDOW.store(0, Ordering::Relaxed);
    });
}

/// Cache la fenêtre principale. Faux s'il n'y a pas d'icône pour la rouvrir.
pub fn hide() -> bool {
    let h = WINDOW.load(Ordering::Relaxed);
    h != 0 && unsafe { PostMessageW(Some(HWND(h as _)), HIDE, WPARAM(0), LPARAM(0)) }.is_ok()
}

unsafe fn run(hidden: bool) -> Result<()> {
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(proc_), lpszClassName: CLASS, ..Default::default() };
        RegisterClassW(&class);
        let h = CreateWindowExW(WS_EX_TOOLWINDOW, CLASS, w!(""), WS_POPUP, 0, 0, 0, 0, None, None, None, None)?;
        refresh(h, true);
        WINDOW.store(h.0 as isize, Ordering::Relaxed);
        SetTimer(Some(h), TICK, 1000, None);
        if hidden {
            SetTimer(Some(h), LATER, 1200, None); // la fenêtre se montre toute seule à sa première image
        }
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).as_bool() {
            DispatchMessageW(&m);
        }
        Ok(())
    }
}

unsafe extern "system" fn proc_(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    static CREATED: OnceLock<u32> = OnceLock::new();
    unsafe {
        match msg {
            ICON if l.0 as u32 == WM_LBUTTONUP => open(),
            ICON if l.0 as u32 == WM_RBUTTONUP => menu(h),
            OPEN => open(),
            QUIT => quit(),
            HIDE => show(SW_HIDE),
            WM_TIMER if w.0 == LATER => {
                let _ = KillTimer(Some(h), LATER);
                show(SW_HIDE);
            }
            WM_TIMER => refresh(h, false),
            // L'Explorateur a redémarré : il a oublié toutes les icônes.
            m if m == *CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated"))) => refresh(h, true),
            _ => return DefWindowProcW(h, msg, w, l),
        }
        LRESULT(0)
    }
}

/// La fenêtre de l'appli, reconnue par sa classe : lire son titre d'ici pourrait bloquer.
pub fn main_window() -> Option<HWND> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (mut pid, mut t) = (0, [0u16; 32]);
            GetWindowThreadProcessId(h, Some(&mut pid));
            let n = GetClassNameW(h, &mut t) as usize;
            if pid == std::process::id() && String::from_utf16_lossy(&t[..n]) == "Window Class" {
                *(out.0 as *mut Option<HWND>) = Some(h);
                return false.into();
            }
            true.into()
        }
    }
    let mut found = None;
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut found as *mut _ as isize)) };
    found
}

fn show(how: SHOW_WINDOW_CMD) {
    if let Some(h) = main_window() {
        let _ = unsafe { ShowWindow(h, how) };
    }
}

fn open() {
    if let Some(h) = main_window() {
        unsafe {
            let _ = ShowWindow(h, if IsIconic(h).as_bool() { SW_RESTORE } else { SW_SHOW });
            let _ = SetForegroundWindow(h);
        }
    }
}

/// Comme un clic sur la croix, mais pour de vrai : l'appli finit d'écrire ses vidéos.
fn quit() {
    QUITTING.store(true, Ordering::Relaxed);
    if let Some(h) = main_window() {
        unsafe {
            if !IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_SHOWMINNOACTIVE); // cachée, elle ne lirait pas la demande
            }
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

fn menu(h: HWND) {
    let Some((tx, status)) = LINK.get() else { return };
    let (on, long) = {
        let s = lock(status);
        (s.buffering, s.long.is_some())
    };
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let rows = [
            (1, "Ouvrir"),
            (0, ""),
            (2, "Sauver un clip"),
            (3, if long { "Arrêter l'enregistrement" } else { "Enregistrer l'écran" }),
            (4, if on { "Mettre en pause" } else { "Reprendre" }),
            (0, ""),
            (5, "Quitter (plus rien n'est filmé)"),
        ];
        for (id, text) in rows {
            let _ = AppendMenuW(m, if id == 0 { MF_SEPARATOR } else { MF_STRING }, id, &HSTRING::from(text));
        }
        let _ = SetMenuDefaultItem(m, 1, 0);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(h); // sinon le menu ne se ferme pas en cliquant ailleurs
        let picked = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, None, h, None);
        let _ = DestroyMenu(m);
        match picked.0 {
            1 => open(),
            2 => drop(tx.send(Cmd::Clip)),
            3 => drop(tx.send(Cmd::ToggleLong)),
            4 => drop(tx.send(Cmd::TogglePause)),
            5 => quit(),
            _ => {}
        }
        refresh(h, false);
    }
}

fn refresh(h: HWND, new: bool) {
    let Some((_, status)) = LINK.get() else { return };
    let (kind, text) = {
        let s = lock(status);
        match () {
            _ if s.error.is_some() => (3, "problème de capture".to_string()),
            _ if s.long.is_some() => (1, "enregistrement en cours".into()),
            _ if !s.buffering => (2, "en pause, rien n'est filmé".into()),
            _ => (0, format!("{} s en mémoire", s.buffered / SEC)),
        }
    };
    let mut last = lock(&STATE);
    if !new && *last == (kind, text.clone()) {
        return;
    }
    unsafe {
        let mut d = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: h,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: ICON,
            hIcon: picture(kind),
            ..Default::default()
        };
        let tip: Vec<u16> = format!("{NAME} : {text}").encode_utf16().take(127).collect();
        d.szTip[..tip.len()].copy_from_slice(&tip);
        // Au démarrage de Windows la barre n'est pas toujours prête : on réessaie à la seconde suivante.
        let ok = if new || last.0 == 255 { Shell_NotifyIconW(NIM_ADD, &d) } else { Shell_NotifyIconW(NIM_MODIFY, &d) };
        *last = if ok.as_bool() { (kind, text) } else { (255, String::new()) };
    }
}

/// Le logo, avec une pastille : rouge en enregistrement, grise en pause, orange en panne.
fn picture(kind: u8) -> HICON {
    static ALL: OnceLock<[isize; 4]> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        let logo = image::load_from_memory(include_bytes!("../assets/icone.png")).map(|i| i.thumbnail_exact(32, 32).to_rgba8()).unwrap_or_default();
        [None, Some([232, 72, 72]), Some([150, 150, 160]), Some([240, 150, 50])].map(|dot: Option<[u8; 3]>| {
            let mut img = logo.clone();
            for (x, y, p) in img.enumerate_pixels_mut() {
                if let Some([r, g, b]) = dot.filter(|_| (x as f32 - 23.0).hypot(y as f32 - 23.0) < 8.5) {
                    *p = image::Rgba([r, g, b, 255]);
                }
                p.0.swap(0, 2); // Windows veut bleu, vert, rouge
            }
            let mask = [0u8; 128];
            let bits = img.as_raw();
            if bits.len() != 32 * 32 * 4 {
                return 0;
            }
            unsafe { CreateIcon(None, 32, 32, 1, 32, mask.as_ptr(), bits.as_ptr()) }.map_or(0, |i| i.0 as isize)
        })
    });
    HICON(all[kind as usize] as _)
}
