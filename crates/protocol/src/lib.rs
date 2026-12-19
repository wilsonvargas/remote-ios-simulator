//! Types shared by the Mac agent and the Windows/Linux clients.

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
            x: (self.x + (to.x - self.x) * t).clamp(0.0, 1.0),
            y: (self.y + (to.y - self.y) * t).clamp(0.0, 1.0),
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

/// The stage of a one-finger contact.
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
    fn lerp_hits_both_ends() {
        let (a, b) = (Point::new(0.1, 0.9).unwrap(), Point::new(0.7, 0.2).unwrap());
        assert_eq!(a.lerp(b, 0.0), a);
        let end = a.lerp(b, 1.0);
        assert!((end.x() - b.x()).abs() < 1e-12 && (end.y() - b.y()).abs() < 1e-12);
    }
}
