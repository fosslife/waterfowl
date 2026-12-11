//! PostgreSQL value decoding utilities.
//!
//! This module handles converting PostgreSQL column values to JSON-compatible types
//! for display in the frontend. It supports all common PostgreSQL data types.

use serde_json::{Map, Value, json};
use sqlx::postgres::{PgRow, PgValueFormat};
use sqlx::{Column, Row, TypeInfo, ValueRef};

use super::wire_text;
use crate::types::ColumnInfo;

/// What the decoded value is for. The two consumers want different things
/// from a large value: a grid cell is unreadable past a certain size and
/// shipping megabytes over IPC to render it is waste, while an export has to
/// carry the value in full or it isn't a copy of the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecodeMode {
    /// Rendering into the results grid — large values may be abbreviated.
    Display,
    /// Writing to an export file — values must survive a round trip.
    Export,
}

/// Longest `bytea` rendered in full for display before it's abbreviated.
const DISPLAY_BYTEA_LIMIT: usize = 100;

/// `Number.MAX_SAFE_INTEGER`: the largest magnitude a JS number holds exactly.
const JS_MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

/// An `int8` as JSON. The frontend parses IPC payloads with `JSON.parse`,
/// which rounds integers past 2^53 to the nearest double, so a snowflake-style
/// id would display, edit and filter as a neighbouring value. For display,
/// those become decimal strings; everything downstream (edit WHERE clauses,
/// FK filters cast with `$1::int8`) already accepts a string. Exports stay
/// numbers: they never leave Rust, where `i64` is exact.
fn int8_to_json(i: i64, mode: DecodeMode) -> Value {
    if mode == DecodeMode::Display && !(-JS_MAX_SAFE_INTEGER..=JS_MAX_SAFE_INTEGER).contains(&i) {
        Value::String(i.to_string())
    } else {
        json!(i)
    }
}

/// Decode a single row into a pre-allocated `Vec<Value>` indexed by the
/// caller-supplied column order. `out` is cleared and refilled — caller can
/// reuse the same buffer across rows to avoid per-row allocation.
///
/// Used by the streaming export path which walks the row cursor one row at
/// a time and serializes each decoded row immediately, so it decodes in
/// `Export` mode.
pub fn decode_pg_row_values(row: &PgRow, columns: &[ColumnInfo], out: &mut Vec<Value>) {
    out.clear();
    out.reserve(columns.len());
    // Decoding by ordinal works because `columns` was built from
    // information_schema.columns in ordinal order and the SELECT * preserves
    // that order.
    for (idx, col) in columns.iter().enumerate() {
        let value_ref = match row.try_get_raw(idx) {
            Ok(v) => v,
            Err(_) => {
                out.push(Value::Null);
                continue;
            }
        };
        if value_ref.is_null() {
            out.push(Value::Null);
            continue;
        }
        // Use the source-of-truth type name from the row's column metadata
        // (it matches what the live decoder uses), not the information_schema
        // udt_name which may differ in casing for builtin types.
        let type_name = row
            .columns()
            .get(idx)
            .map(|c| c.type_info().name())
            .unwrap_or(col.data_type.as_str());
        out.push(decode_pg_value(row, idx, type_name, DecodeMode::Export));
    }
}

/// Decode a vector of PgRows into JSON-compatible maps and extract column info.
/// If `column_order` is provided, columns will be returned in that order.
/// Otherwise, columns are extracted from the result set (may not preserve schema order).
pub fn decode_rows(
    rows: &[PgRow],
    column_order: Option<Vec<ColumnInfo>>,
) -> (Vec<Map<String, Value>>, Vec<ColumnInfo>) {
    let mut results = Vec::new();

    // Use provided column order, or extract from result set
    let columns_info = if let Some(ordered_cols) = column_order {
        ordered_cols
    } else {
        // Extract column metadata from the first row (fallback, may not preserve order)
        if let Some(first_row) = rows.first() {
            first_row
                .columns()
                .iter()
                .map(|col| ColumnInfo {
                    name: col.name().to_string(),
                    data_type: col.type_info().name().to_string(),
                    ordinal_position: None,
                    references: None,
                })
                .collect()
        } else {
            Vec::new()
        }
    };

    for row in rows {
        let mut map = Map::new();
        for col in row.columns() {
            let col_name = col.name();

            // A raw read can only fail on an out-of-range ordinal, but treat it
            // as a null cell rather than a panic — same as the streaming path.
            let val = match row.try_get_raw(col.ordinal()) {
                Ok(value_ref) if !value_ref.is_null() => {
                    let type_name = col.type_info().name();
                    decode_pg_value(row, col.ordinal(), type_name, DecodeMode::Display)
                }
                _ => Value::Null,
            };
            map.insert(col_name.to_string(), val);
        }
        results.push(map);
    }

    (results, columns_info)
}

