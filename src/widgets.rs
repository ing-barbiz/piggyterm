//! Small drawing helpers.

use eframe::egui::{self, Button, Color32, ComboBox, RichText, Sense, Stroke, vec2};

use crate::connection::Status;
use crate::theme;

pub fn primary(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).strong().color(theme::PANEL)).fill(theme::PINK)
}

pub fn quiet(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).color(theme::MUTED)).fill(Color32::TRANSPARENT)
}

/// A quiet button, pink while what it controls is on.
pub fn toggle(ui: &mut egui::Ui, on: bool, text: &str) -> egui::Response {
    let color = if on { theme::PINK } else { theme::MUTED };
    let response = ui.add(Button::new(RichText::new(text).color(color)).fill(Color32::TRANSPARENT));
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, text));
    response
}

pub fn choice<T: Copy + PartialEq>(ui: &mut egui::Ui, id: &str, value: &mut T, options: &[(T, String)]) {
    let selected = options.iter().find(|(v, _)| v == value).map_or("", |(_, name)| name);
    ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(selected).show_ui(ui, |ui| {
        for (option, name) in options {
            ui.selectable_value(value, *option, name);
        }
    });
}

/// The page that helps with a message, if there is one. Returns whether it was opened.
pub fn help_link(ui: &mut egui::Ui, message: &str, small: bool) -> bool {
    let Some((label, page)) = crate::rtt::help::link(message) else { return false };
    let text = RichText::new(label).color(theme::PINK).underline();
    let link = egui::Label::new(if small { text.small() } else { text }).sense(Sense::click()).selectable(false);
    let link = ui.add(link).on_hover_text(page).on_hover_cursor(egui::CursorIcon::PointingHand);
    if link.clicked() {
        ui.ctx().open_url(egui::OpenUrl::new_tab(page));
    }
    link.clicked()
}

/// A list of numbers. One that comes from an edited file is offered too.
pub fn number(ui: &mut egui::Ui, id: &str, value: &mut u32, options: &[u32], unit: &str) {
    let extra = Some(*value).filter(|v| !options.contains(v));
    let options: Vec<_> = options.iter().copied().chain(extra).map(|n| (n, format!("{n}{unit}"))).collect();
    choice(ui, id, value, &options);
}

/// The Auto switch of a collection, which connects its sessions.
pub fn switch(ui: &mut egui::Ui, on: bool, name: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(78.0, 30.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Switch, true, on, format!("{name} auto connect")));
    let (label, ink, track, knob) = if on {
        ("Auto", theme::PINK, theme::PINK, theme::PANEL)
    } else {
        ("Off", theme::MUTED, theme::BORDER, theme::TEXT)
    };
    let p = ui.painter();
    if response.has_focus() {
        p.rect_stroke(rect, 8.0, Stroke::new(1.0, theme::PINK), egui::StrokeKind::Inside);
    }
    let track_rect = egui::Rect::from_center_size(rect.right_center() - vec2(19.0, 0.0), vec2(28.0, 16.0));
    p.rect_filled(track_rect, 8.0, track);
    let x = if on { track_rect.right() - 8.0 } else { track_rect.left() + 8.0 };
    p.circle_filled(egui::pos2(x, track_rect.center().y), 5.5, knob);
    let font = egui::TextStyle::Small.resolve(ui.style());
    p.text(track_rect.left_center() - vec2(7.0, 0.0), egui::Align2::RIGHT_CENTER, label, font, ink);
    response.on_hover_text("Auto connect: piggyterm keeps trying to connect these sessions")
}

/// The arrow of lists and sections, which the fonts in use do not provide.
pub fn arrow(painter: &egui::Painter, center: egui::Pos2, down: bool, color: Color32) {
    let points = if down {
        [vec2(-5.0, -3.0), vec2(5.0, -3.0), vec2(0.0, 4.0)]
    } else {
        [vec2(-3.0, -5.0), vec2(4.0, 0.0), vec2(-3.0, 5.0)]
    };
    let points = points.map(|p| center + p).to_vec();
    painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
}

pub fn dot(painter: &egui::Painter, center: egui::Pos2, status: &Status) {
    match status {
        Status::Connected => painter.circle_filled(center, 4.0, theme::PINK),
        Status::Waiting(_) => painter.circle_stroke(center, 3.5, Stroke::new(1.5, theme::YELLOW)),
        Status::Stopped(_) => painter.circle_filled(center, 4.0, theme::YELLOW),
        Status::Disconnected => painter.circle_stroke(center, 3.5, Stroke::new(1.5, theme::MUTED)),
    };
}

/// The pig, for the window icon.
pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).expect("the icon is a valid PNG")
}

/// The pig, for the sidebar.
pub fn logo(ctx: &egui::Context) -> egui::TextureHandle {
    let icon = icon();
    let image = egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
    let smooth = egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear));
    ctx.load_texture("logo", image, smooth)
}
