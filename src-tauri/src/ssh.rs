//! SSH tunnels: reaching a database that only an SSH server can see.
//!
//! A tunnel listens on a free port on 127.0.0.1. Every connection accepted
//! there becomes a `direct-tcpip` channel through the SSH server to the
//! database's host and port, which the SSH server resolves, as with `ssh -L`.
//! The pool, editor sessions and exports all connect to that port, so nothing
//! else needs to know about SSH.
//!
//! Host keys are checked against the user's `~/.ssh/known_hosts` (read, never
//! written) and Waterfowl's own `known_hosts` beside its database. A key
//! neither file knows is refused with its fingerprint, for the user to trust;
//! a key that differs from a recorded one is refused outright.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use russh::client::AuthResult;
use russh::client::{self, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::AgentIdentity;
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::{self, HashAlg, PrivateKeyWithHashAlg, PublicKey, PublicKeyOrCertificate};
use russh::{ChannelOpenFailure, Disconnect, MethodKind};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

use crate::types::{ConnectError, SshAuth, SshConfig, UnknownHostKey};

/// How long to wait for the SSH server to answer and the login to finish.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Where host keys are trusted from.
#[derive(Debug, Clone)]
pub struct HostKeyFiles {
    /// Waterfowl's own known_hosts. Keys the user trusts are recorded here.
    pub app: PathBuf,
    /// The user's `~/.ssh/known_hosts`: a host OpenSSH already trusts is
    /// trusted here too, and a key that differs from it is refused.
    pub user: Option<PathBuf>,
}

impl HostKeyFiles {
    pub fn new(app: PathBuf) -> Self {
        Self {
            app,
            user: std::env::home_dir().map(|home| home.join(".ssh").join("known_hosts")),
        }
    }
}

/// What the known_hosts files say about a server's key.
#[derive(Debug, PartialEq)]
enum Verdict {
    Trusted,
    Unknown,
    /// A different key of the same type is recorded for this host.
    Changed {
        file: PathBuf,
        line: usize,
    },
}

fn verify(host: &str, port: u16, key: &PublicKey, files: &HostKeyFiles) -> Result<Verdict, String> {
    // russh compares comments too, and recorded keys are parsed without one.
    let key = &PublicKey::new(key.key_data().clone(), "");
    let mut trusted = false;
    if let Some(user) = &files.user {
        match keys::check_known_hosts_path(host, port, key, user) {
            Ok(found) => trusted |= found,
            Err(keys::Error::KeyChanged { line }) => {
                return Ok(Verdict::Changed {
                    file: user.clone(),
                    line: file_line(user, line),
                });
            }
            // russh gives up on a whole file over one line it can't parse
            // (a key type it doesn't know, say). Ours is still checked.
            Err(_) => {}
        }
    }
    match keys::check_known_hosts_path(host, port, key, &files.app) {
        Ok(found) => trusted |= found,
        Err(keys::Error::KeyChanged { line }) => {
            return Ok(Verdict::Changed {
                file: files.app.clone(),
                line: file_line(&files.app, line),
            });
        }
        Err(e) => return Err(format!("Can't read {}: {e}", files.app.display())),
    }
    Ok(if trusted {
        Verdict::Trusted
    } else {
        Verdict::Unknown
    })
}

/// The line number in the file of russh's `KeyChanged { line }`, which
/// counts only the lines that aren't comments.
fn file_line(path: &Path, counted: usize) -> usize {
    let Ok(text) = std::fs::read_to_string(path) else {
        return counted;
    };
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.starts_with('#'))
        .nth(counted.saturating_sub(1))
        .map_or(counted, |(index, _)| index + 1)
}

