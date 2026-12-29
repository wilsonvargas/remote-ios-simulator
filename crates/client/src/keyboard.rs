//! Turns keyboard input into the keys of a keyboard connected to the simulator.

use std::collections::BTreeSet;

use eframe::egui::{Event, EventFilter, Id, Key, Rect, Sense, Ui};
use rsim_protocol::wire::ClientMessage;

const LEFT_COMMAND: u8 = 0xE3;
const RIGHT_COMMAND: u8 = 0xE7;

/// The keys that are down in the simulator.
#[derive(Default)]
pub struct Keyboard {
    held: BTreeSet<u8>,
}

impl Keyboard {
    /// Returns the keys for the input of one window frame.
    pub fn keys(&mut self, events: &[Event]) -> Vec<ClientMessage> {
        let mut keys = Vec::new();
        for event in events {
            match event {
                Event::Key {
                    physical_key: Some(key),
                    pressed,
                    ..
                } => {
                    let Some(usage) = usage(*key) else { continue };
                    // The simulator repeats the keys that stay down by itself.
                    let changed = if *pressed {
                        self.held.insert(usage)
                    } else {
                        self.held.remove(&usage)
                    };
                    if changed {
                        keys.push(message(usage, *pressed));
                    }
                }
                // These arrive instead of the key that was pressed. Pasting only does if this
                // computer has something to paste, although the simulator may have its own content.
                Event::Cut => self.tap(Key::X, &mut keys),
                Event::Copy => self.tap(Key::C, &mut keys),
                Event::Paste(_) | Event::PasteImage(_) => self.tap(Key::V, &mut keys),
                // The releases will not arrive if the window is not active.
                Event::WindowFocused(false) => keys.extend(self.release()),
                _ => {}
            }
        }
        keys
    }

    /// Lets go of every key.
    pub fn release(&mut self) -> Vec<ClientMessage> {
        let held = std::mem::take(&mut self.held);
        held.into_iter()
            .map(|usage| message(usage, false))
            .collect()
    }

    /// Without Command it would write the letter, for example with Shift+Delete, which also cuts.
    fn tap(&self, key: Key, keys: &mut Vec<ClientMessage>) {
        let command = self.held.contains(&LEFT_COMMAND) || self.held.contains(&RIGHT_COMMAND);
        if command && let Some(usage) = usage(key) {
            keys.extend([message(usage, true), message(usage, false)]);
        }
    }
}

/// Takes the keyboard input of the window, so that its own buttons do not react to it.
pub fn take_events(ui: &Ui, id: Id, place: Rect) -> Vec<Event> {
    let response = ui.interact(place, id, Sense::focusable_noninteractive());
    if !response.has_focus() {
        response.request_focus();
    }
    let everything = EventFilter {
        tab: true,
        horizontal_arrows: true,
        vertical_arrows: true,
        escape: true,
    };
    ui.memory_mut(|memory| memory.set_focus_lock_filter(id, everything));
    ui.input_mut(|input| {
        let events = input.events.clone();
        input
            .events
            .retain(|event| !matches!(event, Event::Key { .. }));
        events
    })
}

fn message(usage: u8, pressed: bool) -> ClientMessage {
    ClientMessage::Key { usage, pressed }
}

