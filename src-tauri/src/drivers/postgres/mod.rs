//! PostgreSQL database driver implementation.

mod decode;
mod exec;
mod relation;
mod session;
mod stream;
mod wire_text;

use relation::RelationKind;
pub use session::PgSession;
pub use stream::StreamProgress;

use std::sync::Arc;

use async_trait::async_trait;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, Row};

use crate::sql::qualified;

use crate::drivers::DatabaseDriver;
use crate::ssh::Tunnel;
use crate::types::{
    ColumnFilter, ConnectError, ConnectionConfig, DatabaseInfo, EnumValues, FunctionInfo,
    IndexInfo, PaginatedTableData, QueryResult, SchemaObject, SchemaObjects, SequenceInfo,
    TableColumn, TableStructure,
};

/// PostgreSQL driver wrapping a connection pool.
///
/// This is Clone because PgPool is Arc-based internally,
/// so cloning is cheap and shares the same connection pool.
#[derive(Clone)]
pub struct PostgresDriver {
    pool: PgPool,
    /// Kept so editor sessions can open their own connections instead of
    /// pinning one from the pool. Contains the password, exactly as the pool's
    /// own connect options already do.
    url: String,
    /// The SSH tunnel `url` goes through, if the connection uses one. Shared
    /// by every clone; closed with the connection.
    tunnel: Option<Arc<Tunnel>>,
}

impl PostgresDriver {
    /// Establish a new connection to a PostgreSQL database.
    pub async fn connect(config: &ConnectionConfig) -> Result<Self, ConnectError> {
        let (url, tunnel) = route(config).await?;

        // The probe proves the server reachable and the credentials good, so
        // the pool can open its connections as queries need them.
        let pool = match probe(config, &url, tunnel.as_deref()).await.and_then(|()| {
            PgPoolOptions::new()
                .max_connections(5)
                .connect_lazy(&url)
                .map_err(|e| e.to_string())
        }) {
            Ok(pool) => pool,
            Err(e) => {
                if let Some(tunnel) = &tunnel {
                    tunnel.close().await;
                }
                return Err(e.into());
            }
        };

        Ok(Self { pool, url, tunnel })
    }

    /// Create a session that runs statements on a dedicated connection.
    pub fn open_session(&self) -> PgSession {
        PgSession::new(self.url.clone())
    }

    /// Check that `config` can connect, without keeping the connection.
    /// An associated function rather than part of `DatabaseDriver`, which is
    /// for drivers that are already connected.
    pub async fn test_connection(config: &ConnectionConfig) -> Result<String, ConnectError> {
        let (url, tunnel) = route(config).await?;
        let outcome = probe(config, &url, tunnel.as_deref()).await;
        if let Some(tunnel) = &tunnel {
            tunnel.close().await;
        }
        outcome?;
        Ok("Connection successful".to_string())
    }
}

/// The URL to connect with, and the SSH tunnel it goes through when the
/// connection uses one.
async fn route(config: &ConnectionConfig) -> Result<(String, Option<Arc<Tunnel>>), ConnectError> {
    let Some(ssh) = &config.ssh else {
        return Ok((config.to_connection_url(), None));
    };
    if config.is_socket() {
        return Err(
            "A Unix socket can't be reached through an SSH tunnel. Enter the \
                    database's host as the SSH server sees it, such as localhost."
                .into(),
        );
    }
    let host = config.host.trim();
    if host.is_empty() {
        return Err(
            "Enter the database's host as the SSH server sees it, such as localhost.".into(),
        );
    }
    let port = config
        .port
        .trim()
        .parse::<u16>()
        .ok()
        .filter(|&p| p != 0)
        .ok_or_else(|| format!("The port {:?} isn't a number from 1 to 65535.", config.port))?;
    let files = config
        .host_keys
        .clone()
        .ok_or("No known_hosts file to check the SSH server's host key against.")?;
    let tunnel = Tunnel::open(ssh, files, host, port).await?;
    Ok((
        config.to_tunneled_url(tunnel.local_port()),
        Some(Arc::new(tunnel)),
    ))
}

/// How long to wait for a server to accept a connection before giving up.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// Open one connection and close it again, to check a server is reachable and
/// accepts the credentials.
///
/// This deliberately avoids `PgPoolOptions::connect`: the pool retries
/// "connection refused" until its acquire deadline (30s by default) and then
/// reports only `PoolTimedOut`, so a wrong port meant half a minute of waiting
/// followed by a message that hid the cause. A single attempt fails fast with
/// the real error, and the timeout bounds an unreachable host.
///
/// Through a tunnel, a failure to reach the database through the SSH server
/// is reported instead of sqlx's error, which only sees the socket close.
async fn probe(
    config: &ConnectionConfig,
    url: &str,
    tunnel: Option<&Tunnel>,
) -> Result<(), String> {
    check_ca_file(config)?;
    match tokio::time::timeout(CONNECT_TIMEOUT, sqlx::PgConnection::connect(url)).await {
        Ok(Ok(conn)) => {
            let _ = conn.close().await;
            Ok(())
        }
        Ok(Err(e)) => Err(tunnel.and_then(Tunnel::take_last_error).unwrap_or_else(|| {
            explain_read_only_error(config, explain_tls_error(config, e.to_string()))
        })),
        Err(_) => Err(format!(
            "Timed out after {}s connecting to {}:{}. Check the host and port, \
             and that the server is reachable from this machine.",
            CONNECT_TIMEOUT.as_secs(),
            config.host,
            config.port
        )),
    }
}