/// Record `key` (OpenSSH format) as the host key of `host:port`.
pub fn trust_host_key(
    host: &str,
    port: u16,
    key: &str,
    files: &HostKeyFiles,
) -> Result<(), String> {
    let key = PublicKey::from_openssh(key).map_err(|e| format!("Not an SSH public key: {e}"))?;
    let key = key
        .to_openssh()
        .map_err(|e| format!("Not an SSH public key: {e}"))?;
    // As OpenSSH writes them. Not russh's `learn_known_hosts_path`, which
    // starts a new file with a blank line.
    let host = match port {
        22 => host.to_string(),
        port => format!("[{host}]:{port}"),
    };
    let save = || -> std::io::Result<()> {
        if let Some(dir) = files.app.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let existing = std::fs::read_to_string(&files.app).unwrap_or_default();
        let separator = if existing.is_empty() || existing.ends_with('\n') {
            ""
        } else {
            "\n"
        };
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&files.app)?;
        std::io::Write::write_all(&mut file, format!("{separator}{host} {key}\n").as_bytes())
    };
    save().map_err(|e| format!("Couldn't save the host key to {}: {e}", files.app.display()))
}

/// What the server presented and what the known_hosts files said, kept for
/// explaining a refused connection.
type HostKeyCheck = Arc<StdMutex<Option<(PublicKey, Result<Verdict, String>)>>>;

struct Client {
    host: String,
    port: u16,
    files: HostKeyFiles,
    check: HostKeyCheck,
}

impl client::Handler for Client {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        // A host certificate is checked as the key inside it, as OpenSSH does
        // when no `@cert-authority` line covers the host.
        let key = match presented {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(cert) => {
                PublicKey::new(cert.public_key().clone(), "")
            }
        };
        let verdict = verify(&self.host, self.port, &key, &self.files);
        let trusted = verdict == Ok(Verdict::Trusted);
        *self.check.lock().unwrap() = Some((key, verdict));
        Ok(trusted)
    }
}

fn parse_port(port: &str, what: &str) -> Result<u16, String> {
    port.trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("The {what} port {port:?} isn't a number from 1 to 65535."))
}

/// Connect to the SSH server and log in.
async fn connect_session(
    ssh: &SshConfig,
    files: &HostKeyFiles,
) -> Result<Handle<Client>, ConnectError> {
    let host = ssh.host.trim().to_string();
    let port = parse_port(&ssh.port, "SSH")?;
    if host.is_empty() {
        return Err("Enter the SSH server's host.".into());
    }
    if ssh.user.trim().is_empty() {
        return Err("Enter the user to log in to the SSH server as.".into());
    }

    let check: HostKeyCheck = Arc::default();
    let handler = Client {
        host: host.clone(),
        port,
        files: files.clone(),
        check: check.clone(),
    };
    let config = Arc::new(client::Config {
        // Notice a dead link (a laptop that slept, say) within a couple of
        // minutes, so the next query reconnects instead of hanging.
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        nodelay: true,
        ..Default::default()
    });

    let session = async {
        let mut handle = match client::connect(config, (host.as_str(), port), handler).await {
            Ok(handle) => handle,
            Err(e) => {
                return Err(refused(&host, port, &check).unwrap_or_else(|| {
                    format!("Couldn't connect to the SSH server {host}:{port}: {e}").into()
                }));
            }
        };
        authenticate(&mut handle, ssh).await?;
        Ok(handle)
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, session).await {
        Ok(result) => result,
        Err(_) => Err(format!(
            "Timed out after {}s connecting to the SSH server {host}:{port}. Check the \
             host and port, and that the server is reachable from this machine.",
            CONNECT_TIMEOUT.as_secs()
        )
        .into()),
    }
}

