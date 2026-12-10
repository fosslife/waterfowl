# TODO

Roughly in the order worth picking up.

1. **Test keychain passwords on Linux and Windows.** Only macOS has been
   tried. `secrets.rs` uses the Secret Service on Linux and Credential Manager
   on Windows; neither has been run, and Windows isn't even compiled until
   the release workflow builds it. On each, check:
   - An existing connection's plain-text password moves to the keychain at
     startup, and the `password` column in `waterfowl.db` ends up `NULL`.
   - Saving, editing (the form shows the saved password), connecting and
     deleting a connection.
   - Linux without a Secret Service (no GNOME Keyring / KWallet): the app
     opens, saving with a password shows a clear error, an unmoved password
     still connects, and deleting a connection works.

2. **Browser test for `DataTable`'s row bound.** Mount it with 10k rows at
   each mount point (`TablePanel`, `ViewPanel`, `SqlEditorTab`) and assert a
   bounded number of `<tr>`. Whether rows are bounded depends on CSS layout
   (the parent must be a flex column), which jsdom doesn't compute, so this
   needs Vitest browser mode (`@vitest/browser` + Playwright Chromium, also
   in CI).

3. **Nice to have:**
   - Footer aggregates (SUM/AVG/COUNT for numeric columns).
   - Locale-aware date formatting.
   - Marker for empty / whitespace-only strings (NULL already shows as "NULL").
   - Drag column headers to reorder (Move earlier/later in the column menu
     works today).
   - FK navigation for multi-column keys (single-column works).
   - Shortcut browser: one place listing the app's keyboard shortcuts (grid
     search, cell navigation and editing, SQL editor).

4. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

5. **"Apply migration through rust"** — unclear what this means; ask before
   starting.
