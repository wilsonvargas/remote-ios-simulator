//! Where the user chooses a Mac and signs in.

use eframe::egui::{self, Align, Id, Key, Layout, Modal, RichText, ScrollArea, TextEdit, Ui, vec2};

use super::Action;
use crate::{
    discovery::Host,
    remote::{Link, Remote, Scan},
    settings::{Recent, Settings},
    ssh::{DEFAULT_PORT, HostKeyQuestion, Login},
    theme,
};

const WIDTH: f32 = 380.0;

#[derive(Default)]
pub struct Form {
    host: String,
    user: String,
    password: String,
    /// The field to put the cursor in.
    focus: Option<Field>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Host,
    User,
    Password,
}

impl Form {
    /// Starts with the address given, which can include a user, or with the last Mac used.
    pub fn new(address: Option<String>, settings: &Settings) -> Self {
        let mut form = Self::default();
        match (address, settings.recent.first()) {
            (Some(address), _) => {
                form.host = address;
                form.split_user();
            }
            (None, Some(recent)) => form.fill(recent),
            (None, None) => {}
        }
        form.focus_first_empty();
        form
    }

    fn fill(&mut self, recent: &Recent) {
        self.host = show_address(&recent.host, recent.port);
        self.user.clone_from(&recent.user);
        self.password.clear();
        self.focus_first_empty();
    }

    /// Moves the user of `user@host` to its own field.
    fn split_user(&mut self) {
        if let Some((user, host)) = self.host.rsplit_once('@') {
            (self.user, self.host) = (user.trim().to_owned(), host.to_owned());
        }
    }

    fn focus_first_empty(&mut self) {
        self.focus = Some(if self.host.trim().is_empty() {
            Field::Host
        } else if self.user.trim().is_empty() {
            Field::User
        } else {
            Field::Password
        });
    }

    fn login(&mut self) -> Option<Login> {
        self.split_user();
        let (host, port) = parse_address(&self.host)?;
        let user = self.user.trim();
        (!user.is_empty()).then(|| Login {
            host,
            port,
            user: user.to_owned(),
            password: self.password.clone(),
        })
    }
}

/// Reads `host`, `host:port` or `[IPv6]:port`.
fn parse_address(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    if let Some((host, rest)) = text.strip_prefix('[').and_then(|text| text.split_once(']')) {
        let port = match rest.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None if rest.is_empty() => DEFAULT_PORT,
            None => return None,
        };
        return (!host.is_empty()).then(|| (host.to_owned(), port));
    }
    let (host, port) = match text.split_once(':') {
        // With more than one colon it is an IPv6 address.
        Some((host, port)) if !port.contains(':') => (host, port.parse().ok()?),
        _ => (text, DEFAULT_PORT),
    };
    let valid = !host.is_empty() && !host.contains(char::is_whitespace);
    valid.then(|| (host.to_owned(), port))
}

fn show_address(host: &str, port: u16) -> String {
    match (port, host.contains(':')) {
        (DEFAULT_PORT, _) => host.to_owned(),
        (_, true) => format!("[{host}]:{port}"),
        (_, false) => format!("{host}:{port}"),
    }
}

pub fn show(ui: &mut Ui, form: &mut Form, remote: &Remote, settings: &Settings) -> Option<Action> {
    let mut action = None;
    ScrollArea::vertical().show(ui, |ui| {
        theme::column(ui, WIDTH, |ui| {
            ui.add_space(28.0);
            ui.heading(RichText::new("Connect to your Mac").strong());
            ui.weak("Use its iOS Simulators from this computer.");
            ui.add_space(12.0);
            action = sign_in(ui, form, &remote.link);
            ui.add_space(16.0);
            if !settings.recent.is_empty() {
                action = action.take().or(recent(ui, form, &settings.recent));
                ui.add_space(16.0);
            }
            action = action.take().or(network(ui, form, &remote.scan));
            ui.add_space(24.0);
        });
    });
    if let Link::Connecting {
        login,
        question: Some(question),
        ..
    } = &remote.link
    {
        action = action.or(ask_trust(ui, &login.host, question));
    }
    action
}

