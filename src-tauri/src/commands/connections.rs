//! Connection management commands.
//!
//! Handles testing, establishing, and closing database connections, and the
//! saved passwords in the system keychain. The rest of a saved connection is
//! stored on the JavaScript side, in SQLite.

use std::sync::Arc;

use crate::drivers::{DatabaseDriver, DriverConnection};
use crate::secrets::{self, SecretKind, Secrets, Storage};
use crate::ssh::{self, HostKeyFiles};
use crate::state::AppState;
use crate::types::{ConnectError, ConnectionConfig, SessionActivity, SessionWork};

/// Test a connection without establishing a persistent connection. The form
/// sends what it shows, secrets included, so nothing is looked up.
#[tauri::command]
pub async fn test_connection(
    host_keys: tauri::State<'_, HostKeyFiles>,
    mut connection: ConnectionConfig,
) -> Result<String, ConnectError> {
    connection.host_keys = Some(host_keys.inner().clone());
    DriverConnection::test(&connection).await
}

/// Trust an SSH server's host key, after the user has compared its
/// fingerprint. `key` is the one an `unknown_host_key` error carried.
#[tauri::command]
pub async fn trust_ssh_host_key(
    host_keys: tauri::State<'_, HostKeyFiles>,
    host: String,
    port: u16,
    key: String,
) -> Result<(), String> {
    ssh::trust_host_key(&host, port, &key, host_keys.inner())
}

/// Establish a persistent connection to a database.
/// Takes the connection config directly (no longer fetches from store).
///
/// Replacing a live connection for the same id closes the old pool, so a
/// reconnect can't strand one.
///
/// A saved connection's password and SSH secret are looked up here when
/// `connection` doesn't carry them.
#[tauri::command]
pub async fn establish_connection(
    state: tauri::State<'_, AppState>,
    secrets: tauri::State<'_, Arc<Secrets>>,
    host_keys: tauri::State<'_, HostKeyFiles>,
    id: String,
    mut connection: ConnectionConfig,
) -> Result<String, ConnectError> {
    if secrets::needs_lookup(&connection) {
        connection = secrets::run(secrets.inner().clone(), move |s| {
            s.fill_secrets(&mut connection)?;
            Ok(connection)
        })
        .await?;
    }
    connection.host_keys = Some(host_keys.inner().clone());
    let driver_conn = DriverConnection::connect(&connection).await?;

    let replaced = state.connections.lock().unwrap().insert(id, driver_conn);
    if let Some(old) = replaced {
        old.close().await;
    }

    Ok("Connected".to_string())
}

/// The connection's editor sessions that closing it would cost something: an
/// open transaction, or a statement still running. The frontend asks before
/// leaving a connection so it can warn instead of silently rolling back.
#[tauri::command]
pub async fn sessions_with_open_work(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Vec<SessionWork>, String> {
    let mut work = Vec::new();
    for (session_id, session) in state.sessions_for(&id) {
        let activity = session.activity().await;
        if activity != SessionActivity::Idle {
            work.push(SessionWork {
                session_id,
                activity,
            });
        }
    }
    Ok(work)
}

/// Close an active database connection.
///
/// Everything is taken out of shared state before the first await. Closing a
/// session waits for any statement running on it, and if the removal waited
/// too, a reconnect for the same id landing in the meantime would be the
/// connection removed.
#[tauri::command]
pub async fn close_connection(state: tauri::State<'_, AppState>, id: String) -> Result<(), String> {
    // Editor sessions hold their own connections to this database, so they have
    // to go too — otherwise they would sit open against a database the user
    // believes they have disconnected from.
    let sessions = state.take_sessions_for(&id);
    let conn = state.connections.lock().unwrap().remove(&id);

    for session in sessions {
        session.close().await;
    }
    if let Some(conn) = conn {
        conn.close().await;
    }

    Ok(())
}

/// The password saved for a connection, or `None` if it has none. Only the
/// edit form needs it; connecting reads it on this side.
#[tauri::command]
pub async fn get_connection_password(
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
    kind: Option<SecretKind>,
) -> Result<Option<String>, String> {
    let account = secrets::account(&id, kind.unwrap_or_default());
    secrets::run(secrets.inner().clone(), move |s| s.get(&account)).await
}

/// Save a connection's password. `None` or an empty password removes the
/// saved one.
#[tauri::command]
pub async fn set_connection_password(
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
    kind: Option<SecretKind>,
    password: Option<String>,
) -> Result<(), String> {
    let account = secrets::account(&id, kind.unwrap_or_default());
    secrets::run(secrets.inner().clone(), move |s| {
        s.set(&account, password.as_deref())
    })
    .await
}

/// Remove a connection's saved password, if it has one.
#[tauri::command]
pub async fn delete_connection_password(
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
    kind: Option<SecretKind>,
) -> Result<(), String> {
    let account = secrets::account(&id, kind.unwrap_or_default());
    secrets::run(secrets.inner().clone(), move |s| s.delete(&account)).await
}

/// Where passwords are saved: the system keychain, or the file used when
/// there is none. The connection form explains the file.
#[tauri::command]
pub async fn password_storage(secrets: tauri::State<'_, Arc<Secrets>>) -> Result<Storage, String> {
    secrets::run(secrets.inner().clone(), |s| s.storage()).await
}
