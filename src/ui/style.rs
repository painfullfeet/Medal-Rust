// Couleurs, polices, icônes et petits morceaux d'interface partagés.

use std::sync::{Arc, RwLock};

use eframe::egui::{self, *};

use crate::settings::{Accent, Theme};

/// Couleurs du thème choisi. Les fonds viennent de Shazim.
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub accent: Color32,
    pub red: Color32,
    pub ink: Color32, // texte posé sur l'accent
}

const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

static CURRENT: RwLock<Palette> = RwLock::new(palette(Theme::Dark, Accent::White));

pub fn th() -> Palette {
    *CURRENT.read().unwrap_or_else(|e| e.into_inner())
}

const fn palette(t: Theme, a: Accent) -> Palette {
    let [bg, panel, card, hover, line, text, dim, red] = match t {
        Theme::Dark => [0x131316, 0x19191D, 0x232329, 0x2E2E36, 0x393943, 0xF2F2F5, 0xA2A2AE, 0xF07178],
        Theme::Midnight => [0x000000, 0x0C0C10, 0x1A1A21, 0x25252E, 0x2A2A33, 0xF4F4F8, 0x9C9CAB, 0xF07178],
        Theme::Night => [0x17142B, 0x201C3A, 0x2C2750, 0x383264, 0x3A3463, 0xF3F0FF, 0xA39EC6, 0xF07178],
        Theme::Light => [0xF5F5F7, 0xFFFFFF, 0xE8E8ED, 0xDCDCE3, 0xD0D0D9, 0x1B1B20, 0x5C5C68, 0xC93A3A],
    };
    let light = matches!(t, Theme::Light);
    // (accent, texte dessus) : des teintes calmes, lisibles sur chaque fond.
    let (accent, ink) = match (a, light) {
        (Accent::White, false) => (0xECECF1, 0x17171B),
        (Accent::White, true) => (0x26262C, 0xFFFFFF),
        (Accent::Blue, false) => (0x7FAEE8, 0x10151C),
        (Accent::Blue, true) => (0x2F67B0, 0xFFFFFF),
        (Accent::Violet, false) => (0xAB9BE8, 0x15121F),
        (Accent::Violet, true) => (0x6650B4, 0xFFFFFF),
        (Accent::Green, false) => (0x86C79B, 0x101A13),
        (Accent::Green, true) => (0x2E7A48, 0xFFFFFF),
        (Accent::Rust, false) => (0xDC8F68, 0x1E120C),
        (Accent::Rust, true) => (0xA8512A, 0xFFFFFF),
    };
    Palette {
        bg: hex(bg), panel: hex(panel), card: hex(card), hover: hex(hover), line: hex(line),
        text: hex(text), dim: hex(dim), accent: hex(accent), red: hex(red), ink: hex(ink),
    }
}

// Police d'icônes livrée avec Windows 10 et 11.
pub mod icon {
    pub const ALL: &str = "\u{E8F1}";
    pub const STAR: &str = "\u{E734}";
    pub const STAR_ON: &str = "\u{E735}";
    pub const GAME: &str = "\u{E7FC}";
    pub const FOLDER: &str = "\u{E8D5}";
    pub const TRASH: &str = "\u{E74D}";
    pub const SETTINGS: &str = "\u{E713}";
    pub const PLAY: &str = "\u{E768}";
    pub const PAUSE: &str = "\u{E769}";
    pub const CUT: &str = "\u{E8C6}";
    pub const SEARCH: &str = "\u{E721}";
    pub const ADD: &str = "\u{E710}";
    pub const RECORD: &str = "\u{E7C8}";
    pub const STOP: &str = "\u{E71A}";
    pub const BACK: &str = "\u{E72B}";
    pub const VOLUME: &str = "\u{E767}";
    pub const MORE: &str = "\u{E712}";
    pub const RENAME: &str = "\u{E8AC}";
    pub const RESTORE: &str = "\u{E7A7}";
    pub const CLOSE: &str = "\u{E711}";
    pub const CHECK: &str = "\u{E73E}";
    pub const MUTE: &str = "\u{E74F}";
    pub const LOOP: &str = "\u{E8EE}";
    pub const FULL: &str = "\u{E740}";
    pub const UNFULL: &str = "\u{E73F}";
    pub const PREVIOUS: &str = "\u{E892}";
    pub const NEXT: &str = "\u{E893}";
    pub const MIXER: &str = "\u{E9E9}";
    pub const UNDO: &str = "\u{E7A7}";
    pub const SHARE: &str = "\u{E72D}";
    pub const VIDEO: &str = "\u{E714}";
    pub const LEFT: &str = "\u{E76B}";
    pub const RIGHT: &str = "\u{E76C}";
}

