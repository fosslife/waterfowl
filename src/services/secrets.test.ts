import { beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import { movePasswordsToKeychain } from "./secrets";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);

/** A `connections` table holding just ids and plain-text passwords. */
function fakeDatabase(rows: Record<string, string | null>) {
  const table = new Map(Object.entries(rows));
  const statements: string[] = [];
  const db = {
    select: vi.fn(async () =>
      [...table]
        .filter(([, password]) => password !== null)
        .map(([id, password]) => ({ id, password })),
    ),
    execute: vi.fn(async (sql: string, params: unknown[] = []) => {
      statements.push(sql);
      if (sql.startsWith("UPDATE connections SET password = NULL")) {
        const [id, password] = params as [string, string];
        if (table.get(id) === password) table.set(id, null);
      }
      return { rowsAffected: 1 };
    }),
  };
  return { db, table, statements };
}

/** The keychain as the backend sees it; `refuse` lists ids it rejects. */
function fakeKeychain(refuse: string[] = []) {
  const saved = new Map<string, string>();
  mockInvoke.mockImplementation(async (cmd, args) => {
    const { id, password } = args as { id: string; password: string | null };
    if (cmd !== "set_connection_password") throw new Error(`unexpected ${cmd}`);
    if (refuse.includes(id)) throw "Couldn't use the system keychain: locked";
    if (password) saved.set(id, password);
    else saved.delete(id);
  });
  return saved;
}

beforeEach(() => {
  mockInvoke.mockReset();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

describe("movePasswordsToKeychain", () => {
  it("moves plain-text passwords to the keychain and clears them", async () => {
    const keychain = fakeKeychain();
    const { db, table } = fakeDatabase({ a: "pw-a", b: "pw-b", c: null });

    await movePasswordsToKeychain(db as never);

    expect(Object.fromEntries(keychain)).toEqual({ a: "pw-a", b: "pw-b" });
    expect(Object.fromEntries(table)).toEqual({ a: null, b: null, c: null });
  });

  it("compacts the file afterwards so the old text is gone", async () => {
    fakeKeychain();
    const { db, statements } = fakeDatabase({ a: "pw-a" });

    await movePasswordsToKeychain(db as never);

    expect(statements.slice(-2)).toEqual([
      "VACUUM",
      "PRAGMA wal_checkpoint(TRUNCATE)",
    ]);
  });

  it("clears an empty password without filing one", async () => {
    const keychain = fakeKeychain();
    const { db, table } = fakeDatabase({ a: "" });

    await movePasswordsToKeychain(db as never);

    expect(keychain.size).toBe(0);
    expect(table.get("a")).toBeNull();
  });

  it("keeps a password the keychain refuses, and moves the rest", async () => {
    const keychain = fakeKeychain(["a"]);
    const { db, table } = fakeDatabase({ a: "pw-a", b: "pw-b" });

    await movePasswordsToKeychain(db as never);

    expect(table.get("a")).toBe("pw-a");
    expect(table.get("b")).toBeNull();
    expect(Object.fromEntries(keychain)).toEqual({ b: "pw-b" });
  });

  it("does nothing, not even compacting, when there is nothing to move", async () => {
    fakeKeychain();
    const { db, statements } = fakeDatabase({ a: null });

    await movePasswordsToKeychain(db as never);

    expect(mockInvoke).not.toHaveBeenCalled();
    expect(statements).toEqual([]);
  });

  it("never throws, so the app still opens", async () => {
    fakeKeychain(["a"]);
    const { db, statements } = fakeDatabase({ a: "pw-a" });
    await expect(movePasswordsToKeychain(db as never)).resolves.toBeUndefined();
    expect(statements).toEqual([]);

    db.select.mockRejectedValueOnce(new Error("no such table"));
    await expect(movePasswordsToKeychain(db as never)).resolves.toBeUndefined();
  });
});
