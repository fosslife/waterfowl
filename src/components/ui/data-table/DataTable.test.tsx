import { describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ToastProvider } from "@context/ToastContext";
import { DataTable, type ColumnInfo } from "./DataTable";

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
