//! Pinned editor sessions.
//!
//! Every SQL editor tab owns one of these. Statements from a tab always run on
//! the same backend session, which is what makes `BEGIN`/`COMMIT`, `SET`,
//! `SET ROLE` and temp tables behave the way anyone typing them expects.
//!
//! Running them on the shared pool instead would scatter consecutive statements
//! across different connections: a `BEGIN` would open a transaction on one, the
//! `UPDATE` after it would autocommit on another, and the `COMMIT` would fail on
//! a third — with the user believing the whole time that they had a safety net.
//!
//! Sessions connect on their own rather than borrowing from the pool, so a tab
//! sitting idle in a transaction can never starve schema browsing of
//! connections.

use futures::lock::Mutex;
use sqlx::postgres::PgConnection;
use sqlx::{ConnectOptions, Connection};
use std::sync::Arc;

use super::exec;
use crate::types::{QueryResult, ScriptResult, ScriptStatementResult, SessionActivity};

/// A database session bound to one editor tab. Cheap to clone — clones share
/// the same underlying connection.
#[derive(Clone)]
pub struct PgSession {
    url: String,
    /// `None` before the first statement, and again after anything that leaves
    /// the connection unusable. The next statement reconnects.
    conn: Arc<Mutex<Option<PgConnection>>>,
}

impl PgSession {
    /// Create a session. Connecting is deferred to the first statement so that
    /// opening an editor tab can't fail or block on the network.
    pub fn new(url: String) -> Self {
        Self {
            url,
            conn: Arc::new(Mutex::new(None)),
        }
    }

    /// Run one statement on this session.
    ///
    /// Returns `(result, session_reset)`. `session_reset` is true when the
    /// connection had to be thrown away — see the truncation note below — which
    /// means any session state the user had built up is gone.
    pub async fn execute_query(&self, query: &str) -> Result<(QueryResult, bool), String> {
        let mut guard = self.conn.lock().await;

        if guard.is_none() {
            let conn = self
                .url
                .parse::<sqlx::postgres::PgConnectOptions>()
                .map_err(|e| e.to_string())?
                .connect()
                .await
                .map_err(|e| e.to_string())?;
            *guard = Some(conn);
        }

        let conn = guard.as_mut().expect("connection was just established");
        let outcome = match exec::run_statement(conn, query).await {
            Ok(outcome) => outcome,
            Err(err) => {
                // A statement erroring is ordinary — Postgres keeps the session
                // alive (in a failed transaction, if one was open) and the user
                // is expected to fix their SQL and retry. Keep the connection.
                return Err(err);
            }
        };

        if outcome.connection_spent {
            // The result set was truncated, so the server is still streaming
            // rows down this connection. Draining them could take minutes on a
            // large table, so close it and let the next statement reconnect.
            // The cost is any open transaction rolling back, which is the safe
            // direction to fail: nothing gets committed that the user didn't
            // ask for.
            if let Some(conn) = guard.take() {
                let _ = conn.close().await;
            }
            return Ok((outcome.result, true));
        }

        Ok((outcome.result, false))
    }

    /// Run `statements` in order on this session, stopping at the first error
    /// or at the first statement that cost the session (see `execute_query`):
    /// everything after it would run on a fresh connection, outside any
    /// transaction the script had opened.
    pub async fn run_script(&self, statements: Vec<String>) -> ScriptResult {
        let start_time = std::time::Instant::now();
        let total = statements.len();
        let mut results: Vec<ScriptStatementResult> = Vec::with_capacity(total);

        for (index, statement) in statements.into_iter().enumerate() {
            match self.execute_query(&statement).await {
                Ok((mut result, session_reset)) => {
                    result.session_reset = session_reset;
                    results.push(ScriptStatementResult {
                        index,
                        statement,
                        result: Some(result),
                        error: None,
                    });
                    if session_reset {
                        break;
                    }
                }
                Err(error) => {
                    results.push(ScriptStatementResult {
                        index,
                        statement,
                        result: None,
                        error: Some(error),
                    });
                    break;
                }
            }
        }

        ScriptResult {
            stopped_early: results.len() < total,
            statements: results,
            execution_time_ms: start_time.elapsed().as_millis(),
        }
    }

