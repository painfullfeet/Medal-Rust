// Enregistreur de clips : garde les dernières secondes de l'écran en mémoire
// et les sauve quand on appuie sur F8. Tout reste sur ce PC.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod echo;
mod encode;
mod engine;
mod essai;
mod install;
mod library;
mod mp4;
mod notif;
mod packet;
mod player;
mod render;
mod screen;
mod settings;
mod sound;
mod tray;
mod ui;
mod voice;
mod window;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use engine::Engine;
use library::Library;
use settings::Settings;

// Options de contrôle, sans effet sur l'usage normal :
//   --essai <dossier> [options]
//   --screenshot <image.png> [page] [dossier] [gestes séparés par « ; »]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if install::handle() {
        return Ok(());
    }
    let args: Vec<String> = std::env::args().collect();
    let arg = |i: usize| args.get(i).map(|s| s.as_str());
    if arg(1) == Some("--essai") {
        essai::run(arg(2).ok_or("--essai <dossier> [options]")?, arg(3).unwrap_or(""));
        return Ok(());
    }
    let shot = (arg(1) == Some("--screenshot")).then(|| ui::Shot {
        file: arg(2).unwrap_or("capture.png").into(),
        page: arg(3).unwrap_or("").into(),
        steps: arg(5).map_or(vec![], |s| s.split(';').map(String::from).collect()),
    });

    if shot.is_none() && !install::first_copy() {
        return Ok(()); // déjà ouverte : elle vient de passer devant
    }

    let dir = match arg(4) {
        Some(d) if shot.is_some() => PathBuf::from(d),
        _ => PathBuf::from(std::env::var("USERPROFILE")?).join("Videos").join("Clips"),
    };
    let lib = Arc::new(Mutex::new(Library::open(&dir)?));
    let file = dir.join(".donnees").join("reglages.json");
    let settings = Settings::load(&file);
    // En contrôle automatique, rien n'est filmé.
    let used = Settings { buffering: settings.buffering && shot.is_none(), ..settings.clone() };
    let engine = Engine::start(used, lib.clone());
    let hidden = arg(1) == Some("--reduit");
    if shot.is_none() {
        let (tx, status) = engine.link();
        tray::start(tx, status, hidden);
    }
    ui::run(engine, lib, settings, file, shot, hidden)?;
    Ok(())
}
