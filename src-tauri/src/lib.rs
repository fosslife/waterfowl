//! Waterfowl - A cross-platform database management GUI.
//!
//! This is the main entry point for the Tauri application.
//! The codebase is organized as follows:
//!
//! - `types.rs` - Shared data structures (ConnectionConfig, QueryResult, etc.)
//! - `state.rs` - Application state management
//! - `secrets.rs` - Connection passwords: the OS keychain, or a private file
//! - `ssh.rs` - SSH tunnels to databases only an SSH server can reach
//! - `commands/` - Tauri command handlers
//!   - `connections.rs` - Connection CRUD operations
//!   - `queries.rs` - Query execution and schema introspection
//! - `drivers/` - Database driver implementations
//!   - `mod.rs` - Driver trait and connection enum
//!   - `postgres/` - PostgreSQL driver
//!
//! To add support for a new database (e.g., MySQL):
//! 1. Create `drivers/mysql/mod.rs` implementing `DatabaseDriver`
//! 2. Add `MySQL(MySqlDriver)` variant to `DriverConnection` enum
//! 3. Update `DriverConnection::connect()` and `DriverConnection::test()`

mod commands;
mod drivers;
mod exporters;
mod secrets;
mod sql;
mod ssh;
mod state;
mod types;

#[cfg(test)]
mod test_support;

use secrets::Secrets;
use state::AppState;
use std::env;
use std::sync::Arc;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_sql::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .manage(AppState::new())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            // Connection commands
            commands::test_connection,
            commands::establish_connection,
            commands::close_connection,
            commands::sessions_with_open_work,
            commands::get_connection_password,
            commands::set_connection_password,
            commands::delete_connection_password,
            commands::password_storage,
            commands::trust_ssh_host_key,
            // Query commands
            commands::get_schemas,
            commands::get_tables,
            commands::get_table_data,
            commands::get_filtered_table_data,
            commands::get_view_data,
            commands::get_database_info,
            commands::get_schema_objects,
            commands::get_function_info,
            commands::get_sequence_info,
            commands::get_table_structure,
            commands::get_enum_values,
            commands::execute_query,
            commands::execute_script,
            commands::open_session,
            commands::close_session,
            // Export commands
            commands::export_table_streaming,
            commands::cancel_export,
            commands::write_text_file,
        ])
        .setup(|app| {
            // Beside waterfowl.db, which tauri-plugin-sql keeps in the app
            // config directory.
            let secrets = Arc::new(Secrets::new(
                app.path().app_config_dir()?.join("passwords.json"),
            ));
            app.manage(secrets.clone());
            // Host keys the user has trusted, beside the passwords.
            app.manage(ssh::HostKeyFiles::new(
                app.path().app_config_dir()?.join("known_hosts"),
            ));
            // Passwords saved to the file while there was no keychain move
            // into one that has appeared since.
            tauri::async_runtime::spawn_blocking(move || match secrets.move_file_into_keychain() {
                Ok(0) => {}
                Ok(n) => eprintln!("Moved {n} saved password(s) into the system keychain"),
                Err(e) => eprintln!("Couldn't move saved passwords into the system keychain: {e}"),
            });

            let process_arg: Vec<String> = env::args().collect();
            if process_arg.contains(&"--debug".to_string()) {
                // in prod build, if --debug is passed, open devtools
                app.get_webview_window("main").unwrap().open_devtools();
            }

            // open devtools in dev build anyway
            #[cfg(debug_assertions)]
            app.get_webview_window("main").unwrap().open_devtools();

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
