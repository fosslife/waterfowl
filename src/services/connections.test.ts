import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  deleteConnection,
  getConnection,
  getConnections,
  saveConnection,
  type ConnectionInput,
} from "./connections";
import { getDatabase } from "./database";
import { deleteSavedPassword, savePassword } from "./secrets";

vi.mock("./database", () => ({ getDatabase: vi.fn() }));
vi.mock("./secrets", () => ({
  savePassword: vi.fn(),
  deleteSavedPassword: vi.fn(),
}));

const db = {
  select: vi.fn(),
  execute: vi.fn(),
};

const INPUT = {
  name: "Prod",
  host: "db.local",
  port: "5432",
  username: "postgres",
  password: "s3cret",
  database_name: "app",
  driver: "postgres",
  default_schema: "public",
  ssl_mode: "prefer",
  ssl_root_cert: null,
  read_only: false,
  ssh_enabled: false,
  ssh_host: "",
  ssh_port: "22",
  ssh_user: "",
  ssh_auth: "password",
  ssh_key_path: null,
} satisfies ConnectionInput;

/** Every value written to the database, across all statements. */
const writtenValues = () =>
  db.execute.mock.calls.flatMap(([, params]) => params);

beforeEach(() => {
  vi.mocked(getDatabase).mockResolvedValue(db as never);
  db.select.mockReset().mockResolvedValue([]);
  db.execute.mockReset().mockResolvedValue({ rowsAffected: 1 });
  vi.mocked(savePassword).mockReset().mockResolvedValue();
  vi.mocked(deleteSavedPassword).mockReset().mockResolvedValue();
  vi.spyOn(console, "error").mockImplementation(() => {});
});

