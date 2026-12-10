//! Row-streaming utilities for the PostgreSQL driver.
//!
//! Used by the export pipeline to walk a (possibly very large) result set
//! row-by-row without loading it all into memory. The single sqlx
//! `.fetch()` cursor avoids the `OFFSET N` quadratic blowup of repeated
//! `LIMIT/OFFSET` paging.

use futures::TryStreamExt;
use serde_json::Value;
use sqlx::AssertSqlSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::PostgresDriver;
use super::relation::{RelationKind, build_filter};
use crate::drivers::postgres::decode::decode_pg_row_values;
use crate::sql::qualified;
use crate::types::{ColumnFilter, ColumnInfo};

/// Progress snapshot emitted to subscribers while a stream is in flight.
#[derive(Debug, Clone)]
pub struct StreamProgress {
    pub rows_written: u64,
    /// May be `None` when the streaming source is a view with no cheap count.
    pub total_estimate: Option<i64>,
}

impl PostgresDriver {
    /// Stream every row of a table or view, decoding each into JSON values
    /// and invoking `on_row` per row. `on_row(&values, &columns)` returns
    /// `Err(_)` to abort the stream (the error is propagated).
    ///
    /// `cancel`, when set true by another task, aborts after the current row.
    ///
    /// Returns the number of rows actually written.
    // The table, its filters, cancellation and two callbacks are all
    // independent inputs; a struct to carry them would only rename them.
    #[allow(clippy::too_many_arguments)]
    pub async fn stream_table_data<F>(
        &self,
        table: &str,
        schema: &str,
        is_table: bool,
        filters: &[ColumnFilter],
        cancel: Arc<AtomicBool>,
        mut on_progress: impl FnMut(StreamProgress) + Send,
        mut on_row: F,
    ) -> Result<u64, String>
    where
        F: FnMut(&[Value], &[ColumnInfo]) -> Result<(), String> + Send,
    {
        let relation = self.relation_columns(schema, table).await?;
        let filter = build_filter(filters, &relation);
        let kind = if is_table {
            RelationKind::Table
        } else {
            RelationKind::View
        };

        // Best-effort total for the progress UI. `None` just means the UI
        // shows indeterminate progress.
        let total_estimate = self.count_rows(schema, table, kind, &filter).await;

        // Identifiers quoted, filter values bound — see `relation::build_filter`.
        let sql = format!(
            "SELECT * FROM {}{}",
            qualified(schema, table),
            filter.where_sql
        );
        let mut query = sqlx::query(AssertSqlSafe(sql));
        for v in &filter.binds {
            query = query.bind(v);
        }

        // Decode + dispatch each row. Reuse a single Vec<Value> buffer so
        // we don't churn the allocator on large exports.
        let mut buf: Vec<Value> = Vec::with_capacity(relation.columns.len());
        let mut rows_written: u64 = 0;
        // Emit a progress event at most every PROGRESS_EVERY rows. Tauri IPC
        // has non-trivial per-event overhead, so per-row events would dominate
        // CPU on fast exports.
        const PROGRESS_EVERY: u64 = 1000;

        let mut stream = query.fetch(&self.pool);
        while let Some(row) = stream
            .try_next()
            .await
            .map_err(|e| format!("query stream error: {}", e))?
        {
            if cancel.load(Ordering::Relaxed) {
                return Err("cancelled".to_string());
            }

            decode_pg_row_values(&row, &relation.columns, &mut buf);
            on_row(&buf, &relation.columns)?;
            rows_written += 1;

            if rows_written.is_multiple_of(PROGRESS_EVERY) {
                on_progress(StreamProgress {
                    rows_written,
                    total_estimate,
                });
            }
        }

        // Final progress tick so the UI always sees the actual end value
        // (rather than the last multiple of PROGRESS_EVERY).
        on_progress(StreamProgress {
            rows_written,
            total_estimate,
        });

        Ok(rows_written)
    }
}
