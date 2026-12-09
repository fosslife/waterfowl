use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Configuration for a database connection.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ConnectionConfig {
    pub id: Option<String>,
    pub name: String,
    pub host: String,
    pub port: String,
    pub user: String,
    pub password: Option<String>,
    pub database: String,
    pub driver: String,
    #[serde(default = "default_schema")]
    pub default_schema: String,
}

fn default_schema() -> String {
    "public".to_string()
}

impl ConnectionConfig {
    /// Builds a connection URL for the database.
    /// The `postgres://` URL for this connection.
    ///
    /// Every part a user types is percent-encoded: interpolated raw, a password
    /// containing `/`, `#`, `?` or `@` split the URL in the wrong place and the
    /// connection failed, or went to the wrong host. sqlx decodes the parts
    /// again when it parses the URL, and still applies `.pgpass` and the `PG*`
    /// environment variables the way it always did.
    pub fn to_connection_url(&self) -> String {
        let mut url = format!("postgres://{}", encode_url_part(&self.user));
        if let Some(password) = self.password.as_deref().filter(|p| !p.is_empty()) {
            url.push(':');
            url.push_str(&encode_url_part(password));
        }
        url.push('@');
        url.push_str(&url_host(self.host.trim()));
        url.push(':');
        url.push_str(self.port.trim());
        url.push('/');
        url.push_str(&encode_url_part(&self.database));
        url
    }
}

/// Percent-encode everything but RFC 3986's unreserved characters.
fn encode_url_part(part: &str) -> String {
    let mut out = String::with_capacity(part.len());
    for byte in part.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The host as it has to appear in the URL. sqlx decodes a Unix socket
/// directory (a host starting with `/`), so that is encoded; an IPv6 literal
/// goes in brackets; a hostname or IPv4 address is used as is, because sqlx
/// passes it through without decoding.
fn url_host(host: &str) -> String {
    if host.starts_with('/') {
        encode_url_part(host)
    } else if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// High-level database statistics.
#[derive(Serialize)]
pub struct DatabaseInfo {
    pub version: String,
    pub database_name: String,
    pub database_size: String,
    pub total_tables: i64,
    pub total_views: i64,
    pub total_functions: i64,
    pub total_sequences: i64,
}

/// Represents a database object (table, view, function, sequence).
#[derive(Serialize)]
pub struct SchemaObject {
    pub name: String,
    pub object_type: String,
    pub row_count: Option<i64>,
    pub size: Option<String>,
}

/// Collection of schema objects grouped by type.
#[derive(Serialize)]
pub struct SchemaObjects {
    pub tables: Vec<SchemaObject>,
    pub views: Vec<SchemaObject>,
    pub functions: Vec<SchemaObject>,
    pub sequences: Vec<SchemaObject>,
}

/// Column metadata.
#[derive(Serialize, Clone)]
pub struct ColumnInfo {
    pub name: String,
    /// PostgreSQL type name (e.g., "TEXT", "INT4", "user_role" for enums)
    #[serde(rename = "pg_type")]
    pub data_type: String,
    /// Column position in the table (1-indexed, from information_schema)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ordinal_position: Option<i32>,
    /// The column a single-column foreign key on this column points at.
    /// Only set when reading a table page; lets the grid jump to the row.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub references: Option<ColumnReference>,
}

/// The target of a single-column foreign key.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
pub struct ColumnReference {
    pub schema: String,
    pub table: String,
    pub column: String,
}

/// Result of a paginated table data query.
#[derive(Serialize)]
pub struct PaginatedTableData {
    pub rows: Vec<Map<String, Value>>,
    pub total_count: i64,
    pub columns: Vec<ColumnInfo>,
}

/// What an editor session is doing, as far as closing it is concerned.
#[derive(Serialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionActivity {
    /// Closing it loses nothing.
    Idle,
    /// A transaction is open, or failed and waiting for `ROLLBACK`. Closing
    /// the session rolls it back.
    InTransaction,
    /// A statement is running, so there is no way to look. Whatever it is
    /// part of finishes before the session closes, but a transaction around
    /// it is still rolled back.
    Running,
}

/// An editor session that closing its connection would cost something.
#[derive(Serialize)]
pub struct SessionWork {
    pub session_id: String,
    pub activity: SessionActivity,
}

/// Result of executing a SQL query.
#[derive(Serialize)]
pub struct QueryResult {
    pub rows: Vec<Map<String, Value>>,
    pub columns: Vec<ColumnInfo>,
    /// Rows touched as reported by the server's command tag. This is the only
    /// meaningful count for `INSERT`/`UPDATE`/`DELETE` without `RETURNING`,
    /// where `rows` comes back empty.
    pub rows_affected: u64,
    /// True when the result set was larger than the driver's row cap and
    /// `rows` holds only the first chunk of it.
    pub truncated: bool,
    /// True when running this statement cost the editor tab its session — any
    /// open transaction was rolled back and session settings are gone. Only
    /// ever set for statements run on a session.
    #[serde(default)]
    pub session_reset: bool,
    pub execution_time_ms: u128,
}

/// Outcome of one statement within a script run.
#[derive(Serialize)]
pub struct ScriptStatementResult {
    /// Position of this statement in the submitted script.
    pub index: usize,
    /// The statement as sent, so the log can show what ran.
    pub statement: String,
    /// The result, when the statement succeeded.
    pub result: Option<QueryResult>,
    /// The failure, when it didn't. A script stops at its first error.
    pub error: Option<String>,
}

/// Result of running a whole script.
#[derive(Serialize)]
pub struct ScriptResult {
    /// One entry per statement *attempted* — shorter than the submitted script
    /// when execution stopped early.
    pub statements: Vec<ScriptStatementResult>,
    /// True when execution stopped before the end of the script.
    pub stopped_early: bool,
    pub execution_time_ms: u128,
}

/// Information about a database function/stored procedure.
#[derive(Serialize)]
pub struct FunctionInfo {
    pub name: String,
    pub schema: String,
    pub language: String,
    pub return_type: String,
    pub arguments: String,
    pub definition: String,
    pub volatility: String,
    pub is_strict: bool,
    pub description: Option<String>,
}

/// Information about a database sequence.
#[derive(Serialize)]
pub struct SequenceInfo {
    pub name: String,
    pub schema: String,
    pub data_type: String,
    pub start_value: i64,
    pub min_value: i64,
    pub max_value: i64,
    pub increment: i64,
    pub cycle: bool,
    pub current_value: i64,
}

/// Column definition for table structure.
#[derive(Serialize)]
pub struct TableColumn {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub default_value: Option<String>,
    pub is_primary_key: bool,
    pub is_unique: bool,
    pub foreign_key: Option<String>,
    pub character_maximum_length: Option<i32>,
    pub numeric_precision: Option<i32>,
    pub description: Option<String>,
}

/// Index information.
#[derive(Serialize)]
pub struct IndexInfo {
    pub name: String,
    pub columns: Vec<String>,
    pub is_unique: bool,
    pub is_primary: bool,
    pub index_type: String,
}

/// Complete table structure information.
#[derive(Serialize)]
pub struct TableStructure {
    pub name: String,
    pub schema: String,
    pub columns: Vec<TableColumn>,
    pub indexes: Vec<IndexInfo>,
    pub row_count: i64,
    pub size: String,
    pub description: Option<String>,
}

/// Filter operator for column filtering.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "snake_case")]
pub enum FilterOperator {
    Equals,
    NotEquals,
    Contains,
    StartsWith,
    EndsWith,
    GreaterThan,
    LessThan,
    GreaterThanOrEqual,
    LessThanOrEqual,
    IsNull,
    IsNotNull,
}

/// A single column filter sent from the frontend.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct ColumnFilter {
    pub column: String,
    pub operator: FilterOperator,
    /// The filter value. None for IS NULL / IS NOT NULL operators.
    pub value: Option<String>,
}

