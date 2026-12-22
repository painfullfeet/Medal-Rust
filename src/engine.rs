// Moteur : un thread filme et encode, un autre surveille les touches.
// L'interface envoie des commandes et lit l'état partagé.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::Result;

use crate::audio::{AudioConfig, AudioThread, now};
use crate::encode::{VideoEncoder, init_thread};
use crate::library::{Clip, GB, Library, clean_name, local_date};
use crate::mp4;
use crate::notif::{self, Kind};
use crate::packet::{MIX, Packet, Ring, SEC, Spool, VIDEO, VideoFormat, open_spool};
use crate::screen::{Gpu, Grabber, Scaler, WindowGrab};
use crate::settings::{CLIP_SECS, Settings, output_size};
use crate::sound::{self, Cue};
use crate::window::{client, clip_rect, foreground_name, inside, monitor_size, window_area};

const MIN_FREE: u64 = 2 * GB;
const AUDIO_WAIT: i64 = SEC; // le son arrive un peu après l'image

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Screen,
    Window(isize, String),
    Monitor(isize, String), // un autre écran que celui de la mémoire
}

pub enum Cmd {
    Clip,
    ToggleLong,
    TogglePause,
    StartLong(Source),
    StopLong,
    Apply(Settings),
    Quit,
}

#[derive(Clone, Default)]
pub struct Status {
    pub buffered: i64,
    pub bytes: usize,
    pub long: Option<(Instant, String)>,
    pub writing: usize,
    pub message: Option<(Instant, String, bool)>, // bool : erreur
    pub error: Option<String>,
    pub buffering: bool,
    pub paused: Option<bool>, // pause ou reprise demandée hors de la fenêtre
    pub revision: u64, // change quand un clip est ajouté
}

pub type SharedLibrary = Arc<Mutex<Library>>;

#[derive(Clone)]
pub struct Shared {
    pub status: Arc<Mutex<Status>>,
    pub library: SharedLibrary,
    notif: Arc<AtomicBool>,
}

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    pub fn say(&self, text: impl Into<String>, error: bool) {
        lock(&self.status).message = Some((Instant::now(), text.into(), error));
    }

    /// Message du moteur : dans la fenêtre, et en notif par-dessus le jeu.
    fn tell(&self, kind: Kind, title: &str, detail: impl Into<String>) {
        let detail = detail.into();
        let text = if detail.is_empty() || kind != Kind::Error { title.to_string() } else { format!("{title}. {detail}") };
        self.say(text, kind == Kind::Error);
        if self.notif.load(Ordering::Relaxed) {
            notif::show(kind, title, detail);
        }
    }
}

pub struct Engine {
    pub shared: Shared,
    tx: Sender<Cmd>,
    keys: Arc<[AtomicU16; 2]>,
    /// Vrai pendant qu'on choisit une nouvelle touche : les raccourcis sont ignorés.
    pub keys_paused: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn start(settings: Settings, library: SharedLibrary) -> Self {
        let shared = Shared { status: Default::default(), library, notif: Arc::new(AtomicBool::new(settings.notif)) };
        *lock(&crate::voice::CONFIG) = settings.voice();
        let (tx, rx) = channel();
        let keys = Arc::new([AtomicU16::new(settings.key_clip), AtomicU16::new(settings.key_long)]);
        let keys_paused = Arc::new(AtomicBool::new(false));
        let (t, k, p) = (tx.clone(), keys.clone(), keys_paused.clone());
        thread::spawn(move || watch_keys(t, k, p));
        let s = shared.clone();
        let join = thread::spawn(move || {
            init_thread();
            let mut w = Worker::new(s.clone(), settings);
            w.recover();
            // Un plantage du moteur ne doit jamais passer inaperçu : on repart et on prévient.
            loop {
                let settings = w.settings.clone();
                if catch_unwind(AssertUnwindSafe(|| w.run(&rx))).is_ok() {
                    return;
                }
                s.tell(Kind::Error, "L'enregistrement a planté", "Il vient de repartir, la mémoire est vide");
                lock(&s.status).long = None;
                w = Worker::new(s.clone(), settings);
            }
        });
        Self { shared, tx, keys, keys_paused, join: Some(join) }
    }

