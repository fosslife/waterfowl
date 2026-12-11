/**
 * Connections storage service.
 * Provides CRUD operations for database connections.
 * Uses the database abstraction layer.
 */

import { getDatabase } from "./database";
import { deleteSavedPassword, savePassword } from "./secrets";

/**
 * How a connection uses TLS, as libpq's `sslmode` (see `SslMode` in
 * `src-tauri/src/types.rs` for how sqlx differs).
 */
export type SslMode =
  "disable" | "prefer" | "require" | "verify-ca" | "verify-full";

/** How to log in to the SSH server a connection tunnels through. */
export type SshAuth = "password" | "key" | "agent";

/** The SSH tunnel columns, kept in both a stored row and an input. */
export interface SshSettings {
  /** Reach the database through an SSH server. */
  ssh_enabled: boolean;
  ssh_host: string;
  ssh_port: string;
  ssh_user: string;
  ssh_auth: SshAuth;
  /** The private key file, for `ssh_auth: "key"`. */
  ssh_key_path: string | null;
}

/**
 * Connection configuration stored in the database.
 */
export interface StoredConnection extends SshSettings {
  id: string;
  name: string;
  host: string;
  port: string;
  username: string;
  /**
   * A password saved in plain text by an earlier version, not yet moved to
   * the system keychain (see `movePasswordsToKeychain`). `null` otherwise:
   * saved passwords are read from the keychain, by `getSavedPassword`.
   */
  password: string | null;
  database_name: string;
  driver: string;
  default_schema: string;
  ssl_mode: SslMode;
  /** CA certificate file to trust; only used by the verifying modes. */
  ssl_root_cert: string | null;
  /**
   * Sessions start read-only, so the server refuses writes (see `read_only`
   * in `src-tauri/src/types.rs` for what that does and doesn't stop).
   */
  read_only: boolean;
  created_at: string;
  updated_at: string;
}

/**
 * Connection data for creating/updating (without timestamps).
 */
export interface ConnectionInput extends SshSettings {
  id?: string;
  name: string;
  host: string;
  port: string;
  username: string;
  /** Saved to the system keychain; blank or `null` removes a saved one. */
  password?: string | null;
  database_name: string;
  driver: string;
  default_schema: string;
  ssl_mode: SslMode;
  ssl_root_cert: string | null;
  read_only: boolean;
  /**
   * The SSH password or key passphrase, saved to the keychain; blank or
   * `null` removes a saved one, as does turning the tunnel off or using the
   * agent.
   */
  ssh_secret?: string | null;
}

/**
 * A row as SQLite returns it: the booleans are the integers 0 or 1.
 */
type ConnectionRow = Omit<StoredConnection, "read_only" | "ssh_enabled"> & {
  read_only: number;
  ssh_enabled: number;
};

function fromRow(row: ConnectionRow): StoredConnection {
  return {
    ...row,
    read_only: row.read_only === 1,
    ssh_enabled: row.ssh_enabled === 1,
  };
}

/** The SSH secret to keep: none when nothing would use it. */
function sshSecretToSave(input: ConnectionInput): string | null {
  return input.ssh_enabled && input.ssh_auth !== "agent"
    ? (input.ssh_secret ?? null)
    : null;
}

/**
 * Generate a UUID v4.
 */
function generateId(): string {
  return crypto.randomUUID();
}

/**
 * Save a connection (create or update).
 * Returns the connection ID.
 *
 * The password goes to the system keychain, first: if the keychain refuses
 * it, nothing is saved. The database row never holds one, and saving clears
 * any left there by an earlier version.
 */
