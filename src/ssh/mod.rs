//! SSH sessions.

pub mod config_file;
pub mod credentials;

use std::collections::VecDeque;
use std::future::Future;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::known_hosts::{known_host_keys_path, learn_known_hosts_path};
use russh::keys::{HashAlg, PrivateKey, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelMsg, ChannelReadHalf, Disconnect, MethodKind};
use serde::{Deserialize, Serialize};
use tokio::runtime::Runtime;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::time::timeout;

use crate::connection::{Ask, Halt, Port};

const CONNECT_TIME: Duration = Duration::from_secs(10);
/// Agents can wait for the user to confirm.
const LOGIN_TIME: Duration = Duration::from_secs(90);
const IDLE: Duration = Duration::from_millis(5);
const DEFAULT_KEYS: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Auth {
    #[default]
    Password,
    Key,
    Agent,
}

pub const AUTHS: [(Auth, &str); 3] =
    [(Auth::Password, "Password"), (Auth::Key, "Key file"), (Auth::Agent, "SSH agent")];

#[derive(Clone, Debug, PartialEq)]
pub struct SshConfig {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: Auth,
    /// Empty for the usual keys in `~/.ssh`.
    pub key_file: String,
}

impl Default for SshConfig {
    fn default() -> Self {
        Self { host: String::new(), port: 22, user: String::new(), auth: Auth::Password, key_file: String::new() }
    }
}

impl SshConfig {
    pub fn summary(&self) -> String {
        let port = if self.port == 22 { String::new() } else { format!(":{}", self.port) };
        format!("{}@{}{port}", self.user, self.host)
    }

    pub fn check(&self) -> Result<(), String> {
        let bad = |text: &str| text.chars().any(|c| c.is_whitespace() || c.is_control());
        match self {
            c if c.host.is_empty() => Err("Enter the host".into()),
            c if c.user.is_empty() => Err("Enter the user".into()),
            c if bad(&c.host) => Err("The host cannot contain spaces".into()),
            c if c.port == 0 => Err("The port goes from 1 to 65535".into()),
            _ => Ok(()),
        }
    }
}

/// What SSH uses on this PC.
pub struct Local {
    /// `~/.ssh`, which is only read.
    pub dir: PathBuf,
    /// The hosts trusted in piggyterm.
    pub known_hosts: PathBuf,
    /// Whether to use the agents and the saved passwords. Off for tests and samples.
    pub system: bool,
}

impl Local {
    pub fn new(root: &Path) -> Self {
        let dir = std::env::home_dir().unwrap_or_default().join(".ssh");
        Self { dir, known_hosts: root.join("known_hosts"), system: true }
    }

    /// Keeps everything in one folder.
    pub fn isolated(root: &Path) -> Self {
        Self { dir: root.join(".ssh"), known_hosts: root.join("known_hosts"), system: false }
    }

    /// Records a host key that the user accepted, as OpenSSH text.
    pub fn trust(&self, host: &str, port: u16, key: &str) -> Result<(), String> {
        let key = PublicKey::from_openssh(key).map_err(|e| e.to_string())?;
        learn_known_hosts_path(&host.to_lowercase(), port, &key, &self.known_hosts).map_err(|e| e.to_string())
    }

    /// The keys recorded for a host, here or by OpenSSH.
    fn known_keys(&self, host: &str, port: u16) -> Result<Vec<PublicKey>, String> {
        let mut keys = Vec::new();
        for file in [self.known_hosts.clone(), self.dir.join("known_hosts")] {
            let found = known_host_keys_path(&host.to_lowercase(), port, &file)
                .map_err(|e| format!("Cannot read {}: {e}", file.display()))?;
            keys.extend(found.into_iter().map(|(_, key)| key));
        }
        Ok(keys)
    }

    fn saved_secret(&self, name: &str) -> Option<String> {
        if self.system { credentials::read(name) } else { None }
    }

    /// Keeps a secret for the next time, or forgets the old one.
    pub fn save_secret(&self, name: &str, secret: Option<&str>) -> io::Result<()> {
        match secret {
            _ if !self.system => Ok(()),
            Some(secret) => credentials::write(name, secret),
            None => credentials::delete(name),
        }
    }
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("the system can start threads")
    })
}

fn stop(message: impl Into<String>) -> io::Error {
    Halt { message: message.into(), ask: None }.into()
}