    /// De quoi commander le moteur depuis l'icône près de l'heure.
    pub fn link(&self) -> (Sender<Cmd>, Arc<Mutex<Status>>) {
        (self.tx.clone(), self.shared.status.clone())
    }

    pub fn send(&self, c: Cmd) {
        if let Cmd::Apply(s) = &c {
            self.keys[0].store(s.key_clip, Ordering::Relaxed);
            self.keys[1].store(s.key_long, Ordering::Relaxed);
            self.shared.notif.store(s.notif, Ordering::Relaxed);
            *lock(&crate::voice::CONFIG) = s.voice();
        }
        let _ = self.tx.send(c);
    }

    /// Termine proprement : attend la fin de l'écriture des fichiers.
    pub fn stop(&mut self) {
        let _ = self.tx.send(Cmd::Quit);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

// Lecture directe du clavier : la touche marche en jeu et le jeu la reçoit aussi.
fn watch_keys(tx: Sender<Cmd>, keys: Arc<[AtomicU16; 2]>, paused: Arc<AtomicBool>) {
    let mut was = [true; 2];
    loop {
        for (i, k) in keys.iter().enumerate() {
            let down = key_down(k.load(Ordering::Relaxed));
            if down && !was[i] && !paused.load(Ordering::Relaxed) {
                let cmd = if i == 0 { Cmd::Clip } else { Cmd::ToggleLong };
                if tx.send(cmd).is_err() {
                    return;
                }
            }
            was[i] = down;
        }
        thread::sleep(Duration::from_millis(15));
    }
}

pub fn key_down(vk: u16) -> bool {
    vk != 0 && unsafe { GetAsyncKeyState(vk as i32) } < 0
}

/// Un flux vidéo : l'écran entier ou une fenêtre. Les parties GPU sont recréées au besoin.
struct Stream {
    window: Option<isize>,
    monitor: Option<isize>,
    area: RECT,
    format: VideoFormat,
    grab: Option<WindowGrab>,
    plain: bool, // Windows refuse la capture de cette fenêtre
    scaler: Option<Scaler>,
    enc: Option<VideoEncoder>,
}

impl Stream {
    fn new(window: Option<isize>, area: RECT, s: &Settings) -> Self {
        let q = s.quality();
        let (w, h) = output_size((area.right - area.left) as u32, (area.bottom - area.top) as u32, q.height);
        let bitrate = q.mbps * 1_000_000;
        let format = VideoFormat { codec: s.codec, w: w.max(160), h: h.max(90), fps: q.fps, bitrate, header: vec![] };
        Self { window, monitor: None, area, format, grab: None, plain: false, scaler: None, enc: None }
    }

    fn encode(&mut self, gpu: &Gpu, grabber: &Grabber, hw: bool, pts: i64, out: &mut Vec<Packet>) -> Result<()> {
        if let (Some(h), None, false) = (self.window, &self.grab, self.plain) {
            // Refusé par Windows : on recadre l'écran, comme avant.
            self.grab = WindowGrab::new(gpu, h, false).inspect_err(|e| eprintln!("Capture de fenêtre refusée : {e}")).ok();
            self.plain = self.grab.is_none();
        }
        if let (Some(h), None) = (self.monitor, &self.grab) {
            self.grab = Some(WindowGrab::new(gpu, h, true)?);
        }
        let (img, size) = if let Some(g) = &mut self.grab {
            g.image(gpu)?;
            let size = g.size;
            self.area = self.window.map_or(Some(full(size)), |h| inside(h, size)).unwrap_or(self.area);
            let Some(img) = g.image(gpu)? else { return Ok(()) };
            (img, size)
        } else {
            let Some(img) = grabber.image() else { return Ok(()) };
            let size = grabber.size;
            self.area = match self.window {
                None => full(size),
                // Fenêtre réduite ou hors écran : on garde la dernière position connue.
                Some(h) => window_area(h, gpu.origin, size).unwrap_or(self.area),
            };
            (img, size)
        };
        self.area = clip_rect(self.area, size).unwrap_or(full(size));
        if !self.scaler.as_ref().is_some_and(|s| s.fits(size)) {
            self.scaler = Some(Scaler::new(gpu, size, (self.format.w, self.format.h), self.format.fps)?);
        }
        if self.enc.is_none() {
            self.enc = Some(VideoEncoder::new(gpu, VideoFormat { header: vec![], ..self.format.clone() }, hw)?);
        }
        let enc = self.enc.as_mut().unwrap();
        let tex = self.scaler.as_mut().unwrap().scale(img, self.area)?;
        enc.encode(gpu, tex, pts, out)?;
        if self.format.header.is_empty() {
            self.format.header = enc.format.header.clone();
        }
        Ok(())
    }

    fn reset(&mut self) {
        (self.grab, self.scaler, self.enc) = (None, None, None);
    }
}

fn full(size: (u32, u32)) -> RECT {
    RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 }
}

/// Enregistrement long en cours.
struct Long {
    source: Source,
    stream: Option<Stream>, // seulement pour une fenêtre ; sinon on partage le flux de l'écran
    tx: Option<Sender<Packet>>,
    file: PathBuf,
    name: String,
    bytes: u64,
    end: Option<i64>, // arrêt demandé : on attend encore le son
}

/// Clip demandé par F8 : on attend que le son rattrape l'image.
struct Pending {
    end: i64,
    game: String,
}

struct Worker {
    shared: Shared,
    settings: Settings,
    gpu: Option<Gpu>,
    grabber: Grabber,
    main: Option<Stream>,
    ring: Ring,
    audio: Option<(AudioConfig, AudioThread, Receiver<Packet>)>,
    audio_pts: i64,
    long: Option<Long>,
    pending: Vec<Pending>,
    jobs: Vec<JoinHandle<()>>,
    sound_retry: Instant,
    blind: Option<(Instant, bool)>, // image perdue depuis, déjà prévenu
}

impl Worker {
    fn new(shared: Shared, settings: Settings) -> Self {
        lock(&shared.status).buffering = settings.buffering;
        Self {
            sound_retry: Instant::now(),
            blind: None,
            shared,
            settings,
            gpu: None,
            grabber: Grabber::new(),
            main: None,
            ring: Ring::default(),
            audio: None,
            audio_pts: 0,
            long: None,
            pending: Vec::new(),
            jobs: Vec::new(),
        }
    }

