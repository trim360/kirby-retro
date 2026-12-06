//! Lecteur intégré : le core libretro tourne dans Retro (crate retro-host), ses images s'affichent dans cette page.
//! Prototype 2D : touches clavier seulement, pas de son, pas de rendu matériel (voir la doc de retro-host).

use crate::theme::*;
use eframe::egui::{self, Key, RichText};
use retro_host::input::{Button, Buttons};
use retro_host::{CoreConfig, Emulator};
use std::path::PathBuf;

/// Clavier -> manette libretro. Select est sur Retour arrière : egui ne distingue pas Maj gauche et droite.
const KEYMAP: [(Key, Button); 12] = [
    (Key::ArrowUp, Button::Up),
    (Key::ArrowDown, Button::Down),
    (Key::ArrowLeft, Button::Left),
    (Key::ArrowRight, Button::Right),
    (Key::X, Button::A),
    (Key::Z, Button::B),
    (Key::S, Button::X),
    (Key::A, Button::Y),
    (Key::Enter, Button::Start),
    (Key::Backspace, Button::Select),
    (Key::Q, Button::L),
    (Key::W, Button::R),
];

#[derive(Default)]
pub struct Player {
    core: Option<PathBuf>,
    content: Option<PathBuf>,
    emu: Option<Emulator>,
    texture: Option<egui::TextureHandle>,
    last_frame: u64,
    error: String,
}

impl Player {
    /// Appelé quand l'utilisateur quitte la page : le jeu est mis en pause, pas fermé.
    pub fn pause(&self, paused: bool) {
        if let Some(emu) = &self.emu {
            emu.set_paused(paused);
        }
    }

    #[cfg(debug_assertions)]
    pub fn dev_start(&mut self, ctx: &egui::Context, core: PathBuf) {
        self.core = Some(core);
        self.start(ctx);
    }

    fn start(&mut self, ctx: &egui::Context) {
        let Some(core) = self.core.clone() else { return };
        let dir = retro_core::paths::config_dir().join("player");
        let _ = std::fs::create_dir_all(&dir);
        match Emulator::start(CoreConfig { core, content: self.content.clone(), system_dir: dir.clone(), save_dir: dir }) {
            Ok(emu) => {
                self.error.clear();
                self.last_frame = 0;
                self.emu = Some(emu);
                ctx.request_repaint();
            }
            Err(e) => self.error = e.to_string(),
        }
    }

    fn stop(&mut self) {
        if let Some(emu) = self.emu.take() {
            if let Err(e) = emu.stop() {
                self.error = e.to_string();
            }
        }
        self.texture = None;
    }

    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        page_title(ui, "Lecteur (test)", "Un core libretro 2D joué dans cette fenêtre, sans fenêtre externe.");
        let running = self.emu.is_some();
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!running, |ui| {
                if button(ui, "Choisir un core…", false).clicked() {
                    if let Some(f) = rfd::FileDialog::new().set_title("Choisis un core libretro (.dll)").add_filter("core libretro", &["dll"]).pick_file() {
                        self.core = Some(f);
                    }
                }
                if button(ui, "Choisir un jeu…", false).clicked() {
                    self.content = rfd::FileDialog::new().set_title("Choisis un jeu (facultatif)").pick_file();
                }
            });
            if running {
                if button(ui, "Arrêter", true).clicked() {
                    self.stop();
                }
            } else if self.core.is_some() && button(ui, "Lancer", true).clicked() {
                self.start(&ctx);
            }
        });
        ui.label(format!("Core : {}", self.core.as_deref().map_or("(aucun)".into(), |p| p.display().to_string())));
        ui.label(format!("Jeu : {}", self.content.as_deref().map_or("(aucun)".into(), |p| p.display().to_string())));
        if !self.error.is_empty() {
            ui.label(RichText::new(&self.error).color(BAD));
        }
        let Some(emu) = &self.emu else { return };

        let info = emu.info();
        let stats = emu.stats();
        ui.label(RichText::new(format!("{} {} · {}×{} à {:.1} images/s · {} images jouées · son non branché", info.name, info.version, info.width, info.height, info.fps, stats.frames_run)).small().color(MUTED));
        if let Some((id, frame)) = emu.frame() {
            if id != self.last_frame {
                self.last_frame = id;
                let image = egui::ColorImage::from_rgba_unmultiplied([frame.width, frame.height], &frame.rgba);
                match &mut self.texture {
                    Some(t) => t.set(image, egui::TextureOptions::NEAREST),
                    None => self.texture = Some(ctx.load_texture("retro-player", image, egui::TextureOptions::NEAREST)),
                }
            }
        }
        ui.label(RichText::new("Flèches · X = A · Z = B · S = X · A = Y · Entrée = Start · Retour arrière = Select · Q/W = L/R").small().color(MUTED));
        let area = ui.available_size();
        let (w, h) = self.texture.as_ref().map_or((info.width as f32, info.height as f32), |t| (t.resolution()[0] as f32, t.resolution()[1] as f32));
        let scale = (area.x / w).min(area.y / h).max(0.1);
        let (response, painter) = ui.allocate_painter(egui::vec2(w * scale, h * scale), egui::Sense::click());
        if let Some(t) = &self.texture {
            painter.image(t.id(), response.rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
        }
        // Les flèches pilotent le jeu, pas la navigation entre widgets : la zone de jeu garde le focus et le verrouille.
        if !response.has_focus() {
            response.request_focus();
        }
        ctx.memory_mut(|m| m.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, tab: false, escape: false }));
        let buttons = ctx.input(|i| KEYMAP.iter().fold(Buttons::default(), |b, (key, button)| b.with(*button, i.key_down(*key))));
        emu.set_buttons(buttons);
        ctx.request_repaint_after(std::time::Duration::from_millis(16));
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}