/// Fail early, and say why, when the CA file can't be read. sqlx reads it
/// only once the server has agreed to TLS, and then reports just the OS
/// error ("No such file or directory"), without saying which file.
fn check_ca_file(config: &ConnectionConfig) -> Result<(), String> {
    match config.ca_file() {
        Some(path) => std::fs::File::open(path)
            .map(drop)
            .map_err(|e| format!("Can't read the CA certificate file {path}: {e}")),
        None => Ok(()),
    }
}

/// Add what to do about a TLS failure to sqlx's message for it.
fn explain_tls_error(config: &ConnectionConfig, error: String) -> String {
    let hint = if error.contains("server does not support TLS") {
        "The server doesn't accept encrypted connections. Enable TLS on the \
         server, or set the TLS mode to Prefer or Disable."
    } else if error.contains("UnknownIssuer") {
        if config.ca_file().is_some() {
            "The server's certificate isn't signed by the CA certificate \
             file chosen, nor by a public CA."
        } else {
            "The server's certificate isn't signed by a public CA. Choose \
             the CA certificate file your provider or administrator gives \
             out, or set the TLS mode to Require to encrypt without checking \
             the certificate."
        }
    } else if error.contains("not valid for name") || error.contains("NotValidForName") {
        "The server's certificate doesn't name this host. Connect using a \
         host name the certificate lists, or set the TLS mode to Verify CA \
         to skip the host name check."
    } else if error.contains("certificate expired") || error.contains("Expired") {
        "The server's certificate has expired."
    } else {
        return error;
    };
    format!("{error}. {hint}")
}

/// Say why a read-only connection fails where a writable one wouldn't. Read-only
/// mode is sent as the `options` startup parameter, which connection poolers
/// such as PgBouncer refuse unless configured to ignore it ("unsupported
/// startup parameter: options").
fn explain_read_only_error(config: &ConnectionConfig, error: String) -> String {
    if config.read_only && error.contains("unsupported startup parameter") {
        format!(
            "{error}. Read-only mode is sent as the \"options\" startup \
             parameter, which this server or connection pooler doesn't accept. \
             Connect to the database directly rather than through the pooler, \
             or turn read-only off and connect as a user without write \
             privileges."
        )
    } else {
        error
    }
}

/// Maps a Postgres `udt_name` (uppercased) to the SQL type name suitable for
/// casting a text parameter: `$1::type`. This lets Postgres use B-tree
/// indexes on the column instead of forcing a sequential scan.
///
/// For custom / unknown types (e.g. user-defined enums), the udt_name is
/// returned as-is — Postgres will resolve it correctly.
/// Builds a schema-qualified cast target for user-defined types (enums, domains, composites).
/// Builtin types live in `pg_catalog` and resolve without qualification, so we use the
/// canonical name from `pg_cast_type`. For everything else we must qualify with the
/// schema where the type lives, because the user's `search_path` may not include it.
///
/// `udt_name_original` MUST be the original-case name from `information_schema.columns`
/// — Postgres stores type names case-sensitively, so an enum created as `"EddMethod"`
/// will not resolve as `eddmethod`.
fn pg_cast_target(udt_name_upper: &str, udt_name_original: &str, udt_schema: &str) -> String {
    match udt_name_upper {
        "INT2" | "INT4" | "INT8" | "FLOAT4" | "FLOAT8" | "NUMERIC" | "BOOL" | "UUID" | "DATE"
        | "TIME" | "TIMETZ" | "TIMESTAMP" | "TIMESTAMPTZ" | "INTERVAL" | "INET" | "CIDR"
        | "MACADDR" | "JSON" | "JSONB" | "BYTEA" | "MONEY" | "OID" | "TEXT" | "VARCHAR"
        | "CHAR" | "BPCHAR" | "NAME" | "CITEXT" => pg_cast_type(udt_name_upper),
        // User-defined type — qualify with the schema where the type lives, and use
        // the original-case name so quoted identifiers match.
        _ => qualified(udt_schema, udt_name_original),
    }
}

fn pg_cast_type(udt_name: &str) -> String {
    match udt_name {
        // Integer types
        "INT2" => "smallint".to_string(),
        "INT4" => "integer".to_string(),
        "INT8" => "bigint".to_string(),
        // Floating-point
        "FLOAT4" => "real".to_string(),
        "FLOAT8" => "double precision".to_string(),
        "NUMERIC" => "numeric".to_string(),
        // Boolean
        "BOOL" => "boolean".to_string(),
        // UUID
        "UUID" => "uuid".to_string(),
        // Date/time
        "DATE" => "date".to_string(),
        "TIME" => "time".to_string(),
        "TIMETZ" => "time with time zone".to_string(),
        "TIMESTAMP" => "timestamp".to_string(),
        "TIMESTAMPTZ" => "timestamp with time zone".to_string(),
        "INTERVAL" => "interval".to_string(),
        // Network
        "INET" => "inet".to_string(),
        "CIDR" => "cidr".to_string(),
        "MACADDR" => "macaddr".to_string(),
        // JSON
        "JSON" => "json".to_string(),
        "JSONB" => "jsonb".to_string(),
        // Byte array
        "BYTEA" => "bytea".to_string(),
        // Money
        "MONEY" => "money".to_string(),
        // OID
        "OID" => "oid".to_string(),
        // Fallback: use the type name directly (handles enums, domains, etc.)
        other => other.to_lowercase(),
    }
}

