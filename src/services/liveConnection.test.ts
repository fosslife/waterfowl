import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  closeLive,
  establishLive,
  sessionsWithOpenWork,
} from "./liveConnection";
import type { StoredConnection } from "./connections";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);

/**
 * Stands in for the backend: every command stays pending until the test
 * settles it, and `log` records when each one started and finished — the
 * order the backend would see them in.
 */
function fakeBackend() {
  const log: string[] = [];
  const pending: { name: string; settle: (fail?: boolean) => void }[] = [];
  mockInvoke.mockImplementation((cmd: string) => {
    const name = cmd.replace(/_connection$/, "");
    log.push(`start ${name}`);
    return new Promise((resolve, reject) => {
      pending.push({
        name,
        settle: (fail) => {
          log.push(`end ${name}`);
          if (fail) reject(new Error(`${name} failed`));
          else resolve(undefined);
        },
      });
    });
  });
  /** Settle the oldest pending command, then let the queue move on. */
  const finishNext = async (fail = false) => {
    const next = pending.shift();
    if (!next) throw new Error("nothing pending");
    next.settle(fail);
    await flush();
  };
  return { log, finishNext, pendingCount: () => pending.length };
}

const flush = () => new Promise((r) => setTimeout(r, 0));

let n = 0;
/** A fresh id per test so queues left by one test can't touch another. */
const freshId = () => `conn-${++n}`;

const config = { id: "x" } as StoredConnection;

beforeEach(() => {
  mockInvoke.mockReset();
});

describe("live connection queue", () => {
  // The bug the queue exists for: a workspace unmounting (close) while the
  // next one mounts (establish). If close reached the backend after the
  // establish that followed it, it would take down the new connection.
  it("runs establish → close → establish strictly in order (StrictMode remount)", async () => {
    const backend = fakeBackend();
    const id = freshId();

    establishLive(id, config);
    closeLive(id);
    establishLive(id, config);
    await flush();
    expect(backend.log).toEqual(["start establish"]);

    await backend.finishNext();
    expect(backend.log).toEqual([
      "start establish",
      "end establish",
      "start close",
    ]);

    await backend.finishNext();
    await backend.finishNext();
    expect(backend.log).toEqual([
      "start establish",
      "end establish",
      "start close",
      "end close",
      "start establish",
      "end establish",
    ]);
  });

  it("still closes after an establish that failed", async () => {
    const backend = fakeBackend();
    const id = freshId();

    const opened = establishLive(id, config);
    const closed = closeLive(id);
    await flush();
    await backend.finishNext(true);

    await expect(opened).rejects.toThrow("establish failed");
    expect(backend.log).toContain("start close");
    await backend.finishNext();
    await expect(closed).resolves.toBeUndefined();
  });

  it("closeLive never rejects, so a close error can't block the next open", async () => {
    const backend = fakeBackend();
    const id = freshId();

    const closed = closeLive(id);
    establishLive(id, config);
    await flush();
    await backend.finishNext(true);

    await expect(closed).resolves.toBeUndefined();
    expect(backend.log[backend.log.length - 1]).toBe("start establish");
  });

  it("doesn't make different connections wait on each other", async () => {
    const backend = fakeBackend();

    establishLive(freshId(), config);
    closeLive(freshId());
    await flush();

    expect(backend.pendingCount()).toBe(2);
    expect(backend.log).toEqual(["start establish", "start close"]);
  });
});

describe("sessionsWithOpenWork", () => {
  afterEach(() => vi.useRealTimers());

  it("passes through what the backend reports", async () => {
    const work = [{ session_id: "tab-1", activity: "in_transaction" }];
    mockInvoke.mockResolvedValue(work);
    await expect(sessionsWithOpenWork("c")).resolves.toEqual(work);
  });

  // It only exists to warn; a failure must let the user leave.
  it("reports nothing when the check fails", async () => {
    vi.spyOn(console, "error").mockImplementation(() => {});
    mockInvoke.mockRejectedValue(new Error("boom"));
    await expect(sessionsWithOpenWork("c")).resolves.toEqual([]);
  });

  it("reports nothing when the check hangs", async () => {
    vi.useFakeTimers();
    vi.spyOn(console, "error").mockImplementation(() => {});
    mockInvoke.mockReturnValue(new Promise(() => {}));

    const result = sessionsWithOpenWork("c");
    await vi.advanceTimersByTimeAsync(2000);
    await expect(result).resolves.toEqual([]);
  });
});

describe("establishLive", () => {
  // The backend defaults a missing field to writable, so dropping it here
  // would quietly turn read-only mode off.
  it("sends the read-only setting to the backend", async () => {
    mockInvoke.mockResolvedValue(undefined);
    const id = freshId();

    await establishLive(id, { ...config, read_only: true });

    expect(mockInvoke).toHaveBeenCalledWith("establish_connection", {
      id,
      connection: expect.objectContaining({ read_only: true }),
    });
  });
});

describe("establishLive with an SSH tunnel", () => {
  it("sends the tunnel, but no secret: the backend looks that up", async () => {
    mockInvoke.mockResolvedValue(undefined);
    const id = freshId();
    const tunneled = {
      ...config,
      ssh_enabled: true,
      ssh_host: "bastion",
      ssh_port: "2222",
      ssh_user: "me",
      ssh_auth: "key",
      ssh_key_path: "/keys/id",
    } as StoredConnection;

    await establishLive(id, tunneled);
    expect(mockInvoke).toHaveBeenLastCalledWith("establish_connection", {
      id,
      connection: expect.objectContaining({
        ssh: {
          host: "bastion",
          port: "2222",
          user: "me",
          auth: "key",
          key_path: "/keys/id",
        },
      }),
    });

    await establishLive(id, { ...tunneled, ssh_enabled: false });
    expect(mockInvoke).toHaveBeenLastCalledWith("establish_connection", {
      id,
      connection: expect.objectContaining({ ssh: null }),
    });
  });
});
