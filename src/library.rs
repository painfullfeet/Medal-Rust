// Bibliothèque : clips du dossier, favoris, albums, corbeille, espace utilisé.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, MOVEFILE_WRITE_THROUGH, MoveFileExW};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::core::HSTRING;

use crate::settings::write_atomic;

pub const GB: u64 = 1 << 30;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Clip {
    pub title: String,
    pub game: String,
    pub date: String, // heure locale, « 2026-12-22 15:04:05 »
    pub secs: f32,
    pub size: u64,
    pub fav: bool,
    pub album: String,
    pub trashed: bool,
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Data {
    clips: BTreeMap<String, Clip>, // clé : nom du fichier
    albums: Vec<String>,
}

pub struct Library {
    pub dir: PathBuf,
    data: Data,
}

impl Library {
    pub fn open(dir: &Path) -> io::Result<Self> {
        for d in ["corbeille", "miniatures", "encours"] {
            fs::create_dir_all(dir.join(".donnees").join(d))?;
        }
        let file = dir.join(".donnees").join("bibliotheque.json");
        let data = match fs::read(&file) {
            Ok(b) => serde_json::from_slice(&b).unwrap_or_else(|_| {
                // Fichier abîmé : on le garde de côté, les clips eux-mêmes sont intacts.
                let _ = fs::rename(&file, file.with_extension("abime.json"));
                Data::default()
            }),
            Err(_) => Data::default(),
        };
        let mut lib = Self { dir: dir.to_path_buf(), data };
        lib.rescan();
        Ok(lib)
    }

    fn internal(&self, sub: &str) -> PathBuf {
        self.dir.join(".donnees").join(sub)
    }

    pub fn work_dir(&self) -> PathBuf {
        self.internal("encours")
    }

    pub fn path(&self, id: &str) -> PathBuf {
        let trashed = self.data.clips.get(id).is_some_and(|c| c.trashed);
        if trashed { self.internal("corbeille").join(id) } else { self.dir.join(id) }
    }

    pub fn thumb(&self, id: &str) -> PathBuf {
        self.internal("miniatures").join(format!("{id}.jpg"))
    }

    /// Remet la liste d'accord avec le disque (clips ajoutés ou supprimés à la main).
    pub fn rescan(&mut self) {
        let before = self.data.clone();
        let mut seen = Vec::new();
        for (dir, trashed) in [(self.dir.clone(), false), (self.internal("corbeille"), true)] {
            for e in fs::read_dir(dir).into_iter().flatten().flatten() {
                let id = e.file_name().to_string_lossy().to_string();
                let Ok(meta) = e.metadata() else { continue };
                let ext = Path::new(&id).extension().unwrap_or_default().to_ascii_lowercase();
                if !meta.is_file() || !(ext == "mp4" || ext == "avi") {
                    continue;
                }
                let c = self.data.clips.entry(id.clone()).or_insert_with(|| Clip {
                    date: local_date(meta.modified().unwrap_or(SystemTime::now())),
                    game: "Autre".into(),
                    ..Default::default()
                });
                c.size = meta.len();
                c.trashed = trashed;
                seen.push(id);
            }
        }
        self.data.clips.retain(|id, _| seen.contains(id));
        if self.data != before {
            self.save(); // appelé toutes les 5 s : n'écrit que si quelque chose a bougé
        }
    }

    fn save(&self) {
        let file = self.internal("bibliotheque.json");
        let r = serde_json::to_vec_pretty(&self.data).map_err(io::Error::from).and_then(|v| write_atomic(&file, &v));
        if let Err(e) = r {
            eprintln!("Bibliothèque non enregistrée : {e}");
        }
    }

    pub fn clips(&self) -> impl Iterator<Item = (&String, &Clip)> {
        self.data.clips.iter()
    }

    pub fn get(&self, id: &str) -> Option<&Clip> {
        self.data.clips.get(id)
    }

    pub fn albums(&self) -> &[String] {
        &self.data.albums
    }

    pub fn used(&self) -> u64 {
        self.data.clips.values().map(|c| c.size).sum()
    }

    /// Range un fichier terminé dans la bibliothèque sous un nom libre.
    pub fn add(&mut self, file: &Path, name: &str, clip: Clip) -> io::Result<String> {
        let id = self.free_id(&clean_name(name));
        move_file(file, &self.dir.join(&id))?;
        let size = fs::metadata(self.dir.join(&id))?.len();
        self.data.clips.insert(id.clone(), Clip { size, ..clip });
        self.save();
        Ok(id)
    }

    fn free_id(&self, name: &str) -> String {
        (1..)
            .map(|n| if n == 1 { format!("{name}.mp4") } else { format!("{name} ({n}).mp4") })
            .find(|id| {
                !self.data.clips.keys().any(|k| k.eq_ignore_ascii_case(id))
                    && !self.dir.join(id).exists()
                    && !self.internal("corbeille").join(id).exists()
            })
            .unwrap()
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Clip)) {
        if let Some(c) = self.data.clips.get_mut(id) {
            let before = c.clone();
            f(c);
            if *c != before {
                self.save();
            }
        }
    }

    pub fn add_album(&mut self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || self.data.albums.iter().any(|a| a.eq_ignore_ascii_case(name)) {
            return false;
        }
        self.data.albums.push(name.into());
        self.data.albums.sort_by_key(|a| a.to_lowercase());
        self.save();
        true
    }

    /// Supprime l'album, jamais les clips qu'il contient.
    pub fn remove_album(&mut self, name: &str) {
        self.data.albums.retain(|a| a != name);
        self.data.clips.values_mut().filter(|c| c.album == name).for_each(|c| c.album.clear());
        self.save();
    }

    pub fn set_trashed(&mut self, id: &str, trashed: bool) -> io::Result<()> {
        let (home, bin) = (self.dir.join(id), self.internal("corbeille").join(id));
        let (from, to) = if trashed { (home, bin) } else { (bin, home) };
        move_file(&from, &to)?;
        self.edit(id, |c| c.trashed = trashed);
        Ok(())
    }

    /// Définitif. Refuse tout ce qui n'est pas déjà dans la corbeille.
    pub fn delete_forever(&mut self, id: &str) -> io::Result<()> {
        if !self.data.clips.get(id).is_some_and(|c| c.trashed) {
            return Err(io::Error::other("Ce clip n'est pas dans la corbeille"));
        }
        fs::remove_file(self.internal("corbeille").join(id))?;
        let _ = fs::remove_file(self.thumb(id));
        self.data.clips.remove(id);
        self.save();
        Ok(())
    }

    /// Place libre sur le disque, en octets.
    pub fn disk_free(&self) -> u64 {
        let mut free = 0;
        let ok = unsafe { GetDiskFreeSpaceExW(&HSTRING::from(self.dir.as_path()), Some(&mut free), None, None) };
        if ok.is_ok() { free } else { u64::MAX }
    }
}

