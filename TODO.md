# TODO

Roughly in the order worth picking up.

1. **Test saved passwords on Linux and Windows.** Only macOS has been tried
   in the app. `secrets.rs` uses the Secret Service on Linux (falling back to
   `passwords.json`, mode `0600`, beside `waterfowl.db`, when there is none)
   and Credential Manager on Windows, which isn't even compiled until a
   release builds it. Easiest on the builds of a draft release (see README,
   "Releasing"). On each, check:
   - An existing connection's plain-text password moves out of
     `waterfowl.db` at startup (its `password` column ends up `NULL`).
   - Saving, editing (the form shows the saved password), connecting and
     deleting a connection.
   - Linux with no Secret Service (e.g. niri with no keyring): passwords land
     in `passwords.json`, readable only by the user; the connection form says
     so; the file goes away when its last password is deleted.
   - Then start a Secret Service (KeePassXC, GNOME Keyring, oo7) and restart:
     the file's passwords move into it and the file goes away.
   - A Secret Service that's locked, or where access is denied: saving
     fails with an error, and nothing is written to the file.

2. **Release readiness.** Remaining before a 1.0:
   - **Code signing** (needs the user's accounts): Apple Developer ID and
     notarization for macOS, a certificate for Windows. Unsigned builds warn
     on install, and on macOS each update re-asks for keychain access.
   - **LICENSE file** (the user picks the license). There is none, so nobody
     may legally use or contribute the code.
   - **SSH tunnel** option for connections; many databases are only
     reachable that way.
   - **Read-only / safe mode** per connection, so the README's "don't point
     it at production" warning can go.

3. **Browser test for `DataTable`'s row bound.** Mount it with 10k rows at
   each mount point (`TablePanel`, `ViewPanel`, `SqlEditorTab`) and assert a
   bounded number of `<tr>`. Whether rows are bounded depends on CSS layout
   (the parent must be a flex column), which jsdom doesn't compute, so this
   needs Vitest browser mode (`@vitest/browser` + Playwright Chromium, also
   in CI).

4. **Nice to have:**
   - Footer aggregates (SUM/AVG/COUNT for numeric columns).
   - Locale-aware date formatting.
   - Marker for empty / whitespace-only strings (NULL already shows as "NULL").
   - Drag column headers to reorder (Move earlier/later in the column menu
     works today).
   - FK navigation for multi-column keys (single-column works).
   - Shortcut browser: one place listing the app's keyboard shortcuts (grid
     search, cell navigation and editing, SQL editor).
   - TLS client certificates (`sslcert` / `sslkey`) per connection, beside
     the TLS mode and CA file. sqlx already takes both in the URL.

5. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

6. **"Apply migration through rust"** — unclear what this means; ask before
   starting.
