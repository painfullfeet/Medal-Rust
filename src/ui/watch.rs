// Page de lecture : vidéo, bande de temps, commandes, plein écran, découpe.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, *};

use super::App;
use super::grid::{Act, clip_name, day_label};
use super::style::*;
use crate::engine::lock;
use crate::library::{Clip, local_date};
use crate::mp4;
use crate::packet::SEC;
use crate::player::Player;
use crate::settings::Settings;

const SPEEDS: [f64; 6] = [0.25, 0.5, 0.75, 1.0, 1.5, 2.0];
const HIDE: Duration = Duration::from_millis(2500); // commandes du plein écran

pub struct Watch {
    pub id: String,
    player: Player,
    tex: Option<TextureHandle>,
    range: Option<(f64, f64)>, // partie à garder, connue quand la vidéo est chargée
    cutting: bool,
    voice: bool,
    has_voice: bool,
    track: u32,
    chat: bool, // Discord a sa piste
    path: PathBuf,
    others: Vec<(u32, Player)>, // pistes jouées à côté quand on règle leurs volumes
    grabbed: Option<u8>, // 0 : début, 1 : fin, 2 : lecture
    moved: Instant,      // dernier mouvement de souris
}

/// Ce que les commandes demandent à la page.
#[derive(Default)]
struct Asked {
    act: Option<Act>,
    close: bool,
    full: bool,
    jump: i32, // clip suivant ou précédent
    save: bool,
    export: bool,
}

impl Watch {
    pub fn open(id: &str, path: &Path, s: &Settings) -> windows::core::Result<Self> {
        let player = Player::open(path)?;
        let w = Self {
            id: id.into(),
            player,
            tex: None,
            range: None,
            cutting: false,
            voice: true,
            has_voice: mp4::audio_tracks(path) >= 3,
            track: 1,
            chat: mp4::audio_tracks(path) >= 4,
            path: path.into(),
            others: Vec::new(),
            grabbed: None,
            moved: Instant::now(),
        };
        w.sound(s);
        w.player.set_speed(s.speed);
        w.player.play();
        Ok(w)
    }

    // L'oreille entend en décibels : au carré, le curseur est régulier.
    fn sound(&self, s: &Settings) {
        let all = if s.muted { 0.0 } else { s.volume * s.volume };
        let own = |track: u32| match track {
            2 | 3 | 4 if self.track == 1 => s.volumes[track as usize - 2].powi(2),
            _ => 1.0,
        };
        self.player.set_volume(all * if self.others.is_empty() { 1.0 } else { own(2) });
        self.others.iter().for_each(|(t, p)| p.set_volume(all * own(*t)));
    }

    /// Le mélange suffit tant que rien n'est réglé ; sinon chaque piste est jouée à part.
    fn mixer(&mut self, s: &Settings) {
        let split = self.track == 1 && self.has_voice && s.volumes.iter().any(|v| *v < 0.995);
        if split && self.others.is_empty() {
            let tracks = 3..=if self.chat { 4 } else { 3 };
            for t in tracks {
                if let Ok(mut p) = Player::open(&self.path) {
                    p.set_track(t);
                    self.others.push((t, p));
                }
            }
        } else if !split {
            self.others.clear();
        }
        self.player.set_track(if split { 2 } else { self.track });
        self.others.iter_mut().for_each(|(_, p)| p.follow(&self.player, s.speed));
    }

    fn toggle(&self) {
        if !self.player.paused() {
            return self.player.pause();
        }
        let (a, b) = self.bounds();
        if self.player.time() >= b - 0.05 || self.player.time() < a {
            self.player.seek(a);
        }
        self.player.play();
    }

    // Partie lue : tout le clip, ou seulement la découpe en cours.
    fn bounds(&self) -> (f64, f64) {
        self.range.filter(|_| self.cutting).unwrap_or((0.0, self.player.duration()))
    }

