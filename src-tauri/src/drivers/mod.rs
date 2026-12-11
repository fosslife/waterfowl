//! Database driver abstraction layer.
//!
//! This module provides a unified interface for different database backends.
//! To add support for a new database (e.g., MySQL):
//! 1. Create a new module under `drivers/` (e.g., `drivers/mysql/`)
//! 2. Implement the `DatabaseDriver` trait
//! 3. Add the new driver to `DriverConnection` enum
//! 4. Update `create_driver` to handle the new driver type

pub mod postgres;

pub use postgres::StreamProgress;

use crate::types::{
    ColumnFilter, ColumnInfo, ConnectError, ConnectionConfig, DatabaseInfo, EnumValues,
    FunctionInfo, PaginatedTableData, QueryResult, SchemaObjects, ScriptResult, SequenceInfo,
    SessionActivity, TableStructure,
};
use async_trait::async_trait;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

/// Trait that all database drivers must implement.
///
/// This abstraction allows the application to work with different databases
/// through a unified interface.
#[async_trait]
pub trait DatabaseDriver: Send + Sync {
    /// Get list of schemas in the database.
    async fn get_schemas(&self) -> Result<Vec<String>, String>;

    /// Get list of tables in a schema.
    async fn get_tables(&self, schema: &str) -> Result<Vec<String>, String>;

    /// Get paginated data from a table.
    async fn get_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String>;

    /// Get paginated data from a view (read-only).
    async fn get_view_data(
        &self,
        view: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String>;

    /// Get high-level database information.
    async fn get_database_info(&self, schema: &str) -> Result<DatabaseInfo, String>;

    /// Get all objects in a schema (tables, views, functions, sequences).
    async fn get_schema_objects(&self, schema: &str) -> Result<SchemaObjects, String>;

    /// Get function definition and metadata.
    async fn get_function_info(
        &self,
        function_name: &str,
        schema: &str,
    ) -> Result<FunctionInfo, String>;

    /// Get sequence information.
    async fn get_sequence_info(
        &self,
        sequence_name: &str,
        schema: &str,
    ) -> Result<SequenceInfo, String>;

    /// Get table structure (columns, indexes, constraints).
    async fn get_table_structure(
        &self,
        table: &str,
        schema: &str,
    ) -> Result<TableStructure, String>;

    /// Get paginated data from a table with column filters applied.
    async fn get_filtered_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
        filters: &[ColumnFilter],
    ) -> Result<PaginatedTableData, String>;

    /// Get the allowed values for an enum type used by a column.
    async fn get_enum_values(
        &self,
        table: &str,
        column: &str,
        schema: &str,
    ) -> Result<EnumValues, String>;

    /// Execute an arbitrary SQL query.
    async fn execute_query(&self, query: &str) -> Result<QueryResult, String>;

    /// Close the connection.
    async fn close(&self);
}

/// Enum wrapping all supported database connections.
///
/// This allows storing different driver types in the same HashMap.
/// Clone is cheap as the underlying pools are Arc-based.
#[derive(Clone)]
pub enum DriverConnection {
    Postgres(postgres::PostgresDriver),
    // Future: MySQL(mysql::MySqlDriver),
    // Future: SQLite(sqlite::SqliteDriver),
}

/// A database session pinned to one editor tab.
///
/// Statements sent through a session all run on the same backend connection, so
/// transaction control and other session state behave as typed. See
/// `postgres::PgSession` for why that matters.
#[derive(Clone)]
pub enum DriverSession {
    Postgres(postgres::PgSession),
    // Future: MySQL(mysql::MySqlSession),
}

impl DriverSession {
    /// Run one statement on this session. The bool is true when the session's
    /// connection had to be replaced, discarding any state on it.
    pub async fn execute_query(&self, query: &str) -> Result<(QueryResult, bool), String> {
        match self {
            DriverSession::Postgres(session) => session.execute_query(query).await,
        }
    }

    /// Run statements in order, stopping at the first error or session reset.
    pub async fn run_script(&self, statements: Vec<String>) -> ScriptResult {
        match self {
            DriverSession::Postgres(session) => session.run_script(statements).await,
        }
    }

    /// Close the session, rolling back any transaction left open on it.
    pub async fn close(&self) {
        match self {
            DriverSession::Postgres(session) => session.close().await,
        }
    }

    /// Whether closing the session now would lose anything.
    pub async fn activity(&self) -> SessionActivity {
        match self {
            DriverSession::Postgres(session) => session.activity().await,
        }
    }
}