describe("saveConnection", () => {
  it("files the password in the keychain, never the database", async () => {
    const id = await saveConnection(INPUT);

    expect(savePassword).toHaveBeenCalledWith(id, "s3cret");
    expect(db.execute.mock.calls[0][0]).toMatch(/^\s*INSERT INTO connections/);
    expect(writtenValues()).not.toContain("s3cret");
  });

  it("clears a password left in the row when updating", async () => {
    db.select.mockResolvedValue([{ id: "c1" }]);

    await saveConnection({ ...INPUT, id: "c1" });

    expect(savePassword).toHaveBeenCalledWith("c1", "s3cret");
    const [sql, params] = db.execute.mock.calls[0];
    expect(sql).toMatch(/^\s*UPDATE connections SET/);
    expect(sql).toMatch(/password = \?/);
    expect(params).not.toContain("s3cret");
    // Column order: name, host, port, username, password, ...
    expect(params[4]).toBeNull();
  });

  it("removes the saved password when saved without one", async () => {
    await saveConnection({ ...INPUT, id: "c1", password: null });
    expect(savePassword).toHaveBeenCalledWith("c1", null);
  });

  it("saves the TLS settings, inserting and updating", async () => {
    const tls = {
      ssl_mode: "verify-full",
      ssl_root_cert: "/certs/ca.pem",
    } as const;
    await saveConnection({ ...INPUT, ...tls });
    db.select.mockResolvedValue([{ id: "c1" }]);
    await saveConnection({ ...INPUT, ...tls, id: "c1" });

    const [[insert, inserted], [update, updated]] = db.execute.mock.calls;
    for (const [sql, params] of [
      [insert, inserted],
      [update, updated],
    ]) {
      // Each column lines up with its value.
      const columns = /INSERT/.test(sql)
        ? sql
            .match(/\(([^)]*)\)/)[1]
            .split(",")
            .map((c: string) => c.trim())
        : [...sql.matchAll(/(\w+) = \?/g)].map((m) => m[1]);
      expect(params[columns.indexOf("ssl_mode")]).toBe("verify-full");
      expect(params[columns.indexOf("ssl_root_cert")]).toBe("/certs/ca.pem");
    }
  });

  it("saves read-only as 0 or 1, inserting and updating", async () => {
    await saveConnection({ ...INPUT, read_only: true });
    db.select.mockResolvedValue([{ id: "c1" }]);
    await saveConnection({ ...INPUT, id: "c1", read_only: false });

    const [[insert, inserted], [update, updated]] = db.execute.mock.calls;
    const insertColumns = insert
      .match(/\(([^)]*)\)/)[1]
      .split(",")
      .map((c: string) => c.trim());
    const updateColumns = [...update.matchAll(/(\w+) = \?/g)].map(
      (m: RegExpMatchArray) => m[1],
    );
    expect(inserted[insertColumns.indexOf("read_only")]).toBe(1);
    expect(updated[updateColumns.indexOf("read_only")]).toBe(0);
  });

  it("saves the SSH settings, inserting and updating", async () => {
    const ssh = {
      ssh_enabled: true,
      ssh_host: "bastion.example.com",
      ssh_port: "2222",
      ssh_user: "me",
      ssh_auth: "key",
      ssh_key_path: "~/.ssh/id_ed25519",
    } as const;
    await saveConnection({ ...INPUT, ...ssh });
    db.select.mockResolvedValue([{ id: "c1" }]);
    await saveConnection({ ...INPUT, ...ssh, id: "c1" });

    const [[insert, inserted], [update, updated]] = db.execute.mock.calls;
    const insertColumns = insert
      .match(/\(([^)]*)\)/)[1]
      .split(",")
      .map((c: string) => c.trim());
    const updateColumns = [...update.matchAll(/(\w+) = \?/g)].map(
      (m: RegExpMatchArray) => m[1],
    );
    for (const [columns, params] of [
      [insertColumns, inserted],
      [updateColumns, updated],
    ]) {
      // Every placeholder has its value (the UPDATE's `id = ?` included).
      expect(columns.length).toBe(params.length);
      expect(params[columns.indexOf("ssh_enabled")]).toBe(1);
      expect(params[columns.indexOf("ssh_host")]).toBe("bastion.example.com");
      expect(params[columns.indexOf("ssh_port")]).toBe("2222");
      expect(params[columns.indexOf("ssh_user")]).toBe("me");
      expect(params[columns.indexOf("ssh_auth")]).toBe("key");
      expect(params[columns.indexOf("ssh_key_path")]).toBe("~/.ssh/id_ed25519");
    }
  });

  it("files the SSH secret apart, and only keeps it when it's used", async () => {
    const ssh = {
      ssh_enabled: true,
      ssh_host: "bastion",
      ssh_port: "22",
      ssh_user: "me",
      ssh_auth: "password",
      ssh_key_path: null,
      ssh_secret: "tunnel-pw",
    } as const;
    await saveConnection({ ...INPUT, ...ssh, id: "c1" });
    expect(savePassword).toHaveBeenCalledWith("c1", "s3cret");
    expect(savePassword).toHaveBeenCalledWith("c1", "tunnel-pw", "ssh");
    expect(writtenValues()).not.toContain("tunnel-pw");

    vi.mocked(savePassword).mockClear();
    await saveConnection({ ...INPUT, ...ssh, id: "c1", ssh_auth: "agent" });
    expect(savePassword).toHaveBeenCalledWith("c1", null, "ssh");

    vi.mocked(savePassword).mockClear();
    await saveConnection({ ...INPUT, ...ssh, id: "c1", ssh_enabled: false });
    expect(savePassword).toHaveBeenCalledWith("c1", null, "ssh");
  });

  it("saves nothing when the keychain refuses the password", async () => {
    vi.mocked(savePassword).mockRejectedValue("keychain locked");

    await expect(saveConnection(INPUT)).rejects.toBe("keychain locked");
    expect(db.execute).not.toHaveBeenCalled();
  });
});

describe("deleteConnection", () => {
  it("removes the row and the saved password", async () => {
    await deleteConnection("c1");

    expect(db.execute).toHaveBeenCalledWith(
      "DELETE FROM connections WHERE id = ?",
      ["c1"],
    );
    expect(deleteSavedPassword).toHaveBeenCalledWith("c1", "database");
    expect(deleteSavedPassword).toHaveBeenCalledWith("c1", "ssh");
  });

  it("still deletes when the keychain can't be reached", async () => {
    vi.mocked(deleteSavedPassword).mockRejectedValue("no Secret Service");

    await expect(deleteConnection("c1")).resolves.toBeUndefined();
    expect(db.execute).toHaveBeenCalledWith(
      "DELETE FROM connections WHERE id = ?",
      ["c1"],
    );
  });
});

describe("reading connections", () => {
  it("turns SQLite's 0 and 1 into booleans", async () => {
    db.select.mockResolvedValue([
      { id: "a", read_only: 1 },
      { id: "b", read_only: 0 },
    ]);
    const [a, b] = await getConnections();
    expect(a.read_only).toBe(true);
    expect(b.read_only).toBe(false);

    db.select.mockResolvedValue([{ id: "s", read_only: 0, ssh_enabled: 1 }]);
    const [s] = await getConnections();
    expect(s.ssh_enabled).toBe(true);

    db.select.mockResolvedValue([{ id: "a", read_only: 1 }]);
    expect((await getConnection("a"))?.read_only).toBe(true);
    db.select.mockResolvedValue([]);
    expect(await getConnection("x")).toBeNull();
  });
});
