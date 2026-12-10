//! Connection passwords, kept in the operating system's credential store:
//! Keychain on macOS, Credential Manager on Windows, and the Secret Service
//! (GNOME Keyring, KWallet) on Linux.
//!
//! SQLite holds everything else about a saved connection. Its password is
//! filed here under the connection's id, so it never sits in a plain-text file
//! the webview can read back.

use std::sync::{Arc, LazyLock};

use keyring_core::{CredentialStore, Entry, Error};

use crate::types::ConnectionConfig;

/// The service every password is filed under. It is the bundle identifier, so
/// the entries are easy to recognise in the OS's own password manager.
const SERVICE: &str = "com.fosslife.waterfowl";

/// Opened on first use, not at startup: on Linux without a Secret Service the
/// app still runs, and only saving or reading a password fails.
static NATIVE_STORE: LazyLock<Result<Arc<CredentialStore>, String>> =
    LazyLock::new(|| native_store().map_err(|e| describe(&e)));

fn native_store() -> keyring_core::Result<Arc<CredentialStore>> {
    #[cfg(target_os = "macos")]
    let store: Arc<CredentialStore> = apple_native_keyring_store::keychain::Store::new()?;
    #[cfg(target_os = "windows")]
    let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()?;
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

/// Run `op` against the native store on a blocking thread. Keychain calls can
/// wait on D-Bus, or on macOS on the user answering an access prompt.
async fn with_native_store<T, F>(op: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Arc<CredentialStore>) -> keyring_core::Result<T> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || {
        let store = NATIVE_STORE.as_ref().map_err(Clone::clone)?;
        op(store).map_err(|e| describe(&e))
    })
    .await
    .map_err(|e| e.to_string())?
}

fn entry(store: &Arc<CredentialStore>, connection_id: &str) -> keyring_core::Result<Entry> {
    Entry::new_in_store(store, SERVICE, connection_id)
}

/// The saved password, or `None` when the connection has none.
fn get_in(
    store: &Arc<CredentialStore>,
    connection_id: &str,
) -> keyring_core::Result<Option<String>> {
    match entry(store, connection_id)?.get_password() {
        Ok(password) => Ok(Some(password)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Save `password`; `None` or an empty one removes any saved password, the
/// same as a connection saved with the field left blank.
fn set_in(
    store: &Arc<CredentialStore>,
    connection_id: &str,
    password: Option<&str>,
) -> keyring_core::Result<()> {
    match password.filter(|p| !p.is_empty()) {
        Some(password) => entry(store, connection_id)?.set_password(password),
        None => delete_in(store, connection_id),
    }
}

/// Remove the saved password. Not having one is not an error.
fn delete_in(store: &Arc<CredentialStore>, connection_id: &str) -> keyring_core::Result<()> {
    match entry(store, connection_id)?.delete_credential() {
        Ok(()) | Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(e),
    }
}

/// Fill in a saved connection's password from the store, unless the config
/// already carries one (a password typed into the form, or one not yet moved
/// out of SQLite).
fn fill_password_in(
    store: &Arc<CredentialStore>,
    connection: &mut ConnectionConfig,
) -> keyring_core::Result<()> {
    if connection.password.is_some() {
        return Ok(());
    }
    if let Some(id) = &connection.id {
        connection.password = get_in(store, id)?;
    }
    Ok(())
}

pub async fn get(connection_id: String) -> Result<Option<String>, String> {
    with_native_store(move |store| get_in(store, &connection_id)).await
}

pub async fn set(connection_id: String, password: Option<String>) -> Result<(), String> {
    with_native_store(move |store| set_in(store, &connection_id, password.as_deref())).await
}

pub async fn delete(connection_id: String) -> Result<(), String> {
    with_native_store(move |store| delete_in(store, &connection_id)).await
}

pub async fn fill_password(mut connection: ConnectionConfig) -> Result<ConnectionConfig, String> {
    // Nothing to look up: don't open the store (or prompt) for nothing.
    if connection.password.is_some() || connection.id.is_none() {
        return Ok(connection);
    }
    with_native_store(move |store| {
        fill_password_in(store, &mut connection)?;
        Ok(connection)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Arc<CredentialStore> {
        keyring_core::sample::Store::new().unwrap()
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
        }
    }

    #[test]
    fn saves_reads_and_replaces_a_password() {
        let store = store();
        assert_eq!(get_in(&store, "c1").unwrap(), None);

        set_in(&store, "c1", Some("s3cret")).unwrap();
        assert_eq!(get_in(&store, "c1").unwrap().as_deref(), Some("s3cret"));

        set_in(&store, "c1", Some("changed")).unwrap();
        assert_eq!(get_in(&store, "c1").unwrap().as_deref(), Some("changed"));
    }

    #[test]
    fn keeps_each_connection_separate() {
        let store = store();
        set_in(&store, "c1", Some("one")).unwrap();
        set_in(&store, "c2", Some("two")).unwrap();
        delete_in(&store, "c1").unwrap();

        assert_eq!(get_in(&store, "c1").unwrap(), None);
        assert_eq!(get_in(&store, "c2").unwrap().as_deref(), Some("two"));
    }

    #[test]
    fn saving_no_password_removes_the_saved_one() {
        let store = store();
        for blank in [None, Some("")] {
            set_in(&store, "c1", Some("s3cret")).unwrap();
            set_in(&store, "c1", blank).unwrap();
            assert_eq!(get_in(&store, "c1").unwrap(), None, "{blank:?}");
        }
    }

    #[test]
    fn deleting_a_missing_password_is_fine() {
        let store = store();
        delete_in(&store, "never-saved").unwrap();
        set_in(&store, "never-saved", None).unwrap();
    }

    #[test]
    fn fills_in_the_saved_password() {
        let store = store();
        set_in(&store, "c1", Some("s3cret")).unwrap();

        let mut conn = config(Some("c1"), None);
        fill_password_in(&store, &mut conn).unwrap();
        assert_eq!(conn.password.as_deref(), Some("s3cret"));
    }

    #[test]
    fn a_password_already_given_wins() {
        let store = store();
        set_in(&store, "c1", Some("saved")).unwrap();

        let mut conn = config(Some("c1"), Some("typed"));
        fill_password_in(&store, &mut conn).unwrap();
        assert_eq!(conn.password.as_deref(), Some("typed"));
    }

    #[test]
    fn leaves_connections_without_a_saved_password_alone() {
        let store = store();
        let mut unsaved = config(None, None);
        fill_password_in(&store, &mut unsaved).unwrap();
        assert_eq!(unsaved.password, None);

        let mut no_password = config(Some("c1"), None);
        fill_password_in(&store, &mut no_password).unwrap();
        assert_eq!(no_password.password, None);
    }
}