/// Why the server's host key was refused, if it was.
fn refused(host: &str, port: u16, check: &HostKeyCheck) -> Option<ConnectError> {
    let (key, verdict) = check.lock().unwrap().take()?;
    match verdict {
        Ok(Verdict::Trusted) => None,
        Ok(Verdict::Unknown) => Some(ConnectError::UnknownHostKey {
            unknown_host_key: UnknownHostKey {
                host: host.to_string(),
                port,
                fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
                key: key.to_openssh().ok()?,
            },
        }),
        Ok(Verdict::Changed { file, line }) => Some(
            format!(
                "The SSH server {host}:{port} presented a different host key ({}) from the \
                 one recorded on line {line} of {}. Someone may be intercepting the \
                 connection, or the server's key was replaced. If the server's \
                 administrator confirms the new key, delete that line and connect again.",
                key.fingerprint(HashAlg::Sha256),
                file.display()
            )
            .into(),
        ),
        Err(message) => Some(message.into()),
    }
}

async fn authenticate(handle: &mut Handle<Client>, ssh: &SshConfig) -> Result<(), String> {
    let user = ssh.user.trim();
    let secret = ssh.secret.as_deref().unwrap_or("");
    let failed = |e: russh::Error| format!("SSH login failed: {e}");

    let result = match ssh.auth {
        SshAuth::Password => {
            let result = handle
                .authenticate_password(user, secret)
                .await
                .map_err(failed)?;
            // Some servers (macOS, and others that hand passwords to PAM)
            // only ask for them through keyboard-interactive.
            if !result.success()
                && offers(&result, MethodKind::KeyboardInteractive)
                && keyboard_interactive(handle, user, secret)
                    .await
                    .map_err(failed)?
            {
                return Ok(());
            }
            result
        }
        SshAuth::Key => {
            let path = key_path(ssh)?;
            let passphrase = Some(secret).filter(|s| !s.is_empty());
            let key = keys::load_secret_key(&path, passphrase)
                .map_err(|e| explain_key_error(&path, passphrase.is_some(), e))?;
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(failed)?
                .flatten();
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
                .map_err(failed)?
        }
        SshAuth::Agent => return agent_login(handle, user).await,
    };

    if result.success() {
        return Ok(());
    }
    Err(match ssh.auth {
        SshAuth::Password
            if !offers(&result, MethodKind::Password)
                && !offers(&result, MethodKind::KeyboardInteractive) =>
        {
            format!(
                "The SSH server doesn't accept passwords for {user}. Log in with a key \
                 or the SSH agent instead."
            )
        }
        SshAuth::Password => format!("The SSH server refused the password for {user}."),
        _ => format!("The SSH server refused the key for {user}."),
    })
}

fn offers(result: &AuthResult, method: MethodKind) -> bool {
    match result {
        AuthResult::Failure {
            remaining_methods, ..
        } => remaining_methods.contains(&method),
        AuthResult::Success => false,
    }
}

/// Answer the server's keyboard-interactive prompts with the password. Every
/// prompt gets it: servers that use this for passwords ask one hidden
/// question. One that asks for something else, such as a one-time code,
/// can't be answered from here and fails.
async fn keyboard_interactive(
    handle: &mut Handle<Client>,
    user: &str,
    password: &str,
) -> Result<bool, russh::Error> {
    let mut reply = handle
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await?;
    for _ in 0..5 {
        match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { .. } => return Ok(false),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let answers = prompts.iter().map(|_| password.to_string()).collect();
                reply = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
        }
    }
    Ok(false)
}

fn key_path(ssh: &SshConfig) -> Result<PathBuf, String> {
    let path = ssh
        .key_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .ok_or("Choose the private key file to log in to the SSH server with.")?;
    Ok(match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir()
            .map(|home| home.join(rest))
            .unwrap_or_else(|| PathBuf::from(path)),
        None => PathBuf::from(path),
    })
}

fn explain_key_error(path: &Path, had_passphrase: bool, error: keys::Error) -> String {
    let path = path.display();
    match error {
        keys::Error::KeyIsEncrypted => {
            format!("The key {path} is protected by a passphrase. Enter it.")
        }
        keys::Error::IO(e) => format!("Can't read the key file {path}: {e}"),
        _ if had_passphrase => format!(
            "Couldn't open the key {path}. Check the passphrase, and that the file is a \
             private key: {error}"
        ),
        _ => format!("Couldn't read the key {path} as a private key: {error}"),
    }
}

