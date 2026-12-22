// Installation pour l'utilisateur actuel, sans droits d'administrateur.
// C'est le même programme : son nom de fichier décide de ce qu'il fait.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eframe::egui::*;
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WAIT_OBJECT_0, WPARAM};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree, IPersistFile};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateMutexW, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, Interface, Result, w};

use crate::notif::{self, Kind};
use crate::tray;
use crate::ui::style::*;
use crate::window::other_copies;

pub const NAME: &str = "Medal Rust";
pub const OLD: &str = "Enregistreur de clips"; // premier nom, remplacé à la mise à jour
const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\MedalRust";
const OLD_UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\EnregistreurDeClips";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Vrai si le programme a joué l'installateur : il n'y a alors plus rien à faire.
pub fn handle() -> bool {
    let stem = std::env::current_exe().ok().and_then(|p| Some(p.file_stem()?.to_string_lossy().to_string())).unwrap_or_default();
    if stem.starts_with("Installer") {
        // Pas d'init_thread ici : la fenêtre exige un autre mode COM sur son fil.
        if let Err(e) = window() {
            message(&format!("L'installateur n'a pas pu s'ouvrir : {e}"), MB_ICONERROR);
        }
    } else if stem.starts_with("Mise a jour") {
        crate::encode::init_thread();
        match install(None, None) {
            Ok(_) => notif::show(Kind::Saved, "Appli mise à jour", format!("Version {}", env!("CARGO_PKG_VERSION"))),
            Err(e) => notif::show(Kind::Error, "Mise à jour impossible", e),
        }
        std::thread::sleep(Duration::from_secs(4)); // le temps de lire la notif
    } else if std::env::args().nth(1).as_deref() == Some("--desinstaller") {
        crate::encode::init_thread();
        uninstall();
    } else {
        return false;
    }
    true
}

/// Une seule copie à la fois : sinon chaque clip serait sauvé deux fois. Vrai si on est la première.
pub fn first_copy() -> bool {
    unsafe {
        let m = CreateMutexW(None, false, w!("EnregistreurDeClips.unique"));
        if m.is_ok() && GetLastError() != ERROR_ALREADY_EXISTS {
            return true; // jamais fermé : le verrou dure autant que le programme
        }
        if let Ok(h) = FindWindowW(tray::CLASS, None) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(Some(h), tray::OPEN, WPARAM(0), LPARAM(0));
        }
        false
    }
}

fn folder(id: &GUID) -> Result<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None)?;
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0.cast()));
        Ok(s.into())
    }
}

fn target() -> Result<PathBuf> {
    Ok(folder(&FOLDERID_UserProgramFiles)?.join(NAME).join(format!("{NAME}.exe")))
}

fn link(place: &GUID) -> Result<PathBuf> {
    Ok(folder(place)?.join(format!("{NAME}.lnk")))
}

/// Ferme l'appli proprement : elle finit d'écrire ses vidéos.
fn close_running() -> std::result::Result<(), String> {
    // La nouvelle version écoute par son icône ; l'ancienne se ferme avec sa croix.
    let icon = unsafe { FindWindowW(tray::CLASS, None) }.ok().map(|h| {
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
        (h, pid, tray::QUIT)
    });
    let old = other_copies().into_iter().map(|(h, pid)| (h, pid, WM_CLOSE));
    for (h, pid, ask) in icon.into_iter().chain(old) {
        unsafe {
            let Ok(p) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { continue };
            let _ = PostMessageW(Some(h), ask, WPARAM(0), LPARAM(0));
            let done = WaitForSingleObject(p, 120_000) == WAIT_OBJECT_0;
            let _ = CloseHandle(p);
            if !done {
                return Err("L'appli est encore ouverte. Quitte-la depuis son icône près de l'heure, puis réessaie.".into());
            }
        }
    }
    Ok(())
}