    fn timeline(&mut self, ui: &mut Ui) {
        let total = self.player.duration().max(0.01);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click_and_drag());
        resp.widget_info(|| WidgetInfo::slider(true, self.player.time(), "Position dans le clip"));
        let hot = resp.hovered() || resp.dragged();
        let thick = ui.ctx().animate_value_with_time(resp.id.with("épaisseur"), if hot || self.cutting { 12.0 } else { 6.0 }, 0.1);
        let bar = Rect::from_center_size(rect.center(), vec2(rect.width() - 16.0, thick));
        let x = |t: f64| bar.left() + bar.width() * (t / total) as f32;
        let time_at = |px: f32| ((px - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * total;
        let (a, b) = self.bounds();

        if let Some(pos) = resp.interact_pointer_pos() {
            let t = time_at(pos.x);
            if self.grabbed.is_none() {
                let near = |v: f64| (pos.x - x(v)).abs();
                self.grabbed = Some(if self.cutting && near(a).min(near(b)) < 14.0 { (near(b) < near(a)) as u8 } else { 2 });
            }
            match (self.grabbed, &mut self.range) {
                // Les images complètes tombent sur chaque seconde : le début s'y cale.
                (Some(0), Some(r)) => {
                    r.0 = t.round().min((r.1 - 1.0).floor()).max(0.0);
                    self.player.seek(r.0);
                }
                (Some(1), Some(r)) => {
                    r.1 = t.max(r.0 + 1.0).min(total);
                    self.player.seek(r.1);
                }
                _ => self.player.seek(t),
            }
        } else {
            self.grabbed = None;
        }

        let (a, b) = self.bounds();
        let now = self.player.time().min(total);
        let p = ui.painter();
        let part = |from: f64, to: f64| Rect::from_min_max(pos2(x(from), bar.top()), pos2(x(to).max(x(from)), bar.bottom()));
        let round = (thick / 2.0) as u8;
        p.rect_filled(bar, round, th().line);
        if self.cutting {
            p.rect_filled(part(a, b), 0, th().accent.gamma_multiply(0.35));
            p.rect_filled(part(a, now.clamp(a, b)), 0, th().accent.gamma_multiply(0.7));
            for t in [a, b] {
                p.rect_filled(Rect::from_center_size(pos2(x(t), bar.center().y), vec2(8.0, 30.0)), 3, th().accent);
            }
        } else {
            p.rect_filled(part(0.0, now), round, th().accent);
        }
        // Un repère par seconde, comme sur une bande : c'est là que la découpe s'accroche.
        if self.cutting && total <= 120.0 {
            for s in 1..total as u32 {
                p.vline(x(s as f64), Rangef::new(bar.bottom() - 4.0, bar.bottom()), Stroke::new(1.0, th().bg));
            }
        }
        p.circle_filled(pos2(x(now), bar.center().y), if hot { 9.0 } else { 7.0 }, th().text);
        focus_ring(ui, &resp, rect, 8);
        if let Some(pos) = resp.hover_pos() {
            let g = p.layout_no_wrap(clock(time_at(pos.x)), bold(13.0), th().text);
            let at = pos2(pos.x.clamp(rect.left() + 24.0, rect.right() - 24.0), rect.top() - 12.0);
            let r = Rect::from_center_size(at, g.size() + vec2(14.0, 8.0));
            p.rect_filled(r, 6, th().card);
            p.galley(r.center() - g.size() / 2.0, g, th().text);
        }
        resp.on_hover_cursor(CursorIcon::PointingHand);
    }

    fn controls(&mut self, ui: &mut Ui, s: &mut Settings, full: bool, trashed: bool, ask: &mut Asked) {
        self.timeline(ui);
        ui.horizontal(|ui| {
            ui.set_min_height(44.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, icon::PREVIOUS, "Clip précédent (P)").clicked() {
                ask.jump = -1;
            }
            let (ic, tip) = if self.player.paused() { (icon::PLAY, "Lire (Espace)") } else { (icon::PAUSE, "Mettre en pause (Espace)") };
            let (r, play) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::click());
            play.widget_info(|| WidgetInfo::labeled(Role::Button, true, tip));
            ui.painter().circle_filled(r.center(), if play.hovered() { 22.0 } else { 20.0 }, th().accent);
            focus_ring(ui, &play, r, 22);
            ui.painter().text(r.center(), Align2::CENTER_CENTER, ic, icons(16.0), th().ink);
            if play.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.toggle();
            }
            if icon_button(ui, icon::NEXT, "Clip suivant (N)").clicked() {
                ask.jump = 1;
            }
            ui.add_space(6.0);
            let (now, total) = (self.player.time().min(self.player.duration()), self.player.duration().round());
            ui.label(RichText::new(clock(now)).font(bold(15.0)));
            ui.label(RichText::new(format!("sur {}", clock(total))).font(bold(15.0)).color(th().dim));
            ui.add_space(10.0);

            let (ic, tip) = if s.muted { (icon::MUTE, "Remettre le son (M)") } else { (icon::VOLUME, "Couper le son (M)") };
            if icon_toggle(ui, ic, tip, s.muted).clicked() {
                s.muted = !s.muted;
                ask.save = true;
            }
            let vol = fader(ui, &mut s.volume, 1.0, 120.0, "Volume");
            if vol.changed() {
                s.muted = false;
            }
            ask.save |= settled(&vol);
            vol.on_hover_text(format!("Volume {} %, gardé pour les prochains clips", (s.volume * 100.0).round()));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let (ic, tip) = if full { (icon::UNFULL, "Quitter le plein écran (F)") } else { (icon::FULL, "Plein écran (F)") };
                ask.full |= icon_button(ui, ic, tip).clicked();
                if !self.cutting && !trashed && self.range.is_some() && !full {
                    ui.add_space(4.0);
                    if action(ui, icon::CUT, "Découper").clicked() {
                        self.cutting = true;
                    }
                    ui.add_space(4.0);
                }
                if icon_toggle(ui, icon::LOOP, "Lire en boucle (L)", s.looping).clicked() {
                    s.looping = !s.looping;
                    ask.save = true;
                }
                let before = s.speed;
                ComboBox::from_id_salt("vitesse").width(62.0).selected_text(speed_name(s.speed)).show_ui(ui, |ui| {
                    for v in SPEEDS {
                        ui.selectable_value(&mut s.speed, v, speed_name(v));
                    }
                });
                if s.speed != before {
                    self.player.set_speed(s.speed);
                    self.others.iter().for_each(|(_, p)| p.set_speed(s.speed));
                    ask.save = true;
                }
                if self.has_voice {
                    ui.add_space(4.0);
                    let names = [(1, "Tout"), (2, "Jeu"), (3, "Ma voix"), (4, "Discord")];
                    segments(ui, &mut self.track, &names[..if self.chat { 4 } else { 3 }]);
                    let mixed = s.volumes.iter().any(|v| *v < 0.995);
                    let b = icon_toggle(ui, icon::MIXER, "Volume du jeu, de ta voix et de Discord", mixed);
                    Popup::menu(&b).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        for (i, (_, name)) in names[1..if self.chat { 4 } else { 3 }].iter().enumerate() {
                            ui.horizontal(|ui| {
                                ui.allocate_ui(vec2(70.0, 30.0), |ui| ui.label(*name));
                                let r = fader(ui, &mut s.volumes[i], 1.0, 150.0, name);
                                ask.save |= settled(&r);
                                if r.changed() {
                                    self.track = 1;
                                }
                            });
                        }
                        ui.label(dim("Gardé pour les prochains clips et les partages."));
                    });
                }
            });
        });
        self.mixer(s);
        self.sound(s);
        if self.cutting && let Some((a, b)) = self.range {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("De {} à {}", clock(a), clock(b.round()))).font(bold(15.0)));
                ui.label(dim(format!("{} s, l'original reste intact", (b - a).round())));
                if self.has_voice {
                    ui.add_space(8.0);
                    toggle(ui, &mut self.voice, "Garder ma voix");
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if primary(ui, icon::CHECK, "Enregistrer la découpe").clicked() {
                        ask.export = true;
                    }
                    if action(ui, "", "Annuler").clicked() {
                        self.cutting = false;
                    }
                });
            });
        }
    }

    fn picture(&self, ui: &Ui, area: Rect, round: u8) {
        ui.painter().rect_filled(area, round, Color32::BLACK);
        if self.player.failed() {
            let text = "Windows ne sait pas lire ce clip. S'il est en H265, installe l'extension vidéo HEVC\ndepuis le Microsoft Store, ou enregistre en H264.";
            ui.painter().text(area.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), th().text);
        } else if let Some(t) = &self.tex {
            let s = t.resolution_vec2();
            let fit = s * (area.width() / s.x).min(area.height() / s.y);
            egui::Image::new(t).corner_radius(round).paint_at(ui, Rect::from_center_size(area.center(), fit));
        } else {
            Spinner::new().paint_at(ui, Rect::from_center_size(area.center(), vec2(30.0, 30.0)));
        }
    }

    // Clavier du lecteur, sauf quand on écrit ou qu'un bouton a le focus.
    fn keys(&mut self, ui: &Ui, s: &mut Settings, full: bool, ask: &mut Asked) {
        let hit = |k: Key| ui.input(|i| i.key_pressed(k));
        if hit(Key::Space) || hit(Key::K) {
            self.toggle();
        }
        if hit(Key::ArrowLeft) || hit(Key::ArrowRight) {
            self.player.seek(self.player.time() + if hit(Key::ArrowLeft) { -5.0 } else { 5.0 });
        }
        if hit(Key::ArrowUp) || hit(Key::ArrowDown) {
            s.volume = (s.volume + if hit(Key::ArrowUp) { 0.05 } else { -0.05 }).clamp(0.0, 1.0);
            s.muted = false;
            ask.save = true;
        }
        if hit(Key::Comma) || hit(Key::Period) {
            self.player.step(hit(Key::Period));
        }
        if hit(Key::M) {
            s.muted = !s.muted;
            ask.save = true;
        }
        if hit(Key::L) {
            s.looping = !s.looping;
            ask.save = true;
        }
        ask.jump += hit(Key::N) as i32 - hit(Key::P) as i32;
        ask.full |= hit(Key::F) || (full && hit(Key::Escape));
        ask.close |= !full && hit(Key::Escape);
        if ask.save {
            self.moved = Instant::now(); // montre les commandes en plein écran
        }
    }
}

