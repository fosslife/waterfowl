/**
 * Saved connection passwords. They live in the system keychain (Keychain on
 * macOS, Credential Manager on Windows, the Secret Service on Linux), filed
 * under the connection's id; SQLite holds the rest of the connection. On a
 * Linux setup with no Secret Service, the backend keeps them in a file only
 * the user can read instead (see `secrets.rs`).
 */

import { invoke } from "@tauri-apps/api/core";
import type Database from "@tauri-apps/plugin-sql";

/** Where passwords are saved. */
export type PasswordStorage =
  { kind: "keychain" } | { kind: "file"; path: string };

export function getPasswordStorage(): Promise<PasswordStorage> {
  return invoke<PasswordStorage>("password_storage");
}

/**
 * Which of a connection's secrets: the database password, or the SSH
 * password or key passphrase. Each is filed apart, so a connection can have
 * both.
 */
export type SecretKind = "database" | "ssh";

/** The saved password, or `null` if the connection has none. */
export function getSavedPassword(
  id: string,
  kind?: SecretKind,
): Promise<string | null> {
  return invoke<string | null>("get_connection_password", { id, kind });
}

/** Save a password; `null` or `""` removes the saved one. */
export function savePassword(
  id: string,
  password: string | null,
  kind?: SecretKind,
): Promise<void> {
  return invoke<void>("set_connection_password", { id, password, kind });
}

/** Remove the saved password, if there is one. */
export function deleteSavedPassword(
  id: string,
  kind?: SecretKind,
): Promise<void> {
  return invoke<void>("delete_connection_password", { id, kind });
}

/**
 * Move passwords saved in plain text by earlier versions into the keychain
 * (or the backend's password file, without one), then scrub them from the
 * database file.
 *
 * Runs on every start and is a no-op once every row is moved. A password the
 * keychain won't take stays where it is, so its connection keeps working,
 * and is tried again next start. Never throws: the app has to open either way.
 */
export async function movePasswordsToKeychain(
  db: Pick<Database, "select" | "execute">,
): Promise<void> {
  let rows: { id: string; password: string }[];
  try {
    rows = await db.select(
      "SELECT id, password FROM connections WHERE password IS NOT NULL",
    );
  } catch (e) {
    console.error("Couldn't look for passwords to move to the keychain:", e);
    return;
  }

  let moved = 0;
  for (const { id, password } of rows) {
    try {
      await savePassword(id, password);
      // Only clear the value just moved, in case the row changed meanwhile.
      await db.execute(
        "UPDATE connections SET password = NULL WHERE id = ? AND password = ?",
        [id, password],
      );
      moved++;
    } catch (e) {
      console.error(
        `Couldn't move the password of connection ${id} out of the local database; it stays there for now:`,
        e,
      );
    }
  }
  if (moved === 0) return;

  // Setting a column to NULL leaves the old text in free pages (and the
  // write-ahead log) until they are reused. Rebuild the file so it's gone.
  try {
    await db.execute("VACUUM");
    await db.execute("PRAGMA wal_checkpoint(TRUNCATE)");
  } catch (e) {
    console.error("Couldn't compact the database after moving passwords:", e);
  }
}
