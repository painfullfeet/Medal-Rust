// Partage d'un clip et page de montage : plusieurs morceaux, texte, zoom, vitesse.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

use eframe::egui::{self, *};

use super::grid::{clip_name, day_label};
use super::style::*;
use super::{App, Dialog, Page, buttons};
use crate::engine::lock;
use crate::library::{Clip, local_date};
use crate::player::Player;
use crate::render::{self, Job, Kind, Options, Piece, Place, Setup, Shape, TEXT};
use crate::settings::write_atomic;

const SPEEDS: [(f64, &str); 5] = [(0.25, "0,25x"), (0.5, "0,5x"), (1.0, "1x"), (2.0, "2x"), (4.0, "4x")];
const LIMITS: [(u32, &str); 4] = [(20, "20 Mo"), (50, "50 Mo"), (100, "100 Mo"), (0, "Sans limite")];
const SHORTEST: f64 = 0.2; // durée minimale d'un morceau, en secondes

#[derive(Default)]
pub struct Edit {
    pieces: Vec<Piece>,
    saved: Vec<Piece>, // dernier état enregistré, pour annuler et pour le brouillon
    undo: Vec<Vec<Piece>>,
    at: usize,
    open: Option<Preview>,
    playing: bool,
    grabbed: Option<u8>, // 0 : début, 1 : fin, 2 : lecture
}

struct Preview {
    id: String,
    player: Player,
    tex: Option<TextureHandle>,
    seek: Option<f64>, // à faire dès que la vidéo est chargée
}

impl Edit {
    fn piece(&mut self) -> Option<&mut Piece> {
        self.pieces.get_mut(self.at)
    }

    pub fn close(&mut self) {
        (self.open, self.playing) = (None, false);
    }

    fn secs(&self) -> f64 {
        self.pieces.iter().map(Piece::secs).sum()
    }

    fn select(&mut self, at: usize) {
        self.at = at.min(self.pieces.len().saturating_sub(1));
        if let (Some(p), Some(o)) = (self.pieces.get(self.at), &mut self.open) {
            o.seek = Some(p.from);
        }
    }

    fn now(&self) -> f64 {
        self.open.as_ref().map_or(0.0, |o| o.seek.unwrap_or_else(|| o.player.time()))
    }

    /// Coupe le morceau en deux à l'endroit de la lecture.
    fn split(&mut self) -> bool {
        let t = self.now();
        let Some(p) = self.piece() else { return false };
        if t < p.from + SHORTEST || t > p.to - SHORTEST {
            return false;
        }
        let mut second = p.clone();
        (p.to, second.from) = (t, t);
        self.pieces.insert(self.at + 1, second);
        self.select(self.at + 1);
        true
    }

    fn remove(&mut self) {
        if self.at < self.pieces.len() {
            self.pieces.remove(self.at);
            self.select(self.at);
        }
    }

    fn shift(&mut self, by: i32) {
        let to = self.at as i32 + by;
        if to >= 0 && (to as usize) < self.pieces.len() {
            self.pieces.swap(self.at, to as usize);
            self.at = to as usize;
        }
    }

    fn back(&mut self) {
        if let Some(p) = self.undo.pop() {
            self.pieces = p.clone();
            self.saved = p;
            self.select(self.at);
        }
    }

    /// Fait avancer la lecture et passe au morceau suivant quand il est fini.
    fn play(&mut self) {
        let Some(p) = self.pieces.get(self.at) else { return };
        let Some(o) = &mut self.open else { return };
        if !o.player.ready() {
            return;
        }
        if let Some(t) = o.seek.take() {
            o.player.set_speed(p.speed);
            o.player.seek(t);
            return;
        }
        if !self.playing {
            return if o.player.paused() { } else { o.player.pause() };
        }
        let t = o.player.time();
        if t >= p.to - 0.02 || (o.player.paused() && t >= o.player.duration() - 0.05) {
            if self.at + 1 < self.pieces.len() {
                self.select(self.at + 1);
            } else {
                self.playing = false;
                o.player.pause();
            }
        } else if o.player.paused() {
            o.player.play();
        }
    }

