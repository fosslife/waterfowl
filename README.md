# Waterfowl

A fast, native desktop client for PostgreSQL — browse your schema, run queries,
edit data, and export results, without a browser tab in sight.

> **Work in progress.** Waterfowl is usable but still early. For a database you
> care about, turn on **Read-only** in the connection's settings, or connect as a
> user without write privileges.

![Waterfowl](/dev/1.png)
![Waterfowl](/dev/2.png)
![Waterfowl](/dev/3.png)

## Features

- **Connections** — save and manage multiple PostgreSQL connections, test them before connecting.
- **SSH tunnels** — reach a database only an SSH server can see, logging in with a password, a key file or your SSH agent. Host keys are checked against `~/.ssh/known_hosts`, and a new server's fingerprint is shown for you to confirm.
- **Read-only mode** — per connection: the server refuses writes from the grid and the query editor, so a stray `UPDATE` can't land.
- **Schema browser** — tables, views, functions, sequences and enums for every schema in the database.
- **Data grid** — page through table and view data, filter by column, hide columns you don't need, and edit cells in place.
- **Query editor** — run single queries or whole scripts, with per-statement results.
- **Export** — write tables, views or a filtered selection out as CSV, JSON (array or NDJSON) or SQL `INSERT` statements. Exports stream to disk, so table size isn't limited by available memory.
- **Auto-updates** — new releases are picked up in the background.

## Installing

Grab the latest build for your platform from the
[releases page](https://github.com/fosslife/waterfowl/releases):

| Platform              | File                          |
| --------------------- | ----------------------------- |
| macOS (Apple Silicon) | `_aarch64.dmg`                |
| macOS (Intel)         | `_x64.dmg`                    |
| Windows               | `.msi` or `.exe`              |
| Linux                 | `.AppImage`, `.deb` or `.rpm` |

macOS and Windows will warn that the app is from an unidentified developer —
the builds aren't code-signed yet.

### Saved passwords

Connection passwords are kept in your system keychain: Keychain on macOS,
Credential Manager on Windows, and the Secret Service on Linux (GNOME Keyring,
KWallet, KeePassXC, oo7 and others provide it). Linux setups without a Secret
Service get a `passwords.json` beside the app's database instead, readable only
by you, like PostgreSQL's own `~/.pgpass`; it isn't encrypted. Start a Secret
Service later and the passwords move into it the next time Waterfowl starts.

## Building from source

You'll need [Node.js](https://nodejs.org) 24, [pnpm](https://pnpm.io) and a
[Rust toolchain](https://rustup.rs). On Debian/Ubuntu you'll also need the
system libraries Tauri builds against:

```bash
sudo apt-get install libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
```

Then:

```bash
pnpm install
pnpm tauri dev      # run in development mode
pnpm tauri build    # produce a release binary for your platform
```

## Development

Most of the interesting code talks to a live PostgreSQL server, so there's a
seeded test database to develop against:

```bash
podman compose -f dev/compose.yaml up -d   # or `docker compose`
pnpm seed
```

That gives you `postgresql://postgres:postgres@localhost:5432/waterfowl_test`,
populated with tables covering a wide range of PostgreSQL types, and an SSH
server to tunnel to it through: `localhost:2222`, user and password
`waterfowl`, with the database at `host.docker.internal:5432` as the SSH
server sees it (see `dev/compose.yaml`).

Running the tests:

```bash
pnpm test                       # frontend
cd src-tauri && cargo test      # backend
```

The backend tests that need a database (or the SSH server) **skip
themselves** when it isn't running, and still report success — so bring them
up first, or you'll be looking at a green suite that tested nothing. Set
`WATERFOWL_REQUIRE_DEV_DB=1`, as CI does, to make that a failure instead.

Tear it down with `podman compose -f dev/compose.yaml down -v`.

## Releasing

```bash
pnpm release minor            # or patch / major: bumps, commits, tags vX.Y.Z
git push origin master --tags
```

Pushing the tag runs the release workflow. It checks that the tag matches the
version in every file and is on `master`, runs CI, then builds every platform
into a **draft** GitHub release. Auto-updates only see published releases, so
try the builds, then publish the draft on GitHub to ship it.

## Contributing

Issues and pull requests are welcome. If you're picking up something larger,
open an issue first so we can talk it through — `TODO.md` tracks what's
planned and what's known to be broken.

## License

[MIT](LICENSE)