pub static BOLD: &[u8] = include_bytes!("../../assets/Outfit-Bold.ttf");

/// Le logo : une bande dont les derniers instants sont attrapés. Même dessin que l'icône.
pub fn logo(p: &Painter, r: Rect) {
    p.rect_filled(r, (r.width() * 0.26) as u8, hex(0x222228));
    for (i, h) in [0.28, 0.5, 0.36, 0.64].into_iter().enumerate() {
        let at = pos2(r.left() + r.width() * (0.23 + 0.18 * i as f32), r.center().y);
        p.rect_filled(Rect::from_center_size(at, vec2(r.width() * 0.1, r.height() * h)), 1, if i == 3 { hex(0xC96A3B) } else { hex(0xF0F0F4) });
    }
}

pub fn setup(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let segoe = std::fs::read(r"C:\Windows\Fonts\segmdl2.ttf").ok();
    let outfit = |b: &'static [u8]| Some(FontData::from_static(b));
    for (name, data, family) in [
        ("bold", outfit(BOLD), FontFamily::Name("bold".into())),
        ("icons", segoe.map(FontData::from_owned), FontFamily::Name("icons".into())),
        ("outfit", outfit(include_bytes!("../../assets/Outfit-Regular.ttf")), FontFamily::Proportional),
    ] {
        let default = fonts.families[&FontFamily::Proportional].clone();
        let list = fonts.families.entry(family).or_insert(default);
        // Police absente : egui garde simplement la sienne.
        if let Some(d) = data {
            fonts.font_data.insert(name.into(), Arc::new(d));
            list.insert(0, name.into());
        }
    }
    ctx.set_fonts(fonts);
}

pub fn paint(ctx: &Context, theme: Theme, accent: Accent) {
    *CURRENT.write().unwrap_or_else(|e| e.into_inner()) = palette(theme, accent);
    let light = theme == Theme::Light;
    ctx.send_viewport_cmd(ViewportCommand::SetTheme(if light { SystemTheme::Light } else { SystemTheme::Dark })); // barre de titre
    ctx.set_theme(if light { egui::Theme::Light } else { egui::Theme::Dark });
    ctx.all_styles_mut(|s| {
        use FontFamily::Proportional;
        s.text_styles = [
            (TextStyle::Small, FontId::new(12.0, Proportional)),
            (TextStyle::Body, FontId::new(14.0, Proportional)),
            (TextStyle::Button, FontId::new(14.0, Proportional)),
            (TextStyle::Heading, FontId::new(24.0, FontFamily::Name("bold".into()))),
            (TextStyle::Monospace, FontId::new(13.0, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(12.0, 7.0);
        s.spacing.interact_size = vec2(32.0, 32.0);
        s.spacing.combo_width = 150.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        v.panel_fill = th().bg;
        v.window_fill = th().panel;
        v.window_stroke = Stroke::new(1.0, th().line);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = if light { hex(0xFFFFFF) } else { hex(0x0D0D10) };
        v.selection.bg_fill = th().line;
        v.selection.stroke = Stroke::new(1.0, th().text);
        v.hyperlink_color = th().accent;
        v.weak_text_color = Some(th().dim);
        for (w, fill) in [
            (&mut v.widgets.noninteractive, th().panel),
            (&mut v.widgets.inactive, th().card),
            (&mut v.widgets.hovered, th().hover),
            (&mut v.widgets.active, th().line),
            (&mut v.widgets.open, th().hover),
        ] {
            w.bg_fill = fill;
            w.weak_bg_fill = fill;
            w.bg_stroke = Stroke::NONE;
            w.fg_stroke = Stroke::new(1.0, th().text);
            w.corner_radius = CornerRadius::same(8);
            w.expansion = 0.0;
        }
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, th().line);
    });
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn icons(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("icons".into()))
}

/// Bouton carré avec une icône ; le nom sert d'infobulle et aux lecteurs d'écran.
pub fn icon_button(ui: &mut Ui, icon: &str, name: &str) -> Response {
    icon_toggle(ui, icon, name, false)
}

/// Pareil, jaune quand l'option est active.
pub fn icon_toggle(ui: &mut Ui, icon: &str, name: &str, on: bool) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, name));
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 8, th().hover);
    }
    focus_ring(ui, &resp, r, 8);
    let color = if !ui.is_enabled() { th().line } else if on { th().accent } else { th().text };
    ui.painter().text(r.center(), Align2::CENTER_CENTER, icon, icons(16.0), color);
    resp.on_hover_text(name).on_hover_cursor(CursorIcon::PointingHand)
}