    fn toggle(&mut self) {
        self.playing = !self.playing;
        // Relancer à la fin du dernier morceau repart du début du montage.
        if self.playing && self.at + 1 == self.pieces.len() && self.now() >= self.pieces[self.at].to - 0.05 {
            self.select(0);
        }
    }
}

/// Réglages communs au partage et à l'export du montage.
fn options(ui: &mut Ui, o: &mut Options) {
    let line = |ui: &mut Ui, name: &str, add: &mut dyn FnMut(&mut Ui)| {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(80.0, 34.0), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(80.0);
                ui.label(name);
            });
            add(ui);
        });
    };
    line(ui, "Taille", &mut |ui| {
        segments(ui, &mut o.limit_mb, &LIMITS);
    });
    line(ui, "Cadre", &mut |ui| {
        segments(ui, &mut o.shape, &[(Shape::Original, "Original"), (Shape::Vertical, "Vertical"), (Shape::Square, "Carré")]);
    });
    if o.shape != Shape::Original {
        line(ui, "", &mut |ui| {
            toggle(ui, &mut o.fill, "Remplir le cadre en coupant les bords");
        });
    }
    line(ui, "Format", &mut |ui| {
        segments(ui, &mut o.kind, &[(Kind::H264, "Vidéo"), (Kind::H265, "Vidéo H265"), (Kind::Gif, "GIF")]);
    });
    let about = match (o.kind, o.limit_mb) {
        (Kind::Gif, _) => "Sans son, 30 secondes au plus.",
        (Kind::H265, _) => "Plus belle à taille égale, mais certains appareils ne savent pas la lire.",
        (_, 20) => "Passe sur Discord gratuit. Se lit partout.",
        _ => "Se lit partout.",
    };
    ui.label(dim(about));
}

impl App {
    pub fn share_dialog(&mut self, ui: &mut Ui, pieces: &[Piece], name: &str, montage: bool, done: &mut bool) {
        ui.heading(if montage { "Exporter le montage" } else { "Partager le clip" });
        let secs: f64 = pieces.iter().map(Piece::secs).sum();
        ui.label(dim(format!("{name}, {}", clock(secs.round()))));
        ui.add_space(4.0);
        let before = self.settings.share.clone();
        options(ui, &mut self.settings.share);
        if self.settings.share != before {
            self.save_settings();
        }
        let gif = self.settings.share.kind == Kind::Gif;
        buttons(ui, done, |ui| {
            let copy = primary(ui, icon::SHARE, "Créer et copier").on_hover_text("Ensuite, Ctrl+V dans Discord ou ailleurs").clicked();
            let keep = montage && ui.add_enabled_ui(!gif, |ui| action(ui, icon::ALL, "Ranger dans la bibliothèque")).inner.clicked();
            if copy || keep {
                self.produce(pieces, name, keep);
            }
            copy || keep
        });
    }

