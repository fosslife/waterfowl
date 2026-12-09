## Start here

Open work, roughly in the order worth picking up. Everything struck through
further down is done; the notes there say where it lives.

1. **Global search (Ctrl+F) within results** — frontend only, current page.
2. **13 types render as hex dumps** — one decoder per type, driven by the
   pinned list in `decodes_every_showcase_type` (details under section 2).
3. **Component test setup** (jsdom + Testing Library) — see Testing below.
4. **Footer aggregates, date formatting, empty-string marker, dragging column
   headers, multi-column FK navigation** — nice to have.
5. **Paging SQL editor results past the row cap** — large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.
6. **"Apply migration through rust"** — unclear what this means; ask before
   starting.

### Dev environment

- Dev database: `docker compose -f dev/compose.yaml up -d && pnpm seed`. This
  machine runs OrbStack (docker), not podman as `dev/compose.yaml`'s comments
  say; OrbStack has to be running first.
- Rust tests that need the database **pass silently when it's down** — they
  print `skipping: dev database unreachable` and return, and cargo captures
  that output. Run `cargo test -- --nocapture | grep skipping` to be sure
  they actually ran.
- Seeded tables with foreign keys (`user_id → users`, `category_id →
  categories`, …) are handy for trying FK navigation.

---

~~Cell selection & copy — Click a cell to select, Ctrl+C to copy value~~
~~Row selection — bulk export~~ (export dialog has a selection scope)
~~Context menu — Right-click for Copy, Copy Row, Copy as INSERT, etc.~~
~~Column resizing — Drag column borders to resize~~
~~Cell expansion — Click/hover to see full content for truncated text/JSON~~
~~Keyboard navigation — Arrow keys to move between cells~~
Medium Priority:
~~Filtering — Per-column filters (especially useful for VARCHAR/text)~~
Global search — Ctrl+F style find within results
~~Column visibility toggle — Hide columns you don't need~~
~~Inline editing — Double-click to edit cell values~~
~~Export options — CSV, JSON, SQL INSERT statements~~
Server-side pagination — For queries returning 100k+ rows (SQL editor results; table/view grids already page on the server)
Nice to Have:
~~Column pinning — Freeze ID/key columns on the left~~
~~Column reordering~~ — via Move earlier/later in the column menu; dragging headers not done
~~Foreign key navigation — Click FK values to jump to related table~~
Done for single-column keys: the arrow on a FK cell (or right-click → Open
<table>) opens the referenced table in a new tab filtered to `col = value`.
Multi-column keys are not navigable yet. Table tabs are now keyed per tab, so
two tabs on one table keep separate filters.
- ~~**`int8` values above 2^53 lose precision.**~~ Fixed: `int8_to_json` in
  `decode.rs` emits `int8` and `int8[]` values past `Number.MAX_SAFE_INTEGER`
  as strings in `Display` mode; exports stay numbers since they never reach
  JS. Edit WHERE clauses and FK filters already took strings. `TableRow`
  styles string cells in numeric columns as numbers, so `numeric` columns
  now right-align too. Covered by `int8_past_js_safe_range_displays_as_string`
  and `large_int8_survives_decoding`. `MONEY` still goes through `f64` and
  loses cents past ~$90 trillion — not worth fixing unless someone asks.
- **The structure view's FK column uses `information_schema`**
  (`get_table_structure`), which joins constraints by name only and multiplies
  out multi-column keys. `relation::column_references` shows the `pg_catalog`
  query to switch to.
Aggregations in footer — SUM/AVG/COUNT for numeric columns
Date formatting options — Locale-aware display
NULL vs empty string — mostly there: NULL is an italic faded "NULL", empty is a blank cell. Could add a marker for empty/whitespace-only strings.

Apply migration through rust

~~Connection management — edit, duplicate and delete a saved connection without opening it~~
Done: right-click or the "…" button on a connection in the sidebar or on the
Welcome page. New, edit and duplicate share `ConnectionModal`; the old
`/connection/edit/:id` page is gone. Saving new host/port/database/credentials
for the open connection reconnects it. Connecting probes once with a 10s
timeout instead of letting the pool retry for 30s and report `PoolTimedOut`.

