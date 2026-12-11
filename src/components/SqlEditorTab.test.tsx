import { beforeEach, describe, expect, it, vi } from "vitest";
import { forwardRef, useImperativeHandle } from "react";
import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "../context/ToastContext";
import type { SqlEditorProps } from "./sql-editor";
import type { EditorRange } from "./sql-editor/SqlEditor.types";
import type { QueryResult, ScriptResult } from "../types/sql";
import { SqlEditorTab } from "./SqlEditorTab";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const mockInvoke = vi.mocked(invoke);

/**
 * The editor the tab drives. CodeMirror needs real layout, which jsdom
 * doesn't have; what's under test is how the tab reads the cursor and
 * selection, so this stand-in holds both and lets the test move them.
 */
const editor = {
  doc: "",
  cursor: 0,
  selection: { from: 0, to: 0 } as EditorRange,
  highlighted: undefined as EditorRange | null | undefined,
  props: {} as SqlEditorProps,
};

vi.mock("./sql-editor", () => ({
  SqlEditor: forwardRef<unknown, SqlEditorProps>(
    function FakeEditor(props, ref) {
      editor.props = props;
      useImperativeHandle(ref, () => ({
        getValue: () => editor.doc,
        setValue: (v: string) => {
          editor.doc = v;
        },
        focus: () => {},
        getCursorPosition: () => editor.cursor,
        getSelectionRange: () => editor.selection,
        setActiveStatement: (range: EditorRange | null) => {
          editor.highlighted = range;
        },
        insertText: () => {},
      }));
      return null;
    },
  ),
}));

// The grid isn't under test; it needs layout too.
vi.mock("./ui/data-table/DataTable", () => ({
  DataTable: ({ data }: { data: unknown[] }) => (
    <div data-testid="grid">{data.length} rows in grid</div>
  ),
}));

const DOC = "SELECT 1;\nSELECT 2;\nSELECT 3;";
const SECOND = {
  from: DOC.indexOf("SELECT 2"),
  to: DOC.indexOf("SELECT 2") + 8,
};

function result(rows: number): QueryResult {
  return {
    rows: Array.from({ length: rows }, (_, i) => ({ n: i })),
    columns: rows ? [{ name: "n", pg_type: "INT4" }] : [],
    rows_affected: rows,
    truncated: false,
    session_reset: false,
    execution_time_ms: 1,
  };
}

let scriptResult: ScriptResult;

beforeEach(() => {
  editor.doc = DOC;
  editor.cursor = SECOND.from + 3;
  editor.selection = { from: editor.cursor, to: editor.cursor };
  editor.highlighted = undefined;
  mockInvoke.mockReset();
  mockInvoke.mockImplementation(async (cmd: string) => {
    if (cmd === "get_schemas") return [];
    if (cmd === "get_schema_objects")
      return { tables: [], views: [], functions: [], sequences: [] };
    if (cmd === "execute_query") return result(1);
    if (cmd === "execute_script") return scriptResult;
    return undefined;
  });
});

function renderTab() {
  return render(
    <ToastProvider>
      <SqlEditorTab connectionId="conn" sessionId="tab-1" initialQuery={DOC} />
    </ToastProvider>,
  );
}

/** Queries sent to `execute_query`, in order. */
const executed = () =>
  mockInvoke.mock.calls
    .filter(([cmd]) => cmd === "execute_query")
    .map(([, args]) => args as { query: string; sessionId: string });

/** What the user's cursor or selection would report to the tab. */
function moveCursor(position: number, selection?: EditorRange) {
  editor.cursor = position;
  editor.selection = selection ?? { from: position, to: position };
  act(() => editor.props.onCursorActivity?.(position, editor.selection));
}

