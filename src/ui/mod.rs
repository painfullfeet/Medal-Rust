// Interface : fenêtre, barre latérale, barre du haut, dialogues.

mod edit;
mod grid;
mod record;
mod settings;
pub mod style;
mod watch;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use eframe::egui::*;

use crate::engine::{Cmd, Engine, SharedLibrary, Status, lock};
use crate::library::{Clip, GB};
use crate::notif::{self, Kind};
use crate::packet::SEC;
use crate::render::{Job, Piece};
use crate::settings::{CLIP_SECS, Settings};
use edit::Edit;
use record::{Recorder, Tab};
use grid::{Filter, Thumbs, View};
use style::*;
use watch::Watch;

pub enum Dialog {
    Record(Recorder),
    Rename { id: String, text: String },
    NewAlbum { clip: Option<String>, text: String },
    DeleteForever(Vec<String>),
    RemoveAlbum(String),
    Share { pieces: Vec<Piece>, name: String, montage: bool },
    Pick,
}

#[derive(PartialEq)]
enum Page {
    Library,
    Edit,
    Settings,
}

/// Contrôle automatique : enregistre une image de la fenêtre puis quitte.
pub struct Shot {
    pub file: PathBuf,
    pub page: String,
    /// Gestes joués avant l'image : « x,y » pour un clic, sinon un texte à écrire.
    pub steps: Vec<String>,
}

const STEP: u32 = 40; // images entre deux gestes

pub struct App {
    engine: Engine,
    lib: SharedLibrary,
    settings: Settings,
    settings_file: PathBuf,
    status: Status,
    page: Page,
    filter: Filter,
    clips: Vec<(String, Clip)>,
    albums: Vec<String>,
    used: u64,
    revision: Option<u64>,
    scanned: Instant,
    thumbs: Thumbs,
    watch: Option<Watch>,
    edit: Edit,
    job: Option<std::sync::Arc<Job>>, // vidéo en cours de création
    full: bool, // lecteur en plein écran
    dialog: Option<Dialog>,
    binding: Option<usize>, // raccourci en train d'être choisi
    mics: Vec<(String, String)>,
    gpus: Vec<String>,
    screens: Vec<(String, String)>,
    shot: Option<Shot>,
    frames: u32,
    repaint: bool,  // thème à changer
    told: bool, // « je filme toujours » déjà affiché
}

impl App {
    pub fn new(
        ctx: &Context,
        engine: Engine,
        lib: SharedLibrary,
        settings: Settings,
        settings_file: PathBuf,
        shot: Option<Shot>,
    ) -> Self {
        setup(ctx);
        paint(ctx, settings.theme, settings.accent);
        let mut app = Self {
            engine,
            lib,
            settings,
            settings_file,
            status: Status::default(),
            page: Page::Library,
            filter: Filter::default(),
            clips: Vec::new(),
            albums: Vec::new(),
            used: 0,
            revision: None,
            scanned: Instant::now(),
            thumbs: Thumbs::new(ctx.clone()),
            watch: None,
            edit: Edit::default(),
            job: None,
            full: false,
            dialog: None,
            binding: None,
            mics: crate::audio::mics(),
            gpus: crate::screen::gpu_names(),
            screens: crate::screen::screens(),
            shot,
            frames: 0,
            repaint: false,
            told: false,
        };
        app.reload();
        app.open_shot_page(ctx);
        app
    }

    fn open_shot_page(&mut self, ctx: &Context) {
        match self.shot.as_ref().map(|s| s.page.as_str()) {
            Some("reglages") => self.page = Page::Settings,
            Some("corbeille") => self.filter.view = View::Trash,
            Some("lecteur") => {
                if let Some(id) = self.clips.iter().find(|c| !c.1.trashed).map(|c| c.0.clone()) {
                    self.open_clip(&id);
                }
            }
            Some("partage") => {
                if let Some(id) = self.clips.first().map(|c| c.0.clone()) {
                    self.share(&id, None);
                }
            }
            Some("montage") => {
                let ids: Vec<String> = self.clips.iter().filter(|c| !c.1.trashed && c.1.secs > 1.0).take(3).map(|c| c.0.clone()).collect();
                ids.iter().for_each(|id| self.add_piece(id, None));
            }
            Some("bureau") => self.dialog = Some(Dialog::Record(Recorder::new(ctx, "").show_tab(Tab::Screen))),
            Some("jeu") => self.dialog = Some(Dialog::Record(Recorder::new(ctx, "").show_tab(Tab::Game))),
            Some("fenetre") => self.dialog = Some(Dialog::Record(Recorder::new(ctx, "").show_tab(Tab::Window))),
            _ => {}
        }
    }

