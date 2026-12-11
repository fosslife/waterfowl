//! Saved connection passwords, and the SSH password or key passphrase of a
//! connection that tunnels through SSH.
//!
//! They go in the operating system's credential store: Keychain on macOS,
//! Credential Manager on Windows, and the Secret Service on Linux (GNOME
//! Keyring, KWallet, KeePassXC, oo7 and others provide it).
//!
//! Plenty of Linux setups run no Secret Service at all. There, passwords go in
//! `passwords.json` instead, readable only by the user, the way PostgreSQL's
//! own `~/.pgpass` works. Only this side reads it: it is kept out of
//! `waterfowl.db`, which the webview can query. A Secret Service that appears
//! later takes the file's passwords over at the next start.
//!
//! Only a store that is missing falls back to the file. One that is there but
//! locked, or that the user refuses access to, is an error: a "Deny" must not
//! quietly put the password in a file instead.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use keyring_core::{CredentialStore, Entry, Error};
use serde::{Deserialize, Serialize};

use crate::types::ConnectionConfig;

/// The service every keychain password is filed under. It is the bundle
/// identifier, so the entries are easy to recognise in the OS's own password
/// manager.
const SERVICE: &str = "com.fosslife.waterfowl";

/// Whether a missing credential store means saving to the file. Only on
/// Linux and the BSDs: macOS and Windows always have theirs.
const FILE_FALLBACK: bool = cfg!(all(
    unix,
    not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "android"
    ))
));

/// Which of a connection's secrets is meant. Each is filed under its own
/// name, so a connection can have both.
#[derive(Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SecretKind {
    /// The database password, filed under the connection's id, as it always
    /// was.
    #[default]
    Database,
    /// The SSH password, or the SSH key's passphrase.
    Ssh,
}

/// The name a connection's secret is filed under.
pub fn account(connection_id: &str, kind: SecretKind) -> String {
    match kind {
        SecretKind::Database => connection_id.to_string(),
        SecretKind::Ssh => format!("{connection_id}:ssh"),
    }
}

/// Whether connecting needs a saved secret looked up, so the keychain isn't
/// opened (or a prompt shown) for nothing.
pub fn needs_lookup(connection: &ConnectionConfig) -> bool {
    connection.id.is_some()
        && (connection.password.is_none()
            || connection
                .ssh
                .as_ref()
                .is_some_and(|ssh| ssh.secret.is_none() && ssh.auth.uses_secret()))
}

/// Where passwords are saved, for the connection form to explain.
#[derive(Serialize, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Storage {
    Keychain,
    File { path: String },
}

pub struct Secrets {
    /// Opened on first use, not at startup: connecting to a Secret Service
    /// can start one, and an app that never saves a password needn't.
    /// `Ok(None)` means there is none, and the file is used.
    keychain: OnceLock<Result<Option<Keychain>, String>>,
    file: PasswordFile,
}

impl Secrets {
    pub fn new(file_path: PathBuf) -> Self {
        Self {
            keychain: OnceLock::new(),
            file: PasswordFile::new(file_path),
        }
    }

    fn keychain(&self) -> Result<Option<&Keychain>, String> {
        self.keychain
            .get_or_init(open_keychain)
            .as_ref()
            .map(Option::as_ref)
            .map_err(Clone::clone)
    }

    pub fn storage(&self) -> Result<Storage, String> {
        Ok(match self.keychain()? {
            Some(_) => Storage::Keychain,
            None => Storage::File {
                path: self.file.path.display().to_string(),
            },
        })
    }

    /// The saved password, or `None` when the connection has none.
    pub fn get(&self, connection_id: &str) -> Result<Option<String>, String> {
        if let Some(keychain) = self.keychain()?
            && let Some(password) = keychain.get(connection_id)?
        {
            return Ok(Some(password));
        }
        // With a keychain, the file can still hold a password saved before
        // the keychain appeared that hasn't been moved yet.
        self.file.get(connection_id)
    }