/// Efface la version qui portait l'ancien nom. Rend (raccourci sur le bureau, lancée avec Windows).
fn remove_old() -> Option<(bool, bool)> {
    let exe = folder(&FOLDERID_UserProgramFiles).ok()?.join(OLD).join(format!("{OLD}.exe"));
    if !exe.exists() {
        return None;
    }
    let gone = |place| folder(place).is_ok_and(|d| std::fs::remove_file(d.join(format!("{OLD}.lnk"))).is_ok());
    gone(&FOLDERID_Programs);
    let desktop = gone(&FOLDERID_Desktop);
    let startup = unsafe {
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(OLD_UNINSTALL));
        RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(OLD)).is_ok()
    };
    let _ = std::fs::remove_file(&exe);
    let _ = std::fs::remove_dir(exe.parent()?); // seulement s'il est vide
    Some((desktop, startup))
}

pub fn startup() -> bool {
    unsafe { RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(NAME), RRF_RT_REG_SZ, None, None, None) }.is_ok()
}

pub fn set_startup(on: bool) -> Result<()> {
    if on {
        let exe = target()?;
        return set(RUN, NAME, &format!("\"{}\" --reduit", exe.display()));
    }
    unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(NAME)) }.ok()
}

/// `None` : garder le choix déjà fait (mise à jour).
fn install(desktop: Option<bool>, startup: Option<bool>) -> std::result::Result<PathBuf, String> {
    let exe = target().map_err(|e| e.message())?;
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let desktop = desktop.or((!exe.exists()).then_some(true)); // première fois : avec le raccourci
    // On copie d'abord : si le disque est plein, l'ancienne version reste intacte.
    let new = exe.with_extension("nouveau");
    std::fs::create_dir_all(exe.parent().unwrap()).and_then(|_| std::fs::copy(me, &new)).map_err(|e| format!("Copie impossible : {e}"))?;
    close_running()?;
    std::fs::rename(&new, &exe).map_err(|e| format!("Remplacement impossible : {e}"))?;
    let (desktop, startup) = match remove_old() {
        Some((d, s)) => (desktop.or(Some(d)), startup.or(s.then_some(true))),
        None => (desktop, startup),
    };
    declare(&exe, desktop, startup).map_err(|e| e.message())?;
    Command::new(&exe).spawn().map_err(|e| format!("L'appli est installée mais ne démarre pas : {e}"))?;
    Ok(exe)
}

fn declare(exe: &Path, desktop: Option<bool>, startup: Option<bool>) -> Result<()> {
    shortcut(&link(&FOLDERID_Programs)?, exe)?;
    if desktop == Some(true) {
        shortcut(&link(&FOLDERID_Desktop)?, exe)?;
    }
    let quoted = format!("\"{}\"", exe.display());
    set(UNINSTALL, "DisplayName", NAME)?;
    set(UNINSTALL, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
    set(UNINSTALL, "DisplayIcon", &exe.display().to_string())?;
    set(UNINSTALL, "InstallLocation", &exe.parent().unwrap().display().to_string())?;
    set(UNINSTALL, "UninstallString", &format!("{quoted} --desinstaller"))?;
    match startup {
        Some(true) => set(RUN, NAME, &format!("{quoted} --reduit"))?,
        Some(false) => {
            let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(NAME)) };
        }
        None => {}
    }
    Ok(())
}

fn set(key: &str, name: &str, value: &str) -> Result<()> {
    let v: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let r = unsafe {
        RegSetKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(name), REG_SZ.0, Some(v.as_ptr().cast()), v.len() as u32 * 2)
    };
    r.ok()
}

fn shortcut(at: &Path, exe: &Path) -> Result<()> {
    unsafe {
        let l: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        l.SetPath(&HSTRING::from(exe))?;
        l.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap()))?;
        l.SetDescription(w!("Garde les meilleurs moments de tes parties"))?;
        l.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
    }
}

fn message(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(NAME), style) }
}

