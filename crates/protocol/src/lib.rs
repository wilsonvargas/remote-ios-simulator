//! Types shared by the Mac agent and the Windows/Linux clients.

pub mod project;
pub mod wire;

use serde::{Deserialize, Serialize};

/// A simulator installed on the Mac.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Device {
    pub udid: String,
    pub name: String,
    /// For example `iOS 26.2`.
    pub runtime: String,
    pub booted: bool,
}

/// A position on the simulator's screen, normalized to `0.0..=1.0` from the top-left corner.
///
/// Normalized so that a client never needs the device's resolution: it divides by the size of
/// whatever it is drawing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "(f64, f64)", into = "(f64, f64)")]
pub struct Point {
    x: f64,
    y: f64,
}

impl Point {
    /// Returns `None` when a coordinate is outside `0.0..=1.0` or is not a number.
    pub fn new(x: f64, y: f64) -> Option<Self> {
        let valid = |v: f64| (0.0..=1.0).contains(&v);
        (valid(x) && valid(y)).then_some(Self { x, y })
    }

    pub fn x(self) -> f64 {
        self.x
    }

    pub fn y(self) -> f64 {
        self.y
    }

    /// The point a fraction `t` (`0.0..=1.0`) of the way to `to`.
    pub fn lerp(self, to: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        Self {
            x: (self.x * (1.0 - t) + to.x * t).clamp(0.0, 1.0),
            y: (self.y * (1.0 - t) + to.y * t).clamp(0.0, 1.0),
        }
    }
}

impl TryFrom<(f64, f64)> for Point {
    type Error = String;

    fn try_from((x, y): (f64, f64)) -> Result<Self, Self::Error> {
        Self::new(x, y).ok_or_else(|| format!("point ({x}, {y}) is outside 0.0..=1.0"))
    }
}

impl From<Point> for (f64, f64) {
    fn from(p: Point) -> Self {
        (p.x, p.y)
    }
}

/// How the device is held. The names are the ones of iOS, where the top of the device points to the
/// left in `LandscapeLeft`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Orientation {
    #[default]
    Portrait,
    LandscapeLeft,
    UpsideDown,
    LandscapeRight,
}

impl Orientation {
    pub fn turned_left(self) -> Self {
        match self {
            Self::Portrait => Self::LandscapeLeft,
            Self::LandscapeLeft => Self::UpsideDown,
            Self::UpsideDown => Self::LandscapeRight,
            Self::LandscapeRight => Self::Portrait,
        }
    }

    pub fn turned_right(self) -> Self {
        self.turned_left().turned_left().turned_left()
    }

    pub fn is_landscape(self) -> bool {
        matches!(self, Self::LandscapeLeft | Self::LandscapeRight)
    }

    /// Where a point of the device, as it is seen while held like this, is on its screen. The
    /// screen never turns: it is always the one of the device in `Portrait`.
    pub fn to_screen(self, seen: Point) -> Point {
        let Point { x, y } = seen;
        let (x, y) = match self {
            Self::Portrait => (x, y),
            Self::LandscapeLeft => (1.0 - y, x),
            Self::UpsideDown => (1.0 - x, 1.0 - y),
            Self::LandscapeRight => (y, 1.0 - x),
        };
        Point { x, y }
    }
}

/// The stage of a contact, of one or two fingers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TouchPhase {
    Began,
    Moved,
    Ended,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn point_rejects_out_of_range_and_nan() {
        assert!(Point::new(0.0, 1.0).is_some());
        assert!(Point::new(-0.01, 0.5).is_none());
        assert!(Point::new(0.5, 1.01).is_none());
        assert!(Point::new(f64::NAN, 0.5).is_none());
    }

    #[test]
    fn point_is_validated_when_deserialized() {
        let p: Point = serde_json::from_str("[0.25,0.75]").unwrap();
        assert_eq!(p, Point::new(0.25, 0.75).unwrap());
        assert!(serde_json::from_str::<Point>("[2.0,0.5]").is_err());
    }

    #[test]
    fn the_top_of_the_screen_follows_the_device() {
        let point = |x, y| Point::new(x, y).unwrap();
        // The middle of the edge where the top of the device is, near its left corner.
        for (orientation, seen) in [
            (Orientation::Portrait, point(0.25, 0.0)),
            (Orientation::LandscapeLeft, point(0.0, 0.75)),
            (Orientation::UpsideDown, point(0.75, 1.0)),
            (Orientation::LandscapeRight, point(1.0, 0.25)),
        ] {
            assert_eq!(orientation.to_screen(seen), point(0.25, 0.0));
            assert_eq!(orientation.turned_left().turned_right(), orientation);
        }
    }

    #[test]
    fn lerp_hits_both_ends() {
        let (a, b) = (Point::new(0.1, 0.9).unwrap(), Point::new(0.7, 0.2).unwrap());
        assert_eq!(a.lerp(b, 0.0), a);
        assert_eq!(a.lerp(b, 1.0), b);
    }
}