    /// Save `password`; `None` or an empty one removes any saved password,
    /// the same as a connection saved with the field left blank.
    pub fn set(&self, connection_id: &str, password: Option<&str>) -> Result<(), String> {
        let password = password.filter(|p| !p.is_empty());
        match (self.keychain()?, password) {
            (Some(keychain), Some(password)) => {
                keychain.set(connection_id, password)?;
                self.file.delete(connection_id)
            }
            (Some(_), None) => self.delete(connection_id),
            (None, Some(password)) => self.file.set(connection_id, password),
            (None, None) => self.file.delete(connection_id),
        }
    }

    /// Remove the saved password. Not having one is not an error.
    pub fn delete(&self, connection_id: &str) -> Result<(), String> {
        if let Some(keychain) = self.keychain()? {
            keychain.delete(connection_id)?;
        }
        self.file.delete(connection_id)
    }

    /// Fill in a saved connection's password and SSH secret, unless the
    /// config already carries them (a password typed into the form, or one not yet moved out
    /// of SQLite).
    pub fn fill_secrets(&self, connection: &mut ConnectionConfig) -> Result<(), String> {
        let Some(id) = connection.id.clone() else {
            return Ok(());
        };
        if connection.password.is_none() {
            connection.password = self.get(&id)?;
        }
        if let Some(ssh) = connection.ssh.as_mut()
            && ssh.secret.is_none()
            && ssh.auth.uses_secret()
        {
            ssh.secret = self.get(&account(&id, SecretKind::Ssh))?;
        }
        Ok(())
    }

    /// Move passwords saved to the file while there was no keychain into one
    /// there is now. Returns how many moved. Doesn't touch the keychain at all
    /// when there is no file, which is almost always.
    pub fn move_file_into_keychain(&self) -> Result<usize, String> {
        if !self.file.exists() {
            return Ok(0);
        }
        let Some(keychain) = self.keychain()? else {
            return Ok(0);
        };
        self.file
            .drain_into(|id, password| keychain.set(id, password))
    }
}

/// Run `op` on a blocking thread: keychain calls can wait on D-Bus, or on
/// macOS on the user answering an access prompt.
pub async fn run<T, F>(secrets: Arc<Secrets>, op: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Secrets) -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || op(&secrets))
        .await
        .map_err(|e| e.to_string())?
}

fn open_keychain() -> Result<Option<Keychain>, String> {
    match native_store() {
        Ok(store) => Ok(Some(Keychain(store))),
        Err(e) if FILE_FALLBACK => {
            eprintln!("No Secret Service ({e}); saving passwords to a file instead");
            Ok(None)
        }
        Err(e) => Err(describe(&e)),
    }
}

fn native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    #[cfg(target_os = "macos")]
    let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(target_os = "windows")]
    let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()?;
    // Connects to the Secret Service over D-Bus, so this is where a missing
    // one shows up; a locked one only fails later, on a read or write.
    #[cfg(all(
        unix,
        not(any(target_os = "macos", target_os = "ios", target_os = "android"))
    ))]
    let store: Arc<CredentialStore> = zbus_secret_service_keyring_store::Store::new()?;
    #[cfg(any(target_os = "ios", target_os = "android"))]
    let store: Arc<CredentialStore> = {
        return Err(Error::NotSupportedByStore(
            "saved passwords aren't supported on this platform".to_string(),
        ));
    };
    Ok(store)
}

fn describe(e: &Error) -> String {
    format!("Couldn't use the system keychain: {e}")
}

/// The OS credential store, with "no such entry" turned into `None`.
struct Keychain(Arc<CredentialStore>);

impl Keychain {
    fn entry(&self, connection_id: &str) -> Result<Entry, String> {
        Entry::new_in_store(&self.0, SERVICE, connection_id).map_err(|e| describe(&e))
    }

    fn get(&self, connection_id: &str) -> Result<Option<String>, String> {
        match self.entry(connection_id)?.get_password() {
            Ok(password) => Ok(Some(password)),
            Err(Error::NoEntry) => Ok(None),
            Err(e) => Err(describe(&e)),
        }
    }

    fn set(&self, connection_id: &str, password: &str) -> Result<(), String> {
        self.entry(connection_id)?
            .set_password(password)
            .map_err(|e| describe(&e))
    }

