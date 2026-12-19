//! Turns mouse input into touches.

use eframe::egui::{Event, PointerButton, Pos2, Rect};
use rsim_protocol::{Point, TouchPhase, wire::ClientMessage};

/// The finger that the left mouse button controls.
#[derive(Default)]
pub struct Finger {
    /// Where it is, while it is down.
    at: Option<Point>,
}

impl Finger {
    /// Returns the touches for the input of one window frame. `screen` is where the simulator's
    /// screen is drawn. A touch only begins there when nothing covers it.
    pub fn touches(
        &mut self,
        events: &[Event],
        screen: Rect,
        covered: impl Fn(Pos2) -> bool,
    ) -> Vec<ClientMessage> {
        let mut touches: Vec<(TouchPhase, Point)> = Vec::new();
        for event in events {
            let Some(touch) = self.touch(event, screen, &covered) else {
                continue;
            };
            match touches.last_mut() {
                // A mouse can report many positions per frame, and only the last one matters.
                Some(last) if last.0 == TouchPhase::Moved && touch.0 == TouchPhase::Moved => {
                    *last = touch;
                }
                _ => touches.push(touch),
            }
        }
        touches
            .into_iter()
            .map(|(phase, at)| ClientMessage::Touch { phase, at })
            .collect()
    }

    fn touch(
        &mut self,
        event: &Event,
        screen: Rect,
        covered: impl Fn(Pos2) -> bool,
    ) -> Option<(TouchPhase, Point)> {
        match *event {
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: true,
                ..
            } if screen.contains(pos) && self.at.is_none() && !covered(pos) => {
                let at = locate(pos, screen)?;
                self.at = Some(at);
                Some((TouchPhase::Began, at))
            }
            Event::PointerMoved(pos) => {
                let last = self.at?;
                // A drag that leaves the screen continues along its edge.
                let at = locate(pos, screen)?;
                self.at = Some(at);
                (at != last).then_some((TouchPhase::Moved, at))
            }
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed: false,
                ..
            } => {
                let last = self.at.take()?;
                Some((TouchPhase::Ended, locate(pos, screen).unwrap_or(last)))
            }
            // The release will not arrive if the window is not active.
            Event::WindowFocused(false) => self.at.take().map(|at| (TouchPhase::Ended, at)),
            _ => None,
        }
    }
}

/// The position within the screen, or the closest one if it is outside.
fn locate(pos: Pos2, screen: Rect) -> Option<Point> {
    let ratio = |value: f32, start: f32, size: f32| f64::from((value - start) / size).clamp(0., 1.);
    Point::new(
        ratio(pos.x, screen.left(), screen.width()),
        ratio(pos.y, screen.top(), screen.height()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Modifiers, pos2};

    fn button(x: f32, y: f32, pressed: bool) -> Event {
        Event::PointerButton {
            pos: pos2(x, y),
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::default(),
        }
    }

    fn moved(x: f32, y: f32) -> Event {
        Event::PointerMoved(pos2(x, y))
    }

    fn touch(phase: TouchPhase, x: f64, y: f64) -> ClientMessage {
        let at = Point::new(x, y).unwrap();
        ClientMessage::Touch { phase, at }
    }

    fn nothing(_: Pos2) -> bool {
        false
    }

    /// A screen of 100 by 200 at (10, 20).
    fn screen() -> Rect {
        Rect::from_min_max(pos2(10., 20.), pos2(110., 220.))
    }

    #[test]
    fn a_click_within_one_frame_is_a_tap() {
        let events = [button(60., 120., true), button(60., 120., false)];
        assert_eq!(
            Finger::default().touches(&events, screen(), nothing),
            [
                touch(TouchPhase::Began, 0.5, 0.5),
                touch(TouchPhase::Ended, 0.5, 0.5)
            ]
        );
    }

    #[test]
    fn a_drag_keeps_the_last_position_and_stays_on_the_screen() {
        let mut finger = Finger::default();
        let events = [button(60., 120., true), moved(70., 120.), moved(85., 170.)];
        assert_eq!(
            finger.touches(&events, screen(), nothing),
            [
                touch(TouchPhase::Began, 0.5, 0.5),
                touch(TouchPhase::Moved, 0.75, 0.75)
            ]
        );
        assert_eq!(
            finger.touches(
                &[moved(500., -50.), button(500., -50., false)],
                screen(),
                nothing
            ),
            [
                touch(TouchPhase::Moved, 1., 0.),
                touch(TouchPhase::Ended, 1., 0.)
            ]
        );
    }

    #[test]
    fn input_outside_a_touch_is_ignored() {
        let events = [
            moved(60., 120.),
            button(0., 0., true),
            moved(60., 120.),
            button(60., 120., false),
        ];
        assert_eq!(Finger::default().touches(&events, screen(), nothing), []);
    }

    #[test]
    fn a_click_on_something_above_the_screen_is_not_a_touch() {
        let events = [button(60., 120., true), button(60., 120., false)];
        assert_eq!(Finger::default().touches(&events, screen(), |_| true), []);
    }

    #[test]
    fn losing_focus_lifts_the_finger() {
        let mut finger = Finger::default();
        finger.touches(&[button(60., 120., true)], screen(), nothing);
        let events = [Event::WindowFocused(false), button(60., 120., false)];
        assert_eq!(
            finger.touches(&events, screen(), nothing),
            [touch(TouchPhase::Ended, 0.5, 0.5)]
        );
    }
}
