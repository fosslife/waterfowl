import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ToastProvider } from "@context/ToastContext";
import { DataTable, type ColumnInfo } from "./DataTable";
import { findMatches } from "./GridSearch";

// jsdom has no layout, so the real virtualizer sees a zero-height viewport and
// renders no rows. Virtualization isn't under test here: render every row.
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count }: { count: number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_, index) => ({
        index,
        key: index,
        start: index * 36,
        end: (index + 1) * 36,
        size: 36,
        lane: 0,
      })),
    getTotalSize: () => count * 36,
    scrollToIndex: () => {},
  }),
}));

// jsdom has no layout, so no scrollIntoView; the grid calls it when a cell is
// selected or a search match becomes current.
Element.prototype.scrollIntoView = () => {};

function renderCell(value: unknown, pgType: string) {
  const onCellUpdate = vi.fn(async () => {});
  const columns: ColumnInfo[] = [
    { name: "id", pg_type: "INT4" },
    { name: "v", pg_type: pgType },
  ];
  render(
    <ToastProvider>
      <DataTable
        data={[{ id: 1, v: value }]}
        columnInfo={columns}
        isLoading={false}
        cellActions={{ onCellUpdate }}
      />
    </ToastProvider>,
  );
  return { onCellUpdate };
}

/** Open the cell editor on the `v` cell and return its textarea. */
async function openEditor(): Promise<HTMLTextAreaElement> {
  const cell = document.querySelector('td[data-cell-col="v"]');
  if (!cell) throw new Error("no cell rendered for column v");
  await userEvent.dblClick(cell);
  return (await screen.findByRole("textbox")) as HTMLTextAreaElement;
}

const saveButton = () => screen.getByRole("button", { name: /Save Value/ });

describe("DataTable cell editing", () => {
  it.each([
    ["an int array", [1, 2, null], "_INT4", "{1,2,NULL}"],
    [
      "a multi-dimensional array",
      [
        [1, 2],
        [3, 4],
      ],
      "INT4[]",
      "{{1,2},{3,4}}",
    ],
    [
      "a text array that needs quoting",
      ["a b", "", "NULL", 'q"u', null],
      "_TEXT",
      '{"a b","","NULL","q\\"u",NULL}',
    ],
    ["a jsonb array", [1, "x"], "JSONB", '[1,"x"]'],
    ["a jsonb object", { k: [1] }, "JSONB", '{"k":[1]}'],
    ["a boolean", true, "BOOL", "true"],
    ["NULL", null, "TEXT", ""],
    ["text", "hello", "TEXT", "hello"],
  ])(
    "opens %s as text PostgreSQL reads back",
    async (_, value, pgType, text) => {
      renderCell(value, pgType);
      expect((await openEditor()).value).toBe(text);
    },
  );

  it.each([
    ["an array", [1, 2], "_INT4"],
    ["a json value", { k: 1 }, "JSONB"],
    ["a boolean", false, "BOOL"],
    ["NULL", null, "INT4"],
  ])("doesn't write back %s that wasn't changed", async (_, value, pgType) => {
    const { onCellUpdate } = renderCell(value, pgType);
    await openEditor();
    await userEvent.click(saveButton());

    expect(onCellUpdate).not.toHaveBeenCalled();
  });

  it("sends an edited array as an array literal", async () => {
    const { onCellUpdate } = renderCell([1, 2], "_INT4");
    const editor = await openEditor();
    await userEvent.clear(editor);
    // `{` is a userEvent key-descriptor character; `{{` types a literal `{`.
    await userEvent.type(editor, "{{1,2,3}");
    await userEvent.click(saveButton());

    await waitFor(() =>
      expect(onCellUpdate).toHaveBeenCalledWith(
        { id: 1, v: [1, 2] },
        "v",
        "{1,2,3}",
      ),
    );
  });
});

describe("findMatches", () => {
  const rows = [
    { name: "Alice", tags: ["admin", "ops"], active: true, note: null },
    { name: "bob", tags: [], active: false, note: "ALICE's friend" },
  ];
  const cols = ["name", "tags", "active", "note"];

  it("matches cell text case-insensitively, in reading order", () => {
    expect(findMatches(rows, cols, "alice")).toEqual([
      { rowIndex: 0, columnId: "name" },
      { rowIndex: 1, columnId: "note" },
    ]);
  });

  it("searches values as the grid shows them", () => {
    expect(findMatches(rows, cols, "admin, ops")).toEqual([
      { rowIndex: 0, columnId: "tags" },
    ]);
    expect(findMatches(rows, cols, "true")).toEqual([
      { rowIndex: 0, columnId: "active" },
    ]);
    expect(findMatches(rows, cols, "null")).toEqual([
      { rowIndex: 0, columnId: "note" },
    ]);
  });

  it("only searches the given columns", () => {
    expect(findMatches(rows, ["name"], "alice")).toEqual([
      { rowIndex: 0, columnId: "name" },
    ]);
  });

  it("matches nothing for an empty query", () => {
    expect(findMatches(rows, cols, "")).toEqual([]);
  });
});

