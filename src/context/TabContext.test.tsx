import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { invoke } from "@tauri-apps/api/core";
import { TabProvider, useTabs } from "./TabContext";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);

beforeEach(() => {
  mockInvoke.mockReset();
  mockInvoke.mockResolvedValue(undefined);
});

/** Session ids `close_session` was called with, in order. */
const closedSessions = () =>
  mockInvoke.mock.calls
    .filter(([cmd]) => cmd === "close_session")
    .map(([, args]) => (args as { sessionId: string }).sessionId);

function renderTabs() {
  return renderHook(() => useTabs(), { wrapper: TabProvider });
}

const sqlTab = { type: "sql" as const, title: "Query", queryContent: "" };
const tableTab = {
  type: "table" as const,
  title: "users",
  schema: "public",
  tableName: "users",
};

describe("SQL tab sessions", () => {
  it("survive switching to another tab and back", () => {
    const { result } = renderTabs();
    let sql = "";
    act(() => {
      sql = result.current.openTab(sqlTab);
    });
    act(() => result.current.setActiveTab("dashboard"));
    act(() => result.current.setActiveTab(sql));

    expect(closedSessions()).toEqual([]);
  });

  it("close when their tab closes", () => {
    const { result } = renderTabs();
    let first = "";
    let second = "";
    act(() => {
      first = result.current.openTab(sqlTab);
    });
    act(() => {
      second = result.current.openTab(sqlTab);
    });
    act(() => result.current.closeTab(first));

    expect(closedSessions()).toEqual([first]);
    expect(result.current.tabs.map((t) => t.id)).toContain(second);
  });

  it("are not touched when a non-SQL tab closes", () => {
    const { result } = renderTabs();
    let table = "";
    act(() => {
      result.current.openTab(sqlTab);
    });
    act(() => {
      table = result.current.openTab(tableTab);
    });
    act(() => result.current.closeTab(table));

    expect(closedSessions()).toEqual([]);
  });

  it("all close when the connection's workspace goes away", () => {
    const { result, unmount } = renderTabs();
    const opened: string[] = [];
    let closedEarlier = "";
    act(() => {
      opened.push(result.current.openTab(sqlTab));
    });
    act(() => {
      closedEarlier = result.current.openTab(sqlTab);
    });
    act(() => {
      opened.push(result.current.openTab(sqlTab));
    });
    act(() => {
      result.current.openTab(tableTab);
    });
    act(() => result.current.closeTab(closedEarlier));
    mockInvoke.mockClear();

    unmount();

    expect(closedSessions().sort()).toEqual([...opened].sort());
  });
});