    /// Lance le rendu en arrière-plan.
    fn produce(&mut self, pieces: &[Piece], name: &str, keep: bool) {
        let shared = self.engine.shared.clone();
        if self.job.as_ref().is_some_and(|j| !j.over.load(Ordering::Relaxed)) {
            return shared.say("Une vidéo est déjà en cours de création", true);
        }
        let mut list: Vec<(PathBuf, Piece)> = Vec::new();
        let (work, out, game) = {
            let l = lock(&self.lib);
            for p in pieces {
                if l.get(&p.id).is_none_or(|c| c.trashed) {
                    return shared.say("Un clip du montage n'est plus dans la bibliothèque", true);
                }
                list.push((l.path(&p.id), p.clone()));
            }
            (l.work_dir(), l.dir.join("Partages"), pieces.first().and_then(|p| l.get(&p.id)).map(|c| c.game.clone()).unwrap_or_default())
        };
        let s = &self.settings;
        let set = Setup { gpu: s.gpu.clone(), screen: s.screen.clone(), hardware: s.gpu_encoder, volumes: s.volumes };
        let (o, name, job) = (s.share.clone(), name.to_string(), Arc::new(Job::default()));
        self.job = Some(job.clone());
        std::thread::spawn(move || {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
            let _ = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST) }; // le jeu passe avant
            crate::encode::init_thread();
            let date = local_date(SystemTime::now());
            let ext = if o.kind == Kind::Gif { "gif" } else { "mp4" };
            let tmp = work.join(format!("rendu {}.{ext}", crate::audio::now()));
            let make = || -> Result<&str, String> {
                render::render(&list, &o, &set, &tmp, &job).map_err(|e| e.message())?;
                if keep {
                    let secs = list.iter().map(|p| p.1.secs()).sum::<f64>() as f32;
                    let clip = Clip { title: name.clone(), game: game.clone(), date: date.clone(), secs, ..Default::default() };
                    let file = format!("{game} montage {}", date.replace(':', "-"));
                    lock(&shared.library).add(&tmp, &file, clip).map_err(|e| e.to_string())?;
                    lock(&shared.status).revision += 1;
                    return Ok("Montage rangé dans la bibliothèque");
                }
                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                let base = format!("{} {}", crate::library::clean_name(&name), date.replace(':', "-"));
                let file = out.join(format!("{base}.{ext}"));
                std::fs::rename(&tmp, &file).map_err(|e| e.to_string())?;
                let copied = arboard::Clipboard::new().and_then(|mut c| c.set().file_list(&[&file]));
                Ok(if copied.is_ok() { "Copié : fais Ctrl+V dans Discord" } else { "Créé dans le dossier Clips\\Partages" })
            };
            match make() {
                Ok(text) => shared.say(text, false),
                Err(_) if job.cancel.load(Ordering::Relaxed) => shared.say("Création annulée", false),
                Err(e) => shared.say(e, true),
            }
            let _ = std::fs::remove_file(&tmp);
            job.over.store(true, Ordering::Relaxed);
        });
    }

    /// Petit panneau en bas à droite pendant la création.
    pub fn progress(&mut self, ctx: &Context) {
        let Some(job) = self.job.clone() else { return };
        if job.over.load(Ordering::Relaxed) {
            self.job = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        Area::new(Id::unique("création")).order(Order::Foreground).anchor(Align2::RIGHT_BOTTOM, vec2(-20.0, -20.0)).show(ctx, |ui| {
            Frame::popup(ui.style()).fill(th().card).inner_margin(14).show(ui, |ui| {
                ui.set_width(260.0);
                let done = job.done.load(Ordering::Relaxed);
                ui.horizontal(|ui| {
                    ui.label(title(&format!("Création : {} %", done / 10)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, icon::CLOSE, "Annuler la création").clicked() {
                            job.cancel.store(true, Ordering::Relaxed);
                        }
                    });
                });
                meter(ui, done as f32 / 1000.0, th().accent);
            });
        });
    }

    pub fn share(&mut self, id: &str, range: Option<(f64, f64)>) {
        let Some((name, secs)) = lock(&self.lib).get(id).map(|c| (clip_name(c).to_string(), c.secs as f64)) else { return };
        let (from, to) = range.unwrap_or((0.0, secs));
        self.dialog = Some(Dialog::Share { pieces: vec![Piece::new(id, from, to)], name, montage: false });
    }

    pub fn open_edit(&mut self) {
        (self.page, self.watch) = (Page::Edit, None);
        if self.edit.pieces.is_empty() && self.edit.undo.is_empty() {
            let file = self.draft();
            let old: Vec<Piece> = std::fs::read(file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            let l = lock(&self.lib);
            self.edit.pieces = old.into_iter().filter(|p| p.sane() && l.get(&p.id).is_some_and(|c| !c.trashed)).collect();
            self.edit.saved = self.edit.pieces.clone();
        }
    }

    pub fn add_piece(&mut self, id: &str, range: Option<(f64, f64)>) {
        self.open_edit();
        let secs = lock(&self.lib).get(id).map_or(0.0, |c| c.secs as f64);
        let (from, to) = range.unwrap_or((0.0, secs));
        if to - from < SHORTEST {
            return self.engine.shared.say("Ce clip n'est pas encore prêt : réessaie dans un instant", true);
        }
        self.edit.pieces.push(Piece::new(id, from, to));
        self.edit.select(self.edit.pieces.len() - 1);
    }

    fn draft(&self) -> PathBuf {
        self.settings_file.with_file_name("montage.json")
    }

    pub fn edit_page(&mut self, ui: &mut Ui) {
        let mut e = std::mem::take(&mut self.edit);
        self.edit_inner(ui, &mut e);
        // Un geste fini devient une étape qu'on peut annuler, et le brouillon est gardé.
        if e.pieces != e.saved && !ui.input(|i| i.pointer.any_down()) && !ui.ctx().egui_wants_keyboard_input() {
            let old = std::mem::replace(&mut e.saved, e.pieces.clone());
            e.undo.push(old);
            let r = serde_json::to_vec(&e.pieces).map_err(std::io::Error::from).and_then(|b| write_atomic(&self.draft(), &b));
            if let Err(e) = r {
                self.engine.shared.say(format!("Brouillon non enregistré : {e}"), true);
            }
        }
        self.edit = e;
    }

    fn edit_inner(&mut self, ui: &mut Ui, e: &mut Edit) {
        ui.horizontal(|ui| {
            ui.label(title("Montage"));
            if !e.pieces.is_empty() {
                let n = e.pieces.len();
                ui.label(dim(format!("{n} morceau{}, {}", if n > 1 { "x" } else { "" }, clock(e.secs().round()))));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !e.pieces.is_empty() && primary(ui, icon::SHARE, "Exporter").clicked() {
                    e.playing = false;
                    self.dialog = Some(Dialog::Share { pieces: e.pieces.clone(), name: "Montage".into(), montage: true });
                }
                if action(ui, icon::ADD, "Ajouter un clip").clicked() {
                    e.playing = false;
                    self.dialog = Some(Dialog::Pick);
                }
                if ui.add_enabled_ui(!e.undo.is_empty(), |ui| icon_button(ui, icon::UNDO, "Annuler la dernière action (Ctrl+Z)")).inner.clicked() {
                    e.back();
                }
            });
        });
        if e.pieces.is_empty() {
            e.open = None;
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                ui.label(title("Assemble tes meilleurs moments"));
                ui.label(dim("Ajoute des clips, garde le bon passage, puis mets du texte, un zoom ou un ralenti.\nTes clips d'origine ne changent jamais."));
                ui.add_space(8.0);
                if primary(ui, icon::ADD, "Choisir un clip").clicked() {
                    self.dialog = Some(Dialog::Pick);
                }
            });
            return;
        }

        e.at = e.at.min(e.pieces.len() - 1);
        let want = e.pieces[e.at].id.clone();
        if e.open.as_ref().is_none_or(|o| o.id != want) {
            e.open = None; // libère l'ancien avant d'ouvrir le suivant
            let path = lock(&self.lib).path(&want);
            match Player::open(&path) {
                Ok(player) => e.open = Some(Preview { id: want, player, tex: None, seek: Some(e.pieces[e.at].from) }),
                Err(x) => self.engine.shared.say(format!("Lecture impossible : {}", x.message()), true),
            }
        }
        e.play();
        if let Some(o) = &mut e.open {
            if let Ok(Some(img)) = o.player.frame() {
                match &mut o.tex {
                    Some(t) if t.resolution() == img.resolution() => t.set(img, TextureOptions::LINEAR),
                    t => *t = Some(ui.ctx().load_texture("montage", img, TextureOptions::LINEAR)),
                }
            }
            let own = e.pieces[e.at].volume;
            let s = &self.settings;
            o.player.set_volume(if s.muted { 0.0 } else { s.volume * s.volume * own * own });
        }
        ui.ctx().request_repaint_after(Duration::from_millis(if e.playing { 8 } else { 40 }));

        let height = (ui.available_height() - 190.0).max(200.0);
        ui.horizontal_top(|ui| {
            let (area, resp) = ui.allocate_exact_size(vec2((ui.available_width() - 296.0).max(200.0), height), Sense::click());
            preview(ui, area, e);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                e.toggle();
            }
            ui.add_space(8.0);
            ui.allocate_ui_with_layout(vec2(280.0, height), Layout::top_down(Align::Min), |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| inspector(ui, e));
            });
        });
        trimmer(ui, e);
        self.strip(ui, e);
        if self.dialog.is_none() && ui.memory(|m| m.focused().is_none()) {
            let hit = |k: Key| ui.input(|i| i.key_pressed(k));
            if hit(Key::Space) {
                e.toggle();
            }
            if hit(Key::S) {
                e.split();
            }
            if hit(Key::Delete) {
                e.remove();
            }
            if ui.input(|i| i.modifiers.command && i.key_pressed(Key::Z)) {
                e.back();
            }
        }
    }

    /// Les morceaux dans l'ordre, chacun aussi large que sa durée.
    fn strip(&mut self, ui: &mut Ui, e: &mut Edit) {
        ScrollArea::horizontal().auto_shrink([false, true]).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let mut go = None;
                for (i, p) in e.pieces.iter().enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2((p.secs() as f32 * 14.0).clamp(96.0, 280.0), 72.0), Sense::click());
                    let clip = self.clips.iter().find(|c| c.0 == p.id).map(|c| c.1.clone()).unwrap_or_default();
                    let name = clip_name(&clip).to_string();
                    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, i == e.at, format!("Morceau {} : {name}", i + 1)));
                    let paint = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
                    paint.rect_filled(r, 8, th().card);
                    let lib = &self.lib;
                    if let Some(t) = self.thumbs.get(&p.id, || { let l = lock(lib); (l.path(&p.id), l.thumb(&p.id)) }) {
                        // La miniature couvre tout le bloc, sans déformer.
                        let (s, k) = (t.resolution_vec2(), r.aspect_ratio());
                        let part = if s.x / s.y > k { vec2(s.y * k / s.x, 1.0) } else { vec2(1.0, s.x / k / s.y) };
                        egui::Image::new(&t).uv(Rect::from_center_size(pos2(0.5, 0.5), part)).corner_radius(8).paint_at(ui, r);
                    }
                    let bar = Rect::from_min_max(pos2(r.left(), r.bottom() - 24.0), r.max);
                    paint.rect_filled(bar, CornerRadius { sw: 8, se: 8, ..Default::default() }, Color32::from_black_alpha(190));
                    let mut text = format!("{:.1} s", p.secs()).replace('.', ",");
                    if p.speed != 1.0 {
                        text += &format!("  {}", SPEEDS.iter().find(|s| s.0 == p.speed).map_or("", |s| s.1));
                    }
                    paint.text(bar.left_center() + vec2(8.0, 0.0), Align2::LEFT_CENTER, text, bold(12.0), Color32::WHITE);
                    if i == e.at {
                        ui.painter().rect_stroke(r, 8, Stroke::new(2.0, th().accent), StrokeKind::Inside);
                    }
                    focus_ring(ui, &resp, r, 8);
                    if resp.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        go = Some(i);
                    }
                }
                if let Some(i) = go {
                    e.select(i);
                }
            });
        });
    }

    /// Liste des clips à ajouter au montage.
    pub fn pick_dialog(&mut self, ui: &mut Ui, done: &mut bool) {
        ui.heading("Ajouter un clip au montage");
        let list: Vec<(String, String)> = self
            .clips
            .iter()
            .filter(|c| !c.1.trashed)
            .map(|(id, c)| (id.clone(), format!("{}, {} à {}", clip_name(c), day_label(&c.date).to_lowercase(), c.date.get(11..16).unwrap_or(""))))
            .collect();
        if list.is_empty() {
            ui.label("Ta bibliothèque est vide. Fais d'abord un clip.");
        }
        ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for (id, name) in &list {
                let secs = self.clips.iter().find(|c| &c.0 == id).map_or(0.0, |c| c.1.secs as f64);
                if super::nav_row(ui, icon::VIDEO, name, &clock(secs.round()), false).clicked() {
                    self.add_piece(id, None);
                    *done = true;
                }
            }
        });
        let mut cancel = false;
        buttons(ui, &mut cancel, |_| false);
        *done |= cancel;
    }
}