/// Log in with each key the running SSH agent holds, until one works.
async fn agent_login(handle: &mut Handle<Client>, user: &str) -> Result<(), String> {
    #[cfg(unix)]
    {
        let agent = AgentClient::connect_env().await.map_err(|e| {
            format!("Couldn't reach the SSH agent through SSH_AUTH_SOCK: {e}. Start one, or log in with a key file.")
        })?;
        login_with_agent(handle, user, agent).await
    }
    #[cfg(windows)]
    {
        // The OpenSSH agent that ships with Windows, then Pageant.
        match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
            Ok(agent) => login_with_agent(handle, user, agent).await,
            Err(_) => {
                let agent = AgentClient::connect_pageant().await.map_err(|e| {
                    format!(
                        "Couldn't reach an SSH agent (the OpenSSH agent service or Pageant): {e}"
                    )
                })?;
                login_with_agent(handle, user, agent).await
            }
        }
    }
}

async fn login_with_agent<S: AgentStream + Unpin + Send + 'static>(
    handle: &mut Handle<Client>,
    user: &str,
    mut agent: AgentClient<S>,
) -> Result<(), String> {
    let identities: Vec<AgentIdentity> = agent
        .request_identities()
        .await
        .map_err(|e| format!("Couldn't list the SSH agent's keys: {e}"))?;
    if identities.is_empty() {
        return Err("The SSH agent holds no keys. Add one with ssh-add.".to_string());
    }
    let hash = handle
        .best_supported_rsa_hash()
        .await
        .map_err(|e| format!("SSH login failed: {e}"))?
        .flatten();
    for identity in &identities {
        let key = identity.public_key().into_owned();
        if let Ok(result) = handle
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await
            && result.success()
        {
            return Ok(());
        }
    }
    Err(format!(
        "The SSH server refused all {} of the SSH agent's keys for {user}.",
        identities.len()
    ))
}

/// What the tunnel's connections share: how to reach the SSH server, and
/// the session, reopened when it drops.
struct Link {
    ssh: SshConfig,
    files: HostKeyFiles,
    target_host: String,
    target_port: u16,
    session: Mutex<Option<Arc<Handle<Client>>>>,
    /// Why the last forwarded connection failed. sqlx only sees the socket
    /// close, so the driver reports this instead.
    last_error: StdMutex<Option<String>>,
}

impl Link {
    async fn session(&self) -> Result<Arc<Handle<Client>>, String> {
        let mut slot = self.session.lock().await;
        if let Some(session) = slot.as_ref().filter(|s| !s.is_closed()) {
            return Ok(session.clone());
        }
        let session = Arc::new(
            connect_session(&self.ssh, &self.files)
                .await
                .map_err(|e| e.to_string())?,
        );
        *slot = Some(session.clone());
        Ok(session)
    }

    async fn forward(&self, mut socket: TcpStream, peer: SocketAddr) {
        let channel = match self.open_channel(peer).await {
            Ok(channel) => channel,
            Err(message) => {
                eprintln!("SSH tunnel: {message}");
                *self.last_error.lock().unwrap() = Some(message);
                return;
            }
        };
        let mut stream = channel.into_stream();
        let _ = tokio::io::copy_bidirectional(&mut socket, &mut stream).await;
    }

