//! The window of a simulator: its screen and the buttons around it.

use eframe::egui::{
    self, Align, Align2, Color32, Context, Id, Image, Key, KeyboardShortcut, LayerId, Layout, Mesh,
    Modifiers, Order, Popup, Pos2, Rect, RichText, Stroke, StrokeKind, TextureFilter,
    TextureHandle, TextureOptions, Ui, Vec2, ViewportCommand, epaint::Vertex, pos2, vec2,
};
use rsim_protocol::{Device, Orientation, wire::ClientMessage};

use super::Action;
use crate::{
    clipboard::Clipboard,
    finger::{Finger, locate},
    keyboard::{self, Keyboard},
    remote::{Link, Phase, Pick, Remote, Simulator},
    stream::Notice,
    theme::{self, Icon},
    toast::{self, Toast},
};

const SCREENSHOT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const HOME: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::H);
const TURN_LEFT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::L);
const TURN_RIGHT: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::R);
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
    orientation: Orientation,
    /// Whether the simulator accepted input in the last frame.
    usable: bool,
    toast: Option<Toast>,
}

pub fn show(ui: &mut Ui, view: &mut View, remote: &Remote, open: &Simulator) -> Option<Action> {
    view.update(ui.ctx(), open);
    let udid = &open.device.udid;
    let online = matches!(remote.link, Link::Online { .. });
    let mut actions = Vec::new();
    egui::Panel::top("toolbar")
        .exact_size(TOOLBAR)
        .show(ui, |ui| {
            toolbar(ui, open, view.orientation, online, &mut actions)
        });
    egui::CentralPanel::default().show(ui, |ui| {
        let usable = online && matches!(open.phase, Phase::Streaming(_));
        view.device(ui, remote, udid, usable);
        let space = ui.available_rect_before_wrap();
        let (hovering, dropped) = ui.input(|input| {
            let dropped = input.raw.dropped_files.first();
            let dropped = dropped.map(|file| file.path().to_owned());
            (!input.raw.hovered_files.is_empty(), dropped)
        });
        if usable {
            actions.extend(dropped.map(|app| Action::Install(udid.clone(), app)));
        }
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
            Phase::Streaming(_) if hovering => overlay(ui, space, |ui| {
                ui.label(RichText::new("Drop the app to install it").strong());
                ui.weak("An .app folder, or a .zip, .tar.gz or .ipa file with one.");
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
    let action = actions.into_iter().next();
    if let Some(Action::Send(_, ClientMessage::Rotate(orientation))) = &action {
        view.turn(*orientation, ui.ctx());
    }
    action
}

fn toolbar(
    ui: &mut Ui,
    open: &Simulator,
    orientation: Orientation,
    online: bool,
    actions: &mut Vec<Action>,
) {
    let ready = online && matches!(open.phase, Phase::Streaming(_));
    let button = |ui: &mut Ui, actions: &mut Vec<_>, icon, name: &str, shortcut, message| {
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
            ui.set_max_width(ui.available_width() - 218.0);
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
            ui.spacing_mut().item_spacing.x = 4.0;
            button(
                ui,
                actions,
                Icon::Camera,
                "Screenshot",
                &SCREENSHOT,
                ClientMessage::Screenshot,
            );
            button(ui, actions, Icon::House, "Home", &HOME, ClientMessage::Home);
            for (icon, name, shortcut, to) in [
                (
                    Icon::TurnRight,
                    "Rotate right",
                    &TURN_RIGHT,
                    orientation.turned_right(),
                ),
                (
                    Icon::TurnLeft,
                    "Rotate left",
                    &TURN_LEFT,
                    orientation.turned_left(),
                ),
            ] {
                button(ui, actions, icon, name, shortcut, ClientMessage::Rotate(to));
            }
            installer(ui, open, ready, actions);
        });
    });
}

/// The button to install an app, or what is being installed.
fn installer(ui: &mut Ui, open: &Simulator, ready: bool, actions: &mut Vec<Action>) {
    if let Some(app) = &open.installing {
        let place = ui.allocate_ui(vec2(38.0, 34.0), |ui| {
            ui.centered_and_justified(theme::spinner);
        });
        place.response.on_hover_text(format!("Installing {app}…"));
        return;
    }
    let button = ui.add_enabled_ui(ready, |ui| {
        theme::icon_button(ui, Icon::Install, "Install an app")
    });
    Popup::menu(&button.inner).show(|ui| {
        for (text, pick) in [
            ("Choose an .app folder…", Pick::Folder),
            ("Choose a .zip, .tar.gz or .ipa…", Pick::Archive),
        ] {
            if ui.button(text).clicked() {
                actions.push(Action::Pick(open.device.udid.clone(), pick));
            }
        }
        ui.weak("Or drop it on this window.");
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
            orientation: Orientation::default(),
            usable: false,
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

    /// Turns the device, and with it the shape of the window.
    fn turn(&mut self, orientation: Orientation, context: &Context) {
        let same_shape = orientation.is_landscape() == self.orientation.is_landscape();
        self.orientation = orientation;
        let (window, maximized) = context.input(|input| {
            let viewport = input.viewport();
            (viewport.inner_rect, viewport.maximized)
        });
        if let Some(window) = window
            && !same_shape
            && maximized != Some(true)
        {
            let size = turned_window(window.size(), monitor_size(context));
            context.send_viewport_cmd(ViewportCommand::InnerSize(size));
        }
    }

    /// Draws the device and sends it the touches on its screen, the keys and the
    /// copied text.
    fn device(&mut self, ui: &mut Ui, remote: &Remote, udid: &str, usable: bool) {
        let Some(screen) = &self.screen else { return };
        let size = match screen.resolution_vec2() {
            size if self.orientation.is_landscape() => size.yx(),
            size => size,
        };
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
        if self.orientation == Orientation::Portrait {
            Image::from_texture(screen)
                .corner_radius((radius * scale).min(255.0) as u8)
                .paint_at(ui, place);
        } else {
            painter.add(turned_screen(
                screen,
                place,
                radius * scale,
                self.orientation,
            ));
        }

        let layer = ui.layer_id();
        let context = ui.ctx().clone();
        let covered = |at| !usable || context.layer_id_at(at).is_some_and(|top| top != layer);
        let events = ui.input(|input| input.events.clone());
        // It may have been turned off meanwhile, and then it starts in the usual position.
        if usable && !self.usable && self.orientation != Orientation::default() {
            remote.send(udid, ClientMessage::Rotate(self.orientation));
        }
        self.usable = usable;
        let touches = self
            .finger
            .touches(&events, place, self.orientation, covered);
        for touch in touches {
            remote.send(udid, touch);
        }
        for finger in self.finger.pair(place).into_iter().flatten() {
            let edge = Stroke::new(1.5, Color32::from_black_alpha(140));
            let fill = Color32::from_white_alpha(130);
            ui.painter().circle(finger, 13.0, fill, edge);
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

/// The screen turned a quarter or half of a turn, with round corners.
fn turned_screen(
    screen: &TextureHandle,
    place: Rect,
    radius: f32,
    orientation: Orientation,
) -> Mesh {
    let vertex = |pos: Pos2| {
        let on_screen = locate(pos, place).map(|seen| orientation.to_screen(seen));
        let uv = on_screen.map_or(Pos2::ZERO, |at| pos2(at.x() as f32, at.y() as f32));
        Vertex {
            pos,
            uv,
            color: Color32::WHITE,
        }
    };
    let edge = round_rect(place, radius);
    let count = edge.len() as u32;
    let mut mesh = Mesh::with_texture(screen.id());
    mesh.vertices.push(vertex(place.center()));
    mesh.vertices.extend(edge.into_iter().map(vertex));
    for i in 0..count {
        mesh.add_triangle(0, 1 + i, 1 + (i + 1) % count);
    }
    mesh
}

/// The points around a rectangle with round corners, clockwise.
fn round_rect(place: Rect, radius: f32) -> Vec<Pos2> {
    const STEPS: u8 = 12;
    let inner = place.shrink(radius.min(place.size().min_elem() / 2.0));
    let corners = [
        inner.right_bottom(),
        inner.left_bottom(),
        inner.left_top(),
        inner.right_top(),
    ];
    let mut points = Vec::new();
    for (corner, quarter) in corners.into_iter().zip(0_u8..) {
        points.extend((0..=STEPS).map(|step| {
            let turns = f32::from(quarter) + f32::from(step) / f32::from(STEPS);
            corner + radius * Vec2::angled(turns * std::f32::consts::FRAC_PI_2)
        }));
    }
    points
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

/// The size for a window after turning its device a quarter of a turn, which stays as large as it
/// was if the monitor allows it.
fn turned_window(window: Vec2, monitor: Vec2) -> Vec2 {
    let around = vec2(2.0 * MARGIN, TOOLBAR + 2.0 * MARGIN);
    let most = vec2(monitor.x * 0.9, monitor.y * 0.86) - around;
    let device = (window - around).max(Vec2::splat(1.0)).yx();
    let scale = (most / device).min_elem().min(1.0);
    (device * scale + around).max(vec2(340.0, 400.0))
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

    #[test]
    fn a_turned_window_shows_the_device_as_large_as_before() {
        let monitor = vec2(1920., 1080.);
        let window = vec2(428., 960.);
        let turned = turned_window(window, monitor);
        assert_eq!(turned, vec2(880. + 28., 400. + 80.));
        let back = turned_window(turned, monitor);
        assert!(back.x < window.x && (back.y - 928.8).abs() < 0.1, "{back}");
        let small = turned_window(window, vec2(800., 600.));
        assert!(small.x <= 720. && small.y <= 516., "{small}");
    }

    #[test]
    fn the_corners_of_a_turned_screen_stay_inside() {
        let place = Rect::from_min_max(pos2(10., 20.), pos2(210., 120.));
        let points = round_rect(place, 15.);
        assert!(
            points
                .iter()
                .all(|point| place.expand(0.01).contains(*point))
        );
        let around = Rect::from_points(&points);
        assert!((around.size() - place.size()).length() < 0.01);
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