/// L'image telle qu'elle sortira : zoom et texte compris.
fn preview(ui: &Ui, area: Rect, e: &Edit) {
    ui.painter().rect_filled(area, 12, Color32::BLACK);
    let Some(o) = &e.open else { return };
    let p = &e.pieces[e.at];
    if o.player.failed() {
        let text = "Windows ne sait pas lire ce clip. S'il est en H265, installe l'extension vidéo HEVC.";
        ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(14.0), Color32::WHITE);
        return;
    }
    let Some(t) = &o.tex else {
        return Spinner::new().paint_at(ui, Rect::from_center_size(area.center(), vec2(30.0, 30.0)));
    };
    let s = t.resolution_vec2();
    let r = Rect::from_center_size(area.center(), s * (area.width() / s.x).min(area.height() / s.y));
    let src = (s.x as u32, s.y as u32);
    let c = render::crop(src, src, false, p);
    let uv = Rect::from_min_max(pos2(c.left as f32 / s.x, c.top as f32 / s.y), pos2(c.right as f32 / s.x, c.bottom as f32 / s.y));
    egui::Image::new(t).uv(uv).corner_radius(12).paint_at(ui, r);
    if p.text.trim().is_empty() {
        return;
    }
    // Mêmes proportions que dans le fichier final.
    let px = r.height() * TEXT;
    let make = |color| {
        let mut job = text::LayoutJob::simple(p.text.trim().into(), bold(px), color, r.width() * 0.9);
        job.halign = Align::Center;
        ui.painter().layout_job(job)
    };
    let (black, white) = (make(Color32::BLACK), make(Color32::WHITE));
    let (tall, gap) = (white.size().y, r.height() / 16.0);
    let y = match p.place {
        Place::Top => r.top() + gap,
        Place::Middle => r.center().y - tall / 2.0,
        Place::Bottom => r.bottom() - gap - tall,
    };
    let edge = (px / 16.0).max(1.0);
    for (dx, dy) in [(-1., -1.), (0., -1.), (1., -1.), (-1., 0.), (1., 0.), (-1., 1.), (0., 1.), (1., 1.)] {
        ui.painter().galley(pos2(r.center().x + dx * edge, y + dy * edge), black.clone(), Color32::BLACK);
    }
    ui.painter().galley(pos2(r.center().x, y), white, Color32::WHITE);
}