export async function saveConnection(input: ConnectionInput): Promise<string> {
  const db = await getDatabase();
  const id = input.id || generateId();
  const now = new Date().toISOString();

  await savePassword(id, input.password ?? null);
  await savePassword(id, sshSecretToSave(input), "ssh");

  // Check if exists for update vs insert
  const existing = await db.select<{ id: string }[]>(
    "SELECT id FROM connections WHERE id = ?",
    [id],
  );

  if (existing.length > 0) {
    // Update
    await db.execute(
      `UPDATE connections SET
        name = ?, host = ?, port = ?, username = ?, password = ?,
        database_name = ?, driver = ?, default_schema = ?, ssl_mode = ?,
        ssl_root_cert = ?, read_only = ?, ssh_enabled = ?, ssh_host = ?,
        ssh_port = ?, ssh_user = ?, ssh_auth = ?, ssh_key_path = ?,
        updated_at = ?
      WHERE id = ?`,
      [
        input.name,
        input.host,
        input.port,
        input.username,
        null,
        input.database_name,
        input.driver,
        input.default_schema,
        input.ssl_mode,
        input.ssl_root_cert,
        input.read_only ? 1 : 0,
        ...sshValues(input),
        now,
        id,
      ],
    );
  } else {
    // Insert
    await db.execute(
      `INSERT INTO connections 
        (id, name, host, port, username, password, database_name, driver,
         default_schema, ssl_mode, ssl_root_cert, read_only, ssh_enabled,
         ssh_host, ssh_port, ssh_user, ssh_auth, ssh_key_path, created_at,
         updated_at)
      VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      [
        id,
        input.name,
        input.host,
        input.port,
        input.username,
        null,
        input.database_name,
        input.driver,
        input.default_schema,
        input.ssl_mode,
        input.ssl_root_cert,
        input.read_only ? 1 : 0,
        ...sshValues(input),
        now,
        now,
      ],
    );
  }

  return id;
}

/** The SSH columns' values, in the order the statements list them. */
function sshValues(input: ConnectionInput) {
  return [
    input.ssh_enabled ? 1 : 0,
    input.ssh_host,
    input.ssh_port,
    input.ssh_user,
    input.ssh_auth,
    input.ssh_key_path,
  ];
}

/**
 * Get all connections, sorted by name.
 */
export async function getConnections(): Promise<StoredConnection[]> {
  const db = await getDatabase();
  const rows = await db.select<ConnectionRow[]>(
    "SELECT * FROM connections ORDER BY name",
  );
  return rows.map(fromRow);
}

/**
 * Get a single connection by ID.
 */
export async function getConnection(
  id: string,
): Promise<StoredConnection | null> {
  const db = await getDatabase();
  const rows = await db.select<ConnectionRow[]>(
    "SELECT * FROM connections WHERE id = ?",
    [id],
  );
  return rows[0] ? fromRow(rows[0]) : null;
}

/**
 * Delete a connection by ID.
 * Also removes usage tracking (via CASCADE) and its saved password.
 *
 * The password goes last, and failing to remove it doesn't fail the delete:
 * without a keychain (a Linux desktop with no Secret Service) the connection
 * must still be deletable, and a password filed under an id nothing uses any
 * more is harmless.
 */
export async function deleteConnection(id: string): Promise<void> {
  const db = await getDatabase();
  await db.execute("DELETE FROM connections WHERE id = ?", [id]);
  for (const kind of ["database", "ssh"] as const) {
    try {
      await deleteSavedPassword(id, kind);
    } catch (e) {
      console.error(`Couldn't remove the saved ${kind} password of ${id}:`, e);
    }
  }
}

/**
 * Record that a connection was used (for recent connections).
 */
export async function recordConnectionUsage(
  connectionId: string,
): Promise<void> {
  const db = await getDatabase();
  const now = new Date().toISOString();

  // Upsert: insert or update last_used_at
  await db.execute(
    `INSERT INTO connection_usage (connection_id, last_used_at)
     VALUES (?, ?)
     ON CONFLICT(connection_id) DO UPDATE SET last_used_at = ?`,
    [connectionId, now, now],
  );
}

/**
 * Get recent connection IDs, sorted by most recently used.
 */
export async function getRecentConnectionIds(limit = 10): Promise<string[]> {
  const db = await getDatabase();
  const rows = await db.select<{ connection_id: string }[]>(
    `SELECT connection_id FROM connection_usage
     ORDER BY last_used_at DESC
     LIMIT ?`,
    [limit],
  );
  return rows.map((r) => r.connection_id);
}