fn sign_in(ui: &mut Ui, form: &mut Form, link: &Link) -> Option<Action> {
    let progress = match link {
        Link::Connecting {
            installing: true, ..
        } => Some("Installing the agent on the Mac…"),
        Link::Connecting { .. } => Some("Connecting…"),
        _ => None,
    };
    let mut submit = false;
    theme::card(ui)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add_enabled_ui(progress.is_none(), |ui| {
                let focus = form.focus.take();
                let mut field = |ui: &mut Ui, field, label: &str, text: &mut String, hint: &str| {
                    let label = ui.label(label);
                    let edit = TextEdit::singleline(text)
                        .password(field == Field::Password)
                        .hint_text(hint)
                        .margin(vec2(10.0, 8.0))
                        .desired_width(f32::INFINITY);
                    let response = ui.add(edit).labelled_by(label.id);
                    if focus == Some(field) {
                        response.request_focus();
                    }
                    submit |=
                        response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
                    ui.add_space(4.0);
                };
                field(
                    ui,
                    Field::Host,
                    "IP address or name",
                    &mut form.host,
                    "192.168.1.20",
                );
                field(ui, Field::User, "User on the Mac", &mut form.user, "ana");
                field(
                    ui,
                    Field::Password,
                    "Password",
                    &mut form.password,
                    "Empty to use your SSH key",
                );
            });
            let size = vec2(ui.available_width(), 38.0);
            if let Some(progress) = progress {
                let mut cancel = false;
                ui.horizontal(|ui| {
                    theme::spinner(ui);
                    ui.label(progress);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        cancel = ui.button("Cancel").clicked();
                    });
                });
                return cancel.then_some(Action::Disconnect);
            }
            let ready = form.login();
            let button = ui
                .add_enabled_ui(ready.is_some(), |ui| {
                    ui.add_sized(size, theme::primary("Connect"))
                })
                .inner;
            if let Link::Offline { error: Some(error) } = link {
                ui.add_space(4.0);
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
            if button.clicked() || submit {
                return ready.map(Action::Connect);
            }
            None
        })
        .inner
}

fn recent(ui: &mut Ui, form: &mut Form, recent: &[Recent]) -> Option<Action> {
    let mut action = None;
    ui.label(RichText::new("Recent").strong());
    for (index, mac) in recent.iter().enumerate() {
        ui.horizontal(|ui| {
            let name = format!("{} · {}", show_address(&mac.host, mac.port), mac.user);
            let width = ui.available_width() - 44.0;
            if ui
                .add(
                    egui::Button::new(name)
                        .min_size(vec2(width, 34.0))
                        .truncate(),
                )
                .clicked()
            {
                form.fill(mac);
            }
            if theme::icon_button(ui, theme::Icon::Cross, "Remove from this list").clicked() {
                action = Some(Action::Forget(index));
            }
        });
    }
    action
}

fn network(ui: &mut Ui, form: &mut Form, scan: &Scan) -> Option<Action> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("On your network").strong());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if scan.running {
                ui.weak("Searching…");
                theme::spinner(ui);
            } else if ui.button("Search").clicked() {
                action = Some(Action::Scan);
            }
        });
    });
    for host in &scan.hosts {
        let width = ui.available_width();
        let button = egui::Button::new(describe(host))
            .min_size(vec2(width, 34.0))
            .truncate();
        if ui.add(button).clicked() {
            form.host = host.address.to_string();
            form.focus_first_empty();
        }
    }
    if scan.hosts.is_empty() && !scan.running {
        ui.weak(
            "Finds the computers that accept remote logins. On the Mac, turn on Remote Login in \
             System Settings > General > Sharing.",
        );
    }
    action
}

fn describe(host: &Host) -> String {
    let name = match (&host.name, host.likely_mac) {
        (Some(name), _) => name.as_str(),
        (None, true) => "Possible Mac",
        (None, false) => "Other computer",
    };
    format!("{name} · {}", host.address)
}

