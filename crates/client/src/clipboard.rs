//! Takes the text that was copied on this computer to the simulator.

use eframe::egui::Event;
use rsim_protocol::wire::ClientMessage;

/// A larger text would hold back the touches and the keys for too long.
const MAX_LENGTH: usize = 1024 * 1024;

#[derive(Default)]
pub struct Clipboard {
    /// Whether the window was in use in the last frame.
    active: bool,
    /// The last text that was seen. It is sent only once, because after that the simulator may
    /// have copied something else, which is what pasting has to use.
    seen: Option<String>,
}

impl Clipboard {
    /// Whether to read the clipboard, because the window just started to be in use.
    pub fn should_read(&mut self, active: bool) -> bool {
        !std::mem::replace(&mut self.active, active) && active
    }

    /// Returns the text to send for the input of one window frame, or why it is not possible.
    pub fn text(&mut self, events: &[Event]) -> Result<Option<ClientMessage>, String> {
        let pasted = events.iter().rev().find_map(|event| match event {
            Event::Paste(text) => Some(text),
            _ => None,
        });
        let Some(text) = pasted.filter(|text| self.seen.as_ref() != Some(text)) else {
            return Ok(None);
        };
        self.seen = Some(text.clone());
        if text.len() > MAX_LENGTH {
            return Err("The copied text is too long for the simulator".into());
        }
        Ok(Some(ClientMessage::Clipboard(text.clone())))
    }

    /// Forgets what was sent, because the simulator may not have it.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paste(text: &str) -> [Event; 1] {
        [Event::Paste(text.into())]
    }

    fn message(text: &str) -> Result<Option<ClientMessage>, String> {
        Ok(Some(ClientMessage::Clipboard(text.into())))
    }

    #[test]
    fn a_text_is_sent_again_only_if_another_was_copied() {
        let mut clipboard = Clipboard::default();
        assert_eq!(clipboard.text(&[Event::Copy]), Ok(None));
        assert_eq!(clipboard.text(&paste("ñ")), message("ñ"));
        assert_eq!(clipboard.text(&paste("ñ")), Ok(None));
        assert_eq!(clipboard.text(&paste("other")), message("other"));
        clipboard.reset();
        assert_eq!(clipboard.text(&paste("other")), message("other"));
    }

    #[test]
    fn it_is_read_when_the_window_starts_to_be_in_use() {
        let mut clipboard = Clipboard::default();
        let read = [false, true, true, false, true].map(|active| clipboard.should_read(active));
        assert_eq!(read, [false, true, false, false, true]);
    }

    #[test]
    fn a_text_that_is_too_long_is_reported_once() {
        let mut clipboard = Clipboard::default();
        let long = paste(&"a".repeat(MAX_LENGTH + 1));
        assert!(clipboard.text(&long).is_err());
        assert_eq!(clipboard.text(&long), Ok(None));
    }
}
