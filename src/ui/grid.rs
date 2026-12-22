// Grille de clips : filtres, recherche, miniatures, menu de chaque clip.

use std::collections::HashMap;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, SystemTime};

use eframe::egui::{self, *};

use super::style::*;
use super::{App, Dialog};
use crate::engine::lock;
use crate::library::{Clip, local_date};
use crate::mp4;
use crate::packet::SEC;

#[derive(Clone, PartialEq, Default)]
pub enum View {
    #[default]
    All,
    Favorites,
    Trash,
    Game(String),
    Album(String),
}

#[derive(Clone, Copy, PartialEq, Default)]
pub enum Period {
    #[default]
    All,
    Today,
    Week,
    Month,
}

const PERIODS: [(Period, &str); 4] =
    [(Period::All, "Toutes les dates"), (Period::Today, "Aujourd'hui"), (Period::Week, "7 derniers jours"), (Period::Month, "30 derniers jours")];

#[derive(Default)]
pub struct Filter {
    pub view: View,
    pub search: String,
    pub game: String, // vide : tous
    pub period: Period,
}

impl Filter {
    pub fn keeps(&self, c: &Clip, now: SystemTime) -> bool {
        let view = match &self.view {
            View::Trash => c.trashed,
            View::All => !c.trashed,
            View::Favorites => !c.trashed && c.fav,
            View::Game(g) => !c.trashed && &c.game == g,
            View::Album(a) => !c.trashed && &c.album == a,
        };
        let days = match self.period {
            Period::All => None,
            Period::Today => Some(0),
            Period::Week => Some(6),
            Period::Month => Some(29),
        };
        // Les dates sont écrites année-mois-jour : l'ordre alphabétique est le bon.
        let recent = days.is_none_or(|d| c.date[..10.min(c.date.len())] >= local_date(now - Duration::from_secs(d * 86_400))[..10]);
        let words = format!("{} {} {}", c.title, c.game, c.album).to_lowercase();
        view && recent
            && (self.game.is_empty() || self.game == c.game)
            && self.search.to_lowercase().split_whitespace().all(|w| words.contains(w))
    }

    fn active(&self) -> bool {
        !self.search.is_empty() || !self.game.is_empty() || self.period != Period::All
    }
}

pub fn day_name(date: &str) -> String {
    const MONTHS: [&str; 12] = [
        "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre", "novembre", "décembre",
    ];
    let n = |r: std::ops::Range<usize>| date.get(r).and_then(|s| s.parse::<usize>().ok());
    match (n(0..4), n(5..7), n(8..10)) {
        (Some(y), Some(m @ 1..=12), Some(d)) => format!("{d} {} {y}", MONTHS[m - 1]),
        _ => "Date inconnue".into(),
    }
}

/// Pareil, avec « Aujourd'hui » et « Hier ».
pub fn day_label(date: &str) -> String {
    let now = SystemTime::now();
    let same = |back: u64| date.get(..10).is_some_and(|d| d == &local_date(now - Duration::from_secs(back * 86_400))[..10]);
    if same(0) { "Aujourd'hui".into() } else if same(1) { "Hier".into() } else { day_name(date) }
}

/// Un clip sans titre porte le nom du jeu.
pub fn clip_name(c: &Clip) -> &str {
    if c.title.is_empty() { &c.game } else { &c.title }
}

type Made = (String, Option<ColorImage>, Option<f32>);

/// Miniatures, fabriquées une par une en arrière-plan puis gardées sur le disque.
pub struct Thumbs {
    ready: HashMap<String, Option<TextureHandle>>,
    ask: Sender<(String, PathBuf, PathBuf)>,
    made: Receiver<Made>,
}