    fn reload(&mut self) {
        let lib = lock(&self.lib);
        self.clips = lib.clips().map(|(id, c)| (id.clone(), c.clone())).collect();
        self.clips.sort_by(|a, b| b.1.date.cmp(&a.1.date));
        self.albums = lib.albums().to_vec();
        self.used = lib.used();
    }

    /// Modifie la bibliothèque puis rafraîchit la liste.
    fn change<R>(&mut self, f: impl FnOnce(&mut crate::library::Library) -> R) -> R {
        let r = f(&mut lock(&self.lib));
        self.reload();
        r
    }

    fn apply(&mut self, new: Settings) {
        if new == self.settings {
            return;
        }
        self.repaint = (new.theme, new.accent) != (self.settings.theme, self.settings.accent);
        self.settings = new;
        self.save_settings();
        self.engine.send(Cmd::Apply(self.settings.clone()));
    }

    fn save_settings(&self) {
        if let Err(e) = self.settings.save(&self.settings_file) {
            self.engine.shared.say(format!("Réglages non enregistrés : {e}"), true);
        }
    }

    fn open_clip(&mut self, id: &str) {
        let path = lock(&self.lib).path(id);
        match Watch::open(id, &path, &self.settings) {
            Ok(w) => self.watch = Some(w),
            Err(e) => self.engine.shared.say(format!("Lecture impossible : {}", e.message()), true),
        }
    }