pub fn focus_ring(ui: &Ui, resp: &Response, r: Rect, round: u8) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r, round, Stroke::new(2.0, th().accent), StrokeKind::Inside);
    }
}

/// Bouton « icône + texte ».
pub fn action(ui: &mut Ui, icon: &str, text: &str) -> Response {
    ui.add(labeled(icon, text, th().text))
}

/// Le bouton principal d'un écran.
pub fn primary(ui: &mut Ui, icon: &str, text: &str) -> Response {
    ui.add(labeled(icon, text, th().ink).fill(th().accent))
}

/// Bouton plein d'une autre couleur : enregistrement en cours, suppression.
pub fn danger(ui: &mut Ui, icon: &str, text: &str) -> Response {
    ui.add(labeled(icon, text, th().ink).fill(th().red))
}

fn labeled<'a>(icon: &str, text: &str, color: Color32) -> Button<'a> {
    let mut job = text::LayoutJob::default();
    let format = |font_id| TextFormat { font_id, color, valign: Align::Center, ..Default::default() };
    if !icon.is_empty() {
        let color = if icon == icon::RECORD && color == th().text { th().red } else { color };
        job.append(icon, 0.0, TextFormat { color, ..format(icons(14.0)) });
    }
    job.append(text, if icon.is_empty() { 0.0 } else { 8.0 }, format(bold(14.0)));
    Button::new(job).min_size(vec2(0.0, 36.0))
}

/// Interrupteur avec son texte.
pub fn toggle(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), FontId::proportional(14.0), th().text);
    let (r, mut resp) = ui.allocate_exact_size(vec2(48.0 + g.size().x, 30.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), *on, text));
    let t = ui.ctx().animate_bool_with_time(resp.id, *on, 0.12);
    let track = Rect::from_min_size(pos2(r.left(), r.center().y - 10.0), vec2(38.0, 20.0));
    let alpha = if ui.is_enabled() { 1.0 } else { 0.4 };
    ui.painter().rect_filled(track, 10, th().line.lerp_to_gamma(th().accent, t).gamma_multiply(alpha));
    ui.painter().circle_filled(pos2(track.left() + 10.0 + 18.0 * t, track.center().y), 7.0, th().text.lerp_to_gamma(th().ink, t));
    ui.painter().galley(pos2(r.left() + 48.0, r.center().y - g.size().y / 2.0), g, th().text.gamma_multiply(alpha));
    focus_ring(ui, &resp, r.expand2(vec2(4.0, 0.0)), 8);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Curseur horizontal. `changed` pendant le geste, `done` quand la valeur peut être enregistrée.
pub fn fader(ui: &mut Ui, v: &mut f64, max: f64, width: f32, name: &str) -> Response {
    let (r, mut resp) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click_and_drag());
    let bar = Rect::from_center_size(r.center(), vec2(width - 14.0, 6.0));
    let before = *v;
    if let Some(p) = resp.interact_pointer_pos() {
        *v = ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0) as f64 * max;
    }
    if resp.has_focus() {
        let keys = EventFilter { horizontal_arrows: true, ..Default::default() };
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, keys));
        let step = ui.input(|i| i.num_presses(Key::ArrowRight) as f64 - i.num_presses(Key::ArrowLeft) as f64);
        *v = (*v + step * max / 20.0).clamp(0.0, max);
    }
    if *v != before {
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::slider(ui.is_enabled(), *v, name));
    let x = bar.left() + bar.width() * (*v / max) as f32;
    let hot = resp.hovered() || resp.dragged() || resp.has_focus();
    let color = if ui.is_enabled() { th().accent } else { th().dim };
    ui.painter().rect_filled(bar, 3, th().line);
    ui.painter().rect_filled(Rect::from_min_max(bar.min, pos2(x, bar.bottom())), 3, color);
    ui.painter().circle_filled(pos2(x, bar.center().y), if hot { 8.0 } else { 6.0 }, th().text);
    focus_ring(ui, &resp, r, 8);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Le geste est fini : c'est le moment d'écrire la valeur sur le disque.
