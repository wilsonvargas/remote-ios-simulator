//! The list of simulators of the Mac.

use eframe::egui::{
    Align, Button, Color32, Layout, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    TextEdit, Ui, pos2, vec2,
};
use rsim_protocol::Device;

use super::Action;
use crate::{
    remote::{Link, Remote, Task},
    theme,
};

const WIDTH: f32 = 520.0;
/// With fewer simulators than this, a search field is only a distraction.
const SEARCHABLE: usize = 7;

pub fn show(ui: &mut Ui, remote: &Remote, search: &mut String) -> Option<Action> {
    let mut action = None;
    ScrollArea::vertical().show(ui, |ui| {
        theme::column(ui, WIDTH, |ui| {
            ui.add_space(16.0);
            action = header(ui, &remote.link);
            ui.add_space(12.0);
            match remote.devices.as_deref() {
                None => {
                    ui.horizontal(|ui| {
                        theme::spinner(ui);
                        ui.label("Looking for simulators…");
                    });
                }
                Some([]) => {
                    ui.label("This Mac has no iOS Simulators.");
                    ui.weak("Add one in Xcode > Settings > Components.");
                }
                Some(devices) => {
                    action = action.take().or(list(ui, remote, devices, search));
                }
            }
            ui.add_space(24.0);
        });
    });
    action
}

fn header(ui: &mut Ui, link: &Link) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().interact_size.y = 18.0;
            ui.heading(RichText::new("Simulators").strong());
            ui.horizontal(|ui| match link {
                Link::Online { login, .. } => {
                    dot(ui, theme::GOOD);
                    ui.weak(format!("{}@{}", login.user, login.host));
                }
                _ => {
                    theme::spinner(ui);
                    ui.weak("Connection lost. Reconnecting…");
                }
            });
        });
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if ui.button("Disconnect").clicked() {
                action = Some(Action::Disconnect);
            }
        });
    });
    action
}

fn list(ui: &mut Ui, remote: &Remote, devices: &[Device], search: &mut String) -> Option<Action> {
    if devices.len() >= SEARCHABLE {
        ui.add(
            TextEdit::singleline(search)
                .hint_text("Search")
                .margin(vec2(10.0, 8.0))
                .desired_width(f32::INFINITY),
        );
    } else {
        search.clear();
    }
    let online = matches!(remote.link, Link::Online { .. });
    let mut action = None;
    let mut runtime = None;
    for device in devices.iter().filter(|device| matches(device, search)) {
        if runtime != Some(&device.runtime) {
            runtime = Some(&device.runtime);
            ui.add_space(6.0);
            ui.label(RichText::new(&device.runtime).strong());
        }
        ui.add_enabled_ui(online, |ui| {
            let open = remote.simulator(&device.udid).is_some();
            let asked = row(ui, device, remote.task(&device.udid), open);
            action = action.take().or(asked);
        });
    }
    if runtime.is_none() {
        ui.weak("No simulator has that name.");
    }
    action
}

fn matches(device: &Device, search: &str) -> bool {
    let text = format!("{} {}", device.name, device.runtime).to_lowercase();
    search
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

fn row(ui: &mut Ui, device: &Device, task: Option<Task>, open: bool) -> Option<Action> {
    let mut action = None;
    theme::card(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icon(ui, device.name.starts_with("iPad"));
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.spacing_mut().interact_size.y = 18.0;
                ui.label(RichText::new(&device.name).strong());
                ui.horizontal(|ui| {
                    let (color, state) = match (task, device.booted) {
                        (Some(Task::Booting), _) => (None, "Turning on…"),
                        (Some(Task::ShuttingDown), _) => (None, "Turning off…"),
                        (None, true) => (Some(theme::GOOD), "On"),
                        (None, false) => (Some(Color32::GRAY), "Off"),
                    };
                    if let Some(color) = color {
                        dot(ui, color);
                    }
                    ui.weak(state);
                });
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if task.is_some() {
                    theme::spinner(ui);
                    return;
                }
                let button = match (open, device.booted) {
                    (true, _) => Button::new("Show"),
                    (false, true) => theme::primary("Open"),
                    (false, false) => Button::new("Turn on"),
                };
                if ui.add(button).clicked() {
                    action = Some(Action::Open(device.clone()));
                }
                if (open || device.booted) && ui.button("Turn off").clicked() {
                    action = Some(Action::ShutDown(device.udid.clone()));
                }
            });
        });
    });
    action
}

fn dot(ui: &mut Ui, color: Color32) {
    let (place, _) = ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
    ui.painter().circle_filled(place.center(), 4.0, color);
}

/// The outline of a phone or a tablet.
fn icon(ui: &mut Ui, tablet: bool) {
    let (place, _) = ui.allocate_exact_size(vec2(34.0, 40.0), Sense::hover());
    let size = if tablet {
        vec2(28.0, 36.0)
    } else {
        vec2(19.0, 38.0)
    };
    let outline = Rect::from_center_size(place.center(), size);
    let stroke = Stroke::new(1.5, ui.visuals().weak_text_color());
    let painter = ui.painter();
    painter.rect_stroke(outline, 5.0, stroke, StrokeKind::Inside);
    let bar = outline.bottom() - 5.0;
    let center = outline.center().x;
    painter.line_segment([pos2(center - 4.0, bar), pos2(center + 4.0, bar)], stroke);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_every_word_in_the_name_and_the_system() {
        let device = Device {
            udid: "A".into(),
            name: "iPhone 18 Pro".into(),
            runtime: "iOS 27.0".into(),
            booted: false,
        };
        for text in ["", "pro", "IPHONE 27", " 18  ios "] {
            assert!(matches(&device, text), "{text}");
        }
        assert!(!matches(&device, "ipad") && !matches(&device, "pro 26"));
    }
}