fn inspector(ui: &mut Ui, e: &mut Edit) {
    let mut speed = false;
    let Some(p) = e.piece() else { return };
    let l = ui.label(title("Texte"));
    ui.add(TextEdit::singleline(&mut p.text).desired_width(f32::INFINITY).char_limit(120).margin(vec2(10.0, 8.0))).labelled_by(l.id);
    if !p.text.is_empty() {
        segments(ui, &mut p.place, &[(Place::Top, "En haut"), (Place::Middle, "Au milieu"), (Place::Bottom, "En bas")]);
    }
    ui.add_space(8.0);
    ui.label(title("Vitesse"));
    speed |= segments(ui, &mut p.speed, &SPEEDS);
    ui.add_space(8.0);
    ui.label(title(&format!("Zoom {}", format!("{:.1}x", p.zoom).replace('.', ","))));
    let mut z = p.zoom - 1.0;
    let width = ui.available_width() - 8.0;
    if fader(ui, &mut z, 3.0, width, "Zoom").changed() {
        p.zoom = 1.0 + (z * 10.0).round() / 10.0;
    }
    if p.zoom > 1.0 {
        for (v, name) in [(&mut p.x, "Gauche, droite"), (&mut p.y, "Haut, bas")] {
            ui.label(dim(name));
            fader(ui, v, 1.0, width, name);
        }
    }
    ui.add_space(8.0);
    ui.label(title("Volume"));
    fader(ui, &mut p.volume, 1.0, width, "Volume du morceau");
    let rate = p.speed;
    if speed && let Some(o) = &e.open {
        o.player.set_speed(rate);
    }
}