pub fn settled(r: &Response) -> bool {
    r.drag_stopped() || r.clicked() || (r.changed() && !r.dragged())
}

/// Choix entre quelques options côte à côte.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, list: &[(T, &str)]) -> bool {
    let galleys: Vec<_> = list.iter().map(|(_, n)| ui.painter().layout_no_wrap(n.to_string(), bold(13.0), Color32::PLACEHOLDER)).collect();
    let width = galleys.iter().map(|g| g.size().x + 24.0).sum::<f32>() + 6.0;
    let (all, _) = ui.allocate_exact_size(vec2(width, 34.0), Sense::hover());
    ui.painter().rect_filled(all, 9, th().card);
    let (mut x, mut changed) = (all.left() + 3.0, false);
    for ((v, name), g) in list.iter().zip(galleys) {
        let r = Rect::from_min_size(pos2(x, all.top() + 3.0), vec2(g.size().x + 24.0, 28.0));
        x = r.right();
        let resp = ui.interact(r, ui.scope_id().with(("choix", name)), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, *value == *v, *name));
        if resp.clicked() && *value != *v {
            *value = *v;
            changed = true;
        }
        let on = *value == *v;
        if on || resp.hovered() {
            ui.painter().rect_filled(r, 7, if on { th().accent } else { th().hover });
        }
        focus_ring(ui, &resp, r, 7);
        ui.painter().galley(r.center() - g.size() / 2.0, g, if on { th().ink } else { th().text });
        resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    changed
}

pub fn title(text: &str) -> RichText {
    RichText::new(text).font(bold(17.0)).color(th().text)
}

pub fn dim(text: impl Into<String>) -> RichText {
    RichText::new(text).size(13.0).color(th().dim)
}

/// Barre de remplissage fine (stockage, volume du micro).
pub fn meter(ui: &mut Ui, ratio: f32, color: Color32) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 5.0), Sense::hover());
    ui.painter().rect_filled(r, 3, th().line);
    let mut full = r;
    full.set_width(r.width() * ratio.clamp(0.0, 1.0));
    ui.painter().rect_filled(full, 3, color);
}

pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

pub fn size(bytes: u64) -> String {
    let mb = bytes as f64 / (1 << 20) as f64;
    let s = if mb >= 1024.0 { format!("{:.1} Go", mb / 1024.0) } else { format!("{mb:.1} Mo") };
    s.replace('.', ",")
}

/// Nom d'une touche du clavier.
pub fn key_name(vk: u16) -> String {
    match vk {
        0x13 => "PAUSE".into(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x60..=0x69 => format!("Pavé {}", vk - 0x60),
        0x6A => "Pavé *".into(),
        0x6B => "Pavé +".into(),
        0x6D => "Pavé -".into(),
        0x6F => "Pavé /".into(),
        0x21 => "Page haut".into(),
        0x22 => "Page bas".into(),
        0x23 => "Fin".into(),
        0x24 => "Début".into(),
        0x2C => "Impr écran".into(),
        0x2D => "Inser".into(),
        0x2E => "Suppr".into(),
        0x91 => "Arrêt défil".into(),
        0x05 => "Souris 4".into(),
        0x06 => "Souris 5".into(),
        _ => format!("Touche {vk}"),
    }
}

/// Touches qu'on accepte comme raccourci (pas Échap, Entrée, clic gauche...).
pub fn usable_keys() -> impl Iterator<Item = u16> {
    [0x13, 0x05, 0x06, 0x6A, 0x6B, 0x6D, 0x6F, 0x2C, 0x2D, 0x2E, 0x91]
        .into_iter()
        .chain(0x21..=0x24)
        .chain(0x30..=0x39)
        .chain(0x41..=0x5A)
        .chain(0x60..=0x69)
        .chain(0x70..=0x87)
}