fn speed_name(v: f64) -> String {
    format!("{v}x").replace('.', ",")
}

impl App {
    pub fn watch_page(&mut self, ui: &mut Ui) {
        let Some(mut w) = self.watch.take() else { return };
        let Some(clip) = lock(&self.lib).get(&w.id).cloned() else { return self.leave_full(ui.ctx()) }; // supprimé entre-temps
        let (mut ask, full) = (Asked::default(), self.full);
        let mut s = self.settings.clone();

        match w.player.frame() {
            Ok(Some(img)) => match &mut w.tex {
                Some(t) if t.resolution() == img.resolution() => t.set(img, TextureOptions::LINEAR),
                t => *t = Some(ui.ctx().load_texture("lecture", img, TextureOptions::LINEAR)),
            },
            Ok(None) => {}
            Err(e) => self.engine.shared.say(format!("Image illisible : {}", e.message()), true),
        }
        if w.player.ready() && w.range.is_none() {
            w.range = Some((0.0, w.player.duration()));
        }
        let (from, to) = w.bounds();
        if w.player.ready() && to > 0.0 && w.player.time() >= to - 0.02 && w.grabbed.is_none() {
            if s.looping {
                w.player.seek(from);
                w.player.play();
            } else if w.cutting && !w.player.paused() {
                w.player.pause();
            }
        }

        let resp = if full {
            let area = ui.max_rect();
            let resp = ui.allocate_rect(area, Sense::click());
            w.picture(ui, area, 0);
            if ui.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) {
                w.moved = Instant::now();
            }
            if w.moved.elapsed() < HIDE || w.player.paused() || w.cutting {
                let bar = Rect::from_min_max(pos2(area.left(), area.bottom() - if w.cutting { 150.0 } else { 104.0 }), area.max);
                ui.painter().rect_filled(bar, 0, th().bg.gamma_multiply(0.88));
                let mut inside = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(24.0, 8.0))));
                w.controls(&mut inside, &mut s, full, clip.trashed, &mut ask);
            } else {
                ui.ctx().set_cursor_icon(CursorIcon::None);
            }
            resp
        } else {
            self.watch_header(ui, &clip, &mut ask);
            ui.add_space(4.0);
            let below = if w.cutting { 144.0 } else { 98.0 };
            let size = vec2(ui.available_width(), (ui.available_height() - below).max(80.0));
            let (area, resp) = ui.allocate_exact_size(size, Sense::click());
            w.picture(ui, area, 12);
            w.controls(ui, &mut s, full, clip.trashed, &mut ask);
            resp
        };
        if resp.double_clicked() {
            ask.full = true;
        }
        if resp.clicked() {
            w.toggle(); // un double-clic bascule deux fois : la lecture ne change pas
        }
        if self.dialog.is_none() && ui.memory(|m| m.focused().is_none()) {
            w.keys(ui, &mut s, full, &mut ask);
        }
        ui.ctx().request_repaint_after(Duration::from_millis(if w.player.paused() { 50 } else { 8 }));

        // Le son change tout de suite, le fichier n'est écrit qu'à la fin du geste.
        self.settings = s;
        if ask.save {
            self.save_settings();
        }
        if ask.export && let Some((a, b)) = w.range {
            self.export(&w.id, &clip, a, b, w.voice);
            w.cutting = false;
        }
        if ask.full {
            self.full = !full;
            ui.ctx().send_viewport_cmd(ViewportCommand::Fullscreen(self.full));
        }
        let id = w.id.clone();
        let range = w.range.filter(|_| w.cutting);
        if !ask.close {
            self.watch = Some(w);
        }
        if ask.jump != 0 {
            self.jump(&id, ask.jump);
        }
        // Pendant une découpe, seul le passage choisi est partagé ou ajouté au montage.
        match ask.act {
            Some(Act::Share) => {
                self.watch.iter().for_each(|w| w.player.pause());
                self.share(&id, range);
            }
            Some(Act::Montage) => self.add_piece(&id, range),
            Some(a) => self.do_act(&id, a),
            None => {}
        }
    }

    pub fn leave_full(&mut self, ctx: &Context) {
        if std::mem::take(&mut self.full) {
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(false));
        }
    }

    // Clip voisin dans la liste affichée.
    fn jump(&mut self, id: &str, by: i32) {
        let now = SystemTime::now();
        let list: Vec<&String> = self.clips.iter().filter(|c| self.filter.keeps(&c.1, now)).map(|c| &c.0).collect();
        let at = list.iter().position(|x| *x == id).map_or(0, |i| i as i32 + by);
        if let Some(next) = usize::try_from(at).ok().and_then(|i| list.get(i)).map(|s| s.to_string()) {
            self.open_clip(&next);
        }
    }

    fn watch_header(&mut self, ui: &mut Ui, clip: &Clip, ask: &mut Asked) {
        ui.horizontal(|ui| {
            ask.close |= icon_button(ui, icon::BACK, "Revenir à la bibliothèque (Échap)").clicked();
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add(Label::new(title(clip_name(clip))).truncate());
                let time = clip.date.get(11..16).unwrap_or("").replace(':', " h ");
                ui.label(dim(format!("{}, {} à {time}, {}", clip.game, day_label(&clip.date).to_lowercase(), size(clip.size))));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if clip.trashed {
                    if action(ui, icon::RESTORE, "Restaurer le clip").clicked() {
                        ask.act = Some(Act::Trash(false));
                    }
                    return;
                }
                let more = icon_button(ui, icon::MORE, "Plus d'actions");
                Popup::menu(&more).show(|ui| self.menu(ui, clip, &mut ask.act));
                if primary(ui, icon::SHARE, "Partager").clicked() {
                    ask.act = Some(Act::Share);
                }
                if icon_button(ui, icon::RENAME, "Renommer").clicked() {
                    ask.act = Some(Act::Rename);
                }
                let (ic, tip) = if clip.fav { (icon::STAR_ON, "Retirer des favoris") } else { (icon::STAR, "Ajouter aux favoris") };
                if icon_toggle(ui, ic, tip, clip.fav).clicked() {
                    ask.act = Some(Act::Fav);
                }
            });
        });
    }

    fn export(&mut self, id: &str, clip: &Clip, from: f64, to: f64, voice: bool) {
        let (shared, clip) = (self.engine.shared.clone(), clip.clone());
        let (src, work) = {
            let l = lock(&self.lib);
            (l.path(id), l.work_dir())
        };
        shared.say("Découpe en cours", false);
        std::thread::spawn(move || {
            crate::encode::init_thread();
            let date = local_date(SystemTime::now());
            let tmp = work.join(format!("découpe {}.mp4", crate::audio::now()));
            let ticks = |s: f64| (s * SEC as f64) as i64;
            let r = mp4::trim(&src, &tmp, ticks(from), ticks(to), voice).map_err(|e| e.message()).and_then(|d| {
                let name = format!("{} découpe {}", clip.game, date.replace(':', "-"));
                let title = if clip.title.is_empty() { "Découpe".into() } else { format!("{} (découpe)", clip.title) };
                let new = Clip { title, date, secs: d as f32 / SEC as f32, fav: false, ..clip };
                lock(&shared.library).add(&tmp, &name, new).map_err(|e| e.to_string())
            });
            match r {
                Ok(_) => {
                    lock(&shared.status).revision += 1;
                    shared.say("Découpe sauvée dans la bibliothèque", false);
                }
                Err(e) => shared.say(format!("Découpe impossible : {e}"), true),
            }
        });
    }
}
