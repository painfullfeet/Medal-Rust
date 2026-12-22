// Fenêtre « Que veux-tu filmer ? » : un écran, un jeu ou une fenêtre, avec leur aperçu.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui::{self, *};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Dwm::*;

use super::style::*;
use super::{App, buttons};
use crate::engine::{Cmd, Source};
use crate::screen::Monitor;
use crate::window::Win;

#[derive(Clone, Copy, PartialEq)]
pub enum Tab {
    Screen,
    Game,
    Window,
}

pub struct Recorder {
    tab: Tab,
    screens: Vec<(Monitor, Option<TextureHandle>)>,
    windows: Vec<Win>,
    listed: Instant,
    chosen: Option<isize>, // écran ou fenêtre
    live: Live,
}

impl Recorder {
    /// Un jeu ouvert est proposé d'office, sinon l'écran.
    pub fn new(ctx: &Context, wanted: &str) -> Self {
        let screens = crate::screen::monitors();
        let shot = |m: &Monitor| {
            let img = crate::screen::snapshot(m.area, 480)?;
            Some(ctx.load_texture(&m.id, img, TextureOptions::LINEAR))
        };
        let screens: Vec<_> = screens.into_iter().map(|m| { let t = shot(&m); (m, t) }).collect();
        let windows = crate::window::windows();
        let game = windows.iter().find(|w| w.game && !w.small).map(|w| w.h);
        let tab = if game.is_some() { Tab::Game } else { Tab::Screen };
        let screen = screens.iter().find(|s| s.0.id == wanted).or(screens.first()).map(|s| s.0.h);
        Self { tab, screens, windows, listed: Instant::now(), chosen: game.or(screen), live: Live::default() }
    }

    pub fn show_tab(mut self, tab: Tab) -> Self {
        self.set_tab(tab);
        self
    }

    fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
        self.chosen = match tab {
            Tab::Screen => self.screens.first().map(|s| s.0.h),
            Tab::Game => self.windows.iter().find(|w| w.game && !w.small).map(|w| w.h),
            Tab::Window => None,
        };
    }

    fn source(&self, wanted: &str) -> Option<Source> {
        let h = self.chosen?;
        if self.tab != Tab::Screen {
            let w = self.windows.iter().find(|w| w.h == h && !w.small)?;
            return Some(Source::Window(h, w.app.clone()));
        }
        let m = &self.screens.iter().find(|s| s.0.h == h)?.0;
        // L'écran déjà filmé pour la mémoire n'a pas besoin d'une deuxième capture.
        Some(if m.id == wanted { Source::Screen } else { Source::Monitor(h, m.name.clone()) })
    }
}

impl App {
    pub fn record_dialog(&mut self, ui: &mut Ui, r: &mut Recorder, done: &mut bool) {
        if r.listed.elapsed() > Duration::from_secs(2) {
            // Un jeu lancé pendant que la fenêtre est ouverte apparaît tout seul.
            (r.windows, r.listed) = (crate::window::windows(), Instant::now());
        }
        ui.ctx().request_repaint_after(Duration::from_millis(200));
        ui.heading("Que veux-tu filmer ?");
        let mut tab = r.tab;
        if segments(ui, &mut tab, &[(Tab::Screen, "Écran"), (Tab::Game, "Jeu"), (Tab::Window, "Fenêtre")]) {
            r.set_tab(tab);
        }
        ui.label(dim(match r.tab {
            Tab::Screen => "Tout ce qui s'affiche sur l'écran est filmé.",
            _ => "Seule cette fenêtre est filmée, même cachée derrière une autre. Ne la réduis pas.",
        }));
        let mut start = false;
        ScrollArea::vertical().max_height(330.0).min_scrolled_height(330.0).auto_shrink([false, true]).show(ui, |ui| {
            let w = ((ui.available_width() - 24.0) / 3.0).floor();
            let list: Vec<&Win> = r.windows.iter().filter(|w| r.tab == Tab::Window || w.game).collect();
            if r.tab != Tab::Screen && list.is_empty() {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.label(title(if r.tab == Tab::Game { "Aucun jeu ouvert" } else { "Aucune fenêtre ouverte" }));
                    ui.label(dim("Lance ton jeu : il apparaît ici tout seul.\nS'il n'est pas reconnu, choisis-le dans l'onglet Fenêtre."));
                });
                ui.add_space(40.0);
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
                let mut pick = None;
                if r.tab == Tab::Screen {
                    for (m, tex) in &r.screens {
                        let (resp, pic) = card(ui, w, &m.name, &m.size, r.chosen == Some(m.h), true);
                        if let Some(t) = tex {
                            let s = t.resolution_vec2();
                            let fit = s * (pic.width() / s.x).min(pic.height() / s.y);
                            egui::Image::new(t).corner_radius(6).paint_at(ui, Rect::from_center_size(pic.center(), fit));
                        }
                        if resp.clicked() {
                            pick = Some(m.h);
                        }
                        start |= resp.double_clicked();
                    }
                } else {
                    for x in list {
                        let detail = if x.small { "Réduite : ouvre-la d'abord" } else { &x.title };
                        let (resp, pic) = card(ui, w, &x.app, detail, r.chosen == Some(x.h), !x.small);
                        if x.small || !r.live.show(x.h, pic, ui.clip_rect(), ui.ctx().pixels_per_point()) {
                            ui.painter().text(pic.center(), Align2::CENTER_CENTER, if x.game { icon::GAME } else { icon::VIDEO }, icons(26.0), th().line);
                        }
                        if resp.clicked() && !x.small {
                            pick = Some(x.h);
                        }
                        start |= resp.double_clicked() && !x.small;
                    }
                }
                r.chosen = pick.or(r.chosen);
            });
        });
        r.live.sweep();
        let source = r.source(&self.settings.screen);
        buttons(ui, done, |ui| {
            let go = ui.add_enabled_ui(source.is_some(), |ui| primary(ui, icon::RECORD, "Démarrer l'enregistrement")).inner.clicked();
            if let Some(s) = source.filter(|_| go || start) {
                self.engine.send(Cmd::StartLong(s));
                return true;
            }
            false
        });
    }
}