- ~~**Passwords with `/`, `#`, `?` or `@` can't connect.**~~ Fixed:
  `to_connection_url` percent-encodes user, password and database, brackets
  IPv6 hosts and encodes socket paths. It stays a URL rather than
  `PgConnectOptions` built field by field because sqlx only applies `.pgpass`
  while parsing a URL. Covered by `types::tests` and
  `password_with_url_special_characters_connects` (needs the dev database).
- ~~**Switching connections leaves the previous pool open.**~~ Fixed: the
  workspace owns its connection — `ConnectionDetails` connects on mount and
  closes on unmount, so switching, going home and Close all close it.
  `services/liveConnection.ts` queues opens and closes per connection id,
  because StrictMode and reconnect-after-edit overlap an unmount's close with
  the next mount's open. `establish_connection` closes any pool it replaces.
- **Leaving warns before rolling back.** Switching already closed the SQL
  tabs' sessions (`TabProvider`'s unmount), silently rolling back open
  transactions. Now the sidebar links, the logo and Close go through
  `WorkspaceLeaveContext.leaveTo`, which asks `sessions_with_open_work` and
  confirms if a tab has an open or failed transaction or a running statement.
  The probe is `transaction_timestamp() <> statement_timestamp()` over the
  simple query protocol (`PgSession::activity`): sqlx keeps the server's
  transaction status private, and the extended protocol gives false
  positives — tested. Covered by `activity_tracks_typed_transactions` and
  `running_statement_reports_running`. Deleting the open connection and
  saving new settings for it run the same check through
  `WorkspaceLeaveContext.findOpenWork`: delete lists the open work in its own
  confirmation ("Delete and roll back"), and the edit modal checks before
  saving, shows the work inline and turns Save into "Save and reconnect";
  editing the form again re-checks.