    /// Whether closing this session now would lose anything. Never connects:
    /// a session that hasn't run a statement yet has nothing to lose.
    ///
    /// sqlx tracks the server's transaction status but keeps it private, and
    /// its public `is_in_transaction` only counts transactions sqlx began
    /// itself, never a `BEGIN` typed into the editor. So ask the server.
    /// `transaction_timestamp()` is when the current transaction started and
    /// `statement_timestamp()` when the current statement arrived; they are
    /// equal only on a transaction's first statement, which is what the probe
    /// is when no transaction is open. It goes over the simple query protocol
    /// because the extended one restamps the statement on each of its
    /// messages, which would make even an implicit transaction look old.
    pub async fn activity(&self) -> SessionActivity {
        let Some(mut guard) = self.conn.try_lock() else {
            return SessionActivity::Running;
        };
        let Some(conn) = guard.as_mut() else {
            return SessionActivity::Idle;
        };
        let probe =
            sqlx::raw_sql("SELECT 1 WHERE transaction_timestamp() <> statement_timestamp()")
                .fetch_optional(&mut *conn)
                .await;
        match probe {
            Ok(Some(_)) => SessionActivity::InTransaction,
            Ok(None) => SessionActivity::Idle,
            // in_failed_sql_transaction: the probe can't run inside an aborted
            // transaction, which is itself the answer.
            Err(sqlx::Error::Database(e)) if e.code().as_deref() == Some("25P02") => {
                SessionActivity::InTransaction
            }
            // A dead connection has already lost whatever it held.
            Err(_) => SessionActivity::Idle,
        }
    }

    /// Close the session's connection. Rolls back any open transaction.
    pub async fn close(&self) {
        if let Some(conn) = self.conn.lock().await.take() {
            let _ = conn.close().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Matches the credentials in `dev/compose.yaml` and `dev/seed.ts`.
    const DEV_DATABASE_URL: &str = "postgresql://postgres:postgres@localhost:5432/waterfowl_test";

    /// A session on the seeded dev database, or `None` (and the test passes)
    /// when it isn't up.
    async fn dev_session() -> Option<PgSession> {
        let session = PgSession::new(DEV_DATABASE_URL.to_string());
        match session.execute_query("SELECT 1").await {
            Ok(_) => Some(session),
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                None
            }
        }
    }

    async fn run(session: &PgSession, sql: &str) {
        session.execute_query(sql).await.expect(sql);
    }

    #[tokio::test]
    async fn unused_session_is_idle_without_connecting() {
        // Unroutable: if `activity` tried to connect, this would hang or fail.
        let session = PgSession::new("postgresql://nobody@192.0.2.1:5432/none".to_string());
        assert_eq!(session.activity().await, SessionActivity::Idle);
    }

    /// The probe compares two timestamps, so a false positive would be a
    /// timing accident: run it enough times outside a transaction to catch one.
    #[tokio::test]
    async fn activity_tracks_typed_transactions() {
        let Some(session) = dev_session().await else {
            return;
        };

        for _ in 0..200 {
            assert_eq!(session.activity().await, SessionActivity::Idle);
        }

        run(&session, "BEGIN").await;
        assert_eq!(session.activity().await, SessionActivity::InTransaction);
        run(&session, "SELECT 1").await;
        assert_eq!(session.activity().await, SessionActivity::InTransaction);
        run(&session, "COMMIT").await;
        assert_eq!(session.activity().await, SessionActivity::Idle);

        // A failed transaction still needs a ROLLBACK, and closing is that.
        run(&session, "BEGIN").await;
        assert!(session.execute_query("SELECT 1/0").await.is_err());
        assert_eq!(session.activity().await, SessionActivity::InTransaction);
        run(&session, "ROLLBACK").await;
        assert_eq!(session.activity().await, SessionActivity::Idle);

        // Probing must not have disturbed the session for the next statement.
        run(&session, "SELECT 1").await;
    }

    #[tokio::test]
    async fn running_statement_reports_running() {
        let Some(session) = dev_session().await else {
            return;
        };

        let busy = session.clone();
        let sleeper = tokio::spawn(async move { busy.execute_query("SELECT pg_sleep(1)").await });
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        assert_eq!(session.activity().await, SessionActivity::Running);
        sleeper.await.unwrap().expect("pg_sleep");
        assert_eq!(session.activity().await, SessionActivity::Idle);
    }

    /// A truncated result leaves the server streaming the rest down the
    /// connection. The next statement must not queue behind that drain.
    #[tokio::test]
    async fn truncated_result_does_not_stall_the_next_statement() {
        let Some(session) = dev_session().await else {
            return;
        };

        // Far more than the cap, and slow to drain over one connection.
        let (result, reset) = session
            .execute_query("SELECT generate_series(1, 200000000)")
            .await
            .expect("huge select");
        assert!(result.truncated);
        assert!(reset, "a truncated result must report the session reset");

        let next = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            session.execute_query("SELECT 1"),
        )
        .await
        .expect("next statement stalled behind the truncated result");
        assert!(!next.expect("SELECT 1").1);
    }