    fn trash(&mut self, id: &str, trashed: bool) {
        if self.watch.as_ref().is_some_and(|w| w.id == id) {
            self.watch = None; // libère le fichier avant de le déplacer
        }
        self.edit.close();
        let done = if trashed { "Clip mis à la corbeille" } else { "Clip restauré" };
        match self.change(|l| l.set_trashed(id, trashed)) {
            Ok(()) => self.engine.shared.say(done, false),
            Err(e) => self.engine.shared.say(format!("Déplacement impossible : {e}"), true),
        }
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
            logo(ui.painter(), r);
            ui.label(RichText::new(crate::install::NAME).font(bold(20.0)));
            ui.label(dim("bêta"));
        });
        ui.add_space(12.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        let kept = || self.clips.iter().filter(|c| !c.1.trashed);
        let mut games: BTreeMap<&str, usize> = BTreeMap::new();
        kept().for_each(|c| *games.entry(&c.1.game).or_default() += 1);
        let rows = [
            (icon::ALL, "Tous", View::All, kept().count()),
            (icon::STAR, "Favoris", View::Favorites, kept().filter(|c| c.1.fav).count()),
            (icon::TRASH, "Corbeille", View::Trash, self.clips.len() - kept().count()),
        ];
        let mut go = None;
        let row = |ui: &mut Ui, (ic, name, view, n): (&str, &str, View, usize)| {
            let on = self.page == Page::Library && self.filter.view == view;
            nav_row(ui, ic, name, &n.to_string(), on).clicked().then_some(view)
        };
        for r in rows {
            go = row(ui, r).or(go);
        }

        let height = (ui.available_height() - 184.0).max(60.0);
        let (mut new_album, mut remove) = (false, None);
        ScrollArea::vertical().max_height(height).auto_shrink(false).show(ui, |ui| {
            if !games.is_empty() {
                ui.add_space(16.0);
                ui.label(dim("Jeux et applis"));
                ui.add_space(4.0);
            }
            for (g, n) in &games {
                go = row(ui, (icon::GAME, g, View::Game(g.to_string()), *n)).or(go.take());
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(dim("Albums"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    new_album = icon_button(ui, icon::ADD, "Créer un album").clicked();
                });
            });
            if self.albums.is_empty() {
                ui.label(RichText::new("Range tes meilleurs moments ensemble.").size(12.5).color(th().dim));
            }
            for a in &self.albums {
                let n = kept().filter(|c| &c.1.album == a).count();
                let view = View::Album(a.clone());
                let on = self.page == Page::Library && self.filter.view == view;
                let r = nav_row(ui, icon::FOLDER, a, &n.to_string(), on);
                r.context_menu(|ui| {
                    if ui.button("Supprimer l'album").clicked() {
                        remove = Some(a.clone());
                    }
                });
                if r.clicked() {
                    go = Some(view);
                }
            }
        });

        ui.spacing_mut().item_spacing.y = 8.0;
        ui.add_space(4.0);
        if nav_row(ui, icon::VIDEO, "Montage", "", self.page == Page::Edit).clicked() {
            self.open_edit();
        }
        if nav_row(ui, icon::SETTINGS, "Réglages", "", self.page == Page::Settings).clicked() {
            self.page = Page::Settings;
            self.watch = None;
            self.mics = crate::audio::mics();
            self.screens = crate::screen::screens();
        }
        let limit = self.settings.limit_gb as u64 * GB;
        let ratio = self.used as f32 / limit as f32;
        ui.add_space(4.0);
        meter(ui, ratio, if ratio >= 0.9 { th().red } else { th().accent });
        ui.label(dim(format!("{} utilisés sur {} Go", size(self.used), self.settings.limit_gb)));

        if let Some(v) = go {
            self.filter.view = v;
            self.page = Page::Library;
            self.watch = None;
        }
        if new_album {
            self.dialog = Some(Dialog::NewAlbum { clip: None, text: String::new() });
        }
        if let Some(a) = remove {
            self.dialog = Some(Dialog::RemoveAlbum(a));
        }
    }

    fn topbar(&mut self, ui: &mut Ui) {
        let mut s = self.settings.clone();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((since, name)) = &self.status.long {
                let t = clock(since.elapsed().as_secs_f64());
                if danger(ui, icon::STOP, &format!("Arrêter  {t}")).on_hover_text(format!("Tu filmes : {name}")).clicked() {
                    self.engine.send(Cmd::StopLong);
                }
            } else {
                let tip = format!("Filme jusqu'à ce que tu arrêtes. Raccourci : {}", key_name(s.key_long));
                if action(ui, icon::RECORD, "Enregistrer").on_hover_text(tip).clicked() {
                    self.dialog = Some(Dialog::Record(Recorder::new(ui.ctx(), &self.settings.screen)));
                }
            }
            let text = format!("Sauver le clip  {}", key_name(s.key_clip));
            if ui.add_enabled_ui(s.buffering, |ui| primary(ui, icon::CUT, &text)).inner.clicked() {
                self.engine.send(Cmd::Clip);
            }
            let label = CLIP_SECS.iter().find(|c| c.0 == s.clip_secs).map_or("Durée", |c| c.1);
            ComboBox::from_id_salt("durée").width(116.0).selected_text(label).show_ui(ui, |ui| {
                for (v, name) in CLIP_SECS {
                    ui.selectable_value(&mut s.clip_secs, v, name);
                }
            });
            ui.add_space(8.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| self.tape(ui, &mut s));
        });
        self.apply(s);
    }

    /// La bande : un trait par instant gardé en mémoire, le présent est à droite.
    fn tape(&self, ui: &mut Ui, s: &mut Settings) {
        let secs = self.status.buffered as f32 / SEC as f32;
        let text = match (s.buffering, self.status.writing > 0) {
            (false, _) => "Mémoire coupée, rien n'est filmé".to_string(),
            (_, true) => "Écriture du clip".into(),
            (_, false) if secs.round() >= s.clip_secs as f32 => "Prêt : tout est en mémoire".into(),
            _ => format!("{} s en mémoire", secs as u32),
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            ui.add_space((ui.available_height() - 58.0).max(0.0) / 2.0);
            let hint = "Garde les dernières secondes de l'écran en mémoire vive. Rien n'est écrit sur le disque sans toi.";
            toggle(ui, &mut s.buffering, &text).on_hover_text(hint);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let n = (r.width() / 7.0).floor().max(1.0);
            let full = (secs / s.clip_secs as f32).clamp(0.0, 1.0);
            // Les grands traits glissent d'un cran par seconde : on voit que ça tourne.
            let shift = if s.buffering { ui.input(|i| i.time) as usize } else { 0 };
            for i in 0..n as usize {
                let t = (i as f32 + 0.5) / n; // 0 : le plus ancien, 1 : maintenant
                let on = s.buffering && t > 1.0 - full;
                let tall = (i + shift) % 5 == 0;
                let color = if on { th().accent.gamma_multiply(0.35 + 0.65 * t) } else { th().line };
                let at = pos2(r.left() + (i as f32 + 0.5) * r.width() / n, r.center().y);
                ui.painter().rect_filled(Rect::from_center_size(at, vec2(3.0, if tall { 20.0 } else { 11.0 })), 1, color);
            }
        });
    }

    fn dialogs(&mut self, ctx: &Context) {
        let Some(mut d) = self.dialog.take() else { return };
        let mut done = false;
        let r = Modal::new(Id::unique("dialogue")).frame(Frame::popup(&ctx.style_of(Theme::Dark)).inner_margin(20)).show(ctx, |ui| {
            ui.set_width(if matches!(d, Dialog::Record(_)) { 660.0 } else { 480.0 });
            match &mut d {
                Dialog::Record(r) => self.record_dialog(ui, r, &mut done),
                Dialog::Share { pieces, name, montage } => self.share_dialog(ui, pieces, name, *montage, &mut done),
                Dialog::Pick => self.pick_dialog(ui, &mut done),
                Dialog::Rename { id, text } => {
                    ui.heading("Renommer le clip");
                    let enter = field(ui, "Titre", text);
                    buttons(ui, &mut done, |ui| {
                        let ok = primary(ui, icon::CHECK, "Renommer").clicked() || enter;
                        if ok {
                            self.change(|l| l.edit(id, |c| c.title = text.trim().into()));
                        }
                        ok
                    });
                }
                Dialog::NewAlbum { clip, text } => {
                    ui.heading("Créer un album");
                    let enter = field(ui, "Nom de l'album", text);
                    let name = text.trim().to_string();
                    let taken = self.albums.iter().any(|a| a.eq_ignore_ascii_case(&name));
                    if taken {
                        ui.colored_label(th().red, "Un album porte déjà ce nom. Choisis-en un autre.");
                    }
                    buttons(ui, &mut done, |ui| {
                        let ok = primary(ui, icon::ADD, "Créer l'album").clicked() || enter;
                        ok && !name.is_empty() && !taken && {
                            self.change(|l| {
                                l.add_album(&name);
                                if let Some(id) = clip {
                                    l.edit(id, |c| c.album = name.clone());
                                }
                            });
                            true
                        }
                    });
                }
                Dialog::DeleteForever(ids) => {
                    let n = ids.len();
                    ui.heading(if n > 1 { format!("Supprimer {n} clips pour toujours ?") } else { "Supprimer ce clip pour toujours ?".into() });
                    let bytes = self.clips.iter().filter(|c| ids.contains(&c.0)).map(|c| c.1.size).sum();
                    ui.label(format!("{} seront libérés. Tu ne pourras pas revenir en arrière.", size(bytes)));
                    buttons(ui, &mut done, |ui| {
                        let ok = danger(ui, icon::TRASH, "Supprimer pour toujours").clicked();
                        if ok {
                            let r = self.change(|l| ids.iter().filter_map(|id| l.delete_forever(id).err()).next());
                            if let Some(e) = r {
                                self.engine.shared.say(format!("Suppression incomplète : {e}"), true);
                            }
                        }
                        ok
                    });
                }
                Dialog::RemoveAlbum(name) => {
                    ui.heading(format!("Supprimer l'album « {name} » ?"));
                    ui.label("Les clips qu'il contient restent dans la bibliothèque.");
                    buttons(ui, &mut done, |ui| {
                        let ok = primary(ui, icon::TRASH, "Supprimer l'album").clicked();
                        if ok {
                            self.change(|l| l.remove_album(name));
                            if self.filter.view == View::Album(name.clone()) {
                                self.filter.view = View::All;
                            }
                        }
                        ok
                    });
                }
            }
        });
        if !done && !r.should_close() {
            self.dialog = Some(d);
        }
    }

    // Message court en haut à droite, sous la bande.
    fn toast(&self, ctx: &Context) {
        let (text, error) = if let Some(e) = &self.status.error {
            (format!("Capture en pause : {e}"), true)
        } else if let Some((t, m, e)) = &self.status.message
            && t.elapsed() < Duration::from_secs(if *e { 8 } else { 4 })
        {
            (m.clone(), *e)
        } else {
            return;
        };
        Area::new(Id::unique("message")).order(Order::Tooltip).anchor(Align2::RIGHT_TOP, vec2(-20.0, if self.full { 20.0 } else { 92.0 })).show(ctx, |ui| {
            Frame::popup(ui.style()).fill(th().card).inner_margin(12).show(ui, |ui| {
                ui.style_mut().wrap_mode = Some(TextWrapMode::Extend);
                ui.horizontal(|ui| {
                    let (ic, color) = if error { (icon::CLOSE, th().red) } else { (icon::CHECK, th().accent) };
                    ui.label(RichText::new(ic).font(icons(14.0)).color(color));
                    ui.label(text);
                });
            });
        });
    }

    // Attend la touche choisie pour un raccourci.
    fn bind_key(&mut self, ctx: &Context) {
        let Some(i) = self.binding else { return };
        if ctx.input(|i| i.key_pressed(Key::Escape)) || !ctx.input(|i| i.focused) {
            self.binding = None;
        } else if let Some(vk) = usable_keys().find(|k| crate::engine::key_down(*k)) {
            let mut s = self.settings.clone();
            let (mine, other) = if i == 0 { (&mut s.key_clip, s.key_long) } else { (&mut s.key_long, s.key_clip) };
            if vk == other {
                self.engine.shared.say("Cette touche sert déjà à l'autre raccourci", true);
            } else {
                *mine = vk;
                self.apply(s);
            }
            self.binding = None;
        }
        // Le raccourci ne doit pas partir avec l'appui qui vient de le choisir.
        self.engine.keys_paused.store(self.binding.is_some(), Ordering::Relaxed);
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    fn take_shot(&mut self, ctx: &Context) {
        let Some(shot) = &self.shot else { return };
        self.frames += 1;
        ctx.request_repaint_after(Duration::from_millis(16));
        if self.frames == 120 + STEP * shot.steps.len() as u32 {
            let file = shot.file.clone();
            let c = ctx.clone();
            let cb = ScreenshotCallback::new(move |img: std::sync::Arc<ColorImage>| {
                let rgba = image::RgbaImage::from_raw(img.width() as u32, img.height() as u32, img.as_raw().to_vec());
                if let Some(Err(e)) = rgba.map(|i| i.save(&file)) {
                    eprintln!("Capture non enregistrée : {e}");
                }
                c.send_viewport_cmd(ViewportCommand::Close);
            });
            ctx.send_viewport_cmd(ViewportCommand::Screenshot(cb));
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _: &Context, raw: &mut RawInput) {
        let Some(shot) = &self.shot else { return };
        let Some(k) = self.frames.checked_sub(100) else { return };
        let Some(step) = shot.steps.get((k / STEP) as usize) else { return };
        let point = step.split_once(',').and_then(|(x, y)| Some(pos2(x.parse().ok()?, y.parse().ok()?)));
        match (point, k % STEP) {
            (Some(p), 0) => raw.events.push(Event::PointerMoved(p)),
            (Some(pos), n @ (4 | 8)) => {
                let (button, modifiers) = (PointerButton::Primary, Modifiers::NONE);
                raw.events.push(Event::PointerButton { pos, button, pressed: n == 4, modifiers });
            }
            (None, 0) => raw.events.push(Event::Text(step.clone())),
            _ => {}
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.shot.is_none() && ctx.input(|i| i.viewport().close_requested()) && !crate::tray::QUITTING.load(Ordering::Relaxed) && crate::tray::hide() {
            // La croix cache la fenêtre : l'enregistrement continue.
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.watch = None;
            self.edit.close();
            if !std::mem::replace(&mut self.told, true) {
                notif::show(Kind::Record, "Je filme toujours", "L'icône Medal Rust est près de l'heure");
            }
        }
        if let Some(on) = lock(&self.engine.shared.status).paused.take() {
            self.settings.buffering = on; // changé depuis l'icône
            self.save_settings();
        }
        self.status = lock(&self.engine.shared.status).clone();
        if self.revision != Some(self.status.revision) {
            self.revision = Some(self.status.revision);
            self.reload();
        } else if self.scanned.elapsed() > Duration::from_secs(5) {
            self.scanned = Instant::now();
            self.change(|l| l.rescan()); // clips ajoutés ou retirés dans l'Explorateur
        }
        let known = self.thumbs.poll(&ctx);
        if !known.is_empty() {
            self.change(|l| known.iter().for_each(|(id, secs)| l.edit(id, |c| c.secs = *secs)));
        }
        self.bind_key(&ctx);
        if std::mem::take(&mut self.repaint) {
            paint(&ctx, self.settings.theme, self.settings.accent);
        }

        if self.watch.is_none() {
            self.leave_full(&ctx);
        }
        if self.full {
            CentralPanel::default().frame(Frame::new().fill(Color32::BLACK)).show(ui, |ui| self.watch_page(ui));
            self.dialogs(&ctx);
            self.toast(&ctx);
            return self.take_shot(&ctx);
        }
        let frame = |fill| Frame::new().fill(fill).inner_margin(Margin::symmetric(16, 8));
        Panel::left("côté").exact_size(236.0).show_separator_line(false).resizable(false).frame(frame(th().panel)).show(ui, |ui| self.sidebar(ui));
        Panel::top("haut").exact_size(80.0).show_separator_line(false).resizable(false).frame(frame(th().bg)).show(ui, |ui| self.topbar(ui));
        CentralPanel::default().frame(frame(th().bg)).show(ui, |ui| match self.page {
            Page::Settings => self.settings_page(ui),
            Page::Edit => self.edit_page(ui),
            Page::Library if self.watch.is_some() => self.watch_page(ui),
            Page::Library => self.grid_page(ui),
        });
        if self.page != Page::Edit {
            self.edit.close(); // libère la vidéo quand on quitte la page
        }
        self.dialogs(&ctx);
        self.progress(&ctx);
        self.toast(&ctx);
        self.take_shot(&ctx);
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    fn on_exit(&mut self) {
        self.watch = None;
        self.edit.close();
        if let Some(j) = &self.job {
            j.cancel.store(true, Ordering::Relaxed);
        }
        self.engine.stop();
    }
}

/// Ligne cliquable : icône, nom, nombre à droite.
fn nav_row(ui: &mut Ui, ic: &str, name: &str, right: &str, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, format!("{name} {right}")));
    let p = ui.painter();
    if on || resp.hovered() {
        p.rect_filled(r, 8, if on { th().card } else { th().card.gamma_multiply(0.5) });
    }
    if resp.has_focus() {
        p.rect_stroke(r, 8, Stroke::new(2.0, th().accent), StrokeKind::Inside);
    }
    let y = r.center().y;
    p.text(pos2(r.left() + 10.0, y), Align2::LEFT_CENTER, ic, icons(14.0), if on { th().accent } else { th().dim });
    let n = p.text(pos2(r.right() - 10.0, y), Align2::RIGHT_CENTER, right, FontId::proportional(13.0), th().dim);
    let width = n.left() - r.left() - 44.0;
    let mut job = text::LayoutJob::simple_singleline(name.into(), FontId::proportional(14.0), th().text);
    job.wrap = text::TextWrapping::truncate_at_width(width);
    let g = p.layout_job(job);
    p.galley(pos2(r.left() + 34.0, y - g.size().y / 2.0), g, th().text);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Champ avec son étiquette. Vrai si on valide avec Entrée.
fn field(ui: &mut Ui, label: &str, text: &mut String) -> bool {
    let l = ui.label(label);
    let r = ui.add(TextEdit::singleline(text).desired_width(f32::INFINITY).char_limit(80).margin(vec2(10.0, 8.0)));
    let r = r.labelled_by(l.id);
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
    if !r.has_focus() && !enter && ui.memory(|m| m.focused().is_none()) {
        r.request_focus();
    }
    enter
}

fn buttons(ui: &mut Ui, done: &mut bool, ok: impl FnOnce(&mut Ui) -> bool) {
    ui.add_space(8.0);
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        *done = ok(ui) | action(ui, "", "Annuler").clicked();
    });
}

pub fn icon() -> IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../../assets/icone.png")).unwrap_or_default()
}

pub fn run(engine: Engine, lib: SharedLibrary, settings: Settings, file: PathBuf, shot: Option<Shot>, hidden: bool) -> eframe::Result {
    let mut viewport =
        ViewportBuilder::default().with_inner_size([1240.0, 780.0]).with_min_inner_size([1040.0, 620.0]).with_title(crate::install::NAME).with_icon(icon());
    if shot.is_some() {
        // Pour le contrôle automatique : la fenêtre ne prend pas le focus et reste sous les autres.
        viewport = viewport.with_active(false).with_window_level(WindowLevel::AlwaysOnBottom);
    }
    let options = eframe::NativeOptions { viewport, ..Default::default() };
    eframe::run_native(
        crate::install::NAME,
        options,
        Box::new(move |cc| {
            if hidden {
                cc.egui_ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            Ok(Box::new(App::new(&cc.egui_ctx, engine, lib, settings, file, shot)))
        }),
    )
}
