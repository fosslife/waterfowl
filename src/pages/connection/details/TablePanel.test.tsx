import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { invoke } from "@tauri-apps/api/core";
import { ToastProvider } from "@context/ToastContext";
import { TabProvider, type TableTab } from "@context/TabContext";
import { TablePanel } from "./TablePanel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

// jsdom has no layout, so the real virtualizer renders no rows. Render them all.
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

Element.prototype.scrollIntoView = () => {};

const TAB: TableTab = {
  id: "t1",
  type: "table",
  title: "users",
  schema: "public",
  tableName: "users",
};

beforeEach(() => {
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case "get_table_data":
          return {
            rows: [{ id: 1, name: "ada" }],
            total_count: 1,
            columns: [
              { name: "id", pg_type: "INT4" },
              { name: "name", pg_type: "TEXT" },
            ],
          };
        case "get_table_structure":
          return { columns: [{ name: "id", is_primary_key: true }] };
        default:
          return { values: [] };
      }
    });
});

async function renderPanel(readOnly: boolean) {
  render(
    <ToastProvider>
      <TabProvider>
        <TablePanel connectionId="c1" tab={TAB} readOnly={readOnly} />
      </TabProvider>
    </ToastProvider>,
  );
  await screen.findByText("ada");
}

const nameCell = () => {
  const cell = document.querySelector('td[data-cell-col="name"]');
  if (!cell) throw new Error("no cell rendered for column name");
  return cell;
};

async function selectFirstRow() {
  const [, rowCheckbox] = screen.getAllByRole("checkbox");
  await userEvent.click(rowCheckbox);
}

describe("TablePanel on a writable connection", () => {
  it("edits cells and offers to delete rows", async () => {
    await renderPanel(false);

    await userEvent.dblClick(nameCell());
    expect(await screen.findByRole("textbox")).toBeTruthy();

    await selectFirstRow();
    expect(screen.getByRole("button", { name: /Delete Rows/ })).toBeTruthy();
  });
});

describe("TablePanel on a read-only connection", () => {
  it("doesn't edit cells or offer to delete rows", async () => {
    await renderPanel(true);

    await userEvent.dblClick(nameCell());
    expect(screen.queryByRole("textbox")).toBeNull();

    await selectFirstRow();
    expect(screen.queryByRole("button", { name: /Delete Rows/ })).toBeNull();
    // Copying still works: it changes nothing.
    expect(screen.getByRole("button", { name: /Copy Rows/ })).toBeTruthy();
  });
});