    fn script(statements: &[&str]) -> Vec<String> {
        statements.iter().map(|s| s.to_string()).collect()
    }

    /// Statements share the session, so a temp table and a transaction
    /// opened early in the script are there for the statements after.
    #[tokio::test]
    async fn script_runs_every_statement_on_one_session() {
        let Some(session) = dev_session().await else {
            return;
        };

        let run = session
            .run_script(script(&[
                "BEGIN",
                "CREATE TEMP TABLE script_probe (n int)",
                "INSERT INTO script_probe VALUES (1), (2)",
                "SELECT count(*) AS n FROM script_probe",
                "ROLLBACK",
            ]))
            .await;

        assert!(!run.stopped_early);
        assert_eq!(run.statements.len(), 5);
        for (i, entry) in run.statements.iter().enumerate() {
            assert_eq!(entry.index, i);
            assert!(
                entry.error.is_none(),
                "{}: {:?}",
                entry.statement,
                entry.error
            );
        }
        let insert = run.statements[2].result.as_ref().unwrap();
        assert_eq!(insert.rows_affected, 2);
        let count = run.statements[3].result.as_ref().unwrap();
        assert_eq!(count.rows[0]["n"], 2);
        assert_eq!(session.activity().await, SessionActivity::Idle);
    }

    #[tokio::test]
    async fn script_stops_at_the_first_error() {
        let Some(session) = dev_session().await else {
            return;
        };

        let run = session
            .run_script(script(&["SELECT 1", "SELECT 1/0", "SELECT 3"]))
            .await;

        assert!(run.stopped_early);
        assert_eq!(run.statements.len(), 2, "nothing after the failure runs");
        assert!(run.statements[0].result.is_some());
        let failed = &run.statements[1];
        assert!(failed.result.is_none());
        assert!(
            failed
                .error
                .as_deref()
                .unwrap_or("")
                .contains("division by zero"),
            "{:?}",
            failed.error
        );
    }

    /// A truncated result costs the session; whatever follows would run on
    /// a fresh connection, outside the script's transaction.
    #[tokio::test]
    async fn script_stops_when_a_statement_resets_the_session() {
        let Some(session) = dev_session().await else {
            return;
        };

        let run = session
            .run_script(script(&[
                "BEGIN",
                "SELECT generate_series(1, 200000000)",
                "COMMIT",
            ]))
            .await;

        assert!(run.stopped_early);
        assert_eq!(run.statements.len(), 2);
        let huge = run.statements[1].result.as_ref().unwrap();
        assert!(huge.truncated);
        assert!(huge.session_reset);
        assert_eq!(session.activity().await, SessionActivity::Idle);
    }

    #[tokio::test]
    async fn empty_script_runs_nothing() {
        let session = PgSession::new("postgresql://nobody@192.0.2.1:5432/none".to_string());
        let run = session.run_script(Vec::new()).await;
        assert!(run.statements.is_empty());
        assert!(!run.stopped_early);
    }
}
