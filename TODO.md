# TODO

Roughly in the order worth picking up.

1. **Global search (Ctrl+F) within results.** Frontend only, current page.

2. **13 types render as hex dumps instead of their value.** Each needs a real
   decoder in `src-tauri/src/drivers/postgres/decode.rs`. The list is pinned
   in `KNOWN_PLACEHOLDER_COLUMNS` (test `decodes_every_showcase_type`); remove
   entries as they land.
   - `numrange`, `tsrange`, `tstzrange` fail `PgRange` decoding, while
     `int4range`, `int8range`, `daterange` work.
   - `macaddr8` is 8 bytes; the `MacAddress` decoder wants 6.
   - `bit`, `varbit`: no decoder.
   - `line`, `lseg`, `path`, `polygon`, `circle`: no decoder.
   - `tsvector`, `tsquery`: no decoder.

   Once the list is empty, `streamed_sql_replays_into_postgres` can move to a
   richer table.

3. **Component tests.** Add `jsdom` + `@testing-library/react` to vitest, then:
   - `DataTable` renders a bounded number of rows for a large `data` prop, at
     every mount point (it rendered 10k `<tr>` when its parent wasn't a flex
     column).
   - The leave / delete / reconnect warnings (`WorkspaceLeaveContext`,
     `ConnectionActionsContext`, `ConnectionModal`).
   - SQL editor: cursor drives the active-statement highlight, selection
     overrides it, Execute and Ctrl+Enter pick the same statement.
   - Session lifecycle: switching tabs keeps a transaction, closing a tab or
     the connection closes its session.
   - Script runs: stop at the first error, stop when a statement resets the
     session, per-statement outcomes in the log.
   - Pure logic with no setup needed: `formatAsSqlLiteral` and `inferType` in
     `src/utils/sql.ts`, the CSV export writer.

4. **Nice to have:**
   - Footer aggregates (SUM/AVG/COUNT for numeric columns).
   - Locale-aware date formatting.
   - Marker for empty / whitespace-only strings (NULL already shows as "NULL").
   - Drag column headers to reorder (Move earlier/later in the column menu
     works today).
   - FK navigation for multi-column keys (single-column works).
   - `MONEY` goes through `f64` and loses cents past ~$90 trillion.
   - Four pre-existing clippy warnings.

5. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

6. **"Apply migration through rust"** — unclear what this means; ask before
   starting.