- **Not tested by hand yet** (computer use couldn't get screen permissions):
  the leave dialog end to end — `BEGIN` in a SQL tab, switch, Stay keeps the
  transaction, Leave rolls it back; a running `pg_sleep` showing "still
  running"; Close and the logo going through the same check; deleting the
  open connection and saving new host/credentials for it with a `BEGIN`
  open; the old pool
  disappearing from `pg_stat_activity` after a switch; and big `int8` ids
  displaying exactly and editing the right row. The queue ordering is covered
  by `src/services/liveConnection.test.ts` (fails with the queue removed);
  the dialog itself needs the component test setup. The sidebar
  collapse/expand on failure was checked by hand.

---

## Testing

Vitest is set up (`pnpm test`, `pnpm test:watch`): 60 cases in four files —
`src/utils/sqlStatements.test.ts` (statement splitting, cursor-to-statement
resolution), the JSON and SQL exporters under `src/services/exporters/`, and
`src/services/liveConnection.test.ts` (open/close ordering per connection,
with `invoke` mocked).
Rust: 68 tests (`cargo test` in `src-tauri`), several against the dev database.

**A dedicated session should build this out.** What's missing, roughly in the
order it has already cost us:

- **Component tests — nothing exists, and no runner for them.** Needs `jsdom` +
  `@testing-library/react` on top of vitest. The bug that motivated this note:
  `DataTable` renders 10k `<tr>` when its parent is a block instead of a flex
  column, because the virtualizer measures a viewport as tall as the whole
  result set. A test asserting the rendered row count stays bounded for a large
  `data` prop would have caught it, and would catch the next parent that gets
  the layout wrong. Every `DataTable` mount point deserves one.
- **SQL editor behaviour.** Cursor movement drives the active-statement
  highlight, selection overrides it, Execute and Ctrl+Enter resolve to the same
  statement. These are the parts a user notices immediately when wrong.
- **Session lifecycle.** Reattaching on remount (switching tabs must not drop a
  transaction), closing on tab close, closing when the connection closes.
- **Script runs.** Stop at the first error; stop when a statement resets the
  session; the log's per-statement outcomes.
- **Rust side is partly covered.** Unit tests cover the exporters, SQL
  quoting, connection URLs and the filter WHERE builder
  (`drivers/postgres/relation.rs`). Tests against the seeded dev database
  cover decoding, export, reading/filtering/counting tables and views with
  awkward names, foreign-key lookup, and special-character passwords; they
  skip themselves when it isn't up — the pattern to copy. Still uncovered:
  `rows_affected` from the command tag for writes without `RETURNING`, the row
  cap and its `truncated` flag (`exec.rs`), and that a truncated query doesn't
  stall the next one.
- `cargo clippy --all-targets` is clean of errors. Four warnings remain, all
  pre-existing: two `too_many_arguments` in the driver, one
  `manual implementation of .is_multiple_of()`, and a collapsible `if` in
  `decode.rs` test code.
- Pure logic that is testable today with no infrastructure: `formatAsSqlLiteral`
  and `inferType` in `src/utils/sql.ts`, and the export CSV writer.

---

### 1. 🚨 Critical Performance Issues

- ~~**Index Bypass via Text Casting (CRITICAL):**~~ Fixed: comparison filters now cast the parameter (`col = $1::type`, see `pg_cast_type`); only the ILIKE operators still cast the column, which can't use a B-tree index anyway. Original note: In `drivers/postgres/mod.rs` (`get_filtered_table_data`), when translating frontend filters, the code does:
  `where_clauses.push(format!("{}::text = ${}", col_quoted, param_index));`
  By explicitly casting a Postgres column to text before the comparison, **you disable all B-tree indexes** on that column (like INT, UUID, Dates). Filtering an ID or date will force a slow full sequential scan of the entire table. _Fix: Instead of casting the column (`col::text = '1'`), you should cast the parameter to the column's type or let Postgres infer it._
- ~~**Slow `COUNT(*)` Pagination:**~~ Fixed: `relation::count_rows` uses `pg_class.reltuples` for unfiltered tables estimated at 100k rows or more and counts exactly below that, so never-analyzed tables (`reltuples = -1`) no longer show "0 rows". Filtered reads and views always count. Original note: In `get_table_data` and `get_filtered_table_data`, you use `SELECT COUNT(*) FROM "schema"."table"` to get pagination totals. Because of PostgreSQL's MVCC, `COUNT(*)` requires a complete table scan and is notoriously sluggish on multi-million-row tables. _Fix: You should use `pg_class.reltuples` for estimating the count limits (which the AI brilliantly already did in `get_schema_objects`!), and only run `COUNT(_)` when specific filters are applied.\*

### 2. 🛡️ Security & Robustness Issues

- ~~**Binary values leaking into text as control characters.**~~ Fixed:
  `decode_pg_raw_text` accepted any binary payload that happened to be valid
  UTF-8 as text, so `bit`, `varbit` and `tsvector` decoded to their packed
  wire format — a 100-row export of `type_showcase` carried 3039 control
  characters, and the NULs among them made PostgreSQL reject the SQL export
  outright (`08P01 invalid message format`). Binary payloads containing C0
  control characters now render as hex like any other undecodable value.
- ~~**Crashing on Decoding Panics:** In `decode.rs`, the code uses `row.get(ordinal)` for extracting primitive arrays and number types (e.g., `let arr: Vec<uuid::Uuid> = row.get(ordinal);`). If there is a schema mismatch or malformed database data, `row.get()` will literally **panic and crash** the Tauri rust process.~~ Fixed: every arm goes through a `try_decode` helper that falls back to `decode_pg_raw_text`, and `decode_rows` no longer unwraps its raw read. Covered by `type_mismatch_degrades_instead_of_panicking`.
- ~~**Incorrect `rows_affected` Metric:** In `execute_query`: `let rows_affected = rows.len() as u64;`. If the user runs `UPDATE`, `DELETE`, or `INSERT` without a `RETURNING` clause, `fetch_all` simply returns an empty array. This means `rows_affected` will report `0` back to the frontend even if thousands of rows were changed.~~ Fixed: `execute_query` reads the command tag via `fetch_many`.
- ~~**Overly Restrictive Sanitization:**~~ Fixed: the character check is gone from the grid and export paths; names go through `crate::sql` quoting only. Covered by `awkward_names_read_filter_count_and_export` (needs the dev database). Original note: In `get_table_data`, you validate identifiers via `!table.chars().all(|c| c.is_alphanumeric() || c == '_')`. This completely breaks functionality if a developer tries to inspect a perfectly valid Postgres table that has spaces or dashes in its name. Since the code already safely wraps SQL identifiers in double quotes (`format!("\"{}\".\"{}\"")`), this check is unnecessarily strict.
- ~~**OOM Risk on Arbitrary Queries:** `execute_query` fetches absolutely everything from the database into RAM (`fetch_all`). If the user types `SELECT * FROM massive_log_table`, the Rust backend will buffer millions of rows, likely resulting in an Out of Memory application crash. _Fix: Clamp this with a hard-coded maximum limit when inspecting, or handle it with an async stream._~~ Fixed: rows stream through a `MAX_QUERY_ROWS` cap and the result carries a `truncated` flag.

- **13 types render as junk instead of their value.** Found by
  `decodes_every_showcase_type`, which pins the current list. The geometric
  (`line`, `lseg`, `path`, `polygon`, `circle`), bit-string (`bit`, `varbit`)
  and text-search (`tsvector`, `tsquery`) types have no sqlx decoder in
  `decode.rs` and fall through to `decode_pg_raw_text`, which can only emit a
  hex dump for a binary-format value — a user sees `[CIRCLE: \x40575ccc...]`
  in the cell. `macaddr8` is 8 bytes and the `MacAddress` decoder wants 6.
  `numrange`, `tsrange` and `tstzrange` fail `PgRange` decoding even though
  `int4range`, `int8range` and `daterange` succeed. Each needs a real decoder;
  the pinned list in the test shrinks as they land, and
  `streamed_sql_replays_into_postgres` can move to a richer table once it's
  empty.
- ~~**Large `bytea` values are truncated by the decoder, and exports inherit
  it.**~~ Fixed: `decode_pg_value` takes a `DecodeMode`. The grid still
  abbreviates anything over 100 bytes to `\x<first 50>... (N bytes)`, but the
  streaming export path decodes in `Export` mode and writes every byte.
  Covered by `large_bytea_is_abbreviated_only_for_display` and
  `streamed_export_carries_full_bytea`.

### 3. 🧹 "Vibe Coded" Junk & Code Smells (Duplicate Logic)

- ~~**Useless Fallback Match:**~~ Gone with the URL encoding rewrite. Original note: In `types.rs`, `ConnectionConfig::to_connection_url()` checks for `"postgres"` and returns a formatted URL, and then the default catch-all `_` arm falls back and literally returns the identical `"postgres"` formatted string anyway. This is definitively "AI filler space."
- ~~**Redundant Table Querying:**~~ Fixed: table, filtered-table and view reads are one-line calls to `relation::read_page`, and export shares its column metadata, WHERE builder and count. Original note: `get_table_data` and `get_filtered_table_data` are ~95% identical block-for-block (around 100 lines duplicated). `get_table_data` shouldn't even exist as a separate implementation; it should either just call `get_filtered_table_data` passing an empty `[]` filter array, or both should share a common helper.
- ~~**Duplicate Column Extraction SQL:**~~ Fixed: `relation_columns` is the only copy. Original note: The exact same large 15-line SQL query asking `information_schema.columns` for `udt_name` and `ordinal_position` is copied verbatim three times across `get_table_data`, `get_filtered_table_data`, and `get_view_data`. This should absolutely be abstracted into a private `get_column_metadata` method.
- ~~**Repeated Default Unwraps:**~~ Fixed: `schema_or_default`. Original note: In `commands/queries.rs`, the line `let schema_name = schema.unwrap_or_else(|| "public".to_string());` is copy-pasted identically 10 times across 10 commands.
- ~~**Leaky Trait Implementations:**~~ Fixed: `test_connection` is an associated function on `PostgresDriver`, no longer on `DatabaseDriver`. Original note: In `drivers/mod.rs`, `DriverConnection` implements `DatabaseDriver`. However, for `test_connection()`, it explicitly defines an `Err` implementation telling the developer: _"Use DriverConnection::test() instead"_. If a trait configuration doesn't logically apply to the wrapper enum, the abstraction footprint should be updated rather than purposefully building dead ends.