    async fn open_channel(&self, peer: SocketAddr) -> Result<russh::Channel<client::Msg>, String> {
        let session = self.session().await?;
        let (host, port) = (&self.target_host, self.target_port);
        session
            .channel_open_direct_tcpip(
                host.as_str(),
                port.into(),
                peer.ip().to_string(),
                peer.port().into(),
            )
            .await
            .map_err(|e| match e {
                russh::Error::ChannelOpenFailure(
                    ChannelOpenFailure::AdministrativelyProhibited,
                ) => "The SSH server doesn't allow port forwarding (AllowTcpForwarding in \
                     its sshd_config)."
                    .to_string(),
                russh::Error::ChannelOpenFailure(ChannelOpenFailure::ConnectFailed) => format!(
                    "The SSH server couldn't reach the database at {host}:{port}. The host \
                     and port are looked up on the SSH server, so use the name or address \
                     the database has from there (localhost for one on the SSH server \
                     itself)."
                ),
                e => format!("Couldn't open a channel to {host}:{port} through SSH: {e}"),
            })
    }
}

/// A local port forwarded through an SSH server to the database.
pub struct Tunnel {
    local_port: u16,
    link: Arc<Link>,
    accept: JoinHandle<()>,
}

impl Tunnel {
    /// Connect and log in to the SSH server, then start listening. Logging
    /// in first means a wrong password or an untrusted host is reported as
    /// such, not as a database connection that closed.
    pub async fn open(
        ssh: &SshConfig,
        files: HostKeyFiles,
        target_host: &str,
        target_port: u16,
    ) -> Result<Self, ConnectError> {
        let session = connect_session(ssh, &files).await?;
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|e| format!("Couldn't open a local port for the SSH tunnel: {e}"))?;
        let local_port = listener
            .local_addr()
            .map_err(|e| format!("Couldn't open a local port for the SSH tunnel: {e}"))?
            .port();
        let link = Arc::new(Link {
            ssh: ssh.clone(),
            files,
            target_host: target_host.to_string(),
            target_port,
            session: Mutex::new(Some(Arc::new(session))),
            last_error: StdMutex::new(None),
        });
        let accept = tokio::spawn(accept_loop(listener, link.clone()));
        Ok(Self {
            local_port,
            link,
            accept,
        })
    }

    pub fn local_port(&self) -> u16 {
        self.local_port
    }

    /// Why the last connection through the tunnel failed, if one did.
    pub fn take_last_error(&self) -> Option<String> {
        self.link.last_error.lock().unwrap().take()
    }

    /// Stop listening and log out. Connections still open through the tunnel
    /// close with the session.
    pub async fn close(&self) {
        self.accept.abort();
        let session = self.link.session.lock().await.take();
        if let Some(session) = session {
            let _ = session
                .disconnect(Disconnect::ByApplication, "", "en")
                .await;
        }
    }
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        self.accept.abort();
    }
}

