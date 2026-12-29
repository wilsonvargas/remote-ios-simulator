//! Turns mouse input into touches.

use eframe::egui::{Event, Modifiers, PointerButton, Pos2, Rect, lerp, pos2};
use rsim_protocol::{Orientation, Point, TouchPhase, wire::ClientMessage};

/// How far apart two fingers that move together are, as a part of the shortest side.
const APART: f32 = 0.2;

/// The finger that the left mouse button controls, or the two of the right one.
#[derive(Default)]
pub struct Finger {
    touch: Option<Touch>,
}

/// A touch that has not ended. The points are the ones that the user sees, however the device is
/// turned.
#[derive(Clone, Copy, PartialEq)]
struct Touch {
    button: PointerButton,
    at: Point,
    second: Second,
}

#[derive(Clone, Copy, PartialEq)]
enum Second {
    None,
    /// At the same distance from the center, on the opposite side. It pinches and turns.
    Opposite,
    /// Next to the first one.
    Beside,
}

impl Touch {
    fn new(button: PointerButton, modifiers: Modifiers, at: Point) -> Option<Self> {
        let second = match button {
            // The Simulator app uses this key.
            PointerButton::Primary if !modifiers.alt => Second::None,
            PointerButton::Primary | PointerButton::Secondary if modifiers.shift => Second::Beside,
            PointerButton::Primary | PointerButton::Secondary => Second::Opposite,
            _ => return None,
        };
        Some(Self { button, at, second })
    }

    fn fingers(self, screen: Rect) -> (Point, Option<Point>) {
        let (x, y) = (self.at.x(), self.at.y());
        match self.second {
            Second::None => (self.at, None),
            Second::Opposite => (self.at, Point::new(1.0 - x, 1.0 - y)),
            Second::Beside => {
                let apart = APART * screen.size().min_elem() / screen.width();
                let x = x.min(1.0 - f64::from(apart));
                let first = Point::new(x, y).unwrap_or(self.at);
                (first, Point::new(x + f64::from(apart), y))
            }
        }
    }
}

impl Finger {
    /// Where to show the fingers, when there are two.
    pub fn pair(&self, screen: Rect) -> Option<[Pos2; 2]> {
        let (first, second) = self.touch?.fingers(screen);
        let place = |at: Point| {
            pos2(
                lerp(screen.x_range(), at.x() as f32),
                lerp(screen.y_range(), at.y() as f32),
            )
        };
        Some([place(first), place(second?)])
    }

    /// Returns the touches for the input of one window frame. `screen` is where the simulator's
    /// screen is drawn, turned as `orientation` says. A touch only begins there when nothing
    /// covers it.
    pub fn touches(
        &mut self,
        events: &[Event],
        screen: Rect,
        orientation: Orientation,
        covered: impl Fn(Pos2) -> bool,
    ) -> Vec<ClientMessage> {
        let mut touches: Vec<(TouchPhase, Touch)> = Vec::new();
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
            .map(|(phase, touch)| {
                let (at, second) = touch.fingers(screen);
                ClientMessage::Touch {
                    phase,
                    at: orientation.to_screen(at),
                    second: second.map(|at| orientation.to_screen(at)),
                }
            })
            .collect()
    }

    fn touch(
        &mut self,
        event: &Event,
        screen: Rect,
        covered: impl Fn(Pos2) -> bool,
    ) -> Option<(TouchPhase, Touch)> {
        match *event {
            Event::PointerButton {
                pos,
                button,
                pressed: true,
                modifiers,
            } if screen.contains(pos) && self.touch.is_none() && !covered(pos) => {
                self.touch = Touch::new(button, modifiers, locate(pos, screen)?);
                Some((TouchPhase::Began, self.touch?))
            }
            Event::PointerMoved(pos) => {
                let last = self.touch?;
                // A drag that leaves the screen continues along its edge.
                let at = locate(pos, screen)?;
                let touch = Touch { at, ..last };
                self.touch = Some(touch);
                (touch != last).then_some((TouchPhase::Moved, touch))
            }
            Event::PointerButton {
                pos,
                button,
                pressed: false,
                ..
            } if self.touch.is_some_and(|touch| touch.button == button) => {
                let last = self.touch.take()?;
                let at = locate(pos, screen).unwrap_or(last.at);
                Some((TouchPhase::Ended, Touch { at, ..last }))
            }
            // The release will not arrive if the window is not active.
            Event::WindowFocused(false) => {
                self.touch.take().map(|touch| (TouchPhase::Ended, touch))
            }
            _ => None,
        }
    }
}

