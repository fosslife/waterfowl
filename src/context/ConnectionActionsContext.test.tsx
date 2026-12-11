import { beforeEach, describe, expect, it, vi } from "vitest";
import { useEffect } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, useLocation } from "react-router-dom";
import { ToastProvider } from "./ToastContext";
import { ConnectionsProvider } from "./ConnectionsContext";
import {
  WorkspaceLeaveProvider,
  useWorkspaceLeave,
} from "./WorkspaceLeaveContext";
import {
  ConnectionActionsProvider,
  useConnectionActions,
} from "./ConnectionActionsContext";
import { deleteConnection, getConnections } from "@services/connections";
import type { StoredConnection } from "@services/connections";
import { closeLive } from "@services/liveConnection";

vi.mock("@services/connections", () => ({
  getConnections: vi.fn(),
  getConnection: vi.fn(),
  saveConnection: vi.fn(),
  deleteConnection: vi.fn(),
}));
vi.mock("@services/liveConnection", () => ({ closeLive: vi.fn() }));

const stored = (id: string, name: string): StoredConnection => ({
  id,
  name,
  host: "db.local",
  port: "5432",
  username: "postgres",
  password: null,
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
  created_at: "2026-01-01T00:00:00Z",
  updated_at: "2026-01-01T00:00:00Z",
});

/** Order the backend saw things in. */
let calls: string[];

beforeEach(() => {
  calls = [];
  vi.mocked(getConnections).mockResolvedValue([
    stored("a", "Alpha"),
    stored("b", "Beta"),
  ]);
  vi.mocked(closeLive).mockImplementation(async (id) => {
    calls.push(`close ${id}`);
  });
  vi.mocked(deleteConnection).mockImplementation(async (id) => {
    calls.push(`delete ${id}`);
  });
});

function Path() {
  return <output aria-label="path">{useLocation().pathname}</output>;
}

/** The open workspace, reporting `work`, with a delete button per connection. */
function Workspace({ work }: { work: string[] }) {
  const { registerOpenWorkCheck } = useWorkspaceLeave();
  const { requestDeleteConnection } = useConnectionActions();
  useEffect(
    () => registerOpenWorkCheck(async () => work),
    [registerOpenWorkCheck, work],
  );
  return (
    <>
      <button onClick={() => requestDeleteConnection("a")}>Delete a</button>
      <button onClick={() => requestDeleteConnection("b")}>Delete b</button>
    </>
  );
}

async function renderAt(path: string, work: string[]) {
  render(
    <MemoryRouter initialEntries={[path]}>
      <ToastProvider>
        <ConnectionsProvider>
          <WorkspaceLeaveProvider>
            <ConnectionActionsProvider>
              <Workspace work={work} />
              <Path />
            </ConnectionActionsProvider>
          </WorkspaceLeaveProvider>
        </ConnectionsProvider>
      </ToastProvider>
    </MemoryRouter>,
  );
  // Connections load asynchronously; deleting needs them.
  await waitFor(() => expect(getConnections).toHaveBeenCalled());
}

const OPEN_WORK = "Query 1 has an open transaction.";

describe("deleting a connection", () => {
  it("doesn't warn about work on a connection that isn't open", async () => {
    await renderAt("/connection/a", [OPEN_WORK]);
    await userEvent.click(screen.getByText("Delete b"));

    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toContain('"Beta"');
    expect(dialog.textContent).not.toContain(OPEN_WORK);
    expect(screen.getByRole("button", { name: "Delete" })).toBeTruthy();
  });

  it("warns that deleting the open connection rolls back its work", async () => {
    await renderAt("/connection/a", [OPEN_WORK]);
    await userEvent.click(screen.getByText("Delete a"));

    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toContain(OPEN_WORK);
    expect(dialog.textContent).toContain("rolls back any open transaction");
    expect(
      screen.getByRole("button", { name: "Delete and roll back" }),
    ).toBeTruthy();
  });

  it("doesn't warn when the open connection has nothing to lose", async () => {
    await renderAt("/connection/a", []);
    await userEvent.click(screen.getByText("Delete a"));

    await screen.findByRole("alertdialog");
    expect(screen.getByRole("button", { name: "Delete" })).toBeTruthy();
  });

  it("leaves the workspace, closes, then deletes", async () => {
    await renderAt("/connection/a", [OPEN_WORK]);
    await userEvent.click(screen.getByText("Delete a"));
    await userEvent.click(
      await screen.findByRole("button", { name: "Delete and roll back" }),
    );

    await waitFor(() => expect(calls).toEqual(["close a", "delete a"]));
    expect(screen.getByLabelText("path").textContent).toBe("/");
    expect(await screen.findByText('Deleted "Alpha"')).toBeTruthy();
  });

  it("does nothing when cancelled", async () => {
    await renderAt("/connection/a", [OPEN_WORK]);
    await userEvent.click(screen.getByText("Delete a"));
    // By text: the dialog's close icon is also titled "Cancel".
    await userEvent.click(await screen.findByText("Cancel"));

    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(calls).toEqual([]);
    expect(screen.getByLabelText("path").textContent).toBe("/connection/a");
  });
});
