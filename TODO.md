# TODO

Roughly in the order worth picking up.

## Needs the maintainer

These need accounts, machines or decisions only the maintainer has.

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

2. **Code signing**: Apple Developer ID and notarization for macOS, a
   certificate for Windows. Unsigned builds warn on install, and on macOS
   each update re-asks for keychain access.

3. **Try SSH tunnels on Windows.** The agent login there (the OpenSSH agent
   service, then Pageant) isn't even compiled until a release builds it.
   Check a password, a key file and the agent against a real server.

## Ready to pick up

4. **Browser test for `DataTable`'s row bound.** Mount it with 10k rows at
   each mount point (`TablePanel`, `ViewPanel`, `SqlEditorTab`) and assert a
   bounded number of `<tr>`. Whether rows are bounded depends on CSS layout
   (the parent must be a flex column), which jsdom doesn't compute, so this
   needs Vitest browser mode (`@vitest/browser` + Playwright Chromium, also
   in CI).

5. **Nice to have:**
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
   - Show which saved connections are read-only in the connection lists
     (today only the open workspace's header shows it).
   - SSH: jump hosts (`ProxyJump`), and reading `~/.ssh/config` for a host's
     user, port and key. Unix-socket databases on the SSH server
     (`direct-streamlocal`).

6. **Paging SQL editor results past the row cap.** Large. `exec.rs` stops at
   `MAX_QUERY_ROWS` (10k) and sets `truncated`; real paging needs a
   server-side cursor held on the editor session.

7. **"Apply migration through rust"**: probably moving the SQLite migrations
   (`MIGRATIONS` in `src/services/database.ts`) to tauri-plugin-sql's Rust
   `Migration` list, so they run before the window loads. Confirm before
   starting.