    // Enregistrements longs interrompus par un plantage ou une coupure.
    fn recover(&mut self) {
        let dir = lock(&self.shared.library).work_dir();
        let (parts, rest): (Vec<_>, Vec<_>) = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .partition(|p| p.extension().is_some_and(|x| x == "part"));
        for p in rest {
            let _ = std::fs::remove_file(p); // MP4 jamais terminé
        }
        for p in parts {
            let name = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
            let when = std::fs::metadata(&p).and_then(|m| m.modified()).unwrap_or(SystemTime::now());
            let clip = Clip { game: "Récupéré".into(), date: local_date(when), ..Default::default() };
            let s = self.shared.clone();
            self.spawn(move || finish_long(&s, &p, &name, clip));
        }
    }

    fn spawn(&mut self, f: impl FnOnce() + Send + 'static) {
        self.jobs.retain(|j| !j.is_finished());
        let s = self.shared.clone();
        lock(&s.status).writing += 1;
        self.jobs.push(thread::spawn(move || {
            init_thread();
            f();
            lock(&s.status).writing -= 1;
        }));
    }

    fn run(mut self, rx: &Receiver<Cmd>) {
        let (mut base, mut n, mut fps) = (0, 0i64, 0);
        let mut tidy = Instant::now();
        loop {
            while let Ok(c) = rx.try_recv() {
                if matches!(c, Cmd::Quit) {
                    return self.quit();
                }
                self.command(c);
            }
            if !self.settings.buffering && self.long.is_none() {
                // Tout est coupé : on rend la carte graphique et le micro.
                self.release();
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Cmd::Quit) => return self.quit(),
                    Ok(c) => self.command(c),
                    Err(_) => {}
                }
                continue;
            }