#[async_trait]
impl DatabaseDriver for PostgresDriver {
    async fn get_schemas(&self) -> Result<Vec<String>, String> {
        let rows = sqlx::query(
            r#"
            SELECT schema_name 
            FROM information_schema.schemata 
            WHERE schema_name NOT IN ('pg_catalog', 'information_schema', 'pg_toast')
            ORDER BY 
                CASE WHEN schema_name = 'public' THEN 0 ELSE 1 END,
                schema_name
            "#,
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let schemas: Vec<String> = rows
            .iter()
            .map(|r| r.get::<String, _>("schema_name"))
            .collect();
        Ok(schemas)
    }

    async fn get_tables(&self, schema: &str) -> Result<Vec<String>, String> {
        let rows =
            sqlx::query("SELECT table_name FROM information_schema.tables WHERE table_schema = $1")
                .bind(schema)
                .fetch_all(&self.pool)
                .await
                .map_err(|e| e.to_string())?;

        let tables: Vec<String> = rows
            .iter()
            .map(|r| r.get::<String, _>("table_name"))
            .collect();
        Ok(tables)
    }

    async fn get_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String> {
        self.read_page(schema, table, RelationKind::Table, &[], limit, offset)
            .await
    }

    async fn get_database_info(&self, schema: &str) -> Result<DatabaseInfo, String> {
        // Get PostgreSQL version
        let version_row = sqlx::query("SELECT version()")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        let version: String = version_row.get(0);

        // Get current database name
        let db_row = sqlx::query("SELECT current_database()")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        let database_name: String = db_row.get(0);

        // Get database size
        let size_row = sqlx::query("SELECT pg_size_pretty(pg_database_size(current_database()))")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| e.to_string())?;
        let database_size: String = size_row.get(0);

        // Get counts for the specified schema
        let tables_row = sqlx::query(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_schema = $1 AND table_type = 'BASE TABLE'"
        )
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let total_tables: i64 = tables_row.get(0);

        let views_row =
            sqlx::query("SELECT COUNT(*) FROM information_schema.views WHERE table_schema = $1")
                .bind(schema)
                .fetch_one(&self.pool)
                .await
                .map_err(|e| e.to_string())?;
        let total_views: i64 = views_row.get(0);

        let functions_row = sqlx::query(
            "SELECT COUNT(*) FROM information_schema.routines WHERE routine_schema = $1",
        )
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let total_functions: i64 = functions_row.get(0);

        let sequences_row = sqlx::query(
            "SELECT COUNT(*) FROM information_schema.sequences WHERE sequence_schema = $1",
        )
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| e.to_string())?;
        let total_sequences: i64 = sequences_row.get(0);

