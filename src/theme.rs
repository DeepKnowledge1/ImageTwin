use eframe::egui::{self, Color32, RichText, Stroke};

pub const INK: Color32 = Color32::from_rgb(22, 36, 56);
pub const MUTED: Color32 = Color32::from_rgb(82, 98, 119);
pub const SURFACE: Color32 = Color32::WHITE;
pub const CANVAS: Color32 = Color32::from_rgb(242, 245, 249);
pub const LINE: Color32 = Color32::from_rgb(216, 225, 235);
pub const ACCENT: Color32 = Color32::from_rgb(30, 78, 177);
pub const TINT: Color32 = Color32::from_rgb(232, 240, 254);
pub const DANGER: Color32 = Color32::from_rgb(164, 39, 50);
pub const DANGER_TINT: Color32 = Color32::from_rgb(255, 239, 239);

pub fn install(ctx: &egui::Context) {
    ctx.set_theme(egui::Theme::Light);
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 9.0);
    style.spacing.interact_size = egui::vec2(44.0, 30.0);
    style.spacing.button_padding = egui::vec2(11.0, 5.0);
    style
        .text_styles
        .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, egui::FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, egui::FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, egui::FontId::proportional(24.0));
    let visuals = &mut style.visuals;
    visuals.panel_fill = CANVAS;
    visuals.window_fill = SURFACE;
    visuals.window_stroke = Stroke::new(1.0_f32, LINE);
    visuals.faint_bg_color = CANVAS;
    visuals.extreme_bg_color = CANVAS;
    visuals.selection.bg_fill = TINT;
    visuals.selection.stroke = Stroke::new(1.5_f32, ACCENT);
    visuals.error_fg_color = DANGER;
    for (widget, fill, foreground) in [
        (&mut visuals.widgets.noninteractive, SURFACE, INK),
        (&mut visuals.widgets.inactive, SURFACE, INK),
        (&mut visuals.widgets.hovered, TINT, INK),
        (&mut visuals.widgets.active, TINT, INK),
        (&mut visuals.widgets.open, TINT, INK),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0_f32, LINE);
        widget.fg_stroke = Stroke::new(1.0_f32, foreground);
        widget.corner_radius = egui::CornerRadius::same(6);
        widget.expansion = 0.0;
    }
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    visuals.widgets.active.bg_stroke = Stroke::new(2.0_f32, ACCENT);
    ctx.set_style(style);
}

pub fn primary(label: &str) -> egui::Button<'_> {
    filled(label, ACCENT)
}

pub fn destructive(label: &str) -> egui::Button<'_> {
    filled(label, DANGER)
}

fn filled(label: &str, color: Color32) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
        .fill(color)
        .min_size(egui::vec2(112.0, 38.0))
}

pub fn title(ui: &mut egui::Ui, label: &str) {
    ui.label(RichText::new(label).size(26.0).strong().color(INK));
}

pub fn caption(ui: &mut egui::Ui, label: impl Into<String>) {
    ui.label(RichText::new(label.into()).color(MUTED));
}

pub fn panel(fill: Color32, padding: i8) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(egui::CornerRadius::same(12))
        .inner_margin(egui::Margin::same(padding))
}