fn ask_secret(message: impl Into<String>, name: String, label: String) -> io::Error {
    Halt { message: message.into(), ask: Some(Ask::Secret { name, label }) }.into()
}

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Checks the identity of the server.
struct Client {
    host: String,
    port: u16,
    known: Vec<PublicKey>,
    /// Why the server was refused.
    refused: Arc<Mutex<Option<Halt>>>,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else {
            return Ok(false);
        };
        if self.known.iter().any(|k| k.key_data() == key.key_data()) {
            return Ok(true);
        }
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let halt = if self.known.is_empty() {
            Halt {
                message: "The identity of the server is not confirmed yet".into(),
                ask: Some(Ask::Trust {
                    host: self.host.clone(),
                    port: self.port,
                    fingerprint,
                    key: key.to_openssh().map_err(russh::keys::Error::from)?,
                }),
            }
        } else {
            Halt {
                message: format!(
                    "The key of {} is not the known one. Someone may be intercepting the connection, or the server \
                     was reinstalled. If you expected it, remove the host from known_hosts. New key: {fingerprint}",
                    self.host
                ),
                ask: None,
            }
        };
        *self.refused.lock().unwrap() = Some(halt);
        Ok(false)
    }
}

pub fn open(config: &SshConfig, local: &Local, secret: Option<&str>) -> io::Result<Box<dyn Port>> {
    config.check().map_err(stop)?;
    runtime().block_on(async {
        let mut handle = connect(config, local).await?;
        within(LOGIN_TIME, "The login took too long", login(&mut handle, config, local, secret)).await?;
        let shell = async {
            let channel = handle.channel_open_session().await?;
            // The real size follows right after opening.
            channel.request_pty(false, "xterm-256color", 80, 24, 0, 0, &[]).await?;
            channel.request_shell(false).await?;
            Ok::<_, russh::Error>(channel)
        };
        let channel = within(CONNECT_TIME, "The server does not answer", async { shell.await.map_err(other) }).await?;
        let (reader, writer) = channel.split();
        let (commands, mut queue) = unbounded_channel();
        // Writing on its own lets reads go on while the server is not taking input.
        tokio::spawn(async move {
            while let Some(command) = queue.recv().await {
                let done = match command {
                    Command::Data(bytes) => writer.data_bytes(bytes).await,
                    Command::Resize(columns, lines) => writer.window_change(columns, lines, 0, 0).await,
                };
                if done.is_err() {
                    break;
                }
            }
            let _ = handle.disconnect(Disconnect::ByApplication, "", "").await;
        });
        Ok(Box::new(SshPort { reader, commands, received: VecDeque::new(), exited: false }) as Box<dyn Port>)
    })
}

async fn within<T>(time: Duration, message: &str, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    timeout(time, work).await.unwrap_or_else(|_| Err(other(message)))
}

async fn connect(config: &SshConfig, local: &Local) -> io::Result<Handle<Client>> {
    let known = local.known_keys(&config.host, config.port).map_err(stop)?;
    let mut settings = client::Config::default();
    settings.keepalive_interval = Some(Duration::from_secs(15));
    settings.nodelay = true;
    // Asks for a kind of key that is already known, since servers have several.
    settings.preferred.key.to_mut().sort_by_key(|algorithm| {
        !known.iter().any(|k| k.algorithm() == *algorithm || (k.algorithm().is_rsa() && algorithm.clone().is_rsa()))
    });

    let host = &config.host;
    let stream = timeout(CONNECT_TIME, tokio::net::TcpStream::connect((host.as_str(), config.port)))
        .await
        .map_err(|_| other(format!("{host} does not answer")))?
        .map_err(|e| match e.kind() {
            ErrorKind::ConnectionRefused => other(format!("{host} refused the connection on port {}", config.port)),
            ErrorKind::TimedOut => other(format!("{host} does not answer")),
            _ => other(format!("Cannot reach {host}: {e}")),
        })?;
    let _ = stream.set_nodelay(true);
    let refused = Arc::new(Mutex::new(None));
    let client = Client { host: host.clone(), port: config.port, known, refused: refused.clone() };
    let connected = timeout(CONNECT_TIME, client::connect_stream(Arc::new(settings), stream, client)).await;
    if let Some(halt) = refused.lock().unwrap().take() {
        return Err(halt.into());
    }
    connected.map_err(|_| other(format!("{host} does not answer as an SSH server")))?.map_err(other)
}

