# TODO

Roughly in the order worth picking up.

1. **Global search (Ctrl+F) within results.** Frontend only, current page.

2. **Editing an array cell can't work.** `startEditing` in `DataTable.tsx`
   seeds the editor with `String(value)` (`1,2`), the unchanged-check compares
   against `formatValue` (`1, 2`), and neither is PostgreSQL array input
   (`{1,2}`), so saving sends a value the server rejects. Edit arrays as an
   array literal, or make array cells read-only.

3. **`DataTable` row bound needs a real browser.** It rendered 10k `<tr>`
   when its parent wasn't a flex column: a CSS layout bug, which jsdom (no
   layout) can't reproduce, so a jsdom test would pass either way. Needs
   Vitest browser mode (`@vitest/browser` + Playwright Chromium, also in CI),
   then: mount `DataTable` with 10k rows at each mount point (`TablePanel`,
   `ViewPanel`, `SqlEditorTab`) and assert a bounded number of `<tr>`.

4. **Turn on format checks in CI.** Neither formatter is clean today
   (prettier: 9 files, rustfmt: ~21 diffs). One formatting-only commit, then
   add `prettier --check .` and `cargo fmt --check` to `ci.yml`.

5. **Nice to have:**
   - Footer aggregates (SUM/AVG/COUNT for numeric columns).
   - Locale-aware date formatting.
   - Marker for empty / whitespace-only strings (NULL already shows as "NULL").
   - Drag column headers to reorder (Move earlier/later in the column menu
     works today).
   - FK navigation for multi-column keys (single-column works).

6. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

7. **"Apply migration through rust"** — unclear what this means; ask before
   starting.