fn uninstall() {
    let ask = "Désinstaller Medal Rust ?\n\nTes vidéos restent dans ton dossier Vidéos\\Clips.";
    if message(ask, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    if let Err(e) = close_running() {
        message(&e, MB_ICONERROR);
        return;
    }
    for place in [&FOLDERID_Programs, &FOLDERID_Desktop] {
        let _ = link(place).map(std::fs::remove_file);
    }
    unsafe {
        let _ = RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &HSTRING::from(NAME));
        let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(UNINSTALL));
    }
    // Un programme ne peut pas s'effacer lui-même : une commande le fait juste après.
    // Elle ne retire que ce fichier, puis son dossier s'il est vide.
    if let Ok(exe) = target() {
        let dir = exe.parent().unwrap().display().to_string();
        let line = format!("/c ping -n 3 127.0.0.1 >nul & del \"{}\" & rmdir \"{dir}\"", exe.display());
        const HIDDEN: u32 = 0x0800_0000;
        let _ = Command::new("cmd").raw_arg(line).creation_flags(HIDDEN).current_dir(std::env::temp_dir()).spawn();
    }
}

enum Step {
    Ask,
    Busy,
    Done,
    Failed(String),
}

struct Setup {
    step: Arc<Mutex<Step>>,
    desktop: bool,
    startup: bool,
    update: bool,
}

fn window() -> eframe::Result {
    let size = [500.0, 380.0];
    let viewport = ViewportBuilder::default()
        .with_inner_size(size)
        .with_resizable(false)
        .with_maximize_button(false)
        .with_title(format!("Installer {NAME}"))
        .with_icon(crate::ui::icon());
    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let update = target().is_ok_and(|p| p.exists());
    eframe::run_native(
        "Installer",
        options,
        Box::new(move |cc| {
            setup(&cc.egui_ctx);
            paint(&cc.egui_ctx, crate::settings::Theme::Dark, crate::settings::Accent::White);
            Ok(Box::new(Setup { step: Arc::new(Mutex::new(Step::Ask)), desktop: true, startup: false, update }))
        }),
    )
}

impl eframe::App for Setup {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        CentralPanel::default().frame(Frame::new().fill(th().bg).inner_margin(32)).show(ui, |ui| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
                logo(ui.painter(), r);
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.add_space(6.0);
                    ui.heading(NAME);
                    ui.label(dim(format!("Version {}", env!("CARGO_PKG_VERSION"))));
                });
            });
            ui.add_space(18.0);
            let step = self.step.clone();
            let mut step = step.lock().unwrap_or_else(|e| e.into_inner());
            match &*step {
                Step::Ask => {
                    let text = if self.update { "Tes clips et tes réglages sont gardés." } else { "Joue. Appuie sur F8. Ta dernière minute est gardée." };
                    ui.label(text);
                    ui.add_space(12.0);
                    toggle(ui, &mut self.desktop, "Mettre un raccourci sur le bureau");
                    toggle(ui, &mut self.startup, "Lancer avec Windows, en réduit");
                    ui.add_space(20.0);
                    if primary(ui, icon::CHECK, if self.update { "Mettre à jour" } else { "Installer" }).clicked() {
                        *step = Step::Busy;
                        let (out, desktop, startup, ctx) = (self.step.clone(), self.desktop, self.startup, ctx.clone());
                        std::thread::spawn(move || {
                            crate::encode::init_thread();
                            let r = install(Some(desktop), Some(startup));
                            *out.lock().unwrap_or_else(|e| e.into_inner()) = r.map_or_else(Step::Failed, |_| Step::Done);
                            ctx.request_repaint();
                        });
                    }
                }
                Step::Busy => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Installation. Si l'appli est ouverte, elle finit d'écrire tes vidéos.");
                    });
                }
                Step::Done => {
                    ui.label(title("C'est installé"));
                    ui.label("L'appli vient de s'ouvrir. Tu la retrouveras dans le menu Démarrer.");
                    ui.add_space(20.0);
                    if primary(ui, icon::CHECK, "Fermer").clicked() {
                        ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Step::Failed(e) => {
                    ui.label(title("L'installation n'a pas marché"));
                    ui.label(e);
                    ui.add_space(20.0);
                    if primary(ui, icon::RESTORE, "Réessayer").clicked() {
                        *step = Step::Ask;
                    }
                }
            }
        });
    }
}
