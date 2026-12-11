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
    #[serde(default)]
    pub ssl_mode: SslMode,
    /// A PEM file of CA certificates to trust, besides the built-in roots.
    /// Only used by the verifying modes.
    #[serde(default)]
    pub ssl_root_cert: Option<String>,
    /// Start every session read-only, so the server refuses writes from the
    /// grid and the SQL editor alike. A guard against mistakes, not a
    /// permission: `SET default_transaction_read_only = off` (or `BEGIN READ
    /// WRITE`) in the editor still turns it off for that session. Only a
    /// role without write privileges stops someone on purpose.
    #[serde(default)]
    pub read_only: bool,
    /// Reach the database through this SSH server, as `ssh -L` would. The
    /// host and port above are then the database as the SSH server sees it.
    #[serde(default)]
    pub ssh: Option<SshConfig>,
    /// Where SSH host keys are trusted from. Set by the command from the
    /// app's state, never by the frontend.
    #[serde(skip)]
    pub host_keys: Option<crate::ssh::HostKeyFiles>,
}

/// The SSH server a connection tunnels through.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SshConfig {
    pub host: String,
    pub port: String,
    pub user: String,
    #[serde(default)]
    pub auth: SshAuth,
    /// The private key file, for `SshAuth::Key`. A leading `~/` means the
    /// home directory.
    #[serde(default)]
    pub key_path: Option<String>,
    /// The password, or the key file's passphrase. A saved connection leaves
    /// it out and the backend reads it from the keychain, like the database
    /// password.
    #[serde(default)]
    pub secret: Option<String>,
}

/// How to log in to the SSH server.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SshAuth {
    #[default]
    Password,
    /// A private key file, with its passphrase if it has one.
    Key,
    /// Whatever keys the running SSH agent holds.
    Agent,
}

impl SshAuth {
    /// Whether this method uses a secret, and so the keychain.
    pub fn uses_secret(self) -> bool {
        !matches!(self, SshAuth::Agent)
    }
}

/// Why connecting failed. Almost always a message; an SSH server whose host
/// key isn't trusted yet is told apart, so the frontend can show the key's
/// fingerprint and offer to trust it.
///
/// Serialized untagged: a message is a plain string, as every connect error
/// was before, and the other case is `{"unknown_host_key": {...}}`.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(untagged)]
pub enum ConnectError {
    Message(String),
    UnknownHostKey { unknown_host_key: UnknownHostKey },
}

/// An SSH server's host key that no known_hosts file vouches for.
#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct UnknownHostKey {
    pub host: String,
    pub port: u16,
    /// As OpenSSH shows it: `SHA256:` and unpadded base64.
    pub fingerprint: String,
    /// The key in OpenSSH format, to send back when the user trusts it.
    pub key: String,
}

impl From<String> for ConnectError {
    fn from(message: String) -> Self {
        ConnectError::Message(message)
    }
}

impl From<&str> for ConnectError {
    fn from(message: &str) -> Self {
        ConnectError::Message(message.to_string())
    }
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::Message(message) => f.write_str(message),
            ConnectError::UnknownHostKey {
                unknown_host_key: k,
            } => write!(
                f,
                "The SSH server {}:{} isn't trusted yet. Its host key fingerprint is {}.",
                k.host, k.port, k.fingerprint
            ),
        }
    }
}

fn default_schema() -> String {
    "public".to_string()
}

/// How a connection uses TLS. Named and behaving like libpq's `sslmode`,
/// except that `require` never checks the certificate, even with a CA file
/// (sqlx doesn't), and there is no `allow` (sqlx treats it as `disable`).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Default, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SslMode {
    /// Never encrypt.
    Disable,
    /// Encrypt if the server offers TLS, otherwise connect without it. The
    /// certificate isn't checked. What every connection did before this
    /// setting existed.
    #[default]
    Prefer,
    /// Always encrypt, but accept any certificate.
    Require,
    /// Always encrypt, and the certificate must be signed by a trusted CA.
    VerifyCa,
    /// As `VerifyCa`, and the certificate must also name the host connected to.
    VerifyFull,
}

impl SslMode {
    fn as_str(self) -> &'static str {
        match self {
            SslMode::Disable => "disable",
            SslMode::Prefer => "prefer",
            SslMode::Require => "require",
            SslMode::VerifyCa => "verify-ca",
            SslMode::VerifyFull => "verify-full",
        }
    }

    /// Whether the server certificate is checked, and so whether a CA file
    /// means anything.
    pub fn verifies(self) -> bool {
        matches!(self, SslMode::VerifyCa | SslMode::VerifyFull)
    }
}

impl ConnectionConfig {
    /// Whether the host is a Unix socket directory rather than a server.
    pub fn is_socket(&self) -> bool {
        self.host.trim().starts_with('/')
    }

