/**
 * The backend's live connections: opening, closing, and asking what closing
 * one would cost.
 *
 * Opening and closing the same connection are queued behind each other. A
 * workspace closes its connection when it unmounts and opens it when it
 * mounts, and those overlap — StrictMode runs every mount twice in dev, and
 * reconnecting after an edit remounts the workspace. Tauri runs commands
 * concurrently, so without the queue a close could land after the open that
 * followed it and take the new connection down.
 */

import { invoke } from "@tauri-apps/api/core";
import type { StoredConnection } from "./connections";

const queues = new Map<string, Promise<unknown>>();

function enqueue<T>(id: string, op: () => Promise<T>): Promise<T> {
  const prev = queues.get(id) ?? Promise.resolve();
  const next = prev.catch(() => {}).then(op);
  queues.set(id, next);
  // Let the map forget a connection once its queue drains.
  next
    .catch(() => {})
    .finally(() => {
      if (queues.get(id) === next) queues.delete(id);
    });
  return next;
}

/** Connect `id` with its saved settings, replacing any live connection. */
export function establishLive(id: string, config: StoredConnection) {
  return enqueue(id, () =>
    invoke("establish_connection", {
      id,
      connection: {
        id: config.id,
        name: config.name,
        host: config.host,
        port: config.port,
        user: config.username,
        // Only set for a password not yet moved out of SQLite. Otherwise
        // the backend looks up the saved one itself.
        password: config.password,
        database: config.database_name,
        driver: config.driver,
        default_schema: config.default_schema,
        ssl_mode: config.ssl_mode,
        ssl_root_cert: config.ssl_root_cert,
        read_only: config.read_only,
        // The SSH secret, if any, is looked up by the backend too.
        ssh: config.ssh_enabled
          ? {
              host: config.ssh_host,
              port: config.ssh_port,
              user: config.ssh_user,
              auth: config.ssh_auth,
              key_path: config.ssh_key_path,
            }
          : null,
      },
    }),
  );
}

/**
 * Close the live connection and its editor sessions, if any. Never throws:
 * a connection that never opened has nothing to close.
 */
export function closeLive(id: string): Promise<void> {
  return enqueue(id, async () => {
    try {
      await invoke("close_connection", { id });
    } catch (e) {
      console.error("Failed to close connection:", e);
    }
  });
}

export type SessionActivity = "in_transaction" | "running";

export interface SessionWork {
  /** The SQL tab's id — sessions are keyed by the tab that owns them. */
  session_id: string;
  activity: SessionActivity;
}

/**
 * Editor sessions on `id` that closing it would cost something: an open
 * transaction (rolled back) or a running statement (rolled back too, if a
 * transaction surrounds it). Empty if the check fails or takes longer than
 * `CHECK_TIMEOUT_MS` (a session on a dead network can hang its probe) — it is
 * only there to warn, and must never trap the user on a connection.
 */
export async function sessionsWithOpenWork(id: string): Promise<SessionWork[]> {
  const timeout = new Promise<SessionWork[]>((resolve) =>
    setTimeout(() => {
      console.error("Timed out checking for open transactions");
      resolve([]);
    }, CHECK_TIMEOUT_MS),
  );
  const check = invoke<SessionWork[]>("sessions_with_open_work", { id }).catch(
    (e) => {
      console.error("Failed to check for open transactions:", e);
      return [];
    },
  );
  return Promise.race([check, timeout]);
}

const CHECK_TIMEOUT_MS = 2000;