            if fps != self.settings.quality().fps {
                (base, n, fps) = (now(), 0, self.settings.quality().fps);
            }
            n += 1;
            let mut pts = base + n * SEC / fps as i64;
            let late = now() - pts;
            if late > 2 * SEC / fps as i64 {
                n += late * fps as i64 / SEC; // en retard : on saute des images, on ne ralentit pas
                pts = base + n * SEC / fps as i64;
            }
            if let Ok(wait) = u64::try_from(pts - now()) {
                thread::sleep(Duration::from_nanos(wait * 100));
            }

            self.update_audio();
            let r = self.frame(pts);
            lock(&self.shared.status).error = r.as_ref().err().map(|e| e.message());
            self.watch_image(r.is_err());
            if r.is_err() {
                self.reopen();
                thread::sleep(Duration::from_secs(1));
            }
            self.drain_audio();
            self.finish_pending();
            if tidy.elapsed() > Duration::from_secs(1) {
                tidy = Instant::now();
                self.check_long();
            }
            let mut st = lock(&self.shared.status);
            st.buffered = self.ring.span().min(self.settings.clip_secs as i64 * SEC);
            st.bytes = self.ring.bytes();
        }
    }

    fn reopen(&mut self) {
        self.gpu = None; // l'écran sera cherché à nouveau
        self.grabber.lose();
        self.main.iter_mut().for_each(Stream::reset);
        self.long.iter_mut().flat_map(|l| &mut l.stream).for_each(Stream::reset);
    }

    /// Une image figée ne se voit pas en jouant : on relance, puis on prévient par-dessus le jeu.
    fn watch_image(&mut self, failed: bool) {
        if !failed && !self.grabber.lost() {
            if let Some((_, true)) = self.blind.take() {
                self.shared.tell(Kind::Saved, "L'image est revenue", "Tout est filmé à nouveau");
            }
            return;
        }
        let (since, told) = self.blind.unwrap_or((Instant::now(), false));
        self.blind = Some((since, told));
        // PC verrouillé ou question de Windows : normal que l'écran soit caché.
        if since.elapsed() < Duration::from_secs(5) || !crate::screen::desktop_visible() {
            if !crate::screen::desktop_visible() {
                self.blind = Some((Instant::now(), told));
            }
            return;
        }
        if !told {
            self.shared.tell(Kind::Error, "L'image est bloquée", "Je relance la capture, tes clips seraient figés");
        }
        self.blind = Some((Instant::now(), true)); // nouvel essai complet toutes les 5 secondes
        if !failed {
            self.reopen();
        }
    }

    fn release(&mut self) {
        self.main = None;
        self.audio = None;
        self.gpu = None;
        self.grabber = Grabber::new();
        self.ring.clear();
        let mut st = lock(&self.shared.status);
        (st.buffered, st.bytes, st.error) = (0, 0, None);
    }

    fn quit(mut self) {
        drop(self.long.take());
        for p in std::mem::take(&mut self.pending) {
            self.save_clip(p);
        }
        self.release();
        for j in self.jobs.drain(..) {
            let _ = j.join();
        }
    }

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Clip => {
                if !self.settings.buffering {
                    return self.shared.tell(Kind::Error, "La mémoire est coupée", "Réactive-la dans l'appli pour faire des clips");
                }
                if self.ring.span() == 0 {
                    return self.shared.tell(Kind::Error, "Rien en mémoire pour l'instant", "Réessaie dans une seconde");
                }
                let game = foreground_name();
                self.pending.push(Pending { end: now(), game: game.clone() });
                self.beep(Cue::Clip);
                self.shared.tell(Kind::Wait, "Sauvegarde du clip", game);
            }
            Cmd::TogglePause => {
                let on = !self.settings.buffering;
                self.command(Cmd::Apply(Settings { buffering: on, ..self.settings.clone() }));
                lock(&self.shared.status).paused = Some(on);
                let (kind, text, more) = if on { (Kind::Record, "C'est reparti", "Je filme à nouveau") } else { (Kind::Stopped, "En pause", "Rien n'est filmé") };
                self.shared.tell(kind, text, more);
            }
            Cmd::ToggleLong if self.long.is_some() => self.stop_long(),
            Cmd::ToggleLong => self.start_long(Source::Screen),
            Cmd::StartLong(s) if self.long.is_none() => self.start_long(s),
            Cmd::StartLong(_) => {}
            Cmd::StopLong => self.stop_long(),
            Cmd::Apply(new) => {
                if new.needs_restart(&self.settings) {
                    if self.long.is_some() {
                        return self.shared.say("Arrête l'enregistrement avant de changer la qualité", true);
                    }
                    for p in std::mem::take(&mut self.pending) {
                        self.save_clip(p);
                    }
                    self.release();
                }
                if !new.buffering {
                    self.ring.clear();
                }
                self.settings = new;
                lock(&self.shared.status).buffering = self.settings.buffering;
            }
            Cmd::Quit => unreachable!("traité dans run"),
        }
    }

    fn beep(&self, cue: Cue) {
        if self.settings.beep {
            sound::play(self.settings.sound, cue);
        }
    }

    // Un peu plus que demandé : le clip doit commencer sur une image complète.
    fn keep(&self) -> i64 {
        (self.settings.clip_secs as i64 + 3) * SEC
    }

    fn frame(&mut self, pts: i64) -> Result<()> {
        if self.gpu.is_none() {
            self.gpu = Some(Gpu::open(&self.settings.gpu, &self.settings.screen)?);
        }
        let gpu = self.gpu.as_ref().unwrap();
        self.grabber.refresh(gpu)?;
        let size = self.grabber.size;
        if size.0 == 0 {
            return Ok(()); // écran pas encore disponible
        }
        let (hw, keep) = (self.settings.gpu_encoder, self.keep());
        let mut out = Vec::new();
        let on_screen = self.long.as_ref().is_some_and(|l| l.stream.is_none());
        if self.settings.buffering || on_screen {
            let s = self.main.get_or_insert_with(|| Stream::new(None, full(size), &self.settings));
            s.encode(gpu, &self.grabber, hw, pts, &mut out)?;
            for p in out.drain(..) {
                if on_screen {
                    self.long.as_mut().unwrap().send(&s.format, &p, &self.shared, &mut self.jobs);
                }
                if self.settings.buffering {
                    self.ring.push(p, keep);
                }
            }
        }
        if let Some(l) = &mut self.long
            && let Some(s) = &mut l.stream
        {
            s.encode(gpu, &self.grabber, hw, pts, &mut out)?;
            let format = s.format.clone();
            for p in &out {
                l.send(&format, p, &self.shared, &mut self.jobs);
            }
        }
        Ok(())
    }

    fn update_audio(&mut self) {
        if self.audio.as_ref().is_some_and(|a| a.1.dead()) {
            if self.sound_retry.elapsed() > Duration::from_secs(20) {
                self.shared.tell(Kind::Error, "Le son s'est coupé", "Je le relance");
            }
            if self.sound_retry.elapsed() < Duration::from_secs(2) {
                return;
            }
            self.sound_retry = Instant::now();
            self.audio = None;
        }
        let s = &self.settings;
        let same = |a: &(AudioConfig, AudioThread, _)| (a.0.pc, a.0.mic, &a.0.mic_id, a.0.split) == (s.sound_pc, s.sound_mic, &s.mic, s.split_chat);
        if !self.audio.as_ref().is_some_and(same) {
            let cfg = AudioConfig { pc: s.sound_pc, mic: s.sound_mic, mic_id: s.mic.clone(), split: s.split_chat };
            self.audio = None; // attend la fin de l'ancien thread
            let (tx, rx) = channel();
            self.audio = Some((cfg.clone(), AudioThread::start(cfg, tx), rx));
        }
    }

    fn drain_audio(&mut self) {
        let Some((_, _, rx)) = &self.audio else { return };
        for p in rx.try_iter() {
            if p.track == MIX {
                self.audio_pts = p.pts;
            }
            if let Some(Long { tx: Some(tx), end, .. }) = &self.long
                && end.is_none_or(|e| p.pts < e)
            {
                let _ = tx.send(p.clone());
            }
            if self.settings.buffering && self.ring.span() > 0 {
                self.ring.push(p, self.keep());
            }
        }
    }

    // Vrai quand le son couvre l'instant demandé (ou qu'on a assez attendu).
    fn audio_ready(&self, end: i64) -> bool {
        self.audio_pts >= end || now() > end + AUDIO_WAIT
    }

    fn finish_pending(&mut self) {
        let (ready, wait): (Vec<_>, _) = std::mem::take(&mut self.pending).into_iter().partition(|p| self.audio_ready(p.end));
        self.pending = wait;
        for p in ready {
            self.save_clip(p);
        }
        if self.long.as_ref().and_then(|l| l.end).is_some_and(|e| self.audio_ready(e))
            // Lâcher l'émetteur suffit : le thread d'écriture termine alors le fichier.
            && self.long.take().is_some_and(|l| l.tx.is_none())
        {
            self.shared.say("Rien n'a été enregistré", true);
        }
    }

    fn save_clip(&mut self, p: Pending) {
        let packets = self.ring.cut(p.end, self.settings.clip_secs as i64 * SEC);
        let Some(format) = self.main.as_ref().map(|m| m.format.clone()) else { return };
        let s = self.shared.clone();
        let length = CLIP_SECS.iter().find(|c| c.0 == self.settings.clip_secs).map_or("Clip", |c| c.1);
        let detail = format!("{}, {length}", p.game);
        self.spawn(move || {
            let date = local_date(SystemTime::now());
            let name = format!("{} {}", p.game, date.replace(':', "-"));
            let tmp = lock(&s.library).work_dir().join(format!("clip {}.mp4", p.end));
            let r = mp4::write(&tmp, &format, packets.into_iter()).map_err(|e| e.message());
            let clip = Clip { game: p.game, date, ..Default::default() };
            store(&s, r, &tmp, &name, clip, "Clip sauvé", &detail);
        });
    }

    fn start_long(&mut self, source: Source) {
        if let Err(e) = self.room_for(0) {
            return self.shared.tell(Kind::Error, "Enregistrement impossible", e);
        }
        let (label, stream) = match &source {
            Source::Screen => (foreground_name(), None),
            Source::Window(h, name) => {
                let Some((_, (w, height))) = client(*h).filter(|c| c.1.0 >= 16 && c.1.1 >= 16) else {
                    return self.shared.tell(Kind::Error, "Enregistrement impossible", "Cette fenêtre est réduite : ouvre-la d'abord");
                };
                (name.clone(), Some(Stream::new(Some(*h), full((w as u32, height as u32)), &self.settings)))
            }
            Source::Monitor(h, _) => {
                let Some(size) = monitor_size(*h) else {
                    return self.shared.tell(Kind::Error, "Enregistrement impossible", "Cet écran est débranché");
                };
                (foreground_name(), Some(Stream { monitor: Some(*h), ..Stream::new(None, full(size), &self.settings) }))
            }
        };
        let name = clean_name(&format!("Long {} {label}", local_date(SystemTime::now()).replace(':', "-")));
        let file = lock(&self.shared.library).work_dir().join(format!("{name}.part"));
        let mut long = Long { source, stream, tx: None, file, name: label, bytes: 0, end: None };
        // L'écran est déjà filmé : on repart de la dernière image complète.
        if long.stream.is_none()
            && let Some(m) = &self.main
        {
            for p in self.ring.since_last_key() {
                long.send(&m.format, &p, &self.shared, &mut self.jobs);
            }
        }
        lock(&self.shared.status).long = Some((Instant::now(), long.name.clone()));
        self.shared.tell(Kind::Record, "Enregistrement lancé", long.name.clone());
        self.long = Some(long);
        self.beep(Cue::Start);
    }

    fn stop_long(&mut self) {
        if let Some(l) = &mut self.long
            && l.end.is_none()
        {
            l.end = Some(now());
            let since = lock(&self.shared.status).long.take();
            let secs = since.map_or(0, |s| s.0.elapsed().as_secs());
            self.shared.tell(Kind::Stopped, "Enregistrement arrêté", format!("{}:{:02}", secs / 60, secs % 60));
            self.beep(Cue::Stop);
        }
    }

    // Le MP4 final est écrit à côté du fichier temporaire : il faut la place pour les deux.
    fn room_for(&self, bytes: u64) -> std::result::Result<(), String> {
        let lib = lock(&self.shared.library);
        if lib.used() + bytes >= self.settings.limit_gb as u64 * GB {
            let gb = self.settings.limit_gb;
            return Err(format!("Limite de {gb} Go atteinte : vide la corbeille ou augmente la limite"));
        }
        if lib.disk_free() < bytes + MIN_FREE {
            return Err("Le disque est presque plein : libère de la place".into());
        }
        Ok(())
    }

    fn check_long(&mut self) {
        let Some(l) = &self.long else { return };
        if l.end.is_some() {
            return;
        }
        let gone = match l.source {
            Source::Window(h, _) if !unsafe { IsWindow(Some(HWND(h as _))) }.as_bool() => Some("La fenêtre a été fermée"),
            Source::Monitor(h, _) if monitor_size(h).is_none() => Some("L'écran a été débranché"),
            _ => None,
        };
        if let Some(why) = gone {
            self.stop_long();
            self.shared.tell(Kind::Stopped, "Enregistrement terminé", why);
        } else if let Err(e) = self.room_for(l.bytes) {
            self.stop_long();
            self.shared.tell(Kind::Error, "Enregistrement arrêté", e);
        }
    }
}

