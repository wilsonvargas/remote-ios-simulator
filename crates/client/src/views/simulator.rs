//! The window of a simulator: its screen and the buttons around it.

use eframe::egui::{
    self, Align, Align2, Color32, Context, Id, Image, Key, KeyboardShortcut, LayerId, Layout,
    Modifiers, Order, Rect, RichText, Stroke, StrokeKind, TextureFilter, TextureHandle,
    TextureOptions, Ui, Vec2, ViewportCommand, vec2,
};
use rsim_protocol::{Device, wire::ClientMessage};

use super::Action;
use crate::{
    clipboard::Clipboard,
    finger::Finger,
    keyboard::{self, Keyboard},
    remote::{Link, Phase, Remote, Simulator},
    stream::Notice,
    theme::{self, Icon},
    toast::{self, Toast},
};

const SCREENSHOT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const HOME: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::H);
/// The mipmaps keep text readable when the screen is drawn much smaller than it is.
const SMOOTH: TextureOptions = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));
const TOOLBAR: f32 = 52.0;
/// Space around the simulator.
const MARGIN: f32 = 14.0;

/// What the window of a simulator keeps.
pub struct View {
    /// The size to open the window with.
    pub size: Vec2,
    finger: Finger,
    keyboard: Keyboard,
    clipboard: Clipboard,
    screen: Option<TextureHandle>,
    toast: Option<Toast>,
}

pub fn show(ui: &mut Ui, view: &mut View, remote: &Remote, open: &Simulator) -> Option<Action> {
    view.update(ui.ctx(), open);
    let udid = &open.device.udid;
    let online = matches!(remote.link, Link::Online { .. });
    let mut actions = Vec::new();
    egui::Panel::top("toolbar")
        .exact_size(TOOLBAR)
        .show(ui, |ui| toolbar(ui, open, online, &mut actions));
    egui::CentralPanel::default().show(ui, |ui| {
        let usable = online && matches!(open.phase, Phase::Streaming(_));
        view.device(ui, remote, udid, usable);
        let space = ui.available_rect_before_wrap();
        if !online {
            overlay(ui, space, |ui| {
                theme::spinner(ui);
                ui.label("Connection lost. Reconnecting…");
            });
            return;
        }
        match &open.phase {
            Phase::Booting => overlay(ui, space, |ui| {
                theme::spinner(ui);
                ui.label(format!("Turning on {}…", open.device.name));
                ui.weak("The first time can take a few minutes.");
            }),
            Phase::Streaming(_) if view.screen.is_none() => overlay(ui, space, |ui| {
                theme::spinner(ui);
                ui.label("Waiting for the screen…");
            }),
            Phase::Streaming(_) => {}
            Phase::Failed(text) => overlay(ui, space, |ui| {
                ui.label(RichText::new("The simulator is not available").strong());
                ui.label(text);
                if ui.add(theme::primary("Try again")).clicked() {
                    actions.push(Action::Retry(udid.clone()));
                }
            }),
        }
    });
    toast::show(&mut view.toast, ui.ctx());
    // Two in the same frame are not possible, except for keys, and one can wait.
    actions.into_iter().next()
}

fn toolbar(ui: &mut Ui, open: &Simulator, online: bool, actions: &mut Vec<Action>) {
    let ready = online && matches!(open.phase, Phase::Streaming(_));
    let mut button = |ui: &mut Ui, icon, name: &str, shortcut: &KeyboardShortcut, message| {
        let pressed = ui.input_mut(|input| input.consume_shortcut(shortcut));
        let name = format!("{name} ({})", ui.ctx().format_shortcut(shortcut));
        let button = ui.add_enabled_ui(ready, |ui| theme::icon_button(ui, icon, &name).clicked());
        if ready && (button.inner || pressed) {
            actions.push(Action::Send(open.device.udid.clone(), message));
        }
    };
    ui.horizontal_centered(|ui| {
        ui.add_space(6.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            ui.add_space(8.0);
            // The buttons on the other side need their space.
            ui.set_max_width(ui.available_width() - 96.0);
            let name = ui.add(
                egui::Label::new(RichText::new(&open.device.name).strong())
                    .truncate()
                    .sense(egui::Sense::hover()),
            );
            ui.add(egui::Label::new(RichText::new(&open.device.runtime).small().weak()).truncate());
            if let Phase::Streaming(stream) = &open.phase
                && let Some(time) = stream.state().decode_time
            {
                name.on_hover_text(format!(
                    "{}\nLast picture decoded in {:.0} ms",
                    open.device.udid,
                    time.as_secs_f64() * 1000.0
                ));
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            button(
                ui,
                Icon::Camera,
                "Screenshot",
                &SCREENSHOT,
                ClientMessage::Screenshot,
            );
            button(ui, Icon::House, "Home", &HOME, ClientMessage::Home);
        });
    });
}

impl View {
    pub fn new(device: &Device, monitor: Vec2) -> Self {
        // Only the first picture tells the exact shape.
        let tablet = device.name.starts_with("iPad");
        Self {
            size: window_size(if tablet { 0.75 } else { 0.46 }, monitor),
            finger: Finger::default(),
            keyboard: Keyboard::default(),
            clipboard: Clipboard::default(),
            screen: None,
            toast: None,
        }
    }

    pub fn tell(&mut self, notice: Notice) {
        self.toast = Some(Toast::new(notice));
    }

