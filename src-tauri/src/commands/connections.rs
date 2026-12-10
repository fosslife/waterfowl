//! Connection management commands.
//!
//! Handles testing, establishing, and closing database connections, and the
//! saved passwords in the system keychain. The rest of a saved connection is
//! stored on the JavaScript side, in SQLite.

use std::sync::Arc;

use crate::drivers::{DatabaseDriver, DriverConnection};
use crate::secrets::{self, Secrets, Storage};
use crate::state::AppState;
use crate::types::{ConnectionConfig, SessionActivity, SessionWork};

/// Test a connection without establishing a persistent connection.
#[tauri::command]
pub async fn test_connection(connection: ConnectionConfig) -> Result<String, String> {
    DriverConnection::test(&connection).await
}

/// Establish a persistent connection to a database.
/// Takes the connection config directly (no longer fetches from store).
///
/// Replacing a live connection for the same id closes the old pool, so a
/// reconnect can't strand one.
///
/// A saved connection's password is looked up here when `connection`
/// doesn't carry one.
#[tauri::command]
pub async fn establish_connection(
    state: tauri::State<'_, AppState>,
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
    mut connection: ConnectionConfig,
) -> Result<String, String> {
    // Nothing to look up: don't open the keychain (or prompt) for nothing.
    if connection.password.is_none() && connection.id.is_some() {
        connection = secrets::run(secrets.inner().clone(), move |s| {
            s.fill_password(&mut connection)?;
            Ok(connection)
        })
        .await?;
    }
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
) -> Result<Option<String>, String> {
    secrets::run(secrets.inner().clone(), move |s| s.get(&id)).await
}

/// Save a connection's password. `None` or an empty password removes the
/// saved one.
#[tauri::command]
pub async fn set_connection_password(
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
    password: Option<String>,
) -> Result<(), String> {
    secrets::run(secrets.inner().clone(), move |s| {
        s.set(&id, password.as_deref())
    })
    .await
}

/// Remove a connection's saved password, if it has one.
#[tauri::command]
pub async fn delete_connection_password(
    secrets: tauri::State<'_, Arc<Secrets>>,
    id: String,
) -> Result<(), String> {
    secrets::run(secrets.inner().clone(), move |s| s.delete(&id)).await
}

/// Where passwords are saved: the system keychain, or the file used when
/// there is none. The connection form explains the file.
#[tauri::command]
pub async fn password_storage(secrets: tauri::State<'_, Arc<Secrets>>) -> Result<Storage, String> {
    secrets::run(secrets.inner().clone(), |s| s.storage()).await
}