impl Long {
    /// Envoie un paquet au thread d'écriture, créé à la première image complète.
    fn send(&mut self, format: &VideoFormat, p: &Packet, shared: &Shared, jobs: &mut Vec<JoinHandle<()>>) {
        if self.end.is_some_and(|e| p.pts >= e) || (self.tx.is_none() && !(p.track == VIDEO && p.key)) {
            return;
        }
        let tx = self.tx.get_or_insert_with(|| {
            let (tx, rx) = channel::<Packet>();
            let (s, format, file) = (shared.clone(), format.clone(), self.file.clone());
            let clip = Clip { game: self.name.clone(), date: local_date(SystemTime::now()), ..Default::default() };
            lock(&s.status).writing += 1;
            jobs.push(thread::spawn(move || {
                init_thread();
                let name = file.file_stem().unwrap_or_default().to_string_lossy().to_string();
                if let Err(e) = write_spool(&file, &format, rx) {
                    s.say(format!("Écriture interrompue : {e}"), true);
                }
                finish_long(&s, &file, &name, clip); // garde ce qui a pu être écrit
                lock(&s.status).writing -= 1;
            }));
            tx
        });
        self.bytes += p.data.len() as u64;
        let _ = tx.send(p.clone());
    }
}

fn write_spool(file: &Path, format: &VideoFormat, rx: Receiver<Packet>) -> std::io::Result<()> {
    let mut spool = Spool::create(file, format)?;
    for p in rx {
        spool.push(&p)?;
    }
    spool.finish()
}

// Transforme le fichier temporaire en MP4. En cas d'échec il reste là pour le prochain démarrage.
fn finish_long(s: &Shared, part: &Path, name: &str, clip: Clip) {
    let (tmp, game) = (part.with_extension("mp4"), clip.game.clone());
    let r = open_spool(part)
        .map_err(|e| e.to_string())
        .and_then(|(format, packets)| mp4::write(&tmp, &format, packets).map_err(|e| e.message()));
    if store(s, r, &tmp, name, clip, "Enregistrement sauvé", &game) {
        let _ = std::fs::remove_file(part);
    }
}

fn store(s: &Shared, r: std::result::Result<i64, String>, tmp: &Path, name: &str, clip: Clip, ok: &str, detail: &str) -> bool {
    let r = r.and_then(|dur| {
        let clip = Clip { secs: dur as f32 / SEC as f32, ..clip };
        lock(&s.library).add(tmp, name, clip).map_err(|e| e.to_string())
    });
    match r {
        Ok(_) => {
            lock(&s.status).revision += 1;
            s.tell(Kind::Saved, ok, detail);
            true
        }
        Err(e) => {
            s.tell(Kind::Error, "Sauvegarde impossible", e);
            false
        }
    }
}
