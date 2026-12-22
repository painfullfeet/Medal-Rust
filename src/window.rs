// Fenêtres ouvertes et nom du programme au premier plan.

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PWSTR, w};

pub fn clip_rect(r: RECT, size: (u32, u32)) -> Option<RECT> {
    let r = RECT {
        left: r.left.max(0),
        top: r.top.max(0),
        right: r.right.min(size.0 as i32),
        bottom: r.bottom.min(size.1 as i32),
    };
    (r.right - r.left >= 16 && r.bottom - r.top >= 16).then_some(r)
}

/// Intérieur de la fenêtre sur l'écran. `None` si elle est réduite ou hors de l'écran.
/// ponytail: on filme la zone de l'écran, donc une fenêtre posée devant le jeu se voit aussi.
pub fn window_area(h: isize, origin: (i32, i32), screen: (u32, u32)) -> Option<RECT> {
    let (p, (w, h)) = client(h)?;
    let (x, y) = (p.x - origin.0, p.y - origin.1);
    clip_rect(RECT { left: x, top: y, right: x + w, bottom: y + h }, screen)
}

/// Le contenu d'une fenêtre dans sa propre image, sans la barre de titre.
pub fn inside(h: isize, image: (u32, u32)) -> Option<RECT> {
    let (p, (w, height)) = client(h)?;
    let mut r = RECT::default();
    unsafe { DwmGetWindowAttribute(HWND(h as _), DWMWA_EXTENDED_FRAME_BOUNDS, (&mut r as *mut RECT).cast(), size_of::<RECT>() as u32).ok()? };
    let (x, y) = (p.x - r.left, p.y - r.top);
    clip_rect(RECT { left: x, top: y, right: x + w, bottom: y + height }, image)
}

/// Coin à l'écran et taille du contenu. `None` si la fenêtre est réduite.
pub fn client(h: isize) -> Option<(POINT, (i32, i32))> {
    unsafe {
        let h = HWND(h as _);
        if IsIconic(h).as_bool() {
            return None;
        }
        let (mut r, mut p) = (RECT::default(), POINT::default());
        GetClientRect(h, &mut r).ok()?;
        ClientToScreen(h, &mut p).ok().ok()?;
        Some((p, (r.right, r.bottom)))
    }
}

pub struct Win {
    pub h: isize,
    pub app: String,
    pub title: String,
    pub game: bool,
    pub small: bool, // réduite : Windows n'en donne plus l'image
}

/// Fenêtres ouvertes, la plus récente d'abord.
pub fn windows() -> Vec<Win> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let (v, known) = &mut *(out.0 as *mut (Vec<Win>, Vec<String>));
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), 4);
            let tool = GetWindowLongW(h, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if IsWindowVisible(h).as_bool() && cloaked == 0 && !tool && pid != std::process::id() {
                let mut t = [0u16; 256];
                let n = GetWindowTextW(h, &mut t) as usize;
                let title = String::from_utf16_lossy(&t[..n]);
                let mut app = process_name(pid);
                if app == "Bureau" {
                    app = "Explorateur de fichiers".into();
                }
                if n > 0 && title != "Program Manager" {
                    let game = process_path(pid).is_some_and(|p| is_game(&p, known));
                    v.push(Win { h: h.0 as isize, app, title, game, small: IsIconic(h).as_bool() });
                }
            }
            true.into()
        }
    }
    let mut out: (Vec<Win>, Vec<String>) = (Vec::new(), known_games());
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut out as *mut _ as isize)) };
    out.0
}

/// Vrai pour un jeu connu de Windows, ou rangé dans le dossier d'une boutique de jeux.
/// ponytail: un jeu inconnu des deux n'est que dans l'onglet « Fenêtre ».
fn is_game(path: &str, known: &[String]) -> bool {
    const SHOPS: [&str; 9] = [
        r"\steamapps\common\", r"\epic games\", r"\riot games\", r"\roblox\versions\", r"\xboxgames\",
        r"\gog galaxy\games\", r"\ubisoft game launcher\games\", r"\ea games\", r"\minecraft",
    ];
    const NOT: [&str; 6] = ["launcher", "chrome.exe", "msedge.exe", "firefox.exe", "wallpaper", "riotclient"];
    let path = path.to_lowercase();
    let file = path.rsplit('\\').next().unwrap_or_default();
    !NOT.iter().any(|n| file.contains(n)) && (known.contains(&path) || SHOPS.iter().any(|s| path.contains(s)))
}