fn ask_trust(ui: &mut Ui, host: &str, question: &HostKeyQuestion) -> Option<Action> {
    let frame = egui::Frame::window(ui.style());
    let modal = Modal::new(Id::unique("trust"))
        .frame(frame)
        .show(ui.ctx(), |ui| {
            ui.set_width(330.0);
            ui.label(RichText::new("Is this your Mac?").strong().size(18.0));
            ui.label(format!(
                "This is the first time this computer connects to {host}. Its fingerprint is:"
            ));
            ui.add(
                egui::Label::new(RichText::new(&question.fingerprint).monospace().size(12.0))
                    .wrap(),
            );
            ui.weak("To check it, run this on the Mac and compare:");
            ui.add(
                egui::Label::new(
                    RichText::new("ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub")
                        .monospace()
                        .size(12.0),
                )
                .wrap(),
            );
            ui.add_space(8.0);
            let mut answer = None;
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if ui.add(theme::primary("Trust and connect")).clicked() {
                    answer = Some(Action::Trust(true));
                }
                if ui.button("Cancel").clicked() {
                    answer = Some(Action::Trust(false));
                }
            });
            answer
        });
    modal.inner
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_addresses_with_and_without_a_port() {
        let address = |host: &str, port| Some((host.to_owned(), port));
        assert_eq!(parse_address(" 10.0.0.5 "), address("10.0.0.5", 22));
        assert_eq!(parse_address("mac.local:2222"), address("mac.local", 2222));
        assert_eq!(parse_address("fe80::1"), address("fe80::1", 22));
        assert_eq!(parse_address("[fe80::1]:2222"), address("fe80::1", 2222));
        assert_eq!(parse_address("[fe80::1]"), address("fe80::1", 22));
        for invalid in [
            "",
            "  ",
            ":22",
            "mac:ssh",
            "mac:99999",
            "my mac",
            "[]:22",
            "[a]b",
        ] {
            assert_eq!(parse_address(invalid), None, "{invalid}");
        }
        for (host, port) in [("mac", 22), ("mac", 2222), ("fe80::1", 22), ("fe80::1", 2)] {
            assert_eq!(
                parse_address(&show_address(host, port)),
                address(host, port)
            );
        }
    }

    #[test]
    fn the_user_can_be_part_of_the_address() {
        let mut form = Form::new(Some("ana@mac.local:2222".into()), &Settings::default());
        let login = form.login().unwrap();
        assert_eq!(
            (login.user.as_str(), login.host.as_str(), login.port),
            ("ana", "mac.local", 2222)
        );
        form.user.clear();
        assert!(form.login().is_none());
    }

    #[test]
    fn buttons_respond_to_a_click() {
        use egui::{Event, Modifiers, PointerButton, RawInput, Rect, pos2};
        let context = egui::Context::default();
        theme::apply(&context);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let options = crate::remote::Options {
            agent: String::new(),
            bundled_agent: None,
            max_height: 1,
            screenshots: "".into(),
            known_hosts: "".into(),
            video: None,
        };
        let remote = Remote::new(
            runtime.handle().clone(),
            options,
            std::sync::Arc::new(context.clone()),
        );
        let settings = Settings::default();
        let mut form = Form::new(None, &settings);
        let mut frame = |events: Vec<Event>| {
            let mut action = None;
            let input = RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0., 0.), vec2(460., 720.))),
                events,
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    action = show(ui, &mut form, &remote, &settings);
                });
            });
            output.textures_delta.clear();
            action
        };
        for _ in 0..3 {
            frame(vec![]);
        }
        let mut found = false;
        for y in (380..560).step_by(8) {
            let pos = pos2(395., y as f32);
            let button = |pressed| Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::default(),
            };
            found |= frame(vec![Event::PointerMoved(pos), button(true)]).is_some();
            found |= matches!(frame(vec![button(false)]), Some(Action::Scan));
            frame(vec![]);
        }
        assert!(found);
    }
}