/// Decodes a PostgreSQL value to a serde_json::Value based on its type.
///
/// Reads the raw bytes and decodes them with `decode_binary`, so a type
/// reads the same on its own as it does inside an array. A value that
/// doesn't decode falls back to `decode_pg_raw_text` rather than panicking:
/// the worst case is a placeholder in one cell, never a crashed app.
///
/// `mode` only affects values large enough that the grid would abbreviate
/// them; everything else decodes identically either way.
fn decode_pg_value(row: &PgRow, ordinal: usize, type_name: &str, mode: DecodeMode) -> Value {
    let decoded = row.try_get_raw(ordinal).ok().and_then(|value_ref| {
        if value_ref.is_null() {
            return Some(Value::Null);
        }
        // Text format (simple query protocol) is already the server's text.
        if !matches!(value_ref.format(), PgValueFormat::Binary) {
            return None;
        }
        let bytes = value_ref.as_bytes().ok()?;
        match array_element_type(type_name) {
            Some(element) => wire_text::array(bytes, |b| decode_binary(element, b, mode)),
            None => decode_binary(type_name, bytes, mode),
        }
    });
    decoded.unwrap_or_else(|| decode_pg_raw_text(row, ordinal, type_name))
}

/// The element type of an array type: sqlx names arrays `INT4[]`, and
/// `information_schema` names them `_int4`.
fn array_element_type(type_name: &str) -> Option<&str> {
    type_name
        .strip_suffix("[]")
        .or_else(|| type_name.strip_prefix('_'))
}

fn fixed<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    bytes.try_into().ok()
}