// Contrairement à fs::rename, n'écrase jamais un fichier existant.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    unsafe { MoveFileExW(&HSTRING::from(from), &HSTRING::from(to), MOVEFILE_WRITE_THROUGH)? };
    Ok(())
}

/// Nom accepté par Windows.
pub fn clean_name(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { ' ' } else { c }).collect();
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
    let s = s.trim_matches(['.', ' ']);
    if s.is_empty() { "Clip".into() } else { s.into() }
}

pub fn local_date(t: SystemTime) -> String {
    let nanos = t.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_nanos();
    let ticks = (nanos / 100) as u64 + 116_444_736_000_000_000; // depuis 1601, comme Windows
    let ft = windows::Win32::Foundation::FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut l) = Default::default();
    unsafe {
        let _ = FileTimeToSystemTime(&ft, &mut utc);
        let _ = SystemTimeToTzSpecificLocalTime(None, &utc, &mut l);
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", l.wYear, l.wMonth, l.wDay, l.wHour, l.wMinute, l.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("clips_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn add(lib: &mut Library, name: &str) -> String {
        let f = lib.work_dir().join("x.mp4");
        fs::write(&f, b"video").unwrap();
        lib.add(&f, name, Clip { game: "Jeu".into(), ..Default::default() }).unwrap()
    }

    #[test]
    fn names_are_safe_and_never_overwrite() {
        assert_eq!(clean_name("a/b: \"c\"?  d..."), "a b c d");
        assert_eq!(clean_name("///"), "Clip");
        let d = temp("noms");
        let mut lib = Library::open(&d).unwrap();
        let (a, b) = (add(&mut lib, "But : 3/2"), add(&mut lib, "But : 3/2"));
        assert_eq!((a.as_str(), b.as_str()), ("But 3 2.mp4", "But 3 2 (2).mp4"));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn trash_round_trip_keeps_info_and_delete_needs_trash() {
        let d = temp("corbeille");
        let mut lib = Library::open(&d).unwrap();
        let id = add(&mut lib, "clip");
        lib.add_album("Buts");
        lib.edit(&id, |c| (c.fav, c.album) = (true, "Buts".into()));
        assert!(lib.delete_forever(&id).is_err());
        lib.set_trashed(&id, true).unwrap();
        assert!(!d.join(&id).exists() && lib.path(&id).exists());
        lib.set_trashed(&id, false).unwrap();
        let mut lib = Library::open(&d).unwrap(); // relu depuis le disque
        let c = lib.get(&id).unwrap();
        assert!(c.fav && c.album == "Buts" && !c.trashed);
        lib.remove_album("Buts");
        assert!(lib.path(&id).exists() && lib.get(&id).unwrap().album.is_empty());
        lib.set_trashed(&id, true).unwrap();
        lib.delete_forever(&id).unwrap();
        assert_eq!(lib.clips().count(), 0);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn follows_changes_made_by_hand() {
        let d = temp("main");
        let mut lib = Library::open(&d).unwrap();
        fs::write(d.join("ajout.mp4"), b"123").unwrap();
        fs::write(d.join("notes.txt"), b"x").unwrap();
        lib.rescan();
        assert_eq!((lib.clips().count(), lib.used()), (1, 3));
        fs::remove_file(d.join("ajout.mp4")).unwrap();
        lib.rescan();
        assert_eq!(lib.clips().count(), 0);
        fs::remove_dir_all(d).unwrap();
    }
}