async fn accept_loop(listener: TcpListener, link: Arc<Link>) {
    loop {
        match listener.accept().await {
            Ok((socket, peer)) => {
                let _ = socket.set_nodelay(true);
                let link = link.clone();
                tokio::spawn(async move { link.forward(socket, peer).await });
            }
            Err(e) => {
                eprintln!("SSH tunnel: accepting a connection failed: {e}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{ScratchDir, dev_ssh_file};

    fn public_key(file: &str) -> PublicKey {
        keys::load_secret_key(dev_ssh_file(file), None)
            .unwrap()
            .public_key()
            .clone()
    }

    fn line(host: &str, key: &PublicKey) -> String {
        format!("{host} {}\n", key.to_openssh().unwrap())
    }

    struct Files {
        _dir: ScratchDir,
        files: HostKeyFiles,
    }

    fn files(user: &str, app: &str) -> Files {
        let dir = ScratchDir::new("waterfowl-known-hosts");
        let files = HostKeyFiles {
            app: dir.join("app_known_hosts"),
            user: Some(dir.join("user_known_hosts")),
        };
        std::fs::write(files.user.as_ref().unwrap(), user).unwrap();
        std::fs::write(&files.app, app).unwrap();
        Files { _dir: dir, files }
    }

    #[test]
    fn a_key_either_file_records_is_trusted() {
        let key = public_key("id_ed25519");
        for (user, app) in [
            (line("[db.example.com]:2222", &key), String::new()),
            (String::new(), line("[db.example.com]:2222", &key)),
        ] {
            let f = files(&user, &app);
            assert_eq!(
                verify("db.example.com", 2222, &key, &f.files),
                Ok(Verdict::Trusted)
            );
        }
    }

    #[test]
    fn a_key_neither_file_records_is_unknown() {
        let key = public_key("id_ed25519");
        // Recorded for port 22, not 2222; and for another host.
        let f = files(
            &line("db.example.com", &key),
            &line("[other.example.com]:2222", &key),
        );
        assert_eq!(
            verify("db.example.com", 2222, &key, &f.files),
            Ok(Verdict::Unknown)
        );
        // Neither file existing at all is the same.
        let missing = HostKeyFiles {
            app: f.files.app.with_extension("missing"),
            user: None,
        };
        assert_eq!(
            verify("db.example.com", 2222, &key, &missing),
            Ok(Verdict::Unknown)
        );
    }

    #[test]
    fn a_different_key_of_the_same_type_is_refused_even_if_the_other_file_trusts_it() {
        let presented = public_key("id_ed25519");
        let recorded = PublicKey::from_openssh(
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
        )
        .unwrap();
        let f = files(
            &format!("# comment\n{}", line("[db.example.com]:2222", &recorded)),
            &line("[db.example.com]:2222", &presented),
        );
        assert_eq!(
            verify("db.example.com", 2222, &presented, &f.files),
            Ok(Verdict::Changed {
                file: f.files.user.clone().unwrap(),
                line: 2,
            })
        );
    }

    #[test]
    fn an_unreadable_user_file_doesnt_stop_ours_being_checked() {
        let key = public_key("id_ed25519");
        let f = files(
            "db.example.com ssh-unknown not-base64\n",
            &line("db.example.com", &key),
        );
        assert_eq!(
            verify("db.example.com", 22, &key, &f.files),
            Ok(Verdict::Trusted)
        );
    }

    #[test]
    fn trusting_a_key_records_it_in_our_file_only() {
        let key = public_key("id_rsa");
        let f = files("", "");
        trust_host_key("db.example.com", 2222, &key.to_openssh().unwrap(), &f.files).unwrap();
        assert_eq!(
            verify("db.example.com", 2222, &key, &f.files),
            Ok(Verdict::Trusted)
        );
        assert_eq!(
            std::fs::read_to_string(&f.files.app).unwrap(),
            format!("[db.example.com]:2222 {}\n", key.to_openssh().unwrap())
        );
        assert_eq!(
            std::fs::read_to_string(f.files.user.as_ref().unwrap()).unwrap(),
            ""
        );
        assert!(trust_host_key("db.example.com", 22, "not a key", &f.files).is_err());
    }

    #[test]
    fn key_paths_expand_the_home_directory() {
        let ssh = |path: &str| SshConfig {
            host: "h".into(),
            port: "22".into(),
            user: "u".into(),
            auth: SshAuth::Key,
            key_path: Some(path.into()),
            secret: None,
        };
        let home = std::env::home_dir().unwrap();
        assert_eq!(
            key_path(&ssh(" ~/.ssh/id_ed25519 ")).unwrap(),
            home.join(".ssh/id_ed25519")
        );
        assert_eq!(
            key_path(&ssh("/keys/id")).unwrap(),
            PathBuf::from("/keys/id")
        );
        assert!(key_path(&ssh("  ")).is_err());
    }

    #[test]
    fn a_missing_passphrase_is_asked_for() {
        let path = PathBuf::from(dev_ssh_file("id_ed25519_passphrase"));
        let error = keys::load_secret_key(&path, None).unwrap_err();
        assert!(explain_key_error(&path, false, error).contains("protected by a passphrase"),);
        let error = keys::load_secret_key(&path, Some("wrong")).unwrap_err();
        assert!(explain_key_error(&path, true, error).contains("Check the passphrase"));
    }
}