/// Result of fetching enum values for a column.
#[derive(Serialize)]
pub struct EnumValues {
    pub values: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgConnectOptions;

    fn config(host: &str, user: &str, password: Option<&str>, database: &str) -> ConnectionConfig {
        ConnectionConfig {
            id: None,
            name: "test".to_string(),
            host: host.to_string(),
            port: "5432".to_string(),
            user: user.to_string(),
            password: password.map(str::to_string),
            database: database.to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
        }
    }

    fn parse(config: &ConnectionConfig) -> PgConnectOptions {
        config
            .to_connection_url()
            .parse()
            .unwrap_or_else(|e| panic!("{} did not parse: {e}", config.to_connection_url()))
    }

    /// `PgConnectOptions` has no password getter; its derived `Debug` is the
    /// only way to see what sqlx will send.
    fn parsed_password(options: &PgConnectOptions) -> String {
        format!("{options:?}")
    }

    #[test]
    fn special_characters_survive_the_url() {
        let password = "p@ss/w#rd?:%&= ü";
        let options = parse(&config(
            "db.example.com",
            "app user@corp",
            Some(password),
            "my db/1",
        ));

        assert_eq!(options.get_host(), "db.example.com");
        assert_eq!(options.get_port(), 5432);
        assert_eq!(options.get_username(), "app user@corp");
        assert_eq!(options.get_database(), Some("my db/1"));
        assert!(
            parsed_password(&options).contains(&format!("password: Some({password:?})")),
            "{options:?}"
        );
    }

    #[test]
    fn ipv6_host_is_bracketed() {
        let options = parse(&config("::1", "postgres", None, "postgres"));
        assert_eq!(options.get_host(), "[::1]");
    }

    #[test]
    fn socket_directory_becomes_a_socket() {
        let options = parse(&config("/var/run/postgresql", "postgres", None, "postgres"));
        assert_eq!(
            options
                .get_socket()
                .map(|p| p.to_string_lossy().into_owned()),
            Some("/var/run/postgresql".to_string())
        );
    }
}
