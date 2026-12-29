//! Touch and keyboard injection, and rotation.
//!
//! Apple offers no public API for this, so there are two private routes into the simulator:
//!
//! * `Indigo`: mach messages through SimulatorKit, for Xcode 26 and earlier.
//! * `Dtuhid`: XPC messages to the guest's `dtuhidd`, for Xcode 27 and later, where the simulator
//!   drops Indigo touches intermittently.

#[cfg(target_os = "macos")]
mod dtuhid;
#[cfg(target_os = "macos")]
mod indigo;
#[cfg(target_os = "macos")]
mod rotation;

use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use rsim_protocol::{Point, TouchPhase};

/// The first CoreSimulator version that ships `dtuhidd`.
const FIRST_DTUHID_VERSION: &str = "1155.4";
const FRAME: Duration = Duration::from_millis(16);

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum TransportKind {
    Indigo,
    Dtuhid,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchEvent {
    pub phase: TouchPhase,
    pub at: Point,
    /// The other finger. A touch has it from its beginning to its end, or never.
    pub second: Option<Point>,
}

pub trait Transport {
    /// Hands one event over without waiting for the simulator to react to it.
    fn send(&mut self, event: TouchEvent) -> Result<()>;
    /// Presses and releases the home button, which also works on devices that do not have one.
    fn press_home(&mut self) -> Result<()>;
    /// Presses or releases a key, by its number in the keyboard page of the USB HID usage tables.
    fn send_key(&mut self, usage: u8, pressed: bool) -> Result<()>;
    /// Waits until everything sent has been delivered, reporting any failure.
    fn flush(&mut self) -> Result<()>;
}

pub struct Session {
    pub kind: TransportKind,
    pub transport: Box<dyn Transport>,
    pub connect_time: Duration,
}

#[derive(Debug, Default)]
pub struct Stats {
    pub count: u32,
    pub total: Duration,
    pub max: Duration,
}

pub fn default_transport(core_simulator_version: &str) -> TransportKind {
    let parse = |v: &str| -> Vec<u32> { v.split('.').map(|n| n.parse().unwrap_or(0)).collect() };
    if parse(core_simulator_version) >= parse(FIRST_DTUHID_VERSION) {
        TransportKind::Dtuhid
    } else {
        TransportKind::Indigo
    }
}

pub fn tap(at: Point) -> Vec<TouchEvent> {
    let event = |phase| TouchEvent {
        phase,
        at,
        second: None,
    };
    vec![event(TouchPhase::Began), event(TouchPhase::Ended)]
}

/// A drag made of `steps` movements, at least one.
pub fn swipe(from: Point, to: Point, steps: u32) -> Vec<TouchEvent> {
    drag(|t| (from.lerp(to, t), None), steps)
}

/// Two fingers that move away from each other around the center, or towards it.
pub fn pinch(open: bool, steps: u32) -> Vec<TouchEvent> {
    drag(
        |t| {
            let distance = 0.05 + 0.3 * if open { t } else { 1.0 - t };
            let finger = |x| Point::new(x, 0.5).expect("it is inside the screen");
            (finger(0.5 - distance), Some(finger(0.5 + distance)))
        },
        steps,
    )
}

/// `place` says where the fingers are at each moment, from 0 to 1.
fn drag(place: impl Fn(f64) -> (Point, Option<Point>), steps: u32) -> Vec<TouchEvent> {
    let steps = steps.max(1);
    let event = |phase, t| {
        let (at, second) = place(t);
        TouchEvent { phase, at, second }
    };
    let mut events = vec![event(TouchPhase::Began, 0.0)];
    events.extend((1..=steps).map(|i| event(TouchPhase::Moved, f64::from(i) / f64::from(steps))));
    events.push(event(TouchPhase::Ended, 1.0));
    events
}

/// How many movements to make during `duration`, and how long to wait between them.
pub fn pacing(duration: Duration) -> (u32, Duration) {
    let steps = (duration.as_millis() / FRAME.as_millis()).clamp(1, 10_000) as u32;
    (steps, duration / steps)
}

/// Sends the events `interval` apart. If one fails mid-gesture the finger is lifted, so that the
/// simulator is not left with a stuck touch.
pub fn play(
    transport: &mut dyn Transport,
    events: &[TouchEvent],
    interval: Duration,
) -> Result<Stats> {
    let mut stats = Stats::default();
    for (i, event) in events.iter().enumerate() {
        if i > 0 {
            thread::sleep(interval);
        }
        let start = Instant::now();
        if let Err(error) = transport.send(*event) {
            if i > 0 && event.phase != TouchPhase::Ended {
                let _ = transport.send(TouchEvent {
                    phase: TouchPhase::Ended,
                    ..*event
                });
            }
            return Err(error);
        }
        let elapsed = start.elapsed();
        stats.count += 1;
        stats.total += elapsed;
        stats.max = stats.max.max(elapsed);
    }
    transport.flush()?;
    Ok(stats)
}

#[cfg(target_os = "macos")]
pub use crate::simulator::{core_simulator_version, developer_dir};
#[cfg(target_os = "macos")]
pub use rotation::rotate;

#[cfg(target_os = "macos")]
pub fn connect(udid: &str, requested: Option<TransportKind>) -> Result<Session> {
    let start = Instant::now();
    let kind = match requested {
        Some(kind) => kind,
        None => default_transport(&core_simulator_version()?),
    };
    let transport = crate::simulator::guard("connecting the touches", || {
        let device = crate::simulator::device(udid)?;
        Ok::<Box<dyn Transport>, anyhow::Error>(match kind {
            TransportKind::Indigo => Box::new(indigo::Indigo::connect(&device)?),
            TransportKind::Dtuhid => Box::new(dtuhid::Dtuhid::connect(&device)?),
        })
    })??;
    Ok(Session {
        kind,
        transport,
        connect_time: start.elapsed(),
    })
}

#[cfg(not(target_os = "macos"))]
pub use unsupported::{connect, core_simulator_version, developer_dir, rotate};

/// Lets the rest of the agent build and be tested on other systems.
#[cfg(not(target_os = "macos"))]
mod unsupported {
    use super::{Result, Session, TransportKind};
    use rsim_protocol::Orientation;

    pub fn rotate(_: &str, _: Orientation) -> Result<()> {
        anyhow::bail!("the agent only drives simulators on macOS")
    }

    pub fn connect(_: &str, _: Option<TransportKind>) -> Result<Session> {
        anyhow::bail!("the agent only drives simulators on macOS")
    }

    pub fn core_simulator_version() -> Result<String> {
        anyhow::bail!("only available on macOS")
    }

    pub fn developer_dir() -> Result<String> {
        anyhow::bail!("only available on macOS")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        sent: Vec<TouchPhase>,
        fail_at: Option<usize>,
        flushed: bool,
    }

    impl Transport for Fake {
        fn send(&mut self, event: TouchEvent) -> Result<()> {
            self.sent.push(event.phase);
            anyhow::ensure!(self.fail_at != Some(self.sent.len() - 1), "failed");
            Ok(())
        }

        fn press_home(&mut self) -> Result<()> {
            Ok(())
        }

        fn send_key(&mut self, _: u8, _: bool) -> Result<()> {
            Ok(())
        }

        fn flush(&mut self) -> Result<()> {
            self.flushed = true;
            Ok(())
        }
    }

    fn p(x: f64, y: f64) -> Point {
        Point::new(x, y).unwrap()
    }

    #[test]
    fn picks_transport_by_numeric_version() {
        assert_eq!(default_transport("1051.17.7"), TransportKind::Indigo);
        assert_eq!(default_transport("1155.3"), TransportKind::Indigo);
        assert_eq!(default_transport("1155.4"), TransportKind::Dtuhid);
        assert_eq!(default_transport("1155.10"), TransportKind::Dtuhid);
    }

    #[test]
    fn swipe_starts_and_ends_where_asked() {
        let events = swipe(p(0.5, 0.8), p(0.5, 0.2), 4);
        assert_eq!(events.len(), 6);
        assert_eq!(
            (events[0].phase, events[0].at),
            (TouchPhase::Began, p(0.5, 0.8))
        );
        assert_eq!(
            (events[5].phase, events[5].at),
            (TouchPhase::Ended, p(0.5, 0.2))
        );
        assert!((events[2].at.y() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn a_pinch_keeps_both_fingers_on_the_screen() {
        let distance = |event: &TouchEvent| event.second.unwrap().x() - event.at.x();
        for open in [true, false] {
            let events = pinch(open, 10);
            assert_eq!(events.len(), 12);
            assert_eq!(distance(&events[11]) > distance(&events[0]), open);
        }
    }

    #[test]
    fn pacing_never_divides_by_zero() {
        assert_eq!(pacing(Duration::ZERO).0, 1);
        assert_eq!(pacing(Duration::from_millis(320)), (20, FRAME));
    }

    #[test]
    fn play_sends_everything_then_flushes() {
        let mut fake = Fake::default();
        let stats = play(&mut fake, &tap(p(0.5, 0.5)), Duration::ZERO).unwrap();
        assert_eq!(fake.sent, [TouchPhase::Began, TouchPhase::Ended]);
        assert!(fake.flushed && stats.count == 2);
    }

    #[test]
    fn play_lifts_the_finger_when_a_move_fails() {
        let mut fake = Fake {
            fail_at: Some(1),
            ..Fake::default()
        };
        let events = swipe(p(0.1, 0.1), p(0.9, 0.9), 3);
        assert!(play(&mut fake, &events, Duration::ZERO).is_err());
        assert_eq!(
            fake.sent,
            [TouchPhase::Began, TouchPhase::Moved, TouchPhase::Ended]
        );
    }
}
