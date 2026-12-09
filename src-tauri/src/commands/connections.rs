//! Connection management commands.
//!
//! Handles testing, establishing, and closing database connections.
//! Connection CRUD is handled on the JavaScript side using SQLite.

use crate::drivers::{DatabaseDriver, DriverConnection};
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
#[tauri::command]
pub async fn establish_connection(
    state: tauri::State<'_, AppState>,
    id: String,
    connection: ConnectionConfig,
) -> Result<String, String> {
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
