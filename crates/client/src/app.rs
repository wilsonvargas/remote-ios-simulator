//! The windows: the main one, to connect and choose simulators, and one for each open simulator.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use eframe::egui::{
    self, Context, IconData, Id, Modal, Ui, Vec2, ViewportBuilder, ViewportCommand, vec2,
};

use crate::{
    remote::{Link, Remote, window_of},
    settings::Settings,
    theme,
    toast::{self, Toast},
    views::{Action, connect, devices, simulator},
};

pub const WINDOW: Vec2 = vec2(460.0, 720.0);

/// Each window draws itself when it needs to, so they share what they show.
pub struct App(Arc<Mutex<State>>);

struct State {
    icon: Arc<IconData>,
    remote: Remote,
    settings: Settings,
    form: connect::Form,
    search: String,
    /// The windows of the open simulators, by their identifier.
    simulators: HashMap<String, simulator::View>,
    toast: Option<Toast>,
    /// Whether the current Mac is already in the recent ones.
    remembered: bool,
    /// Whether the app ends once the simulators are off.
    closing: bool,
}

impl App {
    pub fn new(
        context: &Context,
        remote: Remote,
        settings: Settings,
        host: Option<String>,
        icon: Arc<IconData>,
    ) -> Self {
        theme::apply(context);
        Self(Arc::new(Mutex::new(State {
            icon,
            remote,
            form: connect::Form::new(host, &settings),
            settings,
            search: String::new(),
            simulators: HashMap::new(),
            toast: None,
            remembered: false,
            closing: false,
        })))
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let windows = {
            let mut state = lock(&self.0);
            state.main_window(ui);
            state.simulator_windows()
        };
        for (udid, window) in windows {
            let state = Arc::clone(&self.0);
            let id = window_of(&udid);
            ui.ctx().show_viewport_deferred(id, window, move |ui, _| {
                lock(&state).simulator_window(ui, &udid);
            });
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        lock(&self.0).remote.disconnect();
    }
}

impl State {
    fn main_window(&mut self, ui: &mut Ui) {
        let context = ui.ctx().clone();
        self.remote.update();
        if let Some(notice) = self.remote.take_notices().pop() {
            self.toast = Some(Toast::new(notice));
        }
        self.remember();
        self.handle_close(&context);

        // While it recovers a connection, what was visible stays there.
        let connected = match &self.remote.link {
            Link::Online { .. } => true,
            Link::Connecting { again, .. } => *again,
            Link::Offline { .. } => false,
        };
        let panel = egui::CentralPanel::default().show(ui, |ui| {
            if connected {
                devices::show(ui, &self.remote, &mut self.search)
            } else {
                connect::show(ui, &mut self.form, &self.remote, &self.settings)
            }
        });
        if let Some(action) = panel.inner {
            self.act(action, &context);
        }
        toast::show(&mut self.toast, &context);
    }

    /// The windows that have to exist, with the identifier of their simulator.
    fn simulator_windows(&mut self) -> Vec<(String, ViewportBuilder)> {
        let remote = &self.remote;
        self.simulators
            .retain(|udid, _| remote.simulator(udid).is_some());
        let window = |(udid, view): (&String, &simulator::View)| {
            let name = &remote.simulator(udid)?.device.name;
            let window = ViewportBuilder::default()
                .with_title(name)
                .with_icon(self.icon.clone())
                .with_inner_size(view.size)
                .with_min_inner_size([240.0, 320.0]);
            Some((udid.clone(), window))
        };
        self.simulators.iter().filter_map(window).collect()
    }

    fn simulator_window(&mut self, ui: &mut Ui, udid: &str) {
        self.remote.update();
        if ui.input(|input| input.viewport().close_requested()) {
            self.act(Action::ShutDown(udid.to_owned()), ui.ctx());
        }
        // The main window removes this one the next time it is drawn.
        let Some(view) = self.simulators.get_mut(udid) else {
            return;
        };
        if let Some(notice) = self.remote.take_notice_of(udid) {
            view.tell(notice);
        }
        let Some(open) = self.remote.simulator(udid) else {
            return;
        };
        if let Some(action) = simulator::show(ui, view, &self.remote, open) {
            self.act(action, ui.ctx());
        }
    }

    fn act(&mut self, action: Action, context: &Context) {
        match action {
            Action::Connect(login) => {
                self.remembered = false;
                self.remote.connect(login);
            }
            Action::Disconnect => self.remote.leave(),
            Action::Trust(trusted) => self.remote.answer(trusted),
            Action::Scan => self.remote.start_scan(),
            Action::Forget(index) => self.settings.forget(index),
            Action::Open(device) if self.remote.simulator(&device.udid).is_some() => {
                let window = window_of(&device.udid);
                context.send_viewport_cmd_to(window, ViewportCommand::Minimized(false));
                context.send_viewport_cmd_to(window, ViewportCommand::Focus);
            }
            Action::Open(device) => {
                let view = simulator::View::new(&device, simulator::monitor_size(context));
                self.simulators.insert(device.udid.clone(), view);
                self.remote.open(device);
            }
            Action::ShutDown(udid) => self.remote.shut_down(udid),
            Action::Retry(udid) => self.remote.retry(udid),
            Action::Send(udid, message) => self.remote.send(&udid, message),
            Action::Install(udid, app) => self.remote.install(&udid, app),
            Action::Pick(udid, pick) => self.remote.pick(udid, pick),
        }
        self.remote.wake();
    }

    /// Remembers a Mac once it has shown that it works.
    fn remember(&mut self) {
        if let Link::Online { login, .. } = &self.remote.link
            && self.remote.devices.is_some()
            && !self.remembered
        {
            self.settings.remember(login);
            self.remembered = true;
        }
    }

    /// Turns the simulators off before the app ends.
    fn handle_close(&mut self, context: &Context) {
        let requested = context.input(|input| input.viewport().close_requested());
        // Asking again closes it without waiting.
        if requested && !self.closing {
            self.remote.leave();
            if self.remote.is_leaving() {
                context.send_viewport_cmd(ViewportCommand::CancelClose);
                self.closing = true;
            }
        }
        if !self.remote.is_leaving() {
            if self.closing {
                context.send_viewport_cmd(ViewportCommand::Close);
            }
            return;
        }
        context.request_repaint_after(Duration::from_millis(200));
        let frame = egui::Frame::window(&context.global_style());
        let modal = Modal::new(Id::unique("leaving")).frame(frame);
        modal.show(context, |ui| {
            ui.horizontal(|ui| {
                theme::spinner(ui);
                ui.label("Turning the simulators off…");
            });
        });
    }
}