/// Decodes one value from its binary wire format. Used for a column's value
/// and for each element of an array, so the two can't drift apart. `None`
/// when the bytes aren't the shape the type promises.
///
/// Types with no natural JSON form read as the server's own text output
/// (see `wire_text`). Dates and times keep the forms the grid has always
/// shown: `timestamptz` as RFC 3339, the others as chrono prints them.
fn decode_binary(type_name: &str, bytes: &[u8], mode: DecodeMode) -> Option<Value> {
    use wire_text as w;
    let text = |s: Option<String>| s.map(Value::String);

    Some(match type_name {
        "BOOL" => Value::Bool(fixed::<1>(bytes)?[0] != 0),
        "INT2" | "SMALLINT" | "SMALLSERIAL" => json!(i16::from_be_bytes(fixed(bytes)?)),
        "INT4" | "INTEGER" | "SERIAL" => json!(i32::from_be_bytes(fixed(bytes)?)),
        "INT8" | "BIGINT" | "BIGSERIAL" => int8_to_json(i64::from_be_bytes(fixed(bytes)?), mode),
        "OID" => json!(u32::from_be_bytes(fixed(bytes)?)),
        "FLOAT4" | "REAL" => json!(f32::from_be_bytes(fixed(bytes)?)),
        "FLOAT8" | "DOUBLE PRECISION" => json!(f64::from_be_bytes(fixed(bytes)?)),
        // Not through `BigDecimal`: it drops the display scale, so `1.50`
        // would print as `1.5000`, and it has no NaN or Infinity.
        "NUMERIC" | "DECIMAL" => return text(w::numeric(bytes)),
        "MONEY" => return text(w::money(bytes)),

        "TEXT" | "VARCHAR" | "CHAR" | "BPCHAR" | "NAME" | "UNKNOWN" | "XML" | "xml" => {
            Value::String(std::str::from_utf8(bytes).ok()?.to_string())
        }
        "BYTEA" => bytea_value(bytes, mode),
        "JSON" => serde_json::from_slice(bytes).ok()?,
        // A version byte, then the JSON text.
        "JSONB" => match bytes.split_first() {
            Some((1, json)) => serde_json::from_slice(json).ok()?,
            _ => return None,
        },
        "UUID" => Value::String(uuid::Uuid::from_slice(bytes).ok()?.to_string()),

        "DATE" => Value::String(match w::date_days(i32::from_be_bytes(fixed(bytes)?))? {
            Ok(d) => d.to_string(),
            Err(infinity) => infinity.to_string(),
        }),
        "TIME" => {
            let micros = i64::from_be_bytes(fixed(bytes)?);
            let secs = u32::try_from(micros / 1_000_000).ok()?;
            let nanos = u32::try_from(micros % 1_000_000).ok()? * 1000;
            match chrono::NaiveTime::from_num_seconds_from_midnight_opt(secs, nanos) {
                Some(t) => Value::String(t.to_string()),
                // 24:00:00 is a valid `time`, but not a chrono one.
                None => Value::String(w::time_of_day(micros)?),
            }
        }
        "TIMETZ" => return text(w::timetz(bytes)),
        "TIMESTAMP" => Value::String(
            match w::timestamp_micros(i64::from_be_bytes(fixed(bytes)?))? {
                Ok(ts) => ts.to_string(),
                Err(infinity) => infinity.to_string(),
            },
        ),
        "TIMESTAMPTZ" => Value::String(
            match w::timestamp_micros(i64::from_be_bytes(fixed(bytes)?))? {
                Ok(ts) => ts.and_utc().to_rfc3339(),
                Err(infinity) => infinity.to_string(),
            },
        ),
        "INTERVAL" => {
            let b = fixed::<16>(bytes)?;
            format_interval(&sqlx::postgres::types::PgInterval {
                microseconds: i64::from_be_bytes(b[0..8].try_into().ok()?),
                days: i32::from_be_bytes(b[8..12].try_into().ok()?),
                months: i32::from_be_bytes(b[12..16].try_into().ok()?),
            })
        }

        "INET" | "CIDR" => return text(w::inet(bytes)),
        "MACADDR" => return text(w::macaddr(bytes)),
        "MACADDR8" => return text(w::macaddr8(bytes)),

        "POINT" => return text(w::point_text(bytes)),
        "LINE" => return text(w::line(bytes)),
        "LSEG" => return text(w::lseg(bytes)),
        "BOX" => return text(w::box_text(bytes)),
        "PATH" => return text(w::path(bytes)),
        "POLYGON" => return text(w::polygon(bytes)),
        "CIRCLE" => return text(w::circle(bytes)),

        "INT4RANGE" => return text(w::range(bytes, w::int4)),
        "INT8RANGE" => return text(w::range(bytes, w::int8)),
        "NUMRANGE" => return text(w::range(bytes, w::numeric)),
        "DATERANGE" => return text(w::range(bytes, w::date)),
        "TSRANGE" => return text(w::range(bytes, w::timestamp)),
        "TSTZRANGE" => return text(w::range(bytes, w::timestamptz)),

        "BIT" | "VARBIT" => return text(w::bits(bytes)),
        // sqlx reports these two by their lowercase `pg_type` names.
        "TSVECTOR" | "tsvector" => return text(w::tsvector(bytes)),
        "TSQUERY" | "tsquery" => return text(w::tsquery(bytes)),

        // Enums, and other types whose binary form is their text label.
        // Packed binary that merely happens to be valid UTF-8 is not text.
        _ => {
            let s = std::str::from_utf8(bytes).ok()?;
            if has_binary_control_chars(s) {
                return None;
            }
            Value::String(s.to_string())
        }
    })
}

/// `bytea` as `\x` hex: abbreviated for the grid, written in full for an
/// export — the abbreviated form is `\x...` followed by a byte count, which
/// is not something PostgreSQL will take back on insert.
fn bytea_value(bytes: &[u8], mode: DecodeMode) -> Value {
    if mode == DecodeMode::Display && bytes.len() > DISPLAY_BYTEA_LIMIT {
        Value::String(format!(
            "\\x{}... ({} bytes)",
            hex::encode(&bytes[..50]),
            bytes.len()
        ))
    } else {
        Value::String(format!("\\x{}", hex::encode(bytes)))
    }
}