/// The number of a key in the keyboard page of the USB HID usage tables.
fn usage(key: Key) -> Option<u8> {
    Some(match key {
        Key::A => 0x04,
        Key::B => 0x05,
        Key::C => 0x06,
        Key::D => 0x07,
        Key::E => 0x08,
        Key::F => 0x09,
        Key::G => 0x0A,
        Key::H => 0x0B,
        Key::I => 0x0C,
        Key::J => 0x0D,
        Key::K => 0x0E,
        Key::L => 0x0F,
        Key::M => 0x10,
        Key::N => 0x11,
        Key::O => 0x12,
        Key::P => 0x13,
        Key::Q => 0x14,
        Key::R => 0x15,
        Key::S => 0x16,
        Key::T => 0x17,
        Key::U => 0x18,
        Key::V => 0x19,
        Key::W => 0x1A,
        Key::X => 0x1B,
        Key::Y => 0x1C,
        Key::Z => 0x1D,
        Key::Num1 => 0x1E,
        Key::Num2 => 0x1F,
        Key::Num3 => 0x20,
        Key::Num4 => 0x21,
        Key::Num5 => 0x22,
        Key::Num6 => 0x23,
        Key::Num7 => 0x24,
        Key::Num8 => 0x25,
        Key::Num9 => 0x26,
        Key::Num0 => 0x27,
        Key::Enter => 0x28,
        Key::Escape => 0x29,
        Key::Backspace => 0x2A,
        Key::Tab => 0x2B,
        Key::Space => 0x2C,
        Key::Minus => 0x2D,
        Key::Equals => 0x2E,
        Key::OpenBracket => 0x2F,
        Key::CloseBracket => 0x30,
        Key::Backslash => 0x31,
        Key::Semicolon => 0x33,
        Key::Quote => 0x34,
        Key::Backtick => 0x35,
        Key::Comma => 0x36,
        Key::Period => 0x37,
        Key::Slash => 0x38,
        Key::CapsLock => 0x39,
        Key::F1 => 0x3A,
        Key::F2 => 0x3B,
        Key::F3 => 0x3C,
        Key::F4 => 0x3D,
        Key::F5 => 0x3E,
        Key::F6 => 0x3F,
        Key::F7 => 0x40,
        Key::F8 => 0x41,
        Key::F9 => 0x42,
        Key::F10 => 0x43,
        Key::F11 => 0x44,
        Key::F12 => 0x45,
        Key::Insert => 0x49,
        Key::Home => 0x4A,
        Key::PageUp => 0x4B,
        Key::Delete => 0x4C,
        Key::End => 0x4D,
        Key::PageDown => 0x4E,
        Key::ArrowRight => 0x4F,
        Key::ArrowLeft => 0x50,
        Key::ArrowDown => 0x51,
        Key::ArrowUp => 0x52,
        // As a physical key it is the one in the numeric keypad.
        Key::Plus => 0x57,
        Key::IntlBackslash => 0x64,
        Key::ShiftLeft => 0xE1,
        Key::AltLeft => 0xE2,
        Key::ShiftRight => 0xE5,
        Key::AltRight => 0xE6,
        // Shortcuts use Command on iOS, and the Windows key belongs to the system.
        Key::ControlLeft => LEFT_COMMAND,
        Key::ControlRight => RIGHT_COMMAND,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{self, Modifiers, RawInput, pos2, vec2};

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::default(),
        }
    }

    #[test]
    fn keys_follow_their_position_and_do_not_repeat() {
        // The key with ñ on a Spanish keyboard.
        let press = Event::Key {
            key: Key::Semicolon,
            physical_key: Some(Key::Semicolon),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        // The A of a French keyboard, which is where others have the Q.
        let french = Event::Key {
            key: Key::A,
            physical_key: Some(Key::Q),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::default(),
        };
        let events = [
            press.clone(),
            press,
            Event::Text("ñ".into()),
            key(Key::Semicolon, false),
            french,
        ];
        assert_eq!(
            Keyboard::default().keys(&events),
            [
                message(0x33, true),
                message(0x33, false),
                message(0x14, true)
            ]
        );
    }

    #[test]
    fn a_release_without_its_press_is_ignored() {
        // What remains of a shortcut of the app.
        assert_eq!(Keyboard::default().keys(&[key(Key::S, false)]), []);
    }

    #[test]
    fn control_is_command_and_the_clipboard_works() {
        let mut keyboard = Keyboard::default();
        let events = [
            key(Key::ControlLeft, true),
            Event::Paste("text".into()),
            key(Key::V, false),
            key(Key::ControlLeft, false),
        ];
        assert_eq!(
            keyboard.keys(&events),
            [
                message(LEFT_COMMAND, true),
                message(0x19, true),
                message(0x19, false),
                message(LEFT_COMMAND, false)
            ]
        );
        assert_eq!(keyboard.keys(&[Event::Cut]), []);
    }

    #[test]
    fn losing_focus_releases_every_key() {
        let mut keyboard = Keyboard::default();
        keyboard.keys(&[key(Key::AltLeft, true), key(Key::A, true)]);
        assert_eq!(
            keyboard.keys(&[Event::WindowFocused(false), key(Key::A, false)]),
            [message(0x04, false), message(0xE2, false)]
        );
    }

    #[test]
    fn the_buttons_of_the_window_do_not_react_to_the_keys() {
        let context = egui::Context::default();
        let place = Rect::from_min_size(pos2(0., 100.), vec2(200., 200.));
        let mut clicked = false;
        let mut taken = 0;
        let mut frame = |events: Vec<Event>| {
            let input = RawInput {
                events,
                ..Default::default()
            };
            let mut output = context.run_ui(input, |ui| {
                clicked |= ui.button("Home").clicked();
                taken += take_events(ui, Id::unique("keyboard"), place).len();
            });
            output.textures_delta.clear();
        };
        frame(vec![]);
        frame(vec![]);
        for pressed in [Key::Tab, Key::Escape, Key::ArrowUp, Key::Space, Key::Enter] {
            frame(vec![key(pressed, true)]);
            frame(vec![key(pressed, false)]);
        }
        assert_eq!(taken, 10);
        assert!(!clicked);
    }
}
