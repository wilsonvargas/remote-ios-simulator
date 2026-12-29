//! One SSH connection to the Mac, which every command shares.

use std::{
    convert::Infallible,
    fmt,
    io::{self, Write},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use russh::{
    ChannelMsg, ChannelReadHalf, MethodKind,
    client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse, Msg},
    keys::{
        self, HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate,
        known_hosts::{check_known_hosts_path, learn_known_hosts_path},
    },
};
use tokio::{net::TcpStream, sync::oneshot, time::timeout};

pub const DEFAULT_PORT: u16 = 22;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Small enough that the video cannot fall far behind on a slow network.
const WINDOW: u32 = 512 * 1024;
/// The key files that `ssh` uses by default.
const KEY_FILES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

#[derive(Clone)]
pub struct Login {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// When empty, the user's SSH keys are used.
    pub password: String,
}

/// Asks the user whether to trust a Mac that this computer has not connected to before.
pub struct HostKeyQuestion {
    pub fingerprint: String,
    answer: oneshot::Sender<bool>,
}

impl HostKeyQuestion {
    pub fn answer(self, trusted: bool) {
        // Nobody is waiting if the connection failed meanwhile.
        let _ = self.answer.send(trusted);
    }
}

/// The Mac or the user said no, so trying again with the same login is pointless.
#[derive(Debug)]
pub struct Refused {
    text: String,
    /// Whether it could work with a password.
    pub needs_password: bool,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl std::error::Error for Refused {}

pub fn refused(text: impl Into<String>) -> anyhow::Error {
    Refused {
        text: text.into(),
        needs_password: false,
    }
    .into()
}

type Ask = Box<dyn Fn(HostKeyQuestion) + Send>;

struct Verifier {
    host: String,
    port: u16,
    known_hosts: PathBuf,
    ask: Ask,
}

impl client::Handler for Verifier {
    type Error = anyhow::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Err(refused("the Mac identifies itself with a certificate"));
        };
        match check_known_hosts_path(&self.host, self.port, key, &self.known_hosts) {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(keys::Error::KeyChanged { line }) => {
                return Err(refused(format!(
                    "The identity of {} is not the one it had before. If you reinstalled that Mac, \
                     remove line {line} of {}. Otherwise, someone may be intercepting the connection",
                    self.host,
                    self.known_hosts.display()
                )));
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("could not read {}", self.known_hosts.display()));
            }
        }
        let (answer, reply) = oneshot::channel();
        (self.ask)(HostKeyQuestion {
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            answer,
        });
        if !reply.await.unwrap_or(false) {
            return Err(refused("You did not trust this Mac"));
        }
        learn_known_hosts_path(&self.host, self.port, key, &self.known_hosts)
            .with_context(|| format!("could not write {}", self.known_hosts.display()))?;
        Ok(true)
    }
}

pub struct Ssh {
    handle: Handle<Verifier>,
}

impl Ssh {
    pub async fn connect(login: &Login, known_hosts: PathBuf, ask: Ask) -> Result<Self> {
        let address = (login.host.as_str(), login.port);
        let socket = timeout(CONNECT_TIMEOUT, TcpStream::connect(address))
            .await
            .map_err(|_| anyhow!("{} did not answer", login.host))?
            .with_context(|| format!("could not connect to {}", login.host))?;
        socket.set_nodelay(true)?;
        let config = client::Config {
            window_size: WINDOW,
            keepalive_interval: Some(Duration::from_secs(5)),
            keepalive_max: 3,
            ..Default::default()
        };
        let verifier = Verifier {
            host: login.host.clone(),
            port: login.port,
            known_hosts,
            ask,
        };
        let mut handle = client::connect_stream(Arc::new(config), socket, verifier).await?;
        if login.password.is_empty() {
            use_keys(&mut handle, &login.user).await?;
        } else {
            use_password(&mut handle, login).await?;
        }
        Ok(Self { handle })
    }

    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "")
            .await;
    }

    /// Starts a command and returns the channel connected to it.
    pub async fn start(&self, command: &str) -> Result<russh::Channel<Msg>> {
        let channel = self.handle.channel_open_session().await?;
        channel.exec(true, command).await?;
        Ok(channel)
    }

    /// Runs a command to completion and returns its standard output.
    pub async fn run(&self, command: &str) -> Result<String> {
        let (mut read, _write) = self.start(command).await?.split();
        finish(&mut read).await
    }

    /// Runs a command that prints here, and returns its status. When something arrives in `stop`,
    /// its input ends, and it has to do the same.
    pub async fn attach(&self, command: &str, mut stop: oneshot::Receiver<()>) -> Result<u32> {
        let (mut read, write) = self.start(command).await?.split();
        let (mut output, mut errors) = (Printer::default(), Printer::default());
        let (mut status, mut stopped) = (None, false);
        loop {
            // Something that the command left running may keep the channel open.
            let patience = match status {
                Some(_) => Duration::from_secs(1),
                None => Duration::MAX,
            };
            let message = tokio::select! {
                message = timeout(patience, read.wait()) => message.unwrap_or(None),
                _ = &mut stop, if !stopped => {
                    stopped = true;
                    let _ = write.eof().await;
                    continue;
                }
            };
            match message {
                Some(ChannelMsg::Data { data }) => output.print(&data, io::stdout()),
                Some(ChannelMsg::ExtendedData { data, .. }) => errors.print(&data, io::stderr()),
                Some(ChannelMsg::ExitStatus { exit_status }) => status = Some(exit_status),
                Some(_) => {}
                None => break,
            }
        }
        let _ = write.close().await;
        status.context("The connection was lost")
    }

    /// Like `run`, but the command also receives `input`.
    pub async fn run_with_input(&self, command: &str, input: Vec<u8>) -> Result<String> {
        let (mut read, write) = self.start(command).await?.split();
        let sending = async {
            // If it fails, the way the command ends says why.
            if write.data_bytes(input).await.is_ok() {
                let _ = write.eof().await;
            }
            std::future::pending::<Infallible>().await
        };
        // The command may end without reading everything, and then sending would never finish.
        tokio::select! {
            result = finish(&mut read) => result,
            never = sending => match never {},
        }
    }
}

