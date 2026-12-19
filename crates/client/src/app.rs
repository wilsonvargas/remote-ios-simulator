//! The window.

use eframe::egui::{
    self, Align, Color32, Key, KeyboardShortcut, Layout, Modifiers, Rect, TextureFilter,
    TextureHandle, TextureOptions, Vec2, ViewportCommand, pos2, vec2,
};
use rsim_protocol::wire::ClientMessage;

use crate::{connection::Connection, finger::Finger};

const SCREENSHOT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
/// The mipmaps keep text readable when the screen is drawn much smaller than it is.
const SMOOTH: TextureOptions = TextureOptions::LINEAR.with_mipmap_mode(Some(TextureFilter::Linear));

pub struct App {
    connection: Connection,
    finger: Finger,
    screen: Option<TextureHandle>,
}

impl App {
    pub fn new(connection: Connection) -> Self {
        Self {
            connection,
            finger: Finger::default(),
            screen: None,
        }
    }

    /// Uploads the newest picture, if there is one.
    fn update_screen(&mut self, context: &egui::Context) {
        let Some(frame) = self.connection.state().frame.take() else {
            return;
        };
        match &mut self.screen {
            Some(screen) => screen.set(frame, SMOOTH),
            None => {
                // Gives the window the shape of the device, which is only known now.
                let [width, height] = frame.resolution().map(|side| side as f32);
                let window = context.content_rect().height();
                context.send_viewport_cmd(ViewportCommand::InnerSize(vec2(
                    (window * width / height).max(320.0),
                    window,
                )));
                self.screen = Some(context.load_texture("screen", frame, SMOOTH));
            }
        }
    }

    fn toolbar(&self, ui: &mut egui::Ui) {
        let state = self.connection.state();
        let mut take_screenshot = ui.input_mut(|input| input.consume_shortcut(&SCREENSHOT));
        ui.horizontal(|ui| {
            match &state.device {
                Some(device) => ui
                    .strong(&device.name)
                    .on_hover_text(format!("{}\n{}", device.runtime, device.udid)),
                None => ui.strong("RemoteSimulator"),
            };
            if let Some(time) = state.decode_time {
                ui.weak(format!("{:.0} ms", time.as_secs_f64() * 1000.0))
                    .on_hover_text("Time spent decoding the last picture");
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let ready = state.device.is_some() && !state.closed;
                take_screenshot |= ui
                    .add_enabled(ready, egui::Button::new("Screenshot"))
                    .on_hover_text(ui.ctx().format_shortcut(&SCREENSHOT))
                    .clicked();
            });
        });
        if state.closed {
            ui.colored_label(ui.visuals().error_fg_color, "Disconnected");
        }
        if let Some(notice) = &state.notice {
            ui.add(egui::Label::new(notice).truncate())
                .on_hover_text(notice);
        }
        if take_screenshot {
            self.connection.send(ClientMessage::Screenshot);
        }
    }

    fn simulator(&mut self, ui: &mut egui::Ui) {
        let Some(screen) = &self.screen else {
            if !self.connection.state().closed {
                ui.centered_and_justified(|ui| ui.label("Waiting for the simulator…"));
            }
            return;
        };
        let place = fit(screen.resolution_vec2(), ui.available_rect_before_wrap());
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter()
            .image(screen.id(), place, whole, Color32::WHITE);
        let touches = ui.input(|input| self.finger.touches(&input.events, place));
        for touch in touches {
            self.connection.send(touch);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.update_screen(ui.ctx());
        egui::Panel::top("toolbar").show(ui, |ui| self.toolbar(ui));
        egui::CentralPanel::default().show(ui, |ui| self.simulator(ui));
    }
}

/// The largest centered rectangle with the proportions of `size` that fits in `space`.
fn fit(size: Vec2, space: Rect) -> Rect {
    let scale = (space.width() / size.x).min(space.height() / size.y);
    Rect::from_center_size(space.center(), size * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_keeps_proportions_and_centers() {
        let space = Rect::from_min_max(pos2(0., 0.), pos2(300., 400.));
        let place = fit(vec2(100., 200.), space);
        assert_eq!(place, Rect::from_min_max(pos2(50., 0.), pos2(250., 400.)));
        let place = fit(vec2(300., 100.), space);
        assert_eq!(place, Rect::from_min_max(pos2(0., 150.), pos2(300., 250.)));
    }
}