        Ok(DatabaseInfo {
            version,
            database_name,
            database_size,
            total_tables,
            total_views,
            total_functions,
            total_sequences,
        })
    }

    async fn get_schema_objects(&self, schema: &str) -> Result<SchemaObjects, String> {
        // Get tables with row counts and sizes
        let table_rows = sqlx::query(
            r#"
            SELECT 
                t.table_name,
                pg_size_pretty(pg_total_relation_size((quote_ident($1) || '.' || quote_ident(t.table_name))::regclass)) as size,
                (SELECT c.reltuples::bigint 
                 FROM pg_class c 
                 JOIN pg_namespace n ON n.oid = c.relnamespace 
                 WHERE c.relname = t.table_name AND n.nspname = $1) as row_estimate
            FROM information_schema.tables t
            WHERE t.table_schema = $1 AND t.table_type = 'BASE TABLE'
            ORDER BY t.table_name
            "#,
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let tables: Vec<SchemaObject> = table_rows
            .iter()
            .map(|r| SchemaObject {
                name: r.get("table_name"),
                object_type: "table".to_string(),
                row_count: r.try_get::<i64, _>("row_estimate").ok(),
                size: r.try_get::<String, _>("size").ok(),
            })
            .collect();

        // Get views
        let view_rows = sqlx::query(
            "SELECT table_name FROM information_schema.views WHERE table_schema = $1 ORDER BY table_name",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let views: Vec<SchemaObject> = view_rows
            .iter()
            .map(|r| SchemaObject {
                name: r.get("table_name"),
                object_type: "view".to_string(),
                row_count: None,
                size: None,
            })
            .collect();

        // Get functions
        let function_rows = sqlx::query(
            "SELECT routine_name FROM information_schema.routines WHERE routine_schema = $1 ORDER BY routine_name",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let functions: Vec<SchemaObject> = function_rows
            .iter()
            .map(|r| SchemaObject {
                name: r.get("routine_name"),
                object_type: "function".to_string(),
                row_count: None,
                size: None,
            })
            .collect();

        // Get sequences
        let sequence_rows = sqlx::query(
            "SELECT sequence_name FROM information_schema.sequences WHERE sequence_schema = $1 ORDER BY sequence_name",
        )
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let sequences: Vec<SchemaObject> = sequence_rows
            .iter()
            .map(|r| SchemaObject {
                name: r.get("sequence_name"),
                object_type: "sequence".to_string(),
                row_count: None,
                size: None,
            })
            .collect();

        Ok(SchemaObjects {
            tables,
            views,
            functions,
            sequences,
        })
    }

    async fn get_view_data(
        &self,
        view: &str,
        schema: &str,
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String> {
        self.read_page(schema, view, RelationKind::View, &[], limit, offset)
            .await
    }

    async fn get_function_info(
        &self,
        function_name: &str,
        schema: &str,
    ) -> Result<FunctionInfo, String> {
        let row = sqlx::query(
            r#"
            SELECT 
                p.proname as name,
                n.nspname as schema,
                l.lanname as language,
                pg_get_function_result(p.oid) as return_type,
                pg_get_function_arguments(p.oid) as arguments,
                pg_get_functiondef(p.oid) as definition,
                CASE p.provolatile 
                    WHEN 'i' THEN 'IMMUTABLE'
                    WHEN 's' THEN 'STABLE'
                    WHEN 'v' THEN 'VOLATILE'
                    ELSE 'UNKNOWN'
                END as volatility,
                p.proisstrict as is_strict,
                d.description
            FROM pg_proc p
            JOIN pg_namespace n ON p.pronamespace = n.oid
            JOIN pg_language l ON p.prolang = l.oid
            LEFT JOIN pg_description d ON d.objoid = p.oid AND d.classoid = 'pg_proc'::regclass
            WHERE p.proname = $1 AND n.nspname = $2
            LIMIT 1
            "#,
        )
        .bind(function_name)
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| format!("Function not found: {}", e))?;

        Ok(FunctionInfo {
            name: row.get("name"),
            schema: row.get("schema"),
            language: row.get("language"),
            return_type: row.get("return_type"),
            arguments: row.get("arguments"),
            definition: row.try_get("definition").unwrap_or_default(),
            volatility: row.get("volatility"),
            is_strict: row.get("is_strict"),
            description: row.try_get("description").ok(),
        })
    }

    async fn get_sequence_info(
        &self,
        sequence_name: &str,
        schema: &str,
    ) -> Result<SequenceInfo, String> {
        // Get sequence metadata from information_schema
        let meta_row = sqlx::query(
            r#"
            SELECT 
                sequence_name,
                sequence_schema,
                data_type,
                start_value::bigint,
                minimum_value::bigint as min_value,
                maximum_value::bigint as max_value,
                increment::bigint,
                cycle_option
            FROM information_schema.sequences 
            WHERE sequence_name = $1 AND sequence_schema = $2
            "#,
        )
        .bind(sequence_name)
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| format!("Sequence not found: {}", e))?;

        // Get current value using dynamic SQL
        let current_row = sqlx::query(AssertSqlSafe(format!(
            "SELECT last_value FROM {}",
            qualified(schema, sequence_name)
        )))
        .fetch_one(&self.pool)
        .await;

        let current_value: i64 = match current_row {
            Ok(row) => row.get(0),
            Err(_) => 0,
        };

        let cycle_option: String = meta_row.get("cycle_option");

        Ok(SequenceInfo {
            name: meta_row.get("sequence_name"),
            schema: meta_row.get("sequence_schema"),
            data_type: meta_row.get("data_type"),
            start_value: meta_row.get("start_value"),
            min_value: meta_row.get("min_value"),
            max_value: meta_row.get("max_value"),
            increment: meta_row.get("increment"),
            cycle: cycle_option == "YES",
            current_value,
        })
    }

    async fn get_table_structure(
        &self,
        table: &str,
        schema: &str,
    ) -> Result<TableStructure, String> {
        // Key flags and foreign keys come from `pg_catalog`, matched by
        // attribute number. `information_schema`'s constraint views join on
        // constraint names, which are only unique per table, and pair every
        // column of a multi-column key with every referenced column: both
        // multiplied the column rows.
        let column_rows = sqlx::query(
            r#"
            SELECT
                c.column_name,
                c.data_type,
                c.is_nullable = 'YES' as nullable,
                c.column_default,
                c.character_maximum_length::int,
                c.numeric_precision::int,
                col_description(a.attrelid, a.attnum) as description,
                EXISTS (
                    SELECT 1 FROM pg_constraint con
                    WHERE con.conrelid = a.attrelid
                      AND con.contype = 'p'
                      AND a.attnum = ANY (con.conkey)
                ) as is_primary_key,
                EXISTS (
                    SELECT 1 FROM pg_constraint con
                    WHERE con.conrelid = a.attrelid
                      AND con.contype = 'u'
                      AND a.attnum = ANY (con.conkey)
                ) as is_unique,
                -- Each column of a foreign key paired with the referenced
                -- column at the same position.
                (
                    SELECT string_agg(
                        DISTINCT rn.nspname || '.' || rc.relname || '(' || ra.attname || ')',
                        ', '
                    )
                    FROM pg_constraint con
                    CROSS JOIN LATERAL unnest(con.conkey, con.confkey) AS k(attnum, ref_attnum)
                    JOIN pg_class rc     ON rc.oid = con.confrelid
                    JOIN pg_namespace rn ON rn.oid = rc.relnamespace
                    JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = k.ref_attnum
                    WHERE con.conrelid = a.attrelid
                      AND con.contype = 'f'
                      AND k.attnum = a.attnum
                ) as foreign_table
            FROM information_schema.columns c
            JOIN pg_namespace n ON n.nspname = c.table_schema
            JOIN pg_class t     ON t.relnamespace = n.oid AND t.relname = c.table_name
            JOIN pg_attribute a ON a.attrelid = t.oid AND a.attname = c.column_name
            WHERE c.table_schema = $2 AND c.table_name = $1
            ORDER BY c.ordinal_position
            "#,
        )
        .bind(table)
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let columns: Vec<TableColumn> = column_rows
            .iter()
            .map(|r| TableColumn {
                name: r.get("column_name"),
                data_type: r.get("data_type"),
                nullable: r.get("nullable"),
                default_value: r.try_get("column_default").ok(),
                is_primary_key: r.get("is_primary_key"),
                is_unique: r.get("is_unique"),
                foreign_key: r.try_get("foreign_table").ok(),
                character_maximum_length: r.try_get("character_maximum_length").ok(),
                numeric_precision: r.try_get("numeric_precision").ok(),
                description: r.try_get("description").ok(),
            })
            .collect();

        // Get indexes
        let index_rows = sqlx::query(
            r#"
            SELECT 
                i.relname as index_name,
                array_agg(a.attname ORDER BY array_position(ix.indkey, a.attnum)) as columns,
                ix.indisunique as is_unique,
                ix.indisprimary as is_primary,
                am.amname as index_type
            FROM pg_index ix
            JOIN pg_class i ON i.oid = ix.indexrelid
            JOIN pg_class t ON t.oid = ix.indrelid
            JOIN pg_namespace n ON n.oid = t.relnamespace
            JOIN pg_am am ON am.oid = i.relam
            JOIN pg_attribute a ON a.attrelid = t.oid AND a.attnum = ANY(ix.indkey)
            WHERE t.relname = $1 AND n.nspname = $2
            GROUP BY i.relname, ix.indisunique, ix.indisprimary, am.amname
            "#,
        )
        .bind(table)
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let indexes: Vec<IndexInfo> = index_rows
            .iter()
            .map(|r| {
                let cols: Vec<String> = r.try_get("columns").unwrap_or_default();
                IndexInfo {
                    name: r.get("index_name"),
                    columns: cols,
                    is_unique: r.get("is_unique"),
                    is_primary: r.get("is_primary"),
                    index_type: r.get("index_type"),
                }
            })
            .collect();

        // Get table stats
        let stats_row = sqlx::query(
            r#"
            SELECT 
                pg_size_pretty(pg_total_relation_size((quote_ident($2) || '.' || quote_ident($1))::regclass)) as size,
                (SELECT reltuples::bigint FROM pg_class c 
                 JOIN pg_namespace n ON n.oid = c.relnamespace 
                 WHERE c.relname = $1 AND n.nspname = $2) as row_count,
                obj_description((quote_ident($2) || '.' || quote_ident($1))::regclass, 'pg_class') as description
            "#,
        )
        .bind(table)
        .bind(schema)
        .fetch_one(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        Ok(TableStructure {
            name: table.to_string(),
            schema: schema.to_string(),
            columns,
            indexes,
            row_count: stats_row.try_get::<i64, _>("row_count").unwrap_or(0),
            size: stats_row
                .try_get("size")
                .unwrap_or_else(|_| "Unknown".to_string()),
            description: stats_row.try_get("description").ok(),
        })
    }

    async fn get_filtered_table_data(
        &self,
        table: &str,
        schema: &str,
        limit: i64,
        offset: i64,
        filters: &[ColumnFilter],
    ) -> Result<PaginatedTableData, String> {
        self.read_page(schema, table, RelationKind::Table, filters, limit, offset)
            .await
    }

    async fn get_enum_values(
        &self,
        table: &str,
        column: &str,
        schema: &str,
    ) -> Result<EnumValues, String> {
        // Query pg_enum to get enum labels for the type used by this column
        let rows = sqlx::query(
            r#"
            SELECT e.enumlabel
            FROM pg_enum e
            JOIN pg_type t ON e.enumtypid = t.oid
            JOIN pg_attribute a ON a.atttypid = t.oid
            JOIN pg_class c ON a.attrelid = c.oid
            JOIN pg_namespace n ON c.relnamespace = n.oid
            WHERE c.relname = $1 AND a.attname = $2 AND n.nspname = $3
            ORDER BY e.enumsortorder
            "#,
        )
        .bind(table)
        .bind(column)
        .bind(schema)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let values: Vec<String> = rows.iter().map(|r| r.get("enumlabel")).collect();

        Ok(EnumValues { values })
    }

    async fn execute_query(&self, query: &str) -> Result<QueryResult, String> {
        // Take a dedicated connection so that a truncated result set can be
        // thrown away along with it, rather than poisoning a pooled one.
        let mut conn = self.pool.acquire().await.map_err(|e| e.to_string())?;
        let outcome = exec::run_statement(&mut conn, query).await?;

        if outcome.connection_spent {
            let _ = conn.detach().close().await;
        }

        Ok(outcome.result)
    }

    async fn close(&self) {
        self.pool.close().await;
        if let Some(tunnel) = &self.tunnel {
            tunnel.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn config_for_port(port: &str) -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            name: "probe".to_string(),
            host: "127.0.0.1".to_string(),
            port: port.to_string(),
            user: "postgres".to_string(),
            password: None,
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

    /// Nothing listens on port 1, so the OS refuses at once. Through the pool
    /// that used to be retried for 30s and then surface as `PoolTimedOut`.
    #[tokio::test]
    async fn refused_port_fails_fast_with_the_real_error() {
        let started = Instant::now();
        let err = PostgresDriver::test_connection(&config_for_port("1"))
            .await
            .unwrap_err();

        assert!(
            started.elapsed() < Duration::from_secs(3),
            "took {:?}",
            started.elapsed()
        );
        assert!(
            err.to_string().to_lowercase().contains("refused"),
            "got: {err}"
        );

        let err = PostgresDriver::connect(&config_for_port("1"))
            .await
            .err()
            .expect("connect should fail");
        assert!(
            err.to_string().to_lowercase().contains("refused"),
            "got: {err}"
        );
    }
}

#[cfg(test)]
mod dev_database_tests {
    use super::*;

    /// Matches `dev/compose.yaml` and `dev/seed.ts`.
    const DEV_DATABASE_URL: &str = "postgresql://postgres:postgres@localhost:5432/waterfowl_test";

    /// A role whose password breaks an unencoded URL in every way it can:
    /// `/` and `?` and `#` end the authority early, `@` moves the host, `:`
    /// and `%` confuse the userinfo.
    #[tokio::test]
    async fn password_with_url_special_characters_connects() {
        let admin = match PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect(DEV_DATABASE_URL)
            .await
        {
            Ok(pool) => pool,
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                return;
            }
        };

        let role = "waterfowl_url_probe";
        let password = "p@ss/w#rd?:%&=";
        // DDL takes no bind parameters; the literal is quoted by doubling `'`.
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP ROLE IF EXISTS {role}; CREATE ROLE {role} LOGIN PASSWORD '{}';",
            password.replace('\'', "''")
        )))
        .execute(&admin)
        .await
        .expect("create role");

        let config = ConnectionConfig {
            id: None,
            name: "probe".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: role.to_string(),
            password: Some(password.to_string()),
            database: "waterfowl_test".to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
        };
        // The pool connects lazily, so query through it before dropping the
        // role: that proves the pool's own logins work, not just the probe.
        let outcome = match PostgresDriver::connect(&config).await {
            Ok(driver) => {
                let schemas = driver.get_schemas().await;
                driver.pool.close().await;
                schemas.map_err(|e| format!("query over the pool: {e}"))
            }
            Err(e) => Err(format!("connect: {e}")),
        };

        sqlx::raw_sql(AssertSqlSafe(format!("DROP ROLE IF EXISTS {role};")))
            .execute(&admin)
            .await
            .expect("drop role");

        let schemas = outcome.expect("special-character password");
        assert!(schemas.iter().any(|s| s == "public"));
    }

    fn dev_config() -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            name: "dev".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: "postgres".to_string(),
            password: Some("postgres".to_string()),
            database: "waterfowl_test".to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
        }
    }

    /// A multi-column foreign key, plus a same-named constraint on another
    /// table, used to multiply the column rows: one row per (column,
    /// referenced column) pair, and a reference borrowed from the other
    /// table's constraint.
    #[tokio::test]
    async fn table_structure_has_one_row_per_column_with_paired_references() {
        let driver = match PostgresDriver::connect(&dev_config()).await {
            Ok(driver) => driver,
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                return;
            }
        };

        let schema = "waterfowl_structure_probe";
        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP SCHEMA IF EXISTS {schema} CASCADE;
             CREATE SCHEMA {schema};
             CREATE TABLE {schema}.parent (a int, b int, PRIMARY KEY (a, b));
             CREATE TABLE {schema}.child (
                 id int PRIMARY KEY,
                 pa int,
                 pb int UNIQUE,
                 CONSTRAINT shared_name FOREIGN KEY (pb, pa) REFERENCES {schema}.parent (b, a)
             );
             CREATE TABLE {schema}.other (
                 x int PRIMARY KEY,
                 CONSTRAINT shared_name FOREIGN KEY (x) REFERENCES {schema}.child (id)
             );"
        )))
        .execute(&driver.pool)
        .await
        .expect("create probe schema");

        let child = driver.get_table_structure("child", schema).await;
        let parent = driver.get_table_structure("parent", schema).await;

        sqlx::raw_sql(AssertSqlSafe(format!("DROP SCHEMA {schema} CASCADE;")))
            .execute(&driver.pool)
            .await
            .expect("drop probe schema");

        let summary = |s: TableStructure| -> Vec<(String, bool, bool, Option<String>)> {
            s.columns
                .into_iter()
                .map(|c| (c.name, c.is_primary_key, c.is_unique, c.foreign_key))
                .collect()
        };
        let fk = |col: &str| Some(format!("{schema}.parent({col})"));

        assert_eq!(
            summary(child.expect("child structure")),
            vec![
                ("id".to_string(), true, false, None),
                ("pa".to_string(), false, false, fk("a")),
                ("pb".to_string(), false, true, fk("b")),
            ]
        );
        assert_eq!(
            summary(parent.expect("parent structure")),
            vec![
                ("a".to_string(), true, false, None),
                ("b".to_string(), true, false, None),
            ]
        );
    }

    /// A read-only connection's pool and editor sessions both refuse writes,
    /// and a session keeps refusing after `RESET ALL` or `DISCARD ALL`.
    #[tokio::test]
    async fn read_only_connection_refuses_writes() {
        let config = ConnectionConfig {
            read_only: true,
            ..dev_config()
        };
        let driver = match PostgresDriver::connect(&config).await {
            Ok(driver) => driver,
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                return;
            }
        };
        let table = "waterfowl_read_only_probe";
        let create = format!("CREATE TABLE {table} (id int)");
        let session = driver.open_session();

        let pooled = driver.execute_query(&create).await;
        let read = driver.execute_query("SELECT 1").await;
        let mut in_session = vec![session.execute_query(&create).await.map(|(r, _)| r)];
        for reset in ["RESET ALL", "DISCARD ALL"] {
            session.execute_query(reset).await.expect(reset);
            in_session.push(session.execute_query(&create).await.map(|(r, _)| r));
        }
        session.close().await;
        driver.pool.close().await;

        // Should any of them have got through, don't leave the table behind.
        if let Ok(writer) = PostgresDriver::connect(&dev_config()).await {
            let _ = writer
                .execute_query(&format!("DROP TABLE IF EXISTS {table}"))
                .await;
            writer.pool.close().await;
        }

        read.expect("reads still work");
        for outcome in std::iter::once(pooled).chain(in_session) {
            let err = outcome.err().expect("write should be refused");
            assert!(err.contains("read-only transaction"), "got: {err}");
        }
    }

    /// The pooled path: a truncated result's connection must not go back to
    /// the pool, where the next query would wait for it to drain.
    #[tokio::test]
    async fn truncated_pool_query_does_not_stall_the_next_one() {
        let driver = match PostgresDriver::connect(&dev_config()).await {
            Ok(driver) => driver,
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                return;
            }
        };

        let result = driver
            .execute_query("SELECT generate_series(1, 200000000)")
            .await
            .expect("huge select");
        assert!(result.truncated);

        // Several in a row, so an idle poisoned connection can't be skipped
        // by luck.
        for _ in 0..5 {
            tokio::time::timeout(
                std::time::Duration::from_secs(5),
                driver.execute_query("SELECT 1"),
            )
            .await
            .expect("next query stalled behind the truncated result")
            .expect("SELECT 1");
        }
    }
}

