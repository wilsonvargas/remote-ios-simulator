//! What the windows of the app show. Each one draws itself and returns what the user asked for.

pub mod connect;
pub mod devices;
pub mod simulator;

use rsim_protocol::{Device, wire::ClientMessage};

use crate::ssh::Login;

pub enum Action {
    Connect(Login),
    /// Stop connecting, or close the connection.
    Disconnect,
    /// Whether to trust a Mac that is new to this computer.
    Trust(bool),
    Scan,
    /// Remove one of the recent Macs.
    Forget(usize),
    /// Open the window of a simulator, or bring it to the front.
    Open(Device),
    /// Turn a simulator off and close its window.
    ShutDown(String),
    Retry(String),
    Send(String, ClientMessage),
}