    fn delete(&self, connection_id: &str) -> Result<(), String> {
        match self.entry(connection_id)?.delete_credential() {
            Ok(()) | Err(Error::NoEntry) => Ok(()),
            Err(e) => Err(describe(&e)),
        }
    }
}

/// Passwords by connection id, as JSON, readable and writable only by the
/// user. Removed once it holds none.
struct PasswordFile {
    path: PathBuf,
    /// Serializes read-modify-write cycles; commands run concurrently.
    lock: Mutex<()>,
}

type PasswordMap = BTreeMap<String, String>;

impl PasswordFile {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    fn exists(&self) -> bool {
        self.path.exists()
    }

    fn get(&self, connection_id: &str) -> Result<Option<String>, String> {
        let _guard = self.lock.lock().unwrap();
        Ok(self.read()?.remove(connection_id))
    }

    fn set(&self, connection_id: &str, password: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.read()?;
        map.insert(connection_id.to_string(), password.to_string());
        self.write(&map)
    }

    fn delete(&self, connection_id: &str) -> Result<(), String> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.read()?;
        if map.remove(connection_id).is_none() {
            return Ok(());
        }
        self.write(&map)
    }

    /// Hand every password to `save`, dropping each one `save` accepts. One it
    /// refuses stays, and the first refusal is returned after the rest moved.
    fn drain_into(
        &self,
        mut save: impl FnMut(&str, &str) -> Result<(), String>,
    ) -> Result<usize, String> {
        let _guard = self.lock.lock().unwrap();
        let mut map = self.read()?;
        let mut moved = 0;
        let mut first_error = None;
        map.retain(|id, password| match save(id, password) {
            Ok(()) => {
                moved += 1;
                false
            }
            Err(e) => {
                first_error.get_or_insert(e);
                true
            }
        });
        if moved > 0 {
            self.write(&map)?;
        }
        first_error.map_or(Ok(moved), Err)
    }

    /// A missing file is an empty one. A damaged one is an error rather than
    /// empty, so the next save doesn't overwrite passwords it couldn't read.
    fn read(&self) -> Result<PasswordMap, String> {
        let text = match fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(PasswordMap::new()),
            Err(e) => return Err(self.error("read", e)),
        };
        serde_json::from_str(&text).map_err(|e| {
            format!(
                "The saved passwords file {} is damaged ({e}). Fix or remove it.",
                self.path.display()
            )
        })
    }

    /// Replace the file in one step (a crash leaves the old one or the new
    /// one), created readable only by the user.
    fn write(&self, map: &PasswordMap) -> Result<(), String> {
        if map.is_empty() {
            return match fs::remove_file(&self.path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
                Err(e) => Err(self.error("remove", e)),
            };
        }
        let json = serde_json::to_vec_pretty(map).map_err(|e| e.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        write_private(&tmp, &json)
            .and_then(|()| fs::rename(&tmp, &self.path))
            .map_err(|e| self.error("write", e))
    }

    fn error(&self, action: &str, e: std::io::Error) -> String {
        format!(
            "Couldn't {action} the saved passwords file {}: {e}",
            self.path.display()
        )
    }
}

fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        options.mode(0o600);
        let mut file = options.open(path)?;
        // `mode` only applies when the file is created; a leftover from a
        // crash keeps whatever it had.
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
        file.write_all(contents)?;
        file.sync_all()
    }
    #[cfg(not(unix))]
    {
        let mut file = options.open(path)?;
        file.write_all(contents)?;
        file.sync_all()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory under the system temp dir, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("waterfowl-secrets-{}", uuid::Uuid::new_v4()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn file(&self) -> PathBuf {
            self.0.join("passwords.json")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Secrets over an in-memory keychain, or none (`keychain: false`).
    fn secrets(dir: &TempDir, keychain: bool) -> Secrets {
        let store: Option<Arc<CredentialStore>> =
            keychain.then(|| keyring_core::sample::Store::new().unwrap() as _);
        let secrets = Secrets::new(dir.file());
        secrets.keychain.set(Ok(store.map(Keychain))).ok().unwrap();
        secrets
    }

    fn file_contents(dir: &TempDir) -> Option<PasswordMap> {
        let text = fs::read_to_string(dir.file()).ok()?;
        Some(serde_json::from_str(&text).unwrap())
    }

    fn config(id: Option<&str>, password: Option<&str>) -> ConnectionConfig {
        ConnectionConfig {
            id: id.map(str::to_string),
            name: "test".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: "postgres".to_string(),
            password: password.map(str::to_string),
            database: "postgres".to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
        }
    }

    #[test]
    fn saves_reads_replaces_and_deletes_with_either_store() {
        for keychain in [true, false] {
            let dir = TempDir::new();
            let s = secrets(&dir, keychain);
            assert_eq!(s.get("c1").unwrap(), None);

            s.set("c1", Some("s3cret")).unwrap();
            s.set("c2", Some("other")).unwrap();
            assert_eq!(s.get("c1").unwrap().as_deref(), Some("s3cret"));

            s.set("c1", Some("changed")).unwrap();
            assert_eq!(s.get("c1").unwrap().as_deref(), Some("changed"));

            s.delete("c1").unwrap();
            assert_eq!(s.get("c1").unwrap(), None, "keychain: {keychain}");
            assert_eq!(s.get("c2").unwrap().as_deref(), Some("other"));
        }
    }

    #[test]
    fn with_a_keychain_nothing_is_written_to_the_file() {
        let dir = TempDir::new();
        let s = secrets(&dir, true);
        s.set("c1", Some("s3cret")).unwrap();
        assert!(!dir.file().exists());
        assert_eq!(s.storage().unwrap(), Storage::Keychain);
    }

    #[test]
    fn without_a_keychain_passwords_go_to_the_file() {
        let dir = TempDir::new();
        let s = secrets(&dir, false);
        s.set("c1", Some("s3cret")).unwrap();

        assert_eq!(
            file_contents(&dir),
            Some(PasswordMap::from([("c1".into(), "s3cret".into())]))
        );
        assert_eq!(
            s.storage().unwrap(),
            Storage::File {
                path: dir.file().display().to_string()
            }
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_only_by_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new();
        let s = secrets(&dir, false);
        // A leftover temp file with loose permissions must not keep them.
        fs::write(dir.file().with_extension("json.tmp"), "{}").unwrap();
        fs::set_permissions(
            dir.file().with_extension("json.tmp"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();

        s.set("c1", Some("s3cret")).unwrap();

        let mode = fs::metadata(dir.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn the_file_goes_once_it_holds_no_passwords() {
        let dir = TempDir::new();
        let s = secrets(&dir, false);
        s.set("c1", Some("s3cret")).unwrap();
        s.delete("c1").unwrap();
        assert!(!dir.file().exists());
    }

    #[test]
    fn saving_no_password_removes_the_saved_one() {
        for keychain in [true, false] {
            for blank in [None, Some("")] {
                let dir = TempDir::new();
                let s = secrets(&dir, keychain);
                s.set("c1", Some("s3cret")).unwrap();
                s.set("c1", blank).unwrap();
                assert_eq!(s.get("c1").unwrap(), None, "{keychain} {blank:?}");
            }
        }
    }

    #[test]
    fn deleting_a_missing_password_is_fine() {
        for keychain in [true, false] {
            let dir = TempDir::new();
            let s = secrets(&dir, keychain);
            s.delete("never-saved").unwrap();
            s.set("never-saved", None).unwrap();
        }
    }

    #[test]
    fn a_damaged_file_is_an_error_and_is_left_alone() {
        let dir = TempDir::new();
        fs::write(dir.file(), "not json").unwrap();
        let s = secrets(&dir, false);

        assert!(s.get("c1").unwrap_err().contains("damaged"));
        assert!(s.set("c1", Some("s3cret")).unwrap_err().contains("damaged"));
        assert_eq!(fs::read_to_string(dir.file()).unwrap(), "not json");
    }

    #[test]
    fn a_keychain_that_appears_later_still_finds_file_passwords() {
        let dir = TempDir::new();
        secrets(&dir, false).set("c1", Some("from-file")).unwrap();

        let s = secrets(&dir, true);
        assert_eq!(s.get("c1").unwrap().as_deref(), Some("from-file"));

        // Saving again moves it into the keychain and out of the file.
        s.set("c1", Some("from-file")).unwrap();
        assert!(!dir.file().exists());
        assert_eq!(s.get("c1").unwrap().as_deref(), Some("from-file"));
    }

    #[test]
    fn moves_file_passwords_into_a_keychain_that_appeared() {
        let dir = TempDir::new();
        let before = secrets(&dir, false);
        before.set("c1", Some("one")).unwrap();
        before.set("c2", Some("two")).unwrap();

        let s = secrets(&dir, true);
        assert_eq!(s.move_file_into_keychain().unwrap(), 2);

        assert!(!dir.file().exists());
        assert_eq!(s.get("c1").unwrap().as_deref(), Some("one"));
        assert_eq!(s.get("c2").unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn moving_needs_both_a_file_and_a_keychain() {
        let dir = TempDir::new();
        assert_eq!(secrets(&dir, true).move_file_into_keychain().unwrap(), 0);

        let without = secrets(&dir, false);
        without.set("c1", Some("s3cret")).unwrap();
        assert_eq!(without.move_file_into_keychain().unwrap(), 0);
        assert!(dir.file().exists());
    }

    #[test]
    fn a_password_the_keychain_refuses_stays_in_the_file() {
        let dir = TempDir::new();
        let s = secrets(&dir, false);
        s.set("ok", Some("one")).unwrap();
        s.set("refused", Some("two")).unwrap();

        let result = s.file.drain_into(|id, _| {
            if id == "refused" {
                Err("locked".to_string())
            } else {
                Ok(())
            }
        });

        assert_eq!(result, Err("locked".to_string()));
        assert_eq!(
            file_contents(&dir),
            Some(PasswordMap::from([("refused".into(), "two".into())]))
        );
    }

    #[test]
    fn fills_in_the_saved_password() {
        let dir = TempDir::new();
        let s = secrets(&dir, true);
        s.set("c1", Some("s3cret")).unwrap();

        let mut conn = config(Some("c1"), None);
        s.fill_secrets(&mut conn).unwrap();
        assert_eq!(conn.password.as_deref(), Some("s3cret"));
    }

    #[test]
    fn a_password_already_given_wins() {
        let dir = TempDir::new();
        let s = secrets(&dir, true);
        s.set("c1", Some("saved")).unwrap();

        let mut conn = config(Some("c1"), Some("typed"));
        s.fill_secrets(&mut conn).unwrap();
        assert_eq!(conn.password.as_deref(), Some("typed"));
    }

    #[test]
    fn leaves_connections_without_a_saved_password_alone() {
        let dir = TempDir::new();
        let s = secrets(&dir, true);
        let mut unsaved = config(None, None);
        s.fill_secrets(&mut unsaved).unwrap();
        assert_eq!(unsaved.password, None);

        let mut no_password = config(Some("c1"), None);
        s.fill_secrets(&mut no_password).unwrap();
        assert_eq!(no_password.password, None);
    }

    #[test]
    fn fills_in_the_ssh_secret_filed_apart_from_the_password() {
        use crate::types::{SshAuth, SshConfig};
        let dir = TempDir::new();
        let s = secrets(&dir, true);
        s.set("c1", Some("db")).unwrap();
        s.set(&account("c1", SecretKind::Ssh), Some("ssh")).unwrap();

        let ssh = |auth| SshConfig {
            host: "bastion".into(),
            port: "22".into(),
            user: "me".into(),
            auth,
            key_path: None,
            secret: None,
        };
        let mut conn = ConnectionConfig {
            ssh: Some(ssh(SshAuth::Password)),
            ..config(Some("c1"), None)
        };
        assert!(needs_lookup(&conn));
        s.fill_secrets(&mut conn).unwrap();
        assert_eq!(conn.password.as_deref(), Some("db"));
        assert_eq!(conn.ssh.unwrap().secret.as_deref(), Some("ssh"));

        // The agent needs no secret, so none is looked up.
        let mut conn = ConnectionConfig {
            ssh: Some(ssh(SshAuth::Agent)),
            ..config(Some("c1"), Some("typed"))
        };
        assert!(!needs_lookup(&conn));
        s.fill_secrets(&mut conn).unwrap();
        assert_eq!(conn.ssh.unwrap().secret, None);
    }
}