#[cfg(test)]
mod tls_tests {
    use super::*;
    use crate::types::SslMode;

    fn config(mode: SslMode, ca: Option<&str>) -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            name: "t".into(),
            host: "db.example.com".into(),
            port: "5432".into(),
            user: "postgres".into(),
            password: None,
            database: "postgres".into(),
            driver: "postgres".into(),
            default_schema: "public".into(),
            ssl_mode: mode,
            ssl_root_cert: ca.map(str::to_string),
            read_only: false,
            ssh: None,
            host_keys: None,
        }
    }

    #[test]
    fn a_pooler_refusing_read_only_says_so() {
        let error = "error returned from database: unsupported startup parameter: options";
        let read_only = ConnectionConfig {
            read_only: true,
            ..config(SslMode::Prefer, None)
        };
        let explained = explain_read_only_error(&read_only, error.to_string());
        assert!(explained.starts_with(error), "{explained}");
        assert!(explained.contains("turn read-only off"), "{explained}");
        assert_eq!(
            explain_read_only_error(&config(SslMode::Prefer, None), error.to_string()),
            error
        );
    }

    #[test]
    fn a_missing_ca_file_is_named() {
        let err = check_ca_file(&config(SslMode::VerifyFull, Some("/nope/ca.pem"))).unwrap_err();
        assert!(err.contains("/nope/ca.pem"), "{err}");
        // Not read at all when the mode doesn't verify.
        assert!(check_ca_file(&config(SslMode::Require, Some("/nope/ca.pem"))).is_ok());
    }

    /// The messages are what sqlx and rustls gave against a real server.
    #[test]
    fn tls_failures_say_what_to_do() {
        let cases = [
            (
                config(SslMode::Require, None),
                "error occurred while attempting to establish a TLS connection: server does not support TLS",
                "set the TLS mode to Prefer",
            ),
            (
                config(SslMode::VerifyCa, None),
                "error communicating with database: invalid peer certificate: UnknownIssuer",
                "Choose the CA certificate file",
            ),
            (
                config(SslMode::VerifyCa, Some("/ca.pem")),
                "error communicating with database: invalid peer certificate: UnknownIssuer",
                "isn't signed by the CA certificate file chosen",
            ),
            (
                config(SslMode::VerifyFull, Some("/ca.pem")),
                "error communicating with database: invalid peer certificate: certificate not valid \
                 for name \"127.0.0.1\"; certificate is only valid for DnsName(\"localhost\")",
                "set the TLS mode to Verify CA",
            ),
        ];
        for (config, error, hint) in cases {
            let explained = explain_tls_error(&config, error.to_string());
            assert!(explained.starts_with(error), "{explained}");
            assert!(explained.contains(hint), "{explained}");
        }
        let other = "password authentication failed for user \"postgres\"";
        assert_eq!(
            explain_tls_error(&config(SslMode::Require, None), other.into()),
            other
        );
    }
}

