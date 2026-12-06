//! Thème DS/DSi du launcher : barre latérale marine, pages claires, cartes blanches à contour fin,
//! bleu d'accent. Les couleurs reprennent celles du site.

use eframe::egui::{self, Color32, RichText};

pub const INK: Color32 = Color32::from_rgb(0x17, 0x23, 0x3a);
pub const TEXT: Color32 = Color32::from_rgb(0x26, 0x33, 0x4a);
pub const MUTED: Color32 = Color32::from_rgb(0x5b, 0x6b, 0x82);
pub const ACCENT: Color32 = Color32::from_rgb(0x2f, 0x7f, 0xd6);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xdc, 0xe9, 0xf8);
pub const GROUND: Color32 = Color32::from_rgb(0xe8, 0xee, 0xf5);
pub const PAPER: Color32 = Color32::WHITE;
pub const OK: Color32 = Color32::from_rgb(0x2f, 0x9e, 0x44);
pub const WARN: Color32 = Color32::from_rgb(0xd9, 0x86, 0x1a);
pub const BAD: Color32 = Color32::from_rgb(0xd9, 0x43, 0x3b);
pub const LINE: Color32 = Color32::from_rgb(0xc9, 0xd5, 0xe4);
pub const SIDEBAR: Color32 = Color32::from_rgb(0x17, 0x23, 0x3a);
pub const SIDEBAR_TEXT: Color32 = Color32::from_rgb(0xc7, 0xd4, 0xe8);

pub fn apply(ctx: &egui::Context) {
    ctx.global_style_mut(|s| {
        s.visuals = egui::Visuals::light();
        let v = &mut s.visuals;
        v.panel_fill = GROUND;
        v.window_fill = PAPER;
        v.extreme_bg_color = PAPER;
        v.faint_bg_color = Color32::from_rgb(0xf1, 0xf5, 0xfa);
        v.override_text_color = Some(TEXT);
        v.selection.bg_fill = ACCENT_SOFT;
        v.selection.stroke = egui::Stroke::new(1.0, ACCENT);
        v.hyperlink_color = ACCENT;
        let radius = egui::CornerRadius::same(8);
        for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = radius;
        }
        v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, LINE);
        v.widgets.inactive.bg_stroke = egui::Stroke::new(1.5, INK);
        v.widgets.hovered.bg_stroke = egui::Stroke::new(1.5, INK);
        v.widgets.active.bg_stroke = egui::Stroke::new(1.5, INK);
        v.widgets.inactive.weak_bg_fill = PAPER;
        v.widgets.inactive.bg_fill = PAPER;
        v.widgets.hovered.weak_bg_fill = ACCENT_SOFT;
        v.widgets.hovered.bg_fill = ACCENT_SOFT;
        v.widgets.active.weak_bg_fill = ACCENT;
        v.widgets.active.bg_fill = ACCENT;
        s.spacing.item_spacing = egui::vec2(10.0, 10.0);
        s.spacing.button_padding = egui::vec2(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
    });
}

pub fn button(ui: &mut egui::Ui, label: &str, primary: bool) -> egui::Response {
    let text = if primary { RichText::new(label).color(Color32::WHITE).strong() } else { RichText::new(label).strong() };
    let mut b = egui::Button::new(text);
    if primary {
        b = b.fill(ACCENT);
    }
    ui.add(b)
}

/// Pastille d'état (compatibilité, latence, salon).
pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32) {
    let frame = egui::Frame::new().fill(color.gamma_multiply(0.16)).stroke(egui::Stroke::new(1.0, color)).corner_radius(10).inner_margin(egui::Margin::symmetric(8, 2));
    frame.show(ui, |ui| ui.label(RichText::new(text).color(color).strong().small()));
}

/// Carte blanche à contour fin.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new().fill(PAPER).stroke(egui::Stroke::new(1.0, LINE)).corner_radius(12).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
        ui.set_min_width(ui.available_width());
        add(ui)
    }).inner
}

/// Titre de page : grand titre et sous-titre discret.
pub fn page_title(ui: &mut egui::Ui, title: &str, subtitle: &str) {
    ui.label(RichText::new(title).strong().size(24.0).color(INK));
    if !subtitle.is_empty() {
        ui.label(RichText::new(subtitle).color(MUTED));
    }
    ui.add_space(4.0);
}

/// Entrée de la barre latérale : toute la largeur, fond bleu quand elle est active.
pub fn nav_item(ui: &mut egui::Ui, label: &str, active: bool) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 38.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let hovered = response.hovered();
    let fill = if active { ACCENT } else if hovered { Color32::from_rgb(0x24, 0x35, 0x55) } else { Color32::TRANSPARENT };
    ui.painter().rect_filled(rect, 10, fill);
    let color = if active { Color32::WHITE } else { SIDEBAR_TEXT };
    ui.painter().text(rect.left_center() + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(15.0), color);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["o", "Ko", "Mo", "Go"];
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} o") } else { format!("{value:.1} {}", UNITS[unit]) }
}