/// Le clip entier du morceau choisi, avec ses deux poignées, puis les actions.
fn trimmer(ui: &mut Ui, e: &mut Edit) {
    let now = e.now();
    let total = e.open.as_ref().map_or(0.0, |o| o.player.duration()).max(e.pieces[e.at].to).max(0.01);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click_and_drag());
    resp.widget_info(|| WidgetInfo::slider(true, now, "Passage gardé dans le clip"));
    let bar = Rect::from_center_size(rect.center(), vec2(rect.width() - 16.0, 14.0));
    let x = |t: f64| bar.left() + bar.width() * (t / total) as f32;
    let (a, b) = (e.pieces[e.at].from, e.pieces[e.at].to);
    if let Some(pos) = resp.interact_pointer_pos() {
        let t = ((pos.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * total;
        if e.grabbed.is_none() {
            let near = |v: f64| (pos.x - x(v)).abs();
            e.grabbed = Some(if near(a).min(near(b)) < 12.0 { (near(b) < near(a)) as u8 } else { 2 });
        }
        let p = &mut e.pieces[e.at];
        let show = match e.grabbed {
            Some(0) => {
                p.from = t.min(p.to - SHORTEST).max(0.0);
                p.from
            }
            Some(1) => {
                p.to = t.max(p.from + SHORTEST).min(total);
                p.to
            }
            _ => t.clamp(p.from, p.to),
        };
        e.playing = false;
        if let Some(o) = &mut e.open {
            o.seek = Some(show);
        }
    } else {
        e.grabbed = None;
    }
    let (a, b) = (e.pieces[e.at].from, e.pieces[e.at].to);
    let p = ui.painter();
    let part = |from: f64, to: f64| Rect::from_min_max(pos2(x(from), bar.top()), pos2(x(to), bar.bottom()));
    p.rect_filled(bar, 4, th().line);
    p.rect_filled(part(a, b), 0, th().accent.gamma_multiply(0.45));
    for t in [a, b] {
        p.rect_filled(Rect::from_center_size(pos2(x(t), bar.center().y), vec2(8.0, 30.0)), 3, th().accent);
    }
    p.vline(x(now.clamp(0.0, total)), Rangef::new(bar.top() - 7.0, bar.bottom() + 7.0), Stroke::new(2.0, th().text));
    focus_ring(ui, &resp, rect, 8);
    resp.on_hover_cursor(CursorIcon::PointingHand);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let (ic, tip) = if e.playing { (icon::PAUSE, "Mettre en pause (Espace)") } else { (icon::PLAY, "Lire le montage (Espace)") };
        if icon_button(ui, ic, tip).clicked() {
            e.toggle();
        }
        ui.label(dim(format!("Garde de {} à {}", tenth(a), tenth(b))));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, icon::TRASH, "Retirer ce morceau du montage (Suppr)").clicked() {
                return e.remove();
            }
            if icon_button(ui, icon::RIGHT, "Déplacer après").clicked() {
                e.shift(1);
            }
            if icon_button(ui, icon::LEFT, "Déplacer avant").clicked() {
                e.shift(-1);
            }
            ui.add_space(4.0);
            let ok = now > a + SHORTEST && now < b - SHORTEST;
            if ui.add_enabled_ui(ok, |ui| action(ui, icon::CUT, "Couper ici").on_hover_text("Fait deux morceaux à cet instant (S)")).inner.clicked() {
                e.split();
            }
        });
    });
}

fn tenth(secs: f64) -> String {
    format!("{}:{:04.1}", (secs / 60.0) as u32, secs % 60.0).replace('.', ",")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_move_and_come_back() {
        let mut e = Edit { pieces: vec![Piece::new("a", 0.0, 4.0), Piece::new("b", 0.0, 2.0)], ..Default::default() };
        assert_eq!(e.secs(), 6.0);
        assert!(!e.split(), "trop près du bord");
        e.shift(-1);
        assert_eq!(e.pieces[0].id, "a");
        e.shift(1);
        assert!(e.pieces[1].id == "a" && e.at == 1);
        e.undo.push(vec![Piece::new("c", 0.0, 1.0)]);
        e.remove();
        assert!(e.pieces.len() == 1 && e.at == 0);
        e.remove();
        e.remove(); // vide : rien à faire, pas de plantage
        e.back();
        assert_eq!(e.pieces[0].id, "c");
        assert_eq!(tenth(65.25), "1:05,2");
    }
}