/// Does `s` contain C0 control characters that mark it as packed binary
/// rather than text? Tab, newline and carriage return are excluded — those
/// appear in genuine text values.
fn has_binary_control_chars(s: &str) -> bool {
    s.chars()
        .any(|c| (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r')
}

/// Attempts to decode a PostgreSQL value by getting its raw bytes.
/// For binary format, tries to interpret as UTF-8 first (works for enums and many text-like types).
fn decode_pg_raw_text(row: &PgRow, ordinal: usize, type_name: &str) -> Value {
    match row.try_get_raw(ordinal) {
        Ok(value_ref) => {
            // Check if we can get the raw bytes
            match value_ref.format() {
                PgValueFormat::Text => {
                    // Text format - we can convert directly to string
                    match value_ref.as_bytes() {
                        Ok(bytes) => match std::str::from_utf8(bytes) {
                            Ok(s) => Value::String(s.to_string()),
                            Err(_) => Value::String(format!("[{} - invalid UTF-8]", type_name)),
                        },
                        Err(_) => Value::String(format!("[{}]", type_name)),
                    }
                }
                PgValueFormat::Binary => {
                    // Binary format - try to interpret as UTF-8 first.
                    // This works for PostgreSQL ENUMs (which are stored as their text labels)
                    // and other text-like types that sqlx doesn't have native support for.
                    match value_ref.as_bytes() {
                        // Valid UTF-8 alone isn't enough to call something text:
                        // `bit`, `varbit` and `tsvector` send a length prefix and
                        // packed bytes that often decode "successfully" into
                        // control characters. Those aren't displayable, and a NUL
                        // can't even survive a round trip through a PostgreSQL
                        // text value — an export carrying one is rejected by the
                        // server on replay. Treat them as binary instead.
                        Ok(bytes) => match std::str::from_utf8(bytes) {
                            Ok(s) if !has_binary_control_chars(s) => Value::String(s.to_string()),
                            _ => {
                                // Not text, show hex representation
                                if bytes.len() <= 100 {
                                    Value::String(format!(
                                        "[{}: \\x{}]",
                                        type_name,
                                        hex::encode(bytes)
                                    ))
                                } else {
                                    Value::String(format!("[{}: {} bytes]", type_name, bytes.len()))
                                }
                            }
                        },
                        Err(_) => Value::String(format!("[{}]", type_name)),
                    }
                }
            }
        }
        Err(_) => Value::String(format!("[{}]", type_name)),
    }
}

/// Formats a PgInterval into a human-readable string.
fn format_interval(interval: &sqlx::postgres::types::PgInterval) -> Value {
    let mut parts = Vec::new();
    if interval.months != 0 {
        let years = interval.months / 12;
        let months = interval.months % 12;
        if years != 0 {
            parts.push(format!(
                "{} year{}",
                years,
                if years.abs() != 1 { "s" } else { "" }
            ));
        }
        if months != 0 {
            parts.push(format!(
                "{} mon{}",
                months,
                if months.abs() != 1 { "s" } else { "" }
            ));
        }
    }
    if interval.days != 0 {
        parts.push(format!(
            "{} day{}",
            interval.days,
            if interval.days.abs() != 1 { "s" } else { "" }
        ));
    }
    if interval.microseconds != 0 {
        let total_secs = interval.microseconds / 1_000_000;
        let hours = total_secs / 3600;
        let mins = (total_secs % 3600) / 60;
        let secs = total_secs % 60;
        let micros = interval.microseconds % 1_000_000;
        if hours != 0 || mins != 0 || secs != 0 || micros != 0 {
            if micros != 0 {
                parts.push(format!(
                    "{:02}:{:02}:{:02}.{:06}",
                    hours, mins, secs, micros
                ));
            } else {
                parts.push(format!("{:02}:{:02}:{:02}", hours, mins, secs));
            }
        }
    }
    if parts.is_empty() {
        Value::String("00:00:00".to_string())
    } else {
        Value::String(parts.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::postgres::PgPoolOptions;
    use sqlx::{AssertSqlSafe, PgPool};

    /// Matches the credentials in `dev/compose.yaml` and `dev/seed.ts`.
    const DEV_DATABASE_URL: &str = "postgresql://postgres:postgres@localhost:5432/waterfowl_test";

    /// Connects to the seeded dev database, or returns `None` so the test
    /// reports as passing on machines that haven't brought it up. Run
    /// `podman compose -f dev/compose.yaml up -d && pnpm seed` first for these
    /// to do anything.
    async fn dev_pool() -> Option<PgPool> {
        match PgPoolOptions::new()
            .max_connections(1)
            .acquire_timeout(std::time::Duration::from_secs(3))
            .connect(DEV_DATABASE_URL)
            .await
        {
            Ok(pool) => Some(pool),
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                None
            }
        }
    }

    /// Whether `s` is one of the decoder's fallbacks — `[TYPE]`,
    /// `[TYPE: \x...]`, `[TYPE: n bytes]`, `[TYPE - invalid UTF-8]` — rather
    /// than a value. A closed range like `[1.5,2.5]` is a value: its "type
    /// name" would contain `,` or `.` or `-`.
    fn is_placeholder(s: &str) -> bool {
        let Some(inner) = s.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
            return false;
        };
        let name = inner
            .split(": ")
            .next()
            .unwrap_or(inner)
            .trim_end_matches(" - invalid UTF-8");
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | ' ' | '[' | ']'))
    }

    #[test]
    fn placeholders_are_told_apart_from_closed_ranges() {
        for p in [
            "[BIT]",
            "[tsvector: \\x00]",
            "[PATH: 300 bytes]",
            "[INET[]]",
            "[XML - invalid UTF-8]",
        ] {
            assert!(is_placeholder(p), "{p}");
        }
        for v in [
            "[1,5]",
            "[34.72,92.72]",
            "[2026-09-07 00:18:54.234,2026-12-08 13:47:51.876]",
            "[(0,1),(2,3)]",
            "[]",
            "plain",
        ] {
            assert!(!is_placeholder(v), "{v}");
        }
    }

    #[tokio::test]
    async fn decodes_every_showcase_type() {
        let Some(pool) = dev_pool().await else { return };

        let rows = sqlx::query("SELECT * FROM type_showcase LIMIT 25")
            .fetch_all(&pool)
            .await
            .expect("query type_showcase");
        assert!(!rows.is_empty(), "type_showcase is empty — run `pnpm seed`");

        let (decoded, _columns) = decode_rows(&rows, None);
        assert_eq!(decoded.len(), rows.len());

        let mut placeholders: Vec<String> = Vec::new();
        for row in &decoded {
            for (name, value) in row {
                if let Value::String(s) = value
                    && is_placeholder(s)
                {
                    placeholders.push(format!("{name} = {s}"));
                }
            }
        }
        assert!(placeholders.is_empty(), "placeholders: {placeholders:#?}");
    }

    /// Types decoded from their wire format (`wire_text`) must read exactly
    /// as the server's output function prints them — `format('%s', ..)`,
    /// not `::text`, which for `inet` is a different function that always
    /// adds the netmask: every showcase value, plus the cases the
    /// seed doesn't reach (quoting, weights, operator nesting, odd bit
    /// lengths, exponent-sized floats).
    #[tokio::test]
    async fn wire_decoded_types_match_server_text() {
        let Some(pool) = dev_pool().await else { return };

        let mut cases: Vec<(String, &str)> = Vec::new();
        for column in [
            "col_macaddr8",
            "col_bit",
            "col_varbit",
            "col_line",
            "col_lseg",
            "col_path",
            "col_polygon",
            "col_circle",
            "col_tsvector",
            "col_tsquery",
            "col_numeric",
            "col_decimal",
            "col_numrange",
        ] {
            cases.push((format!("SELECT {column}, format('%s', {column}) FROM type_showcase WHERE {column} IS NOT NULL"), column));
        }
        let literals: &[(&str, &[&str])] = &[
            (
                "macaddr8",
                &["08:00:2b:01:02:03:04:05", "ff:ff:ff:ff:ff:ff"],
            ),
            ("bit(3)", &["101"]),
            (
                "varbit",
                &[
                    "",
                    "1",
                    "10101010101010101",
                    "0000000000000000000000000000000000000000000000000000000000000000001",
                ],
            ),
            ("line", &["{1,-2.5,3}", "{0.1,1e-05,1e15}"]),
            ("lseg", &["[(0,0),(1e20,-1e-20)]"]),
            (
                "path",
                &[
                    "((0,0),(1,1),(2,0))",
                    "[(0,0),(1,1)]",
                    "[(0.30000000000000004,123456789012345)]",
                ],
            ),
            ("polygon", &["((0,0))", "((-1.5,2),(3,4),(5,-6))"]),
            ("circle", &["<(0,0),1>", "<(1.25,-3),0.0001>"]),
            (
                "tsvector",
                &["", "'it''s':1A,7 'a\\b' nopos 'cat':2B,3C,4D", "'x':16383"],
            ),
            (
                "numeric",
                &[
                    "0",
                    "0.00",
                    "1.50",
                    "-34.72",
                    "100",
                    "10000",
                    "-10000.0001",
                    "0.000012",
                    "123456789012345678901234567890.123456789",
                    "NaN",
                    "Infinity",
                    "-Infinity",
                ],
            ),
            ("numeric(10,2)", &["401.87", "0", "-0.5"]),
            (
                "numrange",
                &["[1.50,2)", "(,3.000]", "(,)", "empty", "[0.000012,)"],
            ),
            ("int4range", &["empty", "[1,5)", "(,)", "(,5]"]),
            (
                "int8range",
                &["empty", "[-9223372036854775808,9223372036854775807)"],
            ),
            (
                "daterange",
                &[
                    "empty",
                    "[2026-01-01,2026-02-01)",
                    "[2026-01-01,infinity)",
                    "[0044-03-15 BC,)",
                ],
            ),
            (
                "tsrange",
                &[
                    "empty",
                    "[2026-01-01 10:00,2026-01-02 00:00:00.5)",
                    "(,infinity)",
                    "[0044-03-15 12:00 BC,2026-01-01 00:00:00.000001]",
                ],
            ),
            (
                "tstzrange",
                &[
                    "empty",
                    "[2026-01-01 10:00+00,)",
                    "(2026-01-01 10:00+05:30,2027-01-01)",
                ],
            ),
            (
                "money",
                &[
                    "0",
                    "1449.53",
                    "-1234567.89",
                    "-0.01",
                    "92233720368547758.07",
                ],
            ),
            (
                "timetz",
                &[
                    "10:00+05:30",
                    "23:59:59.999999-08",
                    "00:00+00",
                    "12:00:00.5-03:30:15",
                    "24:00:00+00",
                ],
            ),
            (
                "inet",
                &[
                    "1.2.3.4",
                    "1.2.3.4/24",
                    "::1",
                    "2001:db8::1/64",
                    "::ffff:1.2.3.4",
                ],
            ),
            ("cidr", &["10.0.0.0/8", "1.2.3.4/32", "2001:db8::/32"]),
            ("macaddr", &["08:00:2B:01:02:03"]),
            ("point", &["(1.5,-2)", "(0,1e-05)"]),
            ("box", &["(1,1),(0,0)", "(-1.5,2),(3,-4)"]),
            (
                "tsquery",
                &[
                    "",
                    "a",
                    "a & (b | c)",
                    "(a | b) & c",
                    "a | b & c",
                    "!(a | b)",
                    "!!a",
                    "!a <-> b",
                    "a <-> (b <-> c)",
                    "(a <-> b) <-> c",
                    "a <3> b",
                    "a & b <-> c",
                    "(a & b) <-> c",
                    "a:*AB & !c:D",
                    "'it''s' & 'a\\b'",
                    "a <0> b",
                ],
            ),
        ];
        for (ty, values) in literals {
            for value in *values {
                let quoted = value.replace('\'', "''");
                cases.push((
                    format!("SELECT '{quoted}'::{ty}, format('%s', '{quoted}'::{ty})"),
                    ty,
                ));
            }
        }

        let mut mismatches = Vec::new();
        let mut checked = 0;
        for (sql, label) in &cases {
            let rows = sqlx::query(AssertSqlSafe(sql.as_str()))
                .fetch_all(&pool)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            for row in &rows {
                let type_name = row.columns()[0].type_info().name().to_string();
                let decoded = decode_pg_value(row, 0, &type_name, DecodeMode::Display);
                let expected: String = row.get(1);
                checked += 1;
                if decoded != Value::String(expected.clone()) {
                    mismatches.push(format!("{label}: decoded {decoded}, server {expected:?}"));
                }
            }
        }
        assert!(
            checked > 100,
            "only {checked} values checked — run `pnpm seed`"
        );
        assert!(mismatches.is_empty(), "{mismatches:#?}");
    }

    /// Every element type decodes inside an array exactly as it does on its
    /// own, with NULL elements as `null` — `Vec<T>` can't hold a NULL, so
    /// one NULL used to turn the whole array into a hex placeholder.
    #[tokio::test]
    async fn array_elements_decode_like_scalars() {
        let Some(pool) = dev_pool().await else { return };

        let samples: &[(&str, &[&str])] = &[
            ("bool", &["true", "false"]),
            ("int2", &["1", "-32768"]),
            ("int4", &["7", "-2147483648"]),
            ("int8", &["1", "9007199254740993"]),
            ("oid", &["4294967295"]),
            ("float4", &["1.5", "-0.1"]),
            ("float8", &["1.5", "1e300"]),
            ("numeric", &["1.50", "NaN", "-0.000012"]),
            ("money", &["1449.53", "-0.01"]),
            ("text", &["a b", "", "quo\"te", "NULL", "{}"]),
            ("varchar", &["x"]),
            ("bpchar", &["x  "]),
            ("name", &["pg_class"]),
            ("\"char\"", &["c"]),
            ("bytea", &["\\x01ff"]),
            ("json", &["{\"a\":[1,null]}"]),
            ("jsonb", &["{\"a\": [1, null]}", "\"s\""]),
            ("uuid", &["5b33d3e6-5db7-421d-ab27-459931e79bb0"]),
            ("date", &["2026-01-01", "infinity"]),
            ("time", &["10:00:00.5", "24:00:00"]),
            ("timetz", &["10:00+05:30"]),
            ("timestamp", &["2026-01-01 10:00:00.123", "-infinity"]),
            ("timestamptz", &["2026-01-01 10:00:00.123+02"]),
            ("interval", &["1 year 2 mons 3 days 04:05:06.7", "-1 day"]),
            ("inet", &["1.2.3.4", "10.0.0.0/8", "::1"]),
            ("cidr", &["10.0.0.0/8"]),
            ("macaddr", &["08:00:2b:01:02:03"]),
            ("macaddr8", &["08:00:2b:01:02:03:04:05"]),
            ("point", &["(1,2)"]),
            ("line", &["{1,2,3}"]),
            ("lseg", &["[(0,0),(1,1)]"]),
            ("box", &["(1,1),(0,0)"]),
            ("path", &["((0,0),(1,1))", "[(0,0),(1,1)]"]),
            ("polygon", &["((0,0),(1,1),(1,0))"]),
            ("circle", &["<(0,0),1>"]),
            ("bit(3)", &["101"]),
            ("varbit", &["", "1010101010"]),
            ("tsvector", &["'a':1A b"]),
            ("tsquery", &["a & !b"]),
            ("xml", &["<a/>"]),
            ("int4range", &["[1,5)", "empty"]),
            ("int8range", &["(,3]"]),
            ("numrange", &["[1.50,2)"]),
            ("daterange", &["[2026-01-01,)"]),
            ("tsrange", &["[2026-01-01 10:00,2026-01-02)"]),
            ("tstzrange", &["[2026-01-01 10:00+00,)"]),
            ("user_role", &["admin", "guest"]),
        ];

        let decode_one = |row: &PgRow| {
            let type_name = row.columns()[0].type_info().name().to_string();
            decode_pg_value(row, 0, &type_name, DecodeMode::Display)
        };
        let lit = |v: &str, ty: &str| format!("'{}'::{ty}", v.replace('\'', "''"));

        let mut failures = Vec::new();
        for (ty, values) in samples {
            let mut expected = Vec::new();
            for v in *values {
                let row = sqlx::query(AssertSqlSafe(format!("SELECT {}", lit(v, ty))))
                    .fetch_one(&pool)
                    .await
                    .unwrap_or_else(|e| panic!("{ty} {v}: {e}"));
                expected.push(decode_one(&row));
            }
            expected.insert(1, Value::Null);

            let mut elements: Vec<String> = values.iter().map(|v| lit(v, ty)).collect();
            elements.insert(1, "NULL".to_string());
            let sql = format!("SELECT ARRAY[{}]::{ty}[]", elements.join(", "));
            let row = sqlx::query(AssertSqlSafe(sql.as_str()))
                .fetch_one(&pool)
                .await
                .unwrap_or_else(|e| panic!("{sql}: {e}"));
            let decoded = decode_one(&row);
            if decoded != Value::Array(expected.clone()) {
                failures.push(format!(
                    "{ty}: array {decoded}, scalars {}",
                    Value::Array(expected)
                ));
            }
        }
        assert!(failures.is_empty(), "{failures:#?}");

        for (sql, expected) in [
            ("SELECT '{}'::int4[]", json!([])),
            (
                "SELECT '{{1,2},{3,NULL}}'::int4[]",
                json!([[1, 2], [3, null]]),
            ),
            ("SELECT '{{{a}},{{b}}}'::text[]", json!([[["a"]], [["b"]]])),
            // Lower bounds don't survive; the elements do.
            ("SELECT '[0:1]={x,y}'::text[]", json!(["x", "y"])),
        ] {
            let row = sqlx::query(sql).fetch_one(&pool).await.expect(sql);
            assert_eq!(decode_one(&row), expected, "{sql}");
        }
    }

    /// A `bytea` past the display limit is abbreviated for the grid but must
    /// come out whole for an export — the abbreviated form carries a byte
    /// count that PostgreSQL won't accept back, so exporting it would quietly
    /// corrupt the column.
    #[tokio::test]
    async fn large_bytea_is_abbreviated_only_for_display() {
        let Some(pool) = dev_pool().await else { return };

        // 500 bytes of 0xAB — comfortably past DISPLAY_BYTEA_LIMIT.
        let row = sqlx::query("SELECT decode(repeat('ab', 500), 'hex') AS blob")
            .fetch_one(&pool)
            .await
            .expect("query bytea");

        let display = decode_pg_value(&row, 0, "BYTEA", DecodeMode::Display);
        let export = decode_pg_value(&row, 0, "BYTEA", DecodeMode::Export);

        let display = display.as_str().expect("display is a string");
        let export = export.as_str().expect("export is a string");

        assert!(
            display.ends_with("(500 bytes)"),
            "display should be abbreviated: {display}"
        );
        // 500 bytes as hex, plus the leading `\x`.
        assert_eq!(export.len(), 1002, "export should carry every byte");
        assert_eq!(export, format!("\\x{}", "ab".repeat(500)));
    }

    /// The regression this module's `try_decode` exists for: when the type we
    /// believe a column has disagrees with what the server actually sent, the
    /// decoder must degrade to a string instead of panicking and taking the
    /// whole process down. Each of these pairings used to be a `row.get()`
    /// unwind.
    #[tokio::test]
    async fn type_mismatch_degrades_instead_of_panicking() {
        let Some(pool) = dev_pool().await else { return };

        let row = sqlx::query(
            "SELECT col_text, col_integer, col_uuid, col_jsonb, col_timestamptz, \
             col_text_array, col_int_array, col_bytea \
             FROM type_showcase WHERE col_text IS NOT NULL LIMIT 1",
        )
        .fetch_one(&pool)
        .await
        .expect("query type_showcase");

        // Deliberately wrong type names, one per decode family.
        let mismatches = [
            (0, "INT4"),
            (0, "UUID"),
            (0, "TIMESTAMPTZ"),
            (0, "BOOL"),
            (0, "INT8[]"),
            (1, "TEXT[]"),
            (2, "INT2"),
            (3, "DATE"),
            (4, "BYTEA"),
            (5, "FLOAT8[]"),
            (6, "JSONB"),
            (7, "UUID[]"),
        ];

        for (ordinal, claimed_type) in mismatches {
            // Must return rather than unwind.
            let value = decode_pg_value(&row, ordinal, claimed_type, DecodeMode::Display);
            assert!(
                !value.is_null(),
                "ordinal {ordinal} as {claimed_type} decoded to null"
            );
        }
    }

    #[test]
    fn int8_past_js_safe_range_displays_as_string() {
        let max = JS_MAX_SAFE_INTEGER;
        for i in [0, 42, -42, max, -max] {
            assert_eq!(int8_to_json(i, DecodeMode::Display), json!(i), "{i}");
        }
        for i in [max + 1, -max - 1, i64::MAX, i64::MIN] {
            assert_eq!(
                int8_to_json(i, DecodeMode::Display),
                Value::String(i.to_string()),
                "{i}"
            );
            // Exports never cross into JS, so they keep the exact number.
            assert_eq!(int8_to_json(i, DecodeMode::Export), json!(i), "{i}");
        }
    }

    /// End to end through the real decoder: a scalar and an array `int8`
    /// holding 2^53 + 1, which `JSON.parse` would round to 2^53.
    #[tokio::test]
    async fn large_int8_survives_decoding() {
        let Some(pool) = dev_pool().await else { return };

        let row = sqlx::query(
            "SELECT 9007199254740993::int8 AS big, \
             ARRAY[1, 9007199254740993, -9223372036854775808]::int8[] AS bigs",
        )
        .fetch_one(&pool)
        .await
        .expect("query int8");

        assert_eq!(
            decode_pg_value(&row, 0, "INT8", DecodeMode::Display),
            json!("9007199254740993")
        );
        assert_eq!(
            decode_pg_value(&row, 1, "INT8[]", DecodeMode::Display),
            json!([1, "9007199254740993", "-9223372036854775808"])
        );
        assert_eq!(
            decode_pg_value(&row, 0, "INT8", DecodeMode::Export),
            json!(9007199254740993_i64)
        );
        assert_eq!(
            decode_pg_value(&row, 1, "INT8[]", DecodeMode::Export),
            json!([1_i64, 9007199254740993_i64, i64::MIN])
        );
    }
}