/// Writes what a command prints as it arrives.
#[derive(Default)]
struct Printer(Vec<u8>);

impl Printer {
    fn print(&mut self, data: &[u8], mut output: impl Write) {
        self.0.extend_from_slice(data);
        // A character can arrive in two parts, and the terminal of Windows needs it whole.
        let end = match std::str::from_utf8(&self.0) {
            Err(error) if error.error_len().is_none() => error.valid_up_to(),
            _ => self.0.len(),
        };
        let text = String::from_utf8_lossy(&self.0[..end]);
        // Nobody may be reading.
        let _ = output.write_all(text.as_bytes());
        let _ = output.flush();
        self.0.drain(..end);
    }
}

/// Waits until a command ends and returns its standard output.
async fn finish(channel: &mut ChannelReadHalf) -> Result<String> {
    let (mut output, mut errors, mut status) = (Vec::new(), Vec::new(), None);
    while let Some(message) = channel.wait().await {
        match message {
            ChannelMsg::Data { data } => output.extend_from_slice(&data),
            ChannelMsg::ExtendedData { data, .. } => errors.extend_from_slice(&data),
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            _ => {}
        }
    }
    match status {
        Some(0) => Ok(String::from_utf8_lossy(&output).into_owned()),
        Some(status) => Err(failure(status, &String::from_utf8_lossy(&errors))),
        None => bail!("the connection was lost"),
    }
}

/// Explains why a command of the agent failed.
pub fn failure(status: u32, errors: &str) -> anyhow::Error {
    match status {
        // What every shell returns for a command that does not exist.
        127 => anyhow!("The agent is not installed on the Mac"),
        126 => anyhow!("The agent on the Mac is not an executable file"),
        _ => {
            let text = errors.trim();
            let text = text.strip_prefix("Error: ").unwrap_or(text);
            if text.is_empty() {
                anyhow!("The agent failed with status {status}")
            } else {
                anyhow!("{text}")
            }
        }
    }
}

async fn use_password(handle: &mut Handle<Verifier>, login: &Login) -> Result<()> {
    let result = handle
        .authenticate_password(&login.user, &login.password)
        .await?;
    let AuthResult::Failure {
        remaining_methods, ..
    } = result
    else {
        return Ok(());
    };
    // Some Macs only take the password as the answer to a question.
    if remaining_methods.contains(&MethodKind::KeyboardInteractive) {
        let mut reply = handle
            .authenticate_keyboard_interactive_start(&login.user, None)
            .await?;
        for _ in 0..3 {
            let KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } = reply else {
                break;
            };
            let answers = prompts.iter().map(|_| login.password.clone()).collect();
            reply = handle
                .authenticate_keyboard_interactive_respond(answers)
                .await?;
        }
        if matches!(reply, KeyboardInteractiveAuthResponse::Success) {
            return Ok(());
        }
    }
    Err(refused("The Mac did not accept that user and password"))
}

async fn use_keys(handle: &mut Handle<Verifier>, user: &str) -> Result<()> {
    let folder = dirs::home_dir().unwrap_or_default().join(".ssh");
    for file in KEY_FILES {
        // Files that do not exist or have a passphrase are skipped.
        let Ok(key) = keys::load_secret_key(folder.join(file), None) else {
            continue;
        };
        let hash = handle.best_supported_rsa_hash().await?.flatten();
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
        if handle.authenticate_publickey(user, key).await?.success() {
            return Ok(());
        }
    }
    let text = "Enter your password. The Mac did not accept any SSH key from this computer";
    Err(Refused {
        text: text.into(),
        needs_password: true,
    }
    .into())
}

/// Reads `host`, `host:port` or `[IPv6]:port`.
pub fn parse_address(text: &str) -> Option<(String, u16)> {
    let text = text.trim();
    if let Some((host, rest)) = text.strip_prefix('[').and_then(|text| text.split_once(']')) {
        let port = match rest.strip_prefix(':') {
            Some(port) => port.parse().ok()?,
            None if rest.is_empty() => DEFAULT_PORT,
            None => return None,
        };
        return (!host.is_empty()).then(|| (host.to_owned(), port));
    }
    let (host, port) = match text.split_once(':') {
        // With more than one colon it is an IPv6 address.
        Some((host, port)) if !port.contains(':') => (host, port.parse().ok()?),
        _ => (text, DEFAULT_PORT),
    };
    let valid = !host.is_empty() && !host.contains(char::is_whitespace);
    valid.then(|| (host.to_owned(), port))
}

/// Quotes an argument for the shell on the Mac.
pub fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}