/// The position within the screen, or the closest one if it is outside.
pub fn locate(pos: Pos2, screen: Rect) -> Option<Point> {
    let ratio = |value: f32, start: f32, size: f32| f64::from((value - start) / size).clamp(0., 1.);
    Point::new(
        ratio(pos.x, screen.left(), screen.width()),
        ratio(pos.y, screen.top(), screen.height()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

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
        ClientMessage::Touch {
            phase,
            at,
            second: None,
        }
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
            Finger::default().touches(&events, screen(), Orientation::Portrait, nothing),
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
            finger.touches(&events, screen(), Orientation::Portrait, nothing),
            [
                touch(TouchPhase::Began, 0.5, 0.5),
                touch(TouchPhase::Moved, 0.75, 0.75)
            ]
        );
        assert_eq!(
            finger.touches(
                &[moved(500., -50.), button(500., -50., false)],
                screen(),
                Orientation::Portrait,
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
        assert_eq!(
            Finger::default().touches(&events, screen(), Orientation::Portrait, nothing),
            []
        );
    }

    #[test]
    fn a_click_on_something_above_the_screen_is_not_a_touch() {
        let events = [button(60., 120., true), button(60., 120., false)];
        assert_eq!(
            Finger::default().touches(&events, screen(), Orientation::Portrait, |_| true),
            []
        );
    }

    #[test]
    fn the_right_button_moves_two_fingers() {
        let press = |button, modifiers, pressed| Event::PointerButton {
            pos: pos2(30., 60.),
            button,
            pressed,
            modifiers,
        };
        let sent = |events: &[Event], orientation| {
            let mut finger = Finger::default();
            let touches = finger.touches(events, screen(), orientation, nothing);
            let pair = finger.pair(screen()).is_some();
            let points = touches.into_iter().map(|touch| match touch {
                ClientMessage::Touch { at, second, .. } => {
                    [at, second.unwrap()].map(|at| [at.x(), at.y()].map(|v| (v * 100.).round()))
                }
                other => panic!("{other:?}"),
            });
            (points.collect::<Vec<_>>(), pair)
        };
        let right = PointerButton::Secondary;
        let pinch = [press(right, Modifiers::NONE, true), moved(35., 70.)];
        assert_eq!(
            sent(&pinch, Orientation::Portrait),
            (
                vec![[[20., 20.], [80., 80.]], [[25., 25.], [75., 75.]]],
                true
            )
        );
        assert_eq!(
            sent(&pinch[..1], Orientation::LandscapeLeft),
            (vec![[[80., 20.], [20., 80.]]], true)
        );
        // The other button does not end it.
        let mut both = pinch.to_vec();
        both.push(press(PointerButton::Primary, Modifiers::NONE, false));
        assert_eq!(sent(&both, Orientation::Portrait).0.len(), 2);
        both.push(press(right, Modifiers::NONE, false));
        assert!(!sent(&both, Orientation::Portrait).1);

        let alt = press(PointerButton::Primary, Modifiers::ALT, true);
        assert_eq!(
            sent(&[alt], Orientation::Portrait).0,
            [[[20., 20.], [80., 80.]]]
        );
        let beside = [press(right, Modifiers::SHIFT, true), moved(110., 60.)];
        assert_eq!(
            sent(&beside, Orientation::Portrait).0,
            [[[20., 20.], [40., 20.]], [[80., 20.], [100., 20.]]]
        );
    }

    #[test]
    fn losing_focus_lifts_the_finger() {
        let mut finger = Finger::default();
        finger.touches(
            &[button(60., 120., true)],
            screen(),
            Orientation::Portrait,
            nothing,
        );
        let events = [Event::WindowFocused(false), button(60., 120., false)];
        assert_eq!(
            finger.touches(&events, screen(), Orientation::Portrait, nothing),
            [touch(TouchPhase::Ended, 0.5, 0.5)]
        );
    }
}
