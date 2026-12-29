//! Short messages over the bottom of a window.

use std::{
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

use eframe::egui::{Align2, Area, Context, Id, Label, Order, RichText, vec2};

use crate::{stream::Notice, theme};

pub struct Toast {
    notice: Notice,
    until: Instant,
}

impl Toast {
    pub fn new(notice: Notice) -> Self {
        let seconds = match notice {
            Notice::Saved(_) | Notice::Installed(_) => 4,
            Notice::Problem(_) => 9,
        };
        Self {
            notice,
            until: Instant::now() + Duration::from_secs(seconds),
        }
    }
}

/// Shows a message in the current window until its time ends or the user closes it.
pub fn show(current: &mut Option<Toast>, context: &Context) {
    let Some(toast) = &current else { return };
    let left = toast.until.saturating_duration_since(Instant::now());
    let mut close = left.is_zero();
    context.request_repaint_after(left);
    Area::new(Id::unique("toast"))
        .order(Order::Foreground)
        .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -18.0))
        .show(context, |ui| {
            let card = theme::card(ui).shadow(ui.visuals().popup_shadow);
            card.show(ui, |ui| {
                ui.horizontal(|ui| {
                    match &toast.notice {
                        Notice::Saved(path) => {
                            ui.label("Screenshot saved")
                                .on_hover_text(path.display().to_string());
                            if ui.button("Show").clicked() {
                                reveal(path);
                                close = true;
                            }
                        }
                        Notice::Installed(name) => {
                            ui.label(format!("{name} was installed"));
                        }
                        Notice::Problem(text) => {
                            let text = RichText::new(text).color(ui.visuals().error_fg_color);
                            ui.add_sized(vec2(240.0, 0.0), Label::new(text).wrap());
                        }
                    }
                    close |= theme::icon_button(ui, theme::Icon::Cross, "Close").clicked();
                });
            });
        });
    if close {
        *current = None;
    }
}

/// Shows a file in the file manager.
#[cfg(windows)]
fn reveal(path: &Path) {
    use std::os::windows::process::CommandExt;

    // Explorer does not follow the usual rules for quotes. If it fails, the notice has the path.
    let _ = Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

/// Shows the folder of a file in the file manager.
#[cfg(not(windows))]
fn reveal(path: &Path) {
    // If it fails, the notice has the path.
    if let Some(folder) = path.parent() {
        let _ = Command::new("xdg-open").arg(folder).spawn();
    }
}
