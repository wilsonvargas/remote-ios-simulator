//! How the app looks, in the light and dark modes of the system.

use std::{f64::consts::TAU, fs, path::PathBuf, sync::Arc, time::Duration};

use eframe::egui::{
    self, Button, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId,
    Frame, Margin, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, TextStyle,
    Theme, Ui, Vec2, Visuals, WidgetInfo, vec2,
};

const ACCENT: Color32 = Color32::from_rgb(10, 110, 235);
pub const GOOD: Color32 = Color32::from_rgb(48, 176, 88);
const RADIUS: u8 = 10;
/// The least space on each side of a column.
const SIDE: f32 = 12.0;

pub fn apply(context: &Context) {
    use_system_font(context);
    let dark = Visuals {
        panel_fill: Color32::from_rgb(24, 25, 28),
        window_fill: Color32::from_rgb(36, 37, 42),
        faint_bg_color: Color32::from_rgb(36, 37, 42),
        text_edit_bg_color: Some(Color32::from_rgb(16, 17, 19)),
        error_fg_color: Color32::from_rgb(255, 112, 102),
        weak_text_color: Some(Color32::from_gray(150)),
        ..Visuals::dark()
    };
    let light = Visuals {
        panel_fill: Color32::from_rgb(243, 244, 246),
        window_fill: Color32::WHITE,
        faint_bg_color: Color32::WHITE,
        text_edit_bg_color: Some(Color32::WHITE),
        error_fg_color: Color32::from_rgb(196, 43, 28),
        weak_text_color: Some(Color32::from_gray(96)),
        ..Visuals::light()
    };
    for (theme, mut visuals) in [(Theme::Dark, dark), (Theme::Light, light)] {
        let line = if theme == Theme::Dark {
            Color32::from_gray(62)
        } else {
            Color32::from_gray(212)
        };
        visuals.selection.bg_fill = ACCENT;
        visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        visuals.hyperlink_color = ACCENT;
        visuals.window_corner_radius = CornerRadius::same(14);
        let widgets = &mut visuals.widgets;
        for state in [
            &mut widgets.noninteractive,
            &mut widgets.inactive,
            &mut widgets.hovered,
            &mut widgets.active,
            &mut widgets.open,
        ] {
            state.corner_radius = CornerRadius::same(RADIUS);
            state.expansion = 0.0;
        }
        widgets.noninteractive.bg_stroke = Stroke::new(1.0, line);
        widgets.inactive.bg_stroke = Stroke::new(1.0, line);
        context.set_visuals_of(theme, visuals);
    }
    context.all_styles_mut(|style| {
        style.spacing.item_spacing = vec2(8.0, 8.0);
        style.spacing.button_padding = vec2(12.0, 7.0);
        style.spacing.interact_size.y = 32.0;
        style.spacing.window_margin = Margin::same(18);
        for (text, size) in [
            (TextStyle::Heading, 24.0),
            (TextStyle::Body, 14.5),
            (TextStyle::Button, 14.5),
            (TextStyle::Small, 12.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
    });
}

/// Prefers the font of Windows. Elsewhere, and for symbols, the ones in the app are used.
fn use_system_font(context: &Context) {
    let folder = std::env::var_os("SystemRoot").map(PathBuf::from);
    let Some(font) = folder.and_then(|folder| fs::read(folder.join("Fonts/segoeui.ttf")).ok())
    else {
        return;
    };
    let mut fonts = FontDefinitions::default();
    let name = "system".to_owned();
    fonts
        .font_data
        .insert(name.clone(), Arc::new(FontData::from_owned(font)));
    if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
        family.insert(0, name);
    }
    context.set_fonts(fonts);
}

/// The button for what most people want to do next.
pub fn primary(text: &str) -> Button<'_> {
    Button::new(RichText::new(text).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
}

/// A turning arc. The one in egui draws as often as it can, which is too much without vsync.
pub fn spinner(ui: &mut Ui) {
    const STEPS: u8 = 24;
    let (place, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
    ui.ctx().request_repaint_after(Duration::from_millis(16));
    let start = ui.input(|input| input.time * TAU) % TAU;
    let points = (0..=STEPS).map(|step| {
        let angle = start + f64::from(step) / f64::from(STEPS) * TAU * 0.7;
        place.center() + 8.0 * Vec2::angled(angle as f32)
    });
    let stroke = Stroke::new(2.0, ui.visuals().strong_text_color());
    ui.painter().add(Shape::line(points.collect(), stroke));
}

#[derive(Clone, Copy)]
pub enum Icon {
    Camera,
    Cross,
    House,
    Install,
    TurnLeft,
    TurnRight,
}

/// A square button with an icon. They are drawn here because not every font has them.
pub fn icon_button(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    let (place, response) = ui.allocate_exact_size(vec2(38.0, 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), name));
    let style = *ui.style().interact(&response);
    let painter = ui.painter();
    if response.hovered() || response.has_focus() {
        painter.rect_filled(place, style.corner_radius, style.weak_bg_fill);
    }
    // The icons are made for a square of 20 by 20.
    let origin = place.center() - vec2(10.0, 10.0);
    let at = |x: f32, y: f32| origin + vec2(x, y);
    let stroke = Stroke::new(1.7, style.fg_stroke.color);
    let line = |points: &[(f32, f32)]| {
        let points = points.iter().map(|&(x, y)| at(x, y)).collect();
        painter.add(Shape::line(points, stroke));
    };
    match icon {
        Icon::Camera => {
            let body = Rect::from_min_max(at(1.5, 5.5), at(18.5, 17.0));
            painter.rect_stroke(body, 3.0, stroke, StrokeKind::Middle);
            painter.circle_stroke(at(10.0, 11.2), 3.3, stroke);
            line(&[(6.8, 5.5), (8.2, 3.2), (11.8, 3.2), (13.2, 5.5)]);
        }
        Icon::Cross => {
            line(&[(6.0, 6.0), (14.0, 14.0)]);
            line(&[(14.0, 6.0), (6.0, 14.0)]);
        }
        Icon::House => {
            line(&[(1.8, 10.0), (10.0, 2.8), (18.2, 10.0)]);
            line(&[(4.4, 8.2), (4.4, 17.0), (15.6, 17.0), (15.6, 8.2)]);
            line(&[(8.2, 17.0), (8.2, 12.0), (11.8, 12.0), (11.8, 17.0)]);
        }
        Icon::Install => {
            line(&[(10.0, 2.5), (10.0, 12.0)]);
            line(&[(6.2, 8.4), (10.0, 12.2), (13.8, 8.4)]);
            line(&[(2.5, 12.0), (2.5, 17.0), (17.5, 17.0), (17.5, 12.0)]);
        }
        Icon::TurnLeft | Icon::TurnRight => {
            let side = |x: f32| match icon {
                Icon::TurnLeft => x,
                _ => 20.0 - x,
            };
            // From below, over the top, to the side where the arrow is.
            let arc = (0..=20_u8).map(|step| {
                let angle = (60.0 - 12.0 * f32::from(step)).to_radians();
                (side(10.0 + 6.8 * angle.cos()), 10.5 + 6.8 * angle.sin())
            });
            line(&arc.collect::<Vec<_>>());
            line(&[(side(0.4), 7.6), (side(3.2), 11.0), (side(6.4), 7.6)]);
        }
    }
    response.on_hover_text(name)
}

/// A box that groups related things.
pub fn card(ui: &Ui) -> Frame {
    Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(RADIUS + 2)
        .inner_margin(Margin::symmetric(14, 12))
}

/// Puts the contents in a column that does not get too wide.
pub fn column(ui: &mut Ui, width: f32, contents: impl FnOnce(&mut Ui)) {
    let width = width.min(ui.available_width() - 2.0 * SIDE);
    let left = ((ui.available_width() - width) / 2.0).max(0.0);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(left);
        ui.allocate_ui_with_layout(
            vec2(width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.set_width(width);
                contents(ui);
            },
        );
    });
}