impl DriverConnection {
    /// Open a session against this connection's database.
    pub fn open_session(&self) -> DriverSession {
        match self {
            DriverConnection::Postgres(driver) => DriverSession::Postgres(driver.open_session()),
        }
    }

    /// Create a new driver connection based on the config's driver type.
    pub async fn connect(config: &ConnectionConfig) -> Result<Self, ConnectError> {
        match config.driver.to_lowercase().as_str() {
            "postgres" | "postgresql" => {
                let driver = postgres::PostgresDriver::connect(config).await?;
                Ok(DriverConnection::Postgres(driver))
            }
            // Future: "mysql" => { ... }
            // Future: "sqlite" => { ... }
            other => Err(format!("Unsupported database driver: {}", other).into()),
        }
    }

    /// Test connection without establishing a persistent connection.
    pub async fn test(config: &ConnectionConfig) -> Result<String, ConnectError> {
        match config.driver.to_lowercase().as_str() {
            "postgres" | "postgresql" => postgres::PostgresDriver::test_connection(config).await,
            other => Err(format!("Unsupported database driver: {}", other).into()),
        }
    }

    /// Stream the entire (optionally filtered) result of a table/view through
    /// `on_row`, decoding values lazily without buffering the result set.
    /// See `PostgresDriver::stream_table_data` for callback semantics.
    /// Kept off the `DatabaseDriver` trait because the generic callback
    /// parameter makes the trait non-object-safe.
    #[allow(clippy::too_many_arguments)] // Mirrors `PostgresDriver::stream_table_data`.
    pub async fn stream_table_data<F>(
        &self,
        table: &str,
        schema: &str,
        is_table: bool,
        filters: &[ColumnFilter],
        cancel: Arc<AtomicBool>,
        on_progress: impl FnMut(StreamProgress) + Send,
        on_row: F,
    ) -> Result<u64, String>
    where
        F: FnMut(&[Value], &[ColumnInfo]) -> Result<(), String> + Send,
    {
        match self {
            DriverConnection::Postgres(d) => {
                d.stream_table_data(
                    table,
                    schema,
                    is_table,
                    filters,
                    cancel,
                    on_progress,
                    on_row,
                )
                .await
            }
        }
    }
}

// Implement DatabaseDriver for DriverConnection by delegating to the inner driver
#[async_trait]
impl DatabaseDriver for DriverConnection {
    async fn get_schemas(&self) -> Result<Vec<String>, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.get_schemas().await,
        }
    }

    async fn get_tables(&self, schema: &str) -> Result<Vec<String>, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.get_tables(schema).await,
        }
    }

    async fn get_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver.get_table_data(table, schema, limit, offset).await
            }
        }
    }

    async fn get_view_data(
        &self,
        view: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver.get_view_data(view, schema, limit, offset).await
            }
        }
    }

    async fn get_database_info(&self, schema: &str) -> Result<DatabaseInfo, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.get_database_info(schema).await,
        }
    }

    async fn get_schema_objects(&self, schema: &str) -> Result<SchemaObjects, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.get_schema_objects(schema).await,
        }
    }

    async fn get_function_info(
        &self,
        function_name: &str,
        schema: &str,
    ) -> Result<FunctionInfo, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver.get_function_info(function_name, schema).await
            }
        }
    }

    async fn get_sequence_info(
        &self,
        sequence_name: &str,
        schema: &str,
    ) -> Result<SequenceInfo, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver.get_sequence_info(sequence_name, schema).await
            }
        }
    }

    async fn get_table_structure(
        &self,
        table: &str,
        schema: &str,
    ) -> Result<TableStructure, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.get_table_structure(table, schema).await,
        }
    }

    async fn get_filtered_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
        filters: &[ColumnFilter],
    ) -> Result<PaginatedTableData, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver
                    .get_filtered_table_data(table, schema, limit, offset, filters)
                    .await
            }
        }
    }

    async fn get_enum_values(
        &self,
        table: &str,
        column: &str,
        schema: &str,
    ) -> Result<EnumValues, String> {
        match self {
            DriverConnection::Postgres(driver) => {
                driver.get_enum_values(table, column, schema).await
            }
        }
    }

    async fn execute_query(&self, query: &str) -> Result<QueryResult, String> {
        match self {
            DriverConnection::Postgres(driver) => driver.execute_query(query).await,
        }
    }

    async fn close(&self) {
        match self {
            DriverConnection::Postgres(driver) => driver.close().await,
        }
    }
}