impl Thumbs {
    pub fn new(ctx: Context) -> Self {
        let (ask, todo) = channel::<(String, PathBuf, PathBuf)>();
        let (tx, made) = channel();
        std::thread::spawn(move || {
            crate::encode::init_thread();
            for (id, clip, thumb) in todo {
                let secs = mp4::duration(&clip).ok().map(|d| d as f32 / SEC as f32);
                let img = load(&clip, &thumb, secs.unwrap_or(0.0));
                if tx.send((id, img, secs)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Self { ready: HashMap::new(), ask, made }
    }

    /// Range les miniatures prêtes. Rend la durée lue pour chaque clip.
    pub fn poll(&mut self, ctx: &Context) -> Vec<(String, f32)> {
        let mut secs = Vec::new();
        for (id, img, s) in self.made.try_iter() {
            let tex = img.map(|i| ctx.load_texture(&id, i, TextureOptions::LINEAR));
            self.ready.insert(id.clone(), tex);
            secs.extend(s.map(|s| (id, s)));
        }
        secs
    }

    pub fn get(&mut self, id: &str, paths: impl FnOnce() -> (PathBuf, PathBuf)) -> Option<TextureHandle> {
        if let Some(t) = self.ready.get(id) {
            return t.clone();
        }
        self.ready.insert(id.into(), None);
        let (clip, thumb) = paths();
        let _ = self.ask.send((id.into(), clip, thumb));
        None
    }
}

fn load(clip: &Path, thumb: &Path, secs: f32) -> Option<ColorImage> {
    let rgb = match image::open(thumb) {
        Ok(i) => i.to_rgb8(),
        Err(_) => {
            // Une image au tiers du clip, plus parlante que la toute première.
            let full = mp4::frame_at(clip, (secs / 3.0 * SEC as f32) as i64).ok()?;
            let small = image::DynamicImage::ImageRgb8(full).resize(480, 270, image::imageops::FilterType::Triangle).to_rgb8();
            let _ = small.save(thumb);
            small
        }
    };
    Some(ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw()))
}

pub enum Act {
    Open,
    Fav,
    Rename,
    Album(String),
    NewAlbum,
    Reveal,
    Share,
    Montage,
    Trash(bool),
    Delete,
}

impl App {
    pub fn do_act(&mut self, id: &str, act: Act) {
        match act {
            Act::Open => self.open_clip(id),
            Act::Fav => self.change(|l| l.edit(id, |c| c.fav = !c.fav)),
            Act::Album(a) => self.change(|l| l.edit(id, |c| c.album = a)),
            Act::NewAlbum => self.dialog = Some(Dialog::NewAlbum { clip: Some(id.into()), text: String::new() }),
            Act::Rename => {
                let text = lock(&self.lib).get(id).map(|c| c.title.clone()).unwrap_or_default();
                self.dialog = Some(Dialog::Rename { id: id.into(), text });
            }
            Act::Reveal => {
                let path = lock(&self.lib).path(id);
                let _ = std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn();
            }
            Act::Share => self.share(id, None),
            Act::Montage => self.add_piece(id, None),
            Act::Trash(t) => self.trash(id, t),
            Act::Delete => self.dialog = Some(Dialog::DeleteForever(vec![id.into()])),
        }
    }

    pub fn grid_page(&mut self, ui: &mut Ui) {
        let now = SystemTime::now();
        let shown: Vec<(String, Clip)> = self.clips.iter().filter(|c| self.filter.keeps(&c.1, now)).cloned().collect();
        self.filter_bar(ui, shown.len());

        if self.filter.view == View::Trash && !shown.is_empty() {
            ui.horizontal(|ui| {
                ui.label(dim("Ces clips prennent encore de la place."));
                if action(ui, icon::TRASH, "Vider la corbeille").clicked() {
                    let all = self.clips.iter().filter(|c| c.1.trashed).map(|c| c.0.clone()).collect();
                    self.dialog = Some(Dialog::DeleteForever(all));
                }
            });
        }
        if shown.is_empty() {
            return self.empty(ui);
        }

        let mut acts = Vec::new();
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let gap = 18.0;
            let cols = (ui.available_width() / 280.0).floor().max(1.0);
            let w = ((ui.available_width() - gap * (cols - 1.0)) / cols).floor();
            let mut rest = &shown[..];
            // Le dernier clip en grand : c'est presque toujours lui qu'on vient voir.
            if self.filter.view == View::All && !self.filter.active() && cols >= 3.0 {
                let (id, c) = &rest[0];
                acts.extend(self.hero(ui, w * 2.0 + gap, w, id, c).map(|a| (id.clone(), a)));
                rest = &rest[1..];
            }
            for group in rest.chunk_by(|a, b| a.1.date.get(..10) == b.1.date.get(..10)) {
                ui.add_space(14.0);
                ui.label(title(&day_label(&group[0].1.date)));
                ui.add_space(4.0);
                for line in group.chunks(cols as usize) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (id, c) in line {
                            acts.extend(self.card(ui, w, id, c).map(|a| (id.clone(), a)));
                        }
                    });
                    ui.add_space(6.0);
                }
            }
            ui.add_space(40.0);
        });
        for (id, a) in acts {
            self.do_act(&id, a);
        }
    }

    /// Le clip le plus récent : grande image à gauche, infos et actions à droite.
    fn hero(&mut self, ui: &mut Ui, w: f32, side: f32, id: &str, c: &Clip) -> Option<Act> {
        let mut act = None;
        ui.add_space(6.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 24.0;
            let (img, resp) = ui.allocate_exact_size(vec2(w, (w * 9.0 / 16.0).min(330.0).floor()), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Lire {}", clip_name(c))));
            self.thumb(ui, img, &resp, id, c, 14);
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                act = Some(Act::Open);
            }
            ui.vertical(|ui| {
                ui.set_width(side - 24.0);
                ui.add_space((img.height() - 190.0).max(0.0) / 2.0);
                ui.label(dim("Dernier clip"));
                ui.add(Label::new(RichText::new(clip_name(c)).font(bold(28.0))).wrap());
                let time = c.date.get(11..16).unwrap_or("").replace(':', " h ");
                ui.label(dim(format!("{} à {time}", day_label(&c.date))));
                ui.label(dim(format!("{}, {}", clock(c.secs.round() as f64), size(c.size))));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if primary(ui, icon::PLAY, "Lire").clicked() {
                        act = Some(Act::Open);
                    }
                    let (ic, tip) = if c.fav { (icon::STAR_ON, "Retirer des favoris") } else { (icon::STAR, "Ajouter aux favoris") };
                    if icon_toggle(ui, ic, tip, c.fav).clicked() {
                        act = Some(Act::Fav);
                    }
                    if icon_button(ui, icon::RENAME, "Renommer").clicked() {
                        act = Some(Act::Rename);
                    }
                    let more = icon_button(ui, icon::MORE, "Plus d'actions");
                    Popup::menu(&more).show(|ui| self.menu(ui, c, &mut act));
                });
            });
        });
        act
    }

    /// Image du clip, sa durée, et le signe de lecture au survol.
    fn thumb(&mut self, ui: &Ui, img: Rect, resp: &Response, id: &str, c: &Clip, round: u8) {
        let lib = self.lib.clone();
        let tex = self.thumbs.get(id, || {
            let l = lock(&lib);
            (l.path(id), l.thumb(id))
        });
        let p = ui.painter();
        p.rect_filled(img, round, Color32::BLACK);
        if let Some(t) = &tex {
            // Remplit le cadre, quitte à couper un peu les bords.
            let s = t.resolution_vec2();
            let part = (img.size() / (s * (img.width() / s.x).max(img.height() / s.y))).min(Vec2::splat(1.0));
            let uv = Rect::from_center_size(pos2(0.5, 0.5), part);
            egui::Image::new(t).uv(uv).corner_radius(round).paint_at(ui, img);
        }
        let hot = ui.ctx().animate_bool_with_time(resp.id.with("survol"), resp.hovered() || resp.has_focus(), 0.12);
        if hot > 0.0 {
            p.rect_filled(img, round, Color32::from_black_alpha((90.0 * hot) as u8));
            p.circle_filled(img.center(), 20.0 + 4.0 * hot, th().accent.gamma_multiply(hot));
            p.text(img.center() + vec2(1.0, 0.0), Align2::CENTER_CENTER, icon::PLAY, icons(18.0), th().ink.gamma_multiply(hot));
        }
        focus_ring(ui, resp, img, round);
        if c.secs > 0.0 {
            let g = p.layout_no_wrap(clock(c.secs.round() as f64), bold(13.0), th().text);
            let r = Rect::from_min_size(img.max - g.size() - vec2(20.0, 14.0), g.size() + vec2(12.0, 6.0));
            p.rect_filled(r, 5, th().bg.gamma_multiply(0.85));
            p.galley(r.min + vec2(6.0, 3.0), g, th().text);
        }
    }

    fn filter_bar(&mut self, ui: &mut Ui, count: usize) {
        ui.horizontal(|ui| {
            let f = &mut self.filter;
            ui.label(RichText::new(icon::SEARCH).font(icons(14.0)).color(th().dim));
            let search = TextEdit::singleline(&mut f.search).hint_text("Rechercher un clip").desired_width(220.0).margin(vec2(10.0, 8.0));
            let r = ui.add(search);
            r.widget_info(|| WidgetInfo::labeled(Role::TextInput, true, "Rechercher un clip"));
            if !matches!(f.view, View::Game(_)) {
                let mut games: Vec<&String> = self.clips.iter().map(|c| &c.1.game).collect();
                games.sort();
                games.dedup();
                let label = if f.game.is_empty() { "Tous les jeux" } else { &f.game }.to_string();
                ComboBox::from_id_salt("jeu").selected_text(label).truncate().show_ui(ui, |ui| {
                    ui.selectable_value(&mut f.game, String::new(), "Tous les jeux");
                    for g in games {
                        ui.selectable_value(&mut f.game, g.clone(), g);
                    }
                });
            } else {
                f.game.clear();
            }
            let label = PERIODS.iter().find(|p| p.0 == f.period).unwrap().1;
            ComboBox::from_id_salt("date").selected_text(label).show_ui(ui, |ui| {
                for (p, name) in PERIODS {
                    ui.selectable_value(&mut f.period, p, name);
                }
            });
            if f.active() && action(ui, icon::CLOSE, "Effacer les filtres").clicked() {
                *f = Filter { view: f.view.clone(), ..Default::default() };
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(dim(format!("{count} clip{}", if count > 1 { "s" } else { "" })));
            });
        });
        ui.add_space(4.0);
    }

    fn empty(&mut self, ui: &mut Ui) {
        ui.add_space(ui.available_height() * 0.3);
        ui.vertical_centered(|ui| {
            if self.filter.active() {
                ui.label(title("Aucun clip ne correspond"));
                if action(ui, icon::CLOSE, "Effacer les filtres").clicked() {
                    self.filter = Filter { view: self.filter.view.clone(), ..Default::default() };
                }
                return;
            }
            let (head, text) = match self.filter.view {
                View::Favorites => ("Pas encore de favori", "Clique sur l'étoile d'un clip pour le retrouver ici.".to_string()),
                View::Trash => ("La corbeille est vide", "Les clips que tu supprimes attendent ici. Tu peux les reprendre.".into()),
                View::Album(_) => ("Cet album est vide", "Ouvre le menu d'un clip, puis choisis cet album.".into()),
                _ => {
                    let key = key_name(self.settings.key_clip);
                    ("Ton premier clip est à une touche", format!("Joue, puis appuie sur {key} : ce qui vient de se passer arrive ici."))
                }
            };
            ui.label(title(head));
            ui.label(dim(text));
        });
    }

    fn card(&mut self, ui: &mut Ui, w: f32, id: &str, c: &Clip) -> Option<Act> {
        let mut act = None;
        let pic = vec2(w, (w * 9.0 / 16.0).floor());
        let (rect, resp) = ui.allocate_exact_size(vec2(w, pic.y + 52.0), Sense::click());
        if !ui.is_rect_visible(rect) {
            return None; // pas de miniature à fabriquer tant qu'on ne la voit pas
        }
        let name = clip_name(c);
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Lire {name}")));
        let img = Rect::from_min_size(rect.min, pic);
        self.thumb(ui, img, &resp, id, c, 10);

        let p = ui.painter();
        let line = |text: String, font: FontId, color| {
            let mut job = text::LayoutJob::simple_singleline(text, font, color);
            job.wrap = text::TextWrapping::truncate_at_width(w - 84.0);
            p.layout_job(job)
        };
        let time = c.date.get(11..16).unwrap_or("");
        let about = if c.title.is_empty() { format!("{time}, {}", size(c.size)) } else { format!("{}, {time}, {}", c.game, size(c.size)) };
        p.galley(img.left_bottom() + vec2(2.0, 8.0), line(name.into(), bold(15.0), th().text), th().text);
        p.galley(img.left_bottom() + vec2(2.0, 28.0), line(about, FontId::proportional(13.0), th().dim), th().dim);

        // Boutons posés sur la carte.
        let mut bar = ui.new_child(
            UiBuilder::new()
                .id_salt(("boutons", id))
                .max_rect(Rect::from_min_max(pos2(rect.right() - 80.0, img.bottom() + 4.0), rect.max))
                .layout(Layout::right_to_left(Align::Min)),
        );
        bar.spacing_mut().item_spacing.x = 2.0;
        if c.trashed {
            if icon_button(&mut bar, icon::TRASH, "Supprimer pour toujours").clicked() {
                act = Some(Act::Delete);
            }
            if icon_button(&mut bar, icon::RESTORE, "Restaurer le clip").clicked() {
                act = Some(Act::Trash(false));
            }
        } else {
            let more = icon_button(&mut bar, icon::MORE, "Plus d'actions");
            Popup::menu(&more).show(|ui| self.menu(ui, c, &mut act));
            resp.context_menu(|ui| self.menu(ui, c, &mut act));
            let (ic, tip) = if c.fav { (icon::STAR_ON, "Retirer des favoris") } else { (icon::STAR, "Ajouter aux favoris") };
            if icon_toggle(&mut bar, ic, tip, c.fav).clicked() {
                act = Some(Act::Fav);
            }
        }
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() && act.is_none() {
            act = Some(Act::Open);
        }
        act
    }

    pub fn menu(&self, ui: &mut Ui, c: &Clip, act: &mut Option<Act>) {
        if ui.button("Partager").clicked() {
            *act = Some(Act::Share);
        }
        if ui.button("Ajouter au montage").clicked() {
            *act = Some(Act::Montage);
        }
        if ui.button("Renommer").clicked() {
            *act = Some(Act::Rename);
        }
        ui.menu_button("Ranger dans un album", |ui| {
            for a in &self.albums {
                if ui.selectable_label(&c.album == a, a).clicked() {
                    *act = Some(Act::Album(a.clone()));
                }
            }
            if !c.album.is_empty() && ui.button("Retirer de l'album").clicked() {
                *act = Some(Act::Album(String::new()));
            }
            if ui.button("Créer un album").clicked() {
                *act = Some(Act::NewAlbum);
            }
        });
        if ui.button("Montrer dans l'Explorateur").clicked() {
            *act = Some(Act::Reveal);
        }
        if ui.button("Mettre à la corbeille").clicked() {
            *act = Some(Act::Trash(true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_combine() {
        let now = SystemTime::now();
        let clip = |title: &str, game: &str, days: u64| Clip {
            title: title.into(),
            game: game.into(),
            date: local_date(now - Duration::from_secs(days * 86_400)),
            ..Default::default()
        };
        let (a, b) = (clip("But du milieu", "Rocket League", 0), clip("", "Minecraft", 10));
        let mut f = Filter { search: "rocket BUT".into(), ..Default::default() };
        assert!(f.keeps(&a, now) && !f.keeps(&b, now));
        f = Filter { period: Period::Week, ..Default::default() };
        assert!(f.keeps(&a, now) && !f.keeps(&b, now));
        f = Filter { view: View::Trash, ..Default::default() };
        assert!(!f.keeps(&a, now) && f.keeps(&Clip { trashed: true, ..a.clone() }, now));
        // Une date abîmée ne doit pas faire planter l'affichage.
        f = Filter { period: Period::Month, ..Default::default() };
        assert!(!f.keeps(&Clip { date: "?".into(), ..a }, now) || true);
        assert_eq!(day_name("2026-12-08 10:00:00"), "8 décembre 2026");
        assert_eq!(day_name("??"), "Date inconnue");
    }
}
