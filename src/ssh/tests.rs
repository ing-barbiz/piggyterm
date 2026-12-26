//! Tests against a server running in this process. They never use the keys, agents or
//! passwords of the user.

use russh::keys::Algorithm;
use russh::keys::ssh_key::LineEnding;
use russh::server::{self, Msg, Session};
use russh::{Channel, ChannelId, MethodSet};

use super::*;
use crate::storage::tests::TempDir;

/// Accepts the password "secret", or one key. The shell echoes, reports its size, and ends
/// with Ctrl+D.
#[derive(Clone)]
struct Shell {
    key: PublicKey,
    methods: Vec<MethodKind>,
}

impl Shell {
    fn reject(&self) -> server::Auth {
        let methods = MethodSet::from(&self.methods[..]);
        server::Auth::Reject { proceed_with_methods: Some(methods), partial_success: false }
    }
}

impl server::Handler for Shell {
    type Error = russh::Error;

    async fn auth_none(&mut self, _: &str) -> Result<server::Auth, Self::Error> {
        Ok(self.reject())
    }

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<server::Auth, Self::Error> {
        Ok(if (user, password) == ("pig", "secret") { server::Auth::Accept } else { self.reject() })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<server::Response<'a>>,
    ) -> Result<server::Auth, Self::Error> {
        let Some(mut response) = response else {
            return Ok(server::Auth::Partial {
                name: "".into(),
                instructions: "".into(),
                prompts: vec![("Password: ".into(), false)].into(),
            });
        };
        let right = response.next().is_some_and(|r| r.as_ref() == b"secret");
        Ok(if right { server::Auth::Accept } else { self.reject() })
    }

    async fn auth_publickey(
        &mut self,
        _: &str,
        key: server::VerifiedPublicKey<'_>,
    ) -> Result<server::Auth, Self::Error> {
        let known = key.public_key.key_data() == self.key.key_data();
        Ok(if known { server::Auth::Accept } else { self.reject() })
    }