async fn login(handle: &mut Handle<Client>, config: &SshConfig, local: &Local, secret: Option<&str>) -> io::Result<()> {
    match config.auth {
        Auth::Password => login_with_password(handle, config, local, secret).await,
        Auth::Key => login_with_key(handle, config, local, secret).await,
        Auth::Agent => login_with_agent(handle, config, local).await,
    }
}

/// Whether the login succeeded. Fails when trying again could not help.
fn accepted(handle: &Handle<Client>, result: AuthResult) -> io::Result<bool> {
    match result {
        AuthResult::Success => Ok(true),
        AuthResult::Failure { partial_success: true, .. } => {
            Err(stop("The server asks for a second login step, which piggyterm does not support"))
        }
        AuthResult::Failure { .. } if handle.is_closed() => Err(other("The server closed the connection during login")),
        AuthResult::Failure { .. } => Ok(false),
    }
}

async fn login_with_password(
    handle: &mut Handle<Client>,
    config: &SshConfig,
    local: &Local,
    secret: Option<&str>,
) -> io::Result<()> {
    // Tells which methods the server offers.
    let methods = match handle.authenticate_none(&config.user).await.map_err(other)? {
        AuthResult::Success => return Ok(()),
        AuthResult::Failure { remaining_methods, .. } => remaining_methods,
    };
    if handle.is_closed() {
        return Err(other("The server closed the connection during login"));
    }
    let interactive = methods.contains(&MethodKind::KeyboardInteractive);
    if !interactive && !methods.contains(&MethodKind::Password) {
        return Err(stop("The server does not accept passwords. Edit the session to use a key"));
    }
    let name = format!("piggyterm:ssh:{}@{}:{}", config.user, config.host.to_lowercase(), config.port);
    let ask = |message: &str| ask_secret(message, name.clone(), format!("Password of {}", config.summary()));
    let Some(password) = secret.map(str::to_owned).or_else(|| local.saved_secret(&name)) else {
        return Err(ask("Password needed"));
    };
    let done = if methods.contains(&MethodKind::Password) {
        let result = handle.authenticate_password(&config.user, password).await.map_err(other)?;
        accepted(handle, result)?
    } else {
        answer_prompts(handle, &config.user, password).await?
    };
    if done { Ok(()) } else { Err(ask("The server refused the password")) }
}

/// Many servers ask for the password as a question.
async fn answer_prompts(handle: &mut Handle<Client>, user: &str, password: String) -> io::Result<bool> {
    let mut password = Some(password);
    let mut reply = handle.authenticate_keyboard_interactive_start(user, None).await.map_err(other)?;
    loop {
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { remaining_methods, partial_success } => {
                return accepted(handle, AuthResult::Failure { remaining_methods, partial_success });
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => match &prompts[..] {
                [] => Vec::new(),
                [prompt] if !prompt.echo && password.is_some() => password.take().into_iter().collect(),
                // Asking again after the password means that it was wrong, or that a code is needed.
                [prompt, ..] if prompt.prompt.to_lowercase().contains("password") => return Ok(false),
                [prompt, ..] => {
                    let question = prompt.prompt.trim();
                    return Err(stop(format!("The server asks \"{question}\", which piggyterm cannot answer")));
                }
            },
        };
        reply = handle.authenticate_keyboard_interactive_respond(answers).await.map_err(other)?;
    }
}

enum KeyFile {
    Ready(PrivateKey),
    Encrypted,
}

fn load_key(path: &Path, passphrase: Option<&str>) -> Result<KeyFile, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    match russh::keys::decode_secret_key(&text, None) {
        Ok(key) => return Ok(KeyFile::Ready(key)),
        Err(russh::keys::Error::KeyIsEncrypted) => {}
        // Other formats say it in the text.
        Err(_) if text.contains("ENCRYPTED") || text.contains("Encryption: aes") => {}
        Err(e) => return Err(format!("Cannot use {}: {e}", path.display())),
    }
    let key = passphrase.and_then(|p| russh::keys::decode_secret_key(&text, Some(p)).ok());
    Ok(key.map_or(KeyFile::Encrypted, KeyFile::Ready))
}

