# TODO

Roughly in the order worth picking up.

1. **Browser test for `DataTable`'s row bound.** Mount it with 10k rows at
   each mount point (`TablePanel`, `ViewPanel`, `SqlEditorTab`) and assert a
   bounded number of `<tr>`. Whether rows are bounded depends on CSS layout
   (the parent must be a flex column), which jsdom doesn't compute, so this
   needs Vitest browser mode (`@vitest/browser` + Playwright Chromium, also
   in CI).

2. **Nice to have:**
   - Footer aggregates (SUM/AVG/COUNT for numeric columns).
   - Locale-aware date formatting.
   - Marker for empty / whitespace-only strings (NULL already shows as "NULL").
   - Drag column headers to reorder (Move earlier/later in the column menu
     works today).
   - FK navigation for multi-column keys (single-column works).
   - Shortcut browser: one place listing the app's keyboard shortcuts (grid
     search, cell navigation and editing, SQL editor).

3. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

4. **"Apply migration through rust"** — unclear what this means; ask before
   starting.