describe("DataTable find in results", () => {
  const columns: ColumnInfo[] = [
    { name: "id", pg_type: "INT4" },
    { name: "name", pg_type: "TEXT" },
  ];
  const data = [
    { id: 1, name: "apple" },
    { id: 2, name: "banana" },
    { id: 3, name: "pineapple" },
  ];

  function renderTable() {
    render(
      <ToastProvider>
        <DataTable data={data} columnInfo={columns} isLoading={false} />
      </ToastProvider>,
    );
  }

  const cell = (row: number, col: string) => {
    const el = document.querySelector(
      `td[data-cell-row="${row}"][data-cell-col="${col}"]`,
    );
    if (!el) throw new Error(`no cell at ${row}/${col}`);
    return el;
  };

  // CSS-module class names carry a prefix and suffix, so match on the name.
  const hasClass = (el: Element, test: (c: string) => boolean) =>
    Array.from(el.classList).some(test);
  const isActive = (el: Element) =>
    hasClass(el, (c) => c.includes("cellMatchActive"));
  const isMatch = (el: Element) =>
    hasClass(
      el,
      (c) => c.includes("cellMatch") && !c.includes("cellMatchActive"),
    );

  /** Focus the grid by clicking a cell, then press Ctrl+F. */
  async function openSearch() {
    await userEvent.click(cell(0, "id"));
    await userEvent.keyboard("{Control>}f{/Control}");
    return screen.getByRole("textbox", { name: "Find in results" });
  }

  it("opens on Ctrl+F in the grid and focuses the input", async () => {
    renderTable();
    const input = await openSearch();
    expect(document.activeElement).toBe(input);
  });

  it("opens on Cmd+F", async () => {
    renderTable();
    await userEvent.click(cell(0, "id"));
    await userEvent.keyboard("{Meta>}f{/Meta}");
    expect(document.activeElement).toBe(
      screen.getByRole("textbox", { name: "Find in results" }),
    );
  });

  it("ignores Ctrl+F outside the grid", async () => {
    renderTable();
    await userEvent.keyboard("{Control>}f{/Control}");
    expect(screen.queryByRole("search")).toBeNull();
  });

  it("highlights matches and steps through them, wrapping", async () => {
    renderTable();
    const input = await openSearch();
    await userEvent.type(input, "apple");

    const bar = screen.getByRole("search");
    await waitFor(() => expect(within(bar).getByText("1 of 2")).toBeTruthy());
    expect(isActive(cell(0, "name"))).toBe(true);
    expect(isMatch(cell(2, "name"))).toBe(true);
    expect(isMatch(cell(1, "name")) || isActive(cell(1, "name"))).toBe(false);

    await userEvent.keyboard("{Enter}");
    expect(within(bar).getByText("2 of 2")).toBeTruthy();
    expect(isActive(cell(2, "name"))).toBe(true);
    expect(isActive(cell(0, "name"))).toBe(false);

    await userEvent.keyboard("{Enter}");
    expect(within(bar).getByText("1 of 2")).toBeTruthy();

    await userEvent.keyboard("{Shift>}{Enter}{/Shift}");
    expect(within(bar).getByText("2 of 2")).toBeTruthy();

    await userEvent.click(
      screen.getByRole("button", { name: "Previous match" }),
    );
    expect(within(bar).getByText("1 of 2")).toBeTruthy();
  });

  it("says when nothing matches", async () => {
    renderTable();
    await userEvent.type(await openSearch(), "cherry");
    await waitFor(() => expect(screen.getByText("No results")).toBeTruthy());
    expect(
      (screen.getByRole("button", { name: "Next match" }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
  });

  it("closes on Escape, clears highlights and selects the current match", async () => {
    renderTable();
    await userEvent.type(await openSearch(), "banana");
    await waitFor(() => expect(isActive(cell(1, "name"))).toBe(true));

    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("search")).toBeNull();
    expect(isActive(cell(1, "name"))).toBe(false);
    expect(cell(1, "name").className).toContain("cellSelected");
  });

  it("keeps the query when reopened", async () => {
    renderTable();
    await userEvent.type(await openSearch(), "banana");
    await userEvent.keyboard("{Escape}");
    const input = await openSearch();
    expect((input as HTMLInputElement).value).toBe("banana");
  });
});
