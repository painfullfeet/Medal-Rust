// Page des réglages.

use eframe::egui::*;

use super::App;
use super::style::*;
use crate::packet::Codec;
use crate::sound::{self, Cue, STYLES};
use crate::settings::{ACCENTS, THEMES, CLIP_SECS, FPS, HEIGHTS, MBPS, Profile, Settings};

const PROFILES: [(Profile, &str, &str, &str); 4] = [
    (Profile::Low, "Basse", "Petits fichiers", "360p, 24 FPS"),
    (Profile::Standard, "Standard", "Bon équilibre", "720p, 60 FPS"),
    (Profile::High, "Haute", "Très net", "1080p, 60 FPS"),
    (Profile::Custom, "Personnalisé", "Tes réglages", ""),
];

impl App {
    pub fn settings_page(&mut self, ui: &mut Ui) {
        let mut s = self.settings.clone();
        let mut done = false;
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(980.0) - 12.0);
            ui.add_space(6.0);
            ui.heading("Réglages");
            block(ui, "Ma voix", "Ce que les autres entendront de toi dans tes clips.", |ui| done = self.voice(ui, &mut s));
            let recording = self.status.long.is_some();
            let about = if recording { "Arrête l'enregistrement en cours pour la changer." } else { "La changer vide la mémoire en cours." };
            block(ui, "Qualité de l'image", about, |ui| {
                ui.add_enabled_ui(!recording, |ui| self.quality(ui, &mut s));
            });
            block(ui, "Clips et raccourcis", "Les touches marchent aussi quand tu es en jeu.", |ui| {
                row(ui, "Durée d'un clip", |ui| {
                    let now = CLIP_SECS.iter().find(|c| c.0 == s.clip_secs).map_or("Autre", |c| c.1);
                    choose(ui, "durée d'un clip", now, 170.0, &mut s.clip_secs, CLIP_SECS.map(|(v, n)| (v, n.to_string())));
                });
                for (i, name, vk) in [(0, "Sauver un clip", s.key_clip), (1, "Lancer ou arrêter l'enregistrement", s.key_long)] {
                    row(ui, name, |ui| {
                        let waiting = self.binding == Some(i);
                        let text = if waiting { "Appuie sur une touche".into() } else { key_name(vk) };
                        if ui.add(Button::new(RichText::new(text).font(bold(14.0))).min_size(vec2(186.0, 34.0)).selected(waiting)).clicked() {
                            self.binding = if waiting { None } else { Some(i) };
                        }
                    });
                }
            });
            block(ui, "Quand tu appuies", "Pour savoir que c'est bien parti sans quitter ton jeu.", |ui| {
                toggle(ui, &mut s.notif, "Notif en haut à gauche de l'écran, invisible dans tes vidéos");
                toggle(ui, &mut s.beep, "Petit son");
                ui.add_enabled_ui(s.beep, |ui| {
                    ui.horizontal(|ui| {
                        if segments(ui, &mut s.sound, &STYLES) {
                            sound::play(s.sound, Cue::Clip);
                        }
                        if action(ui, icon::PLAY, "Écouter").clicked() {
                            sound::play(s.sound, Cue::Clip);
                        }
                    });
                });
            });
            block(ui, "Apparence", "Sombre et calme par défaut.", |ui| {
                segments(ui, &mut s.theme, &THEMES);
                segments(ui, &mut s.accent, &ACCENTS);
            });
            block(ui, "Démarrage", "La croix cache l'appli : elle filme toujours, et son icône reste près de l'heure.", |ui| {
                let mut on = crate::install::startup();
                if toggle(ui, &mut on, "Lancer avec Windows, sans ouvrir la fenêtre").clicked()
                    && let Err(e) = crate::install::set_startup(on)
                {
                    self.engine.shared.say(format!("Réglage refusé par Windows : {}", e.message()), true);
                }
            });
            block(ui, "Stockage", "Aucun clip n'est supprimé sans toi.", |ui| {
                row(ui, "Limite d'espace", |ui| {
                    ui.add(DragValue::new(&mut s.limit_gb).range(1..=2000).suffix(" Go"));
                });
                ui.label(dim("À la limite, l'enregistrement en cours s'arrête et reste gardé."));
                if action(ui, icon::FOLDER, "Ouvrir le dossier des clips").clicked() {
                    let dir = crate::engine::lock(&self.lib).dir.clone();
                    let _ = std::process::Command::new("explorer").arg(dir).spawn();
                }
            });
            ui.add_space(60.0);
        });
        // Pendant qu'on glisse le volume, la voix change déjà mais le fichier attend la fin du geste.
        if (Settings { voice_volume: self.settings.voice_volume, ..s.clone() }) == self.settings {
            *crate::engine::lock(&crate::voice::CONFIG) = s.voice();
            self.settings = s;
            if done {
                self.save_settings();
            }
        } else {
            self.apply(s);
        }
    }

    fn voice(&self, ui: &mut Ui, s: &mut Settings) -> bool {
        let mut done = false;
        toggle(ui, &mut s.sound_mic, "Enregistrer mon micro");
        ui.add_enabled_ui(s.sound_mic, |ui| {
            row(ui, "Micro", |ui| {
                let auto = "Celui de Windows";
                let now = self.mics.iter().find(|m| m.0 == s.mic).map_or(auto, |m| &m.1).to_string();
                let list = std::iter::once((String::new(), auto.to_string())).chain(self.mics.iter().cloned());
                choose(ui, "micro", &now, 300.0, &mut s.mic, list);
            });
            row(ui, "Volume de ma voix", |ui| {
                let mut v = s.voice_volume as f64;
                done = settled(&fader(ui, &mut v, 2.0, 230.0, "Volume de ma voix"));
                s.voice_volume = v as f32;
                ui.label(RichText::new(format!("{} %", (v * 100.0).round())).font(bold(14.0)));
            });
            if s.buffering && s.sound_mic {
                row(ui, "Parle pour tester", |ui| {
                    ui.allocate_ui(vec2(230.0, 20.0), |ui| {
                        ui.add_space(8.0);
                        meter(ui, crate::voice::level().sqrt(), th().accent);
                    });
                });
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
            }
            toggle(ui, &mut s.denoise, "Supprimer le bruit et l'écho du casque");
            toggle(ui, &mut s.voice_level, "Garder ma voix au même volume, même si je parle bas");
            toggle(ui, &mut s.duck, "Baisser le jeu quand je parle");
        });
        toggle(ui, &mut s.sound_pc, "Enregistrer le son du PC : jeu, musique, discussion");
        ui.add_enabled_ui(s.sound_pc, |ui| {
            let hint = "Tu pourras baisser ou couper tes potes après coup, dans le lecteur.";
            toggle(ui, &mut s.split_chat, "Mettre Discord sur sa propre piste").on_hover_text(hint);
        });
        done
    }

    fn quality(&self, ui: &mut Ui, s: &mut Settings) {
        if self.screens.len() > 1 {
            row(ui, "Écran filmé", |ui| {
                let now = self.screens.iter().find(|x| x.0 == s.screen).or(self.screens.first()).map_or("", |x| &x.1).to_string();
                choose(ui, "écran", &now, 300.0, &mut s.screen, self.screens.iter().cloned());
            });
        }
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 24.0) / 4.0;
            for (p, name, about, detail) in PROFILES {
                let on = s.profile == p;
                let (r, resp) = ui.allocate_exact_size(vec2(w, 78.0), Sense::click());
                resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, format!("{name}, {detail}")));
                let paint = ui.painter();
                paint.rect_filled(r, 10, if resp.hovered() { th().hover } else { th().card });
                let line = if on || resp.has_focus() { Stroke::new(2.0, th().accent) } else { Stroke::NONE };
                paint.rect_stroke(r, 10, line, StrokeKind::Inside);
                let at = r.min + vec2(14.0, 12.0);
                paint.text(at, Align2::LEFT_TOP, name, bold(15.0), th().text);
                paint.text(at + vec2(0.0, 22.0), Align2::LEFT_TOP, about, FontId::proportional(12.5), th().dim);
                paint.text(at + vec2(0.0, 40.0), Align2::LEFT_TOP, detail, FontId::proportional(12.5), th().dim);
                if on {
                    paint.text(r.right_top() + vec2(-12.0, 14.0), Align2::RIGHT_TOP, icon::CHECK, icons(14.0), th().accent);
                }
                if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    s.profile = p;
                }
            }
        });
        if s.profile == Profile::Custom {
            ui.horizontal(|ui| {
                let now = HEIGHTS.iter().find(|h| h.0 == s.height).map_or("Autre", |h| h.1);
                column(ui, "Résolution", |ui| {
                    choose(ui, "résolution", now, 170.0, &mut s.height, HEIGHTS.map(|(v, n)| (v, n.to_string())));
                });
                column(ui, "FPS", |ui| {
                    choose(ui, "fps", &s.fps.to_string(), 80.0, &mut s.fps, FPS.map(|v| (v, v.to_string())));
                });
                column(ui, "Débit", |ui| {
                    choose(ui, "débit", &format!("{}M", s.mbps), 80.0, &mut s.mbps, MBPS.map(|v| (v, format!("{v}M"))));
                });
            });
        }
        ui.horizontal(|ui| {
            let name = |g: bool| if g { "GPU" } else { "CPU" }.to_string();
            column(ui, "Encodeur vidéo", |ui| {
                choose(ui, "encodeur", &name(s.gpu_encoder), 110.0, &mut s.gpu_encoder, [true, false].map(|g| (g, name(g))));
            });
            column(ui, "GPU sélectionné", |ui| {
                let auto = self.gpus.first().cloned().unwrap_or("Aucun".into());
                let now = if s.gpu.is_empty() { auto } else { s.gpu.clone() };
                choose(ui, "gpu", &now, 240.0, &mut s.gpu, self.gpus.iter().map(|g| (g.clone(), g.clone())));
            });
            column(ui, "Codec", |ui| {
                let list = [(Codec::H264, "H264".to_string()), (Codec::H265, "H265".to_string())];
                choose(ui, "codec", &format!("{:?}", s.codec), 100.0, &mut s.codec, list);
            });
        });
        let q = s.quality();
        let mb = q.mbps * s.clip_secs / 8;
        ui.label(dim(format!("Un clip pèse environ {mb} Mo, une heure d'enregistrement environ {:.1} Go.", q.mbps as f32 * 0.45).replace('.', ",").replace("Go,", "Go.")));
        if s.codec == Codec::H265 {
            ui.label(dim("H265 : Windows demande l'extension vidéo HEVC pour relire ces clips. H264 se lit partout."));
        }
    }
}

/// Une partie des réglages : son nom à gauche, ses commandes à droite.
fn block(ui: &mut Ui, name: &str, about: &str, add: impl FnOnce(&mut Ui)) {
    ui.add_space(18.0);
    ui.separator();
    ui.add_space(14.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(190.0);
            ui.add(Label::new(title(name)).wrap());
            ui.add(Label::new(dim(about)).wrap());
        });
        ui.add_space(24.0);
        ui.vertical(add);
    });
}

fn row(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(230.0, 32.0), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(230.0);
            ui.label(name);
        });
        add(ui);
    });
}

fn column(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) {
    ui.vertical(|ui| {
        ui.label(dim(name));
        add(ui);
    });
}

fn choose<T: PartialEq>(ui: &mut Ui, id: &str, now: &str, width: f32, value: &mut T, list: impl IntoIterator<Item = (T, String)>) {
    let r = ComboBox::from_id_salt(id).width(width).truncate().selected_text(now).show_ui(ui, |ui| {
        for (v, name) in list {
            ui.selectable_value(value, v, name);
        }
    });
    r.response.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{id} : {now}")));
}
