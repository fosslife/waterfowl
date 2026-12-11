import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  deleteConnection,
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
    expect(deleteSavedPassword).toHaveBeenCalledWith("c1");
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