    /// Uploads the newest picture, if there is one.
    fn update(&mut self, context: &Context, open: &Simulator) {
        let Phase::Streaming(stream) = &open.phase else {
            return;
        };
        let Some(frame) = stream.state().frame.take() else {
            return;
        };
        match &mut self.screen {
            Some(screen) => screen.set(frame, SMOOTH),
            None => {
                let [width, height] = frame.resolution().map(|side| side as f32);
                let size = window_size(width / height, monitor_size(context));
                context.send_viewport_cmd(ViewportCommand::InnerSize(size));
                self.screen = Some(context.load_texture("screen", frame, SMOOTH));
            }
        }
    }

    /// Draws the device and sends it the touches on its screen, the keys and the
    /// copied text.
    fn device(&mut self, ui: &mut Ui, remote: &Remote, udid: &str, usable: bool) {
        let Some(screen) = &self.screen else { return };
        let size = screen.resolution_vec2();
        let space = ui.available_rect_before_wrap();
        let (bezel, radius) = shape(size);
        let body = fit(size + Vec2::splat(2.0 * bezel), space);
        let scale = body.width() / (size.x + 2.0 * bezel);
        let place = body.shrink(bezel * scale);

        let painter = ui.painter();
        let outer = (radius + bezel) * scale;
        painter.rect_filled(body, outer, Color32::BLACK);
        let edge = Stroke::new(1.5, Color32::from_gray(90));
        painter.rect_stroke(body, outer, edge, StrokeKind::Inside);
        Image::from_texture(screen)
            .corner_radius((radius * scale).min(255.0) as u8)
            .paint_at(ui, place);

        let layer = ui.layer_id();
        let context = ui.ctx().clone();
        let covered = |at| !usable || context.layer_id_at(at).is_some_and(|top| top != layer);
        let events = ui.input(|input| input.events.clone());
        for touch in self.finger.touches(&events, place, covered) {
            remote.send(udid, touch);
        }
        let keys = if usable {
            let events = keyboard::take_events(ui, Id::unique("keyboard"), place);
            // It arrives as if it were pasted, also for those who paste with the menus of iOS.
            if self.clipboard.should_read(ui.input(|input| input.focused)) {
                context.send_viewport_cmd(ViewportCommand::RequestPaste);
                context.request_repaint();
            }
            // Before the keys, because one of them may be the one that pastes it.
            match self.clipboard.text(&events) {
                Ok(Some(text)) => remote.send(udid, text),
                Ok(None) => {}
                Err(problem) => self.tell(Notice::Problem(problem)),
            }
            self.keyboard.keys(&events)
        } else {
            self.clipboard.reset();
            self.keyboard.release()
        };
        for key in keys {
            remote.send(udid, key);
        }
    }
}

/// Shows something in the middle, over the last picture of the simulator.
fn overlay(ui: &mut Ui, space: Rect, contents: impl FnOnce(&mut Ui)) {
    let id = Id::unique("overlay");
    ui.painter()
        .clone()
        .with_layer_id(LayerId::new(Order::Middle, id))
        .rect_filled(space, 0.0, ui.visuals().panel_fill.gamma_multiply(0.6));
    egui::Area::new(id.with("text"))
        .order(Order::Foreground)
        .pivot(Align2::CENTER_CENTER)
        .fixed_pos(space.center())
        .show(ui.ctx(), |ui| {
            theme::card(ui).inner_margin(20.0).show(ui, |ui| {
                ui.set_max_width(280.0);
                ui.vertical_centered(contents);
            });
        });
}

/// The width of the frame around a screen of this size, and the radius of its corners.
fn shape(screen: Vec2) -> (f32, f32) {
    let short = screen.x.min(screen.y);
    let ratio = screen.x.max(screen.y) / short;
    if ratio > 1.9 {
        (short * 0.028, short * 0.135) // A phone without a home button.
    } else if ratio > 1.6 {
        (short * 0.04, short * 0.01) // One with it.
    } else {
        (short * 0.028, short * 0.03) // A tablet.
    }
}

/// The size of the monitor of the current window.
pub fn monitor_size(context: &Context) -> Vec2 {
    let monitor = context.input(|input| input.viewport().monitor_size);
    monitor.unwrap_or(vec2(1280.0, 800.0))
}

/// The size for a window whose device has this ratio between width and height.
fn window_size(ratio: f32, monitor: Vec2) -> Vec2 {
    let around = vec2(2.0 * MARGIN, TOOLBAR + 2.0 * MARGIN);
    let most = vec2(monitor.x * 0.9, (monitor.y * 0.86).min(960.0)) - around;
    let height = most.y.min(most.x / ratio);
    (vec2(height * ratio, height) + around).max(vec2(340.0, 400.0))
}

/// The largest centered rectangle with the proportions of `size` that fits in `space`.
fn fit(size: Vec2, space: Rect) -> Rect {
    let scale = (space.width() / size.x).min(space.height() / size.y);
    Rect::from_center_size(space.center(), size * scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::pos2;

    #[test]
    fn fit_keeps_proportions_and_centers() {
        let space = Rect::from_min_max(pos2(0., 0.), pos2(300., 400.));
        let place = fit(vec2(100., 200.), space);
        assert_eq!(place, Rect::from_min_max(pos2(50., 0.), pos2(250., 400.)));
        let place = fit(vec2(300., 100.), space);
        assert_eq!(place, Rect::from_min_max(pos2(0., 150.), pos2(300., 250.)));
    }

    #[test]
    fn the_window_fits_in_the_monitor() {
        for monitor in [vec2(1280., 720.), vec2(3840., 2160.), vec2(800., 1280.)] {
            for ratio in [0.46, 0.75, 1.33, 2.16] {
                let size = window_size(ratio, monitor);
                assert!(
                    size.x <= monitor.x && size.y <= monitor.y,
                    "{size} {monitor}"
                );
            }
        }
    }
}