async fn login_with_key(
    handle: &mut Handle<Client>,
    config: &SshConfig,
    local: &Local,
    secret: Option<&str>,
) -> io::Result<()> {
    let files = if config.key_file.trim().is_empty() {
        let files: Vec<_> = DEFAULT_KEYS.iter().map(|name| local.dir.join(name)).filter(|p| p.is_file()).collect();
        if files.is_empty() {
            return Err(stop("No key found in the .ssh folder. Edit the session to pick a key file"));
        }
        files
    } else {
        vec![config_file::expand(config.key_file.trim(), &local.dir)]
    };
    let mut locked = None;
    for file in files {
        let name = format!("piggyterm:key:{}", file.display());
        let passphrase = secret.map(str::to_owned).or_else(|| local.saved_secret(&name));
        match load_key(&file, passphrase.as_deref()).map_err(stop)? {
            KeyFile::Ready(key) => {
                let hash = rsa_hash(handle, key.public_key()).await?;
                let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
                let result = handle.authenticate_publickey(&config.user, key).await.map_err(other)?;
                if accepted(handle, result)? {
                    return Ok(());
                }
            }
            KeyFile::Encrypted if locked.is_none() => {
                let message = if passphrase.is_some() { "Wrong passphrase" } else { "Passphrase needed" };
                locked = Some(ask_secret(message, name, format!("Passphrase of {}", file.display())));
            }
            KeyFile::Encrypted => {}
        }
    }
    Err(locked.unwrap_or_else(|| stop(format!("The server refused the key for {}", config.user))))
}

/// RSA keys can sign in several ways, and the server chooses.
async fn rsa_hash(handle: &Handle<Client>, key: &PublicKey) -> io::Result<Option<HashAlg>> {
    if !key.algorithm().is_rsa() {
        return Ok(None);
    }
    Ok(handle.best_supported_rsa_hash().await.map_err(other)?.unwrap_or(Some(HashAlg::Sha256)))
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

async fn login_with_agent(handle: &mut Handle<Client>, config: &SshConfig, local: &Local) -> io::Result<()> {
    let mut agents: Vec<Agent> = Vec::new();
    if local.system {
        if let Ok(agent) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            agents.push(agent.dynamic());
        }
        if let Ok(agent) = AgentClient::connect_pageant().await {
            agents.push(agent.dynamic());
        }
    }
    if agents.is_empty() {
        return Err(other("No SSH agent is running. Start the OpenSSH agent or Pageant"));
    }
    let mut tried = false;
    for agent in &mut agents {
        for identity in agent.request_identities().await.unwrap_or_default() {
            let AgentIdentity::PublicKey { key, .. } = identity else { continue };
            tried = true;
            let hash = rsa_hash(handle, &key).await?;
            // An agent can refuse one key and sign with the next.
            if let Ok(result) = handle.authenticate_publickey_with(&config.user, key, hash, agent).await {
                if accepted(handle, result)? {
                    return Ok(());
                }
            }
        }
    }
    Err(stop(if tried { "The server refused the keys of the SSH agent" } else { "The SSH agent has no keys" }))
}

enum Command {
    Data(Vec<u8>),
    Resize(u32, u32),
}

struct SshPort {
    reader: ChannelReadHalf,
    commands: UnboundedSender<Command>,
    received: VecDeque<u8>,
    /// The shell ended by itself, so there is nothing to reconnect to.
    exited: bool,
}

impl Port for SshPort {
    fn resize(&mut self, columns: usize, lines: usize) {
        let _ = self.commands.send(Command::Resize(columns as u32, lines as u32));
    }
}

impl Read for SshPort {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.received.is_empty() {
            let message = runtime().block_on(async { timeout(IDLE, self.reader.wait()).await });
            match message {
                Ok(Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. })) => {
                    self.received.extend(data.iter());
                }
                Ok(Some(ChannelMsg::ExitStatus { .. })) => self.exited = true,
                Ok(None | Some(ChannelMsg::Close)) if self.exited => return Err(stop("The session ended")),
                Ok(None | Some(ChannelMsg::Close)) => return Ok(0),
                Ok(Some(_)) | Err(_) => {}
            }
        }
        if self.received.is_empty() { Err(ErrorKind::TimedOut.into()) } else { self.received.read(buffer) }
    }
}

impl Write for SshPort {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.commands.send(Command::Data(bytes.to_vec())).map_err(|_| other("Connection closed"))?;
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
pub mod tests;