    async fn channel_open_session(
        &mut self,
        _: Channel<Msg>,
        reply: server::ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn shell_request(&mut self, channel: ChannelId, session: &mut Session) -> Result<(), Self::Error> {
        session.data(channel, b"welcome\r\n".to_vec())
    }

    async fn window_change_request(
        &mut self,
        channel: ChannelId,
        columns: u32,
        lines: u32,
        _: u32,
        _: u32,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        session.data(channel, format!("size {columns}x{lines}\r\n").into_bytes())
    }

    async fn data(&mut self, channel: ChannelId, data: &[u8], session: &mut Session) -> Result<(), Self::Error> {
        if data == [4] {
            session.exit_status_request(channel, 0)?;
            return session.close(channel);
        }
        session.data(channel, data.to_vec())
    }
}

pub fn new_key() -> PrivateKey {
    PrivateKey::random(&mut russh::keys::key::safe_rng(), Algorithm::Ed25519).unwrap()
}

/// Starts a server and returns its port.
pub fn serve(host_key: &PrivateKey, user_key: &PrivateKey, methods: &[MethodKind]) -> u16 {
    let mut config = server::Config::default();
    config.keys = vec![host_key.clone()];
    config.auth_rejection_time = Duration::ZERO;
    let shell = Shell { key: user_key.public_key().clone(), methods: methods.to_vec() };
    let listener = runtime().block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    runtime().spawn(async move {
        let config = Arc::new(config);
        while let Ok((stream, _)) = listener.accept().await {
            let (config, shell) = (config.clone(), shell.clone());
            tokio::spawn(async move {
                if let Ok(session) = server::run_stream(config, stream, shell).await {
                    let _ = session.await;
                }
            });
        }
    });
    port
}

fn config(port: u16, auth: Auth) -> SshConfig {
    SshConfig { host: "127.0.0.1".into(), port, user: "pig".into(), auth, key_file: String::new() }
}

fn halt(result: io::Result<Box<dyn Port>>) -> Halt {
    let error = result.err().expect("must be refused");
    Halt::of(&error).unwrap_or_else(|| panic!("would retry: {error}"))
}

fn read_until(port: &mut dyn Port, wanted: &str) -> io::Result<String> {
    let start = std::time::Instant::now();
    let mut text = String::new();
    while !text.contains(wanted) {
        assert!(start.elapsed() < Duration::from_secs(5), "waiting for {wanted:?}, got {text:?}");
        let mut buffer = [0; 256];
        match port.read(&mut buffer) {
            Ok(0) => return Err(other("closed")),
            Ok(n) => text += &String::from_utf8_lossy(&buffer[..n]),
            Err(e) if e.kind() == ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
    }
    Ok(text)
}

/// Accepts the key the server shows now.
fn trust(config: &SshConfig, local: &Local) {
    let Some(Ask::Trust { host, port, key, fingerprint }) = halt(open(config, local, None)).ask else {
        panic!("a new server must be confirmed");
    };
    assert!(fingerprint.starts_with("SHA256:"));
    local.trust(&host, port, &key).unwrap();
}

#[test]
fn password_login_and_shell() {
    let dir = TempDir::new();
    let local = Local::isolated(&dir.0);
    let port = serve(&new_key(), &new_key(), &[MethodKind::Password]);
    let config = config(port, Auth::Password);
    trust(&config, &local);

    let missing = halt(open(&config, &local, None));
    assert!(matches!(missing.ask, Some(Ask::Secret { .. })), "{missing:?}");
    let wrong = halt(open(&config, &local, Some("nope")));
    assert_eq!(wrong.message, "The server refused the password");
    assert!(matches!(wrong.ask, Some(Ask::Secret { .. })));

    let mut shell = open(&config, &local, Some("secret")).unwrap();
    read_until(&mut *shell, "welcome").unwrap();
    shell.resize(132, 43);
    read_until(&mut *shell, "size 132x43").unwrap();
    shell.write_all("ciao è".as_bytes()).unwrap();
    read_until(&mut *shell, "ciao è").unwrap();
    // A shell that ends is not opened again.
    shell.write_all(&[4]).unwrap();
    let end = read_until(&mut *shell, "never").unwrap_err();
    assert_eq!(Halt::of(&end).unwrap().message, "The session ended");
}

#[test]
fn password_as_a_question() {
    let dir = TempDir::new();
    let local = Local::isolated(&dir.0);
    let port = serve(&new_key(), &new_key(), &[MethodKind::KeyboardInteractive]);
    let config = config(port, Auth::Password);
    trust(&config, &local);
    assert!(halt(open(&config, &local, Some("nope"))).ask.is_some());
    read_until(&mut *open(&config, &local, Some("secret")).unwrap(), "welcome").unwrap();
}

#[test]
fn a_changed_server_key_is_refused() {
    let dir = TempDir::new();
    let local = Local::isolated(&dir.0);
    let port = serve(&new_key(), &new_key(), &[MethodKind::Password]);
    let config = config(port, Auth::Password);
    let old = new_key().public_key().to_openssh().unwrap();
    local.trust(&config.host, port, &old).unwrap();
    let refused = halt(open(&config, &local, Some("secret")));
    assert!(refused.ask.is_none() && refused.message.contains("not the known one"), "{refused:?}");
}

#[test]
fn hosts_known_to_openssh_are_trusted() {
    let dir = TempDir::new();
    let local = Local::isolated(&dir.0);
    let host_key = new_key();
    let port = serve(&host_key, &new_key(), &[MethodKind::Password]);
    std::fs::create_dir_all(&local.dir).unwrap();
    let line = format!("[127.0.0.1]:{port} {}\n", host_key.public_key().to_openssh().unwrap());
    std::fs::write(local.dir.join("known_hosts"), &line).unwrap();
    open(&config(port, Auth::Password), &local, Some("secret")).unwrap();
    assert!(!local.known_hosts.exists());
}

#[test]
fn key_login() {
    let dir = TempDir::new();
    let local = Local::isolated(&dir.0);
    let key = new_key();
    let port = serve(&new_key(), &key, &[MethodKind::PublicKey]);
    let mut config = config(port, Auth::Key);
    trust(&config, &local);
    assert!(halt(open(&config, &local, None)).message.contains("No key found"));

    // The usual place, protected by a passphrase.
    std::fs::create_dir_all(&local.dir).unwrap();
    let locked = key.encrypt(&mut russh::keys::key::safe_rng(), "oink").unwrap();
    std::fs::write(local.dir.join("id_ed25519"), locked.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
    assert_eq!(halt(open(&config, &local, None)).message, "Passphrase needed");
    assert_eq!(halt(open(&config, &local, Some("moo"))).message, "Wrong passphrase");
    read_until(&mut *open(&config, &local, Some("oink")).unwrap(), "welcome").unwrap();

    // A chosen file, with a key the server does not know.
    let wrong = new_key().to_openssh(LineEnding::LF).unwrap();
    std::fs::write(dir.0.join("other"), wrong.as_bytes()).unwrap();
    config.key_file = "~/other".into();
    assert_eq!(halt(open(&config, &local, None)).message, "The server refused the key for pig");
}

#[test]
fn an_unreachable_server_is_tried_again() {
    let dir = TempDir::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let error = open(&config(port, Auth::Password), &Local::isolated(&dir.0), None).err().unwrap();
    assert!(Halt::of(&error).is_none(), "{error}");
}
