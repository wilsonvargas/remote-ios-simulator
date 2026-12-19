//! Stands in for a Mac with the agent, to work on the window without one:
//!
//! ```sh
//! cargo run -p rsim --example fake_mac
//! cargo run -p rsim -- ana@127.0.0.1:2222 --agent rsim-agent
//! ```
//!
//! The password is `mac`. Its simulators show a moving pattern with a square where the finger is,
//! and it prints every message it receives.

mod server;

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let mac = server::FakeMac::start(2222, 1).await?;
    println!("Listening on 127.0.0.1:{}", mac.port());
    std::future::pending().await
}