describe("SqlEditorTab statement selection", () => {
  it("highlights the statement under the cursor from the start", () => {
    renderTab();
    expect(editor.highlighted).toEqual(SECOND);
  });

  it("moves the highlight with the cursor", () => {
    renderTab();
    moveCursor(DOC.indexOf("SELECT 3") + 1);
    expect(editor.highlighted).toEqual({
      from: DOC.indexOf("SELECT 3"),
      to: DOC.indexOf("SELECT 3") + 8,
    });
  });

  it("drops the highlight while there is a selection", () => {
    renderTab();
    moveCursor(4, { from: 0, to: 6 });
    expect(editor.highlighted).toBeNull();
  });

  it("runs the highlighted statement from both Execute and Ctrl+Enter", async () => {
    renderTab();
    await userEvent.click(screen.getByRole("button", { name: /Execute/ }));
    // Ctrl+Enter is CodeMirror's keymap calling this prop.
    await act(async () => editor.props.onExecute?.());

    await waitFor(() => expect(executed()).toHaveLength(2));
    expect(executed().map((c) => c.query)).toEqual(["SELECT 2", "SELECT 2"]);
    expect(executed()[0].sessionId).toBe("tab-1");
  });

  it("runs the selection instead when there is one, from both controls", async () => {
    renderTab();
    moveCursor(DOC.length, { from: 0, to: DOC.indexOf(";") });
    await userEvent.click(screen.getByRole("button", { name: /Execute/ }));
    await act(async () => editor.props.onExecute?.());

    await waitFor(() => expect(executed()).toHaveLength(2));
    expect(executed().map((c) => c.query)).toEqual(["SELECT 1", "SELECT 1"]);
  });

  it("runs nothing when the cursor isn't in a statement", async () => {
    editor.doc = "-- just a comment";
    editor.cursor = 3;
    editor.selection = { from: 3, to: 3 };
    renderTab();
    await act(async () => editor.props.onExecute?.());

    expect(
      await screen.findByText("No statement under the cursor"),
    ).toBeTruthy();
    expect(executed()).toEqual([]);
  });
});

describe("SqlEditorTab session", () => {
  it("reattaches to its session on remount and never closes it", () => {
    const first = renderTab();
    first.unmount();
    renderTab();

    const sessionCalls = mockInvoke.mock.calls.filter(([cmd]) =>
      String(cmd).endsWith("_session"),
    );
    expect(sessionCalls).toEqual([
      ["open_session", { id: "conn", sessionId: "tab-1" }],
      ["open_session", { id: "conn", sessionId: "tab-1" }],
    ]);
  });
});

describe("SqlEditorTab script runs", () => {
  const runScript = () =>
    userEvent.click(screen.getByRole("button", { name: /Run Script/ }));

  it("sends every statement, in order, on the tab's session", async () => {
    scriptResult = {
      statements: ["SELECT 1", "SELECT 2", "SELECT 3"].map(
        (statement, index) => ({
          index,
          statement,
          result: result(index + 1),
          error: null,
        }),
      ),
      stopped_early: false,
      execution_time_ms: 3,
    };
    renderTab();
    await runScript();

    expect(mockInvoke).toHaveBeenCalledWith("execute_script", {
      sessionId: "tab-1",
      statements: ["SELECT 1", "SELECT 2", "SELECT 3"],
    });
    // One log row per statement, and the grid shows the last result.
    expect(
      await screen.findByText("Script ran 3 statements in 3ms"),
    ).toBeTruthy();
    expect(screen.getAllByTitle(/^SELECT \d$/)).toHaveLength(3);
    expect(screen.getByTestId("grid").textContent).toBe("3 rows in grid");
  });

  it("opens on the statement that failed", async () => {
    scriptResult = {
      statements: [
        { index: 0, statement: "SELECT 1", result: result(1), error: null },
        { index: 1, statement: "SELECT 2", result: null, error: "boom" },
      ],
      stopped_early: true,
      execution_time_ms: 2,
    };
    renderTab();
    await runScript();

    expect(
      await screen.findByText("Script stopped at statement 2 of 3"),
    ).toBeTruthy();
    expect(screen.getByText("Statement 2 failed: boom")).toBeTruthy();
    expect(screen.getByTitle("SELECT 2").textContent).toContain("failed");
    expect(screen.queryByTestId("grid")).toBeNull();

    // Picking the statement that worked shows its result instead.
    await userEvent.click(screen.getByTitle("SELECT 1"));
    expect(screen.queryByText("Statement 2 failed: boom")).toBeNull();
    expect(screen.getByTestId("grid").textContent).toBe("1 rows in grid");
  });

  it("says so when a statement reset the session and the rest didn't run", async () => {
    scriptResult = {
      statements: [
        {
          index: 0,
          statement: "SELECT 1",
          result: { ...result(1), truncated: true, session_reset: true },
          error: null,
        },
      ],
      stopped_early: true,
      execution_time_ms: 1,
    };
    renderTab();
    await runScript();

    expect(
      await screen.findByText(
        "Script stopped after statement 1 of 3 — the session was reset",
      ),
    ).toBeTruthy();
  });
});
