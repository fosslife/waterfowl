//! Ad-hoc statement execution.
//!
//! Shared by both paths that run user-written SQL: one-off execution on a
//! pooled connection, and execution on a pinned editor session. Keeping it in
//! one place means the row cap and the affected-row accounting can't drift
//! apart between them.

use futures::TryStreamExt;
use sqlx::postgres::{PgConnection, PgRow};
use sqlx::{AssertSqlSafe, Either, Executor};

use super::decode;
use crate::types::QueryResult;

/// Hard ceiling on the number of rows an ad-hoc query may buffer.
///
/// Unlike the table browser, this path has no pagination — a bare
/// `SELECT * FROM huge_table` would otherwise pull the whole result set into
/// RAM and take the app down with it. Rows past the cap are never decoded and
/// the result is flagged `truncated`.
const MAX_QUERY_ROWS: usize = 10_000;

/// A statement's result, plus what it did to the connection it ran on.
pub(super) struct ExecOutcome {
    pub result: QueryResult,
    /// True when we stopped reading mid-result-set. The server is still
    /// streaming rows at this connection, so it can't serve another query until
    /// every one of them has been drained — the caller must discard it rather
    /// than pass it on to an unrelated query that would stall behind the drain.
    pub connection_spent: bool,
}

/// Run a single statement, buffering at most `MAX_QUERY_ROWS` rows.
pub(super) async fn run_statement(
    conn: &mut PgConnection,
    query: &str,
) -> Result<ExecOutcome, String> {
    let start_time = std::time::Instant::now();

    // `fetch_many` yields the server's command tag (`Either::Left`) as well as
    // the rows. Without the tag there is nothing to report for an
    // `UPDATE`/`DELETE`/`INSERT` that has no `RETURNING` clause — those come
    // back as an empty row set, so counting rows would claim "0 affected"
    // however many rows actually changed. Called through `Executor` because
    // `Query::fetch_many` is deprecated for its multi-statement semantics,
    // which we don't rely on: statements are split before they get here.
    // The SQL is whatever the user typed into the editor; running it as-is is
    // the point, so there is nothing to audit.
    let mut stream = conn.fetch_many(sqlx::query(AssertSqlSafe(query)));

    let mut rows: Vec<PgRow> = Vec::new();
    let mut rows_affected: u64 = 0;
    let mut truncated = false;

    while let Some(item) = stream.try_next().await.map_err(|e| e.to_string())? {
        match item {
            Either::Left(tag) => rows_affected += tag.rows_affected(),
            Either::Right(row) => {
                if rows.len() >= MAX_QUERY_ROWS {
                    truncated = true;
                    break;
                }
                rows.push(row);
            }
        }
    }
    drop(stream);

    if truncated {
        // Postgres reports `SELECT n` in the command tag too, but we stopped
        // reading before it arrived. Report what we actually returned.
        rows_affected = rows.len() as u64;
    }

    let execution_time_ms = start_time.elapsed().as_millis();
    let (results, columns_info) = decode::decode_rows(&rows, None);

    Ok(ExecOutcome {
        result: QueryResult {
            rows: results,
            columns: columns_info,
            rows_affected,
            truncated,
            // Only the session path can answer this; it overwrites the flag.
            session_reset: false,
            execution_time_ms,
        },
        connection_spent: truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    /// Matches the credentials in `dev/compose.yaml` and `dev/seed.ts`.
    const DEV_DATABASE_URL: &str = "postgresql://postgres:postgres@localhost:5432/waterfowl_test";

    async fn dev_connection() -> Option<PgConnection> {
        match PgConnection::connect(DEV_DATABASE_URL).await {
            Ok(conn) => Some(conn),
            Err(e) => {
                eprintln!("skipping: dev database unreachable ({e})");
                None
            }
        }
    }

    async fn run(conn: &mut PgConnection, sql: &str) -> ExecOutcome {
        run_statement(conn, sql).await.expect(sql)
    }

    /// Writes without `RETURNING` send back no rows, only a command tag; the
    /// count has to come from the tag.
    #[tokio::test]
    async fn writes_without_returning_report_the_command_tag_count() {
        let Some(mut conn) = dev_connection().await else {
            return;
        };

        run(&mut conn, "CREATE TEMP TABLE affected_probe (n int)").await;

        let insert = run(
            &mut conn,
            "INSERT INTO affected_probe SELECT generate_series(1, 25)",
        )
        .await;
        assert_eq!(insert.result.rows_affected, 25);
        assert!(insert.result.rows.is_empty());

        let update = run(
            &mut conn,
            "UPDATE affected_probe SET n = n + 1 WHERE n <= 10",
        )
        .await;
        assert_eq!(update.result.rows_affected, 10);
        assert!(update.result.rows.is_empty());

        let delete = run(&mut conn, "DELETE FROM affected_probe WHERE n > 20").await;
        assert_eq!(delete.result.rows_affected, 5);

        let none = run(&mut conn, "UPDATE affected_probe SET n = 0 WHERE false").await;
        assert_eq!(none.result.rows_affected, 0);

        let select = run(&mut conn, "SELECT * FROM affected_probe").await;
        assert_eq!(select.result.rows_affected, 20);
        assert_eq!(select.result.rows.len(), 20);
        for outcome in [&insert, &update, &delete, &none, &select] {
            assert!(!outcome.result.truncated);
            assert!(!outcome.connection_spent);
        }
    }

    #[tokio::test]
    async fn result_exactly_at_the_cap_is_not_truncated() {
        let Some(mut conn) = dev_connection().await else {
            return;
        };

        let outcome = run(
            &mut conn,
            &format!("SELECT generate_series(1, {MAX_QUERY_ROWS})"),
        )
        .await;
        assert_eq!(outcome.result.rows.len(), MAX_QUERY_ROWS);
        assert_eq!(outcome.result.rows_affected, MAX_QUERY_ROWS as u64);
        assert!(!outcome.result.truncated);
        assert!(!outcome.connection_spent);
    }

    #[tokio::test]
    async fn result_past_the_cap_is_truncated_and_spends_the_connection() {
        let Some(mut conn) = dev_connection().await else {
            return;
        };

        let outcome = run(
            &mut conn,
            &format!("SELECT generate_series(1, {})", MAX_QUERY_ROWS + 1),
        )
        .await;
        assert_eq!(outcome.result.rows.len(), MAX_QUERY_ROWS);
        // What was returned, not the server's `SELECT n` (never read).
        assert_eq!(outcome.result.rows_affected, MAX_QUERY_ROWS as u64);
        assert!(outcome.result.truncated);
        assert!(outcome.connection_spent);
    }
}