/// Tunnels through the dev SSH server (`ssh` in `dev/compose.yaml`) to the
/// dev database, which it reaches as `host.docker.internal:5432`.
#[cfg(test)]
mod ssh_tunnel_tests {
    use super::*;
    use crate::ssh::{HostKeyFiles, trust_host_key};
    use crate::test_support::{ScratchDir, dev_database_unreachable, dev_ssh_file};
    use crate::types::{SshAuth, SshConfig, UnknownHostKey};

    struct Trust {
        _dir: ScratchDir,
        files: HostKeyFiles,
    }

    fn untrusted() -> Trust {
        let dir = ScratchDir::new("waterfowl-ssh-test");
        let files = HostKeyFiles {
            app: dir.join("known_hosts"),
            user: None,
        };
        Trust { _dir: dir, files }
    }

    fn config(
        trust: &Trust,
        auth: SshAuth,
        key: Option<&str>,
        secret: Option<&str>,
    ) -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            name: "tunnel".into(),
            host: "host.docker.internal".into(),
            port: "5432".into(),
            user: "postgres".into(),
            password: Some("postgres".into()),
            database: "waterfowl_test".into(),
            driver: "postgres".into(),
            default_schema: "public".into(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: Some(SshConfig {
                host: "localhost".into(),
                port: "2222".into(),
                user: "waterfowl".into(),
                auth,
                key_path: key.map(dev_ssh_file),
                secret: secret.map(str::to_string),
            }),
            host_keys: Some(trust.files.clone()),
        }
    }

    fn password(trust: &Trust, password: &str) -> ConnectionConfig {
        config(trust, SshAuth::Password, None, Some(password))
    }

    /// The dev SSH server's host key, as an unknown key error reports it, or
    /// `None` when the server can't be reached (the test then skips).
    async fn host_key(trust: &Trust) -> Option<UnknownHostKey> {
        match PostgresDriver::test_connection(&password(trust, "waterfowl")).await {
            Err(ConnectError::UnknownHostKey { unknown_host_key }) => Some(unknown_host_key),
            Err(ConnectError::Message(m)) if m.contains("connect to the SSH server") => {
                dev_database_unreachable(m);
                None
            }
            other => panic!("expected an unknown host key, got {other:?}"),
        }
    }

    /// A store that trusts the dev SSH server, as after the user accepted
    /// its fingerprint.
    async fn trusted() -> Option<Trust> {
        let trust = untrusted();
        let key = host_key(&trust).await?;
        trust_host_key(&key.host, key.port, &key.key, &trust.files).unwrap();
        Some(trust)
    }

    #[tokio::test]
    async fn an_unknown_host_is_refused_until_trusted() {
        let trust = untrusted();
        let Some(key) = host_key(&trust).await else {
            return;
        };
        assert_eq!((key.host.as_str(), key.port), ("localhost", 2222));
        assert!(key.fingerprint.starts_with("SHA256:"), "{key:?}");
        assert!(
            !trust.files.app.exists(),
            "nothing recorded before trusting"
        );

        trust_host_key(&key.host, key.port, &key.key, &trust.files).unwrap();
        PostgresDriver::test_connection(&password(&trust, "waterfowl"))
            .await
            .expect("trusted now");
    }

    #[tokio::test]
    async fn queries_run_through_the_tunnel_until_it_closes() {
        let Some(trust) = trusted().await else {
            return;
        };
        let driver = PostgresDriver::connect(&password(&trust, "waterfowl"))
            .await
            .expect("connect through the tunnel");
        let port = driver.tunnel.as_ref().expect("a tunnel").local_port();

        let schemas = driver.get_schemas().await.expect("query over the pool");
        assert!(schemas.iter().any(|s| s == "public"));
        let session = driver.open_session();
        let (result, _) = session
            .execute_query("SELECT 1 AS one")
            .await
            .expect("query in an editor session");
        assert_eq!(result.rows.len(), 1);

        session.close().await;
        driver.close().await;
        assert!(
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_err(),
            "the tunnel's port should be closed"
        );
    }

    #[tokio::test]
    async fn logs_in_with_key_files() {
        let Some(trust) = trusted().await else {
            return;
        };
        for (key, passphrase) in [
            ("id_ed25519", None),
            ("id_rsa", None),
            ("id_ed25519_passphrase", Some("waterfowl")),
        ] {
            PostgresDriver::test_connection(&config(&trust, SshAuth::Key, Some(key), passphrase))
                .await
                .unwrap_or_else(|e| panic!("{key}: {e}"));
        }

        let err = PostgresDriver::test_connection(&config(
            &trust,
            SshAuth::Key,
            Some("id_ed25519_passphrase"),
            None,
        ))
        .await
        .unwrap_err()
        .to_string();
        assert!(err.contains("protected by a passphrase"), "{err}");
    }

    /// Needs an agent holding `dev/ssh/id_ed25519` at `SSH_AUTH_SOCK`, which
    /// CI starts. `WATERFOWL_SSH_AGENT_TEST` says it's there.
    #[tokio::test]
    async fn logs_in_with_the_agent() {
        if std::env::var_os("WATERFOWL_SSH_AGENT_TEST").is_none() {
            eprintln!("skipping: WATERFOWL_SSH_AGENT_TEST isn't set");
            return;
        }
        let Some(trust) = trusted().await else {
            return;
        };
        PostgresDriver::test_connection(&config(&trust, SshAuth::Agent, None, None))
            .await
            .expect("log in with the agent's key");
    }

    #[tokio::test]
    async fn a_wrong_password_is_reported_as_such() {
        let Some(trust) = trusted().await else {
            return;
        };
        let err = PostgresDriver::test_connection(&password(&trust, "wrong"))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("refused the password for waterfowl"), "{err}");
    }

    #[tokio::test]
    async fn a_changed_host_key_is_refused() {
        let trust = untrusted();
        let Some(key) = host_key(&trust).await else {
            return;
        };
        // Some other key of the same type, recorded for the server.
        let algorithm = key.key.split(' ').next().unwrap();
        let other = ["id_ed25519", "id_rsa"]
            .into_iter()
            .map(|file| {
                russh::keys::load_secret_key(dev_ssh_file(file), None)
                    .unwrap()
                    .public_key()
                    .to_openssh()
                    .unwrap()
            })
            .find(|k| k.starts_with(algorithm))
            .unwrap_or_else(|| panic!("no dev key of type {algorithm}"));
        trust_host_key(&key.host, key.port, &other, &trust.files).unwrap();

        let err = PostgresDriver::test_connection(&password(&trust, "waterfowl"))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("presented a different host key"), "{err}");
        assert!(err.contains("line 1 of"), "{err}");
    }

    #[tokio::test]
    async fn a_database_the_ssh_server_cant_reach_is_explained() {
        let Some(trust) = trusted().await else {
            return;
        };
        let config = ConnectionConfig {
            port: "1".into(),
            ..password(&trust, "waterfowl")
        };
        let err = PostgresDriver::test_connection(&config)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("couldn't reach the database at host.docker.internal:1"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn a_unix_socket_cant_be_tunneled() {
        let trust = untrusted();
        let config = ConnectionConfig {
            host: "/var/run/postgresql".into(),
            ..password(&trust, "waterfowl")
        };
        let err = PostgresDriver::test_connection(&config)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("Unix socket"), "{err}");
    }
}