/// Carte cliquable : place de l'aperçu, nom et détail. Rend aussi la zone de l'aperçu.
fn card(ui: &mut Ui, w: f32, name: &str, detail: &str, on: bool, enabled: bool) -> (Response, Rect) {
    let tall = (w * 9.0 / 16.0).round();
    let (r, resp) = ui.allocate_exact_size(vec2(w, tall + 46.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, enabled, on, format!("{name}, {detail}")));
    let p = ui.painter();
    p.rect_filled(r, 10, if resp.hovered() && enabled { th().hover } else { th().card });
    let pic = Rect::from_min_size(r.min, vec2(w, tall)).shrink(6.0);
    p.rect_filled(pic, 6, th().bg);
    let line = |text: &str, font, color, y: f32| {
        let mut job = text::LayoutJob::simple_singleline(text.into(), font, color);
        job.wrap = text::TextWrapping::truncate_at_width(w - 20.0);
        let g = p.layout_job(job);
        p.galley(pos2(r.left() + 10.0, r.top() + tall + y), g, color);
    };
    line(name, bold(13.0), if enabled { th().text } else { th().dim }, 2.0);
    line(detail, FontId::proportional(12.0), th().dim, 21.0);
    if on {
        p.rect_stroke(r, 10, Stroke::new(2.0, th().accent), StrokeKind::Inside);
    }
    focus_ring(ui, &resp, r, 10);
    (resp.on_hover_text(format!("{name}\n{detail}")).on_hover_cursor(CursorIcon::PointingHand), pic)
}

/// Aperçus vivants dessinés par Windows par-dessus la fenêtre, comme dans Alt+Tab :
/// les jeux ne sont ni lus ni touchés.
#[derive(Default)]
struct Live {
    ours: Option<HWND>,
    shown: HashMap<isize, (isize, bool)>, // fenêtre : (aperçu, utilisé cette fois)
}

impl Live {
    fn show(&mut self, h: isize, pic: Rect, clip: Rect, scale: f32) -> bool {
        self.ours = self.ours.or_else(crate::tray::main_window);
        let Some(ours) = self.ours else { return false };
        unsafe {
            let id = match self.shown.get(&h) {
                Some(x) => x.0,
                None => match DwmRegisterThumbnail(ours, HWND(h as _)) {
                    Ok(id) => id,
                    Err(_) => return false,
                },
            };
            self.shown.insert(h, (id, true));
            let Ok(size) = DwmQueryThumbnailSourceSize(id) else { return false };
            if size.cx <= 0 || size.cy <= 0 {
                return false;
            }
            let s = vec2(size.cx as f32, size.cy as f32);
            let full = Rect::from_center_size(pic.center(), s * (pic.width() / s.x).min(pic.height() / s.y));
            let seen = full.intersect(clip);
            let (top, bottom) = ((seen.top() - full.top()) / full.height(), (seen.bottom() - full.top()) / full.height());
            let px = |v: f32| (v * scale).round() as i32;
            let look = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_VISIBLE | DWM_TNP_RECTDESTINATION | DWM_TNP_RECTSOURCE,
                rcDestination: RECT { left: px(seen.left()), top: px(seen.top()), right: px(seen.right()), bottom: px(seen.bottom()) },
                // Une carte à moitié défilée ne montre que sa partie visible.
                rcSource: RECT { left: 0, top: (top * s.y) as i32, right: size.cx, bottom: (bottom * s.y) as i32 },
                fVisible: (seen.height() > 1.0).into(),
                ..Default::default()
            };
            DwmUpdateThumbnailProperties(id, &look).is_ok()
        }
    }

    /// Retire les aperçus qui n'ont pas servi à cette image.
    fn sweep(&mut self) {
        self.shown.retain(|_, x| {
            let keep = std::mem::replace(&mut x.1, false);
            if !keep {
                let _ = unsafe { DwmUnregisterThumbnail(x.0) };
            }
            keep
        });
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.sweep();
        self.sweep();
    }
}