    /// The CA file to trust, when the TLS mode uses one.
    pub fn ca_file(&self) -> Option<&str> {
        self.ssl_root_cert
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty() && self.ssl_mode.verifies() && !self.is_socket())
    }

    /// The `postgres://` URL for this connection.
    ///
    /// Every part a user types is percent-encoded: interpolated raw, a password
    /// containing `/`, `#`, `?` or `@` split the URL in the wrong place and the
    /// connection failed, or went to the wrong host. sqlx decodes the parts
    /// again when it parses the URL, and still applies `.pgpass` and the `PG*`
    /// environment variables the way it always did, except `PGSSLMODE`: the
    /// connection's own TLS mode always wins.
    ///
    /// A Unix socket never uses TLS, whatever the mode says. Postgres doesn't
    /// offer it there, so sqlx would fail every mode from `require` up, where
    /// libpq simply connects.
    pub fn to_connection_url(&self) -> String {
        self.url(None)
    }

    /// The URL for reaching this connection through an SSH tunnel listening
    /// on `local_port`. TCP goes to the tunnel, through `hostaddr`; the host
    /// stays the database's, because TLS checks the certificate against it.
    pub fn to_tunneled_url(&self, local_port: u16) -> String {
        self.url(Some(local_port))
    }

    fn url(&self, tunnel_port: Option<u16>) -> String {
        let mut url = format!("postgres://{}", encode_url_part(&self.user));
        if let Some(password) = self.password.as_deref().filter(|p| !p.is_empty()) {
            url.push(':');
            url.push_str(&encode_url_part(password));
        }
        url.push('@');
        url.push_str(&url_host(self.host.trim()));
        url.push(':');
        match tunnel_port {
            Some(port) => url.push_str(&port.to_string()),
            None => url.push_str(self.port.trim()),
        }
        url.push('/');
        url.push_str(&encode_url_part(&self.database));
        let mode = if self.is_socket() {
            SslMode::Disable
        } else {
            self.ssl_mode
        };
        url.push_str("?sslmode=");
        url.push_str(mode.as_str());
        if let Some(ca) = self.ca_file() {
            url.push_str("&sslrootcert=");
            url.push_str(&encode_url_part(ca));
        }
        if tunnel_port.is_some() {
            url.push_str("&hostaddr=127.0.0.1");
        }
        if self.read_only {
            // Sent in the startup packet, so it is the session's own default:
            // `RESET ALL` and `DISCARD ALL` come back to it, and an editor
            // session that reconnects gets it again.
            url.push_str("&options=");
            url.push_str(&encode_url_part("-c default_transaction_read_only=on"));
        }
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
            ssl_mode: SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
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

    fn with_tls(host: &str, mode: SslMode, ca: Option<&str>) -> ConnectionConfig {
        ConnectionConfig {
            ssl_mode: mode,
            ssl_root_cert: ca.map(str::to_string),
            read_only: false,
            ssh: None,
            host_keys: None,
            ..config(host, "postgres", None, "postgres")
        }
    }

    /// The CA file sqlx will read, from the options' `Debug` (there is no
    /// getter).
    fn parsed_ca(options: &PgConnectOptions) -> Option<String> {
        let debug = format!("{options:?}");
        let start =
            debug.find("ssl_root_cert: Some(File(\"")? + "ssl_root_cert: Some(File(\"".len();
        let len = debug[start..].find("\")")?;
        Some(debug[start..start + len].to_string())
    }

    #[test]
    fn every_mode_reaches_sqlx() {
        for (mode, expected) in [
            (SslMode::Disable, "Disable"),
            (SslMode::Prefer, "Prefer"),
            (SslMode::Require, "Require"),
            (SslMode::VerifyCa, "VerifyCa"),
            (SslMode::VerifyFull, "VerifyFull"),
        ] {
            let options = parse(&with_tls("db.example.com", mode, None));
            assert_eq!(format!("{:?}", options.get_ssl_mode()), expected);
        }
    }

    #[test]
    fn modes_serialize_like_libpq() {
        let json = serde_json::to_string(&[SslMode::VerifyCa, SslMode::VerifyFull]).unwrap();
        assert_eq!(json, r#"["verify-ca","verify-full"]"#);
    }

    #[test]
    fn a_config_without_tls_settings_prefers_tls() {
        let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
            "name": "old", "host": "db", "port": "5432", "user": "u",
            "database": "d", "driver": "postgres",
        }))
        .unwrap();
        assert_eq!(config.ssl_mode, SslMode::Prefer);
        assert_eq!(format!("{:?}", parse(&config).get_ssl_mode()), "Prefer");
    }

    #[test]
    fn ca_file_survives_the_url() {
        let path = "/Users/me/certs/rds ca#1?.pem";
        let options = parse(&with_tls("db.example.com", SslMode::VerifyFull, Some(path)));
        assert_eq!(parsed_ca(&options).as_deref(), Some(path));
    }

    #[test]
    fn ca_file_is_left_out_unless_the_mode_verifies() {
        for mode in [SslMode::Disable, SslMode::Prefer, SslMode::Require] {
            let options = parse(&with_tls("db.example.com", mode, Some("/ca.pem")));
            assert_eq!(parsed_ca(&options), None, "{mode:?}");
        }
        let options = parse(&with_tls("db.example.com", SslMode::VerifyCa, Some("  ")));
        assert_eq!(parsed_ca(&options), None);
    }

    #[test]
    fn read_only_starts_sessions_read_only() {
        let config = ConnectionConfig {
            read_only: true,
            ..config("db.example.com", "postgres", None, "postgres")
        };
        assert_eq!(
            parse(&config).get_options(),
            Some("-c default_transaction_read_only=on")
        );
        let config = ConnectionConfig {
            read_only: false,
            ssh: None,
            host_keys: None,
            ..config
        };
        assert_eq!(parse(&config).get_options(), None);
    }

    #[test]
    fn a_config_without_read_only_allows_writes() {
        let config: ConnectionConfig = serde_json::from_value(serde_json::json!({
            "name": "old", "host": "db", "port": "5432", "user": "u",
            "database": "d", "driver": "postgres",
        }))
        .unwrap();
        assert!(!config.read_only);
    }

    #[test]
    fn a_socket_never_uses_tls() {
        let options = parse(&with_tls(
            "/var/run/postgresql",
            SslMode::VerifyFull,
            Some("/ca.pem"),
        ));
        assert_eq!(format!("{:?}", options.get_ssl_mode()), "Disable");
        assert_eq!(parsed_ca(&options), None);
    }
}