/// Jeux que Windows a déjà reconnus sur ce PC (la liste de sa barre de jeu).
fn known_games() -> Vec<String> {
    use windows::Win32::System::Registry::*;
    unsafe {
        let mut root = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, w!(r"System\GameConfigStore\Children"), None, KEY_READ, &mut root).is_err() {
            return Vec::new();
        }
        let mut list = Vec::new();
        for i in 0.. {
            let (mut key, mut n) = ([0u16; 128], 128);
            if RegEnumKeyExW(root, i, Some(PWSTR(key.as_mut_ptr())), &mut n, None, None, None, None).is_err() {
                break;
            }
            let (mut v, mut len) = ([0u16; 1024], 2048u32);
            let sub = HSTRING::from_wide(&key[..n as usize]);
            if RegGetValueW(root, &sub, w!("MatchedExeFullPath"), RRF_RT_REG_SZ, None, Some(v.as_mut_ptr().cast()), Some(&mut len)).is_ok() {
                list.push(String::from_utf16_lossy(&v[..(len as usize / 2).saturating_sub(1)]).to_lowercase());
            }
        }
        let _ = RegCloseKey(root);
        list
    }
}

/// Taille d'un écran. `None` s'il est débranché.
pub fn monitor_size(h: isize) -> Option<(u32, u32)> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    let r = unsafe { GetMonitorInfoW(HMONITOR(h as _), &mut i) };
    r.as_bool().then_some(((i.rcMonitor.right - i.rcMonitor.left) as u32, (i.rcMonitor.bottom - i.rcMonitor.top) as u32))
}

/// Fenêtres de l'ancienne version de cette appli : (fenêtre, processus).
pub fn other_copies() -> Vec<(HWND, u32)> {
    unsafe extern "system" fn each(h: HWND, out: LPARAM) -> BOOL {
        unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid == std::process::id() {
                return true.into(); // demander le titre de nos propres fenêtres peut bloquer pour toujours
            }
            let mut t = [0u16; 64];
            let n = GetWindowTextW(h, &mut t) as usize;
            // Le titre seul ne suffit pas : un dossier ouvert peut porter le même nom.
            let ours = |p: String| {
                let stem = Path::new(&p).file_stem().unwrap_or_default().to_string_lossy().to_string();
                stem == crate::install::OLD || stem == "clip_saver"
            };
            if String::from_utf16_lossy(&t[..n]) == crate::install::OLD && process_path(pid).is_some_and(ours) {
                (*(out.0 as *mut Vec<(HWND, u32)>)).push((h, pid));
            }
            true.into()
        }
    }
    let mut v: Vec<(HWND, u32)> = Vec::new();
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&mut v as *mut _ as isize)) };
    v
}

pub fn foreground_name() -> String {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        if pid == 0 || pid == std::process::id() { "Bureau".into() } else { process_name(pid) }
    }
}

/// Nom lisible d'un programme : sa description, sinon le nom du fichier.
fn process_name(pid: u32) -> String {
    let Some(path) = process_path(pid) else { return "Bureau".into() };
    let stem = Path::new(&path).file_stem().unwrap_or_default().to_string_lossy().to_string();
    if stem.eq_ignore_ascii_case("explorer") {
        return "Bureau".into();
    }
    file_description(&path).filter(|d| !d.is_empty()).unwrap_or(stem)
}

fn process_path(pid: u32) -> Option<String> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut n) = ([0u16; 1024], 1024);
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(h);
        r.ok().map(|_| String::from_utf16_lossy(&buf[..n as usize]))
    }
}

fn file_description(path: &str) -> Option<String> {
    unsafe {
        let path = HSTRING::from(path);
        let size = GetFileVersionInfoSizeW(&path, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&path, None, size, data.as_mut_ptr().cast()).ok()?;
        let (mut ptr, mut len) = (std::ptr::null_mut(), 0);
        VerQueryValueW(data.as_ptr().cast(), w!(r"\VarFileInfo\Translation"), &mut ptr, &mut len).ok().ok()?;
        if len < 4 {
            return None;
        }
        let lang = std::slice::from_raw_parts(ptr as *const u16, 2);
        let key = format!(r"\StringFileInfo\{:04x}{:04x}\FileDescription", lang[0], lang[1]);
        VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(key), &mut ptr, &mut len).ok().ok()?;
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, len as usize));
        Some(s.trim_end_matches('\0').trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_recognised() {
        let known = vec![r"d:\jeux\celeste.exe".to_string()];
        assert!(is_game(r"D:\Jeux\Celeste.exe", &known));
        assert!(is_game(r"C:\Program Files (x86)\Steam\steamapps\common\PEAK\PEAK.exe", &known));
        assert!(!is_game(r"C:\Program Files\Google\Chrome\Application\chrome.exe", &known));
        assert!(!is_game(r"C:\Program Files\Epic Games\Launcher\EpicGamesLauncher.exe", &known));
        assert!(!is_game(r"C:\Windows\notepad.exe", &known));
    }
}
