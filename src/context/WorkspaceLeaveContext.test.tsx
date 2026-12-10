import { describe, expect, it } from "vitest";
import { useEffect } from "react";
import { render, renderHook, screen, act } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, useLocation } from "react-router-dom";
import {
  WorkspaceLeaveProvider,
  useWorkspaceLeave,
} from "./WorkspaceLeaveContext";

function Path() {
  return <output aria-label="path">{useLocation().pathname}</output>;
}

/** Stands in for a connection's workspace: reports `work` as open work. */
function Workspace({ work }: { work: string[] }) {
  const { leaveTo, registerOpenWorkCheck } = useWorkspaceLeave();
  useEffect(
    () => registerOpenWorkCheck(async () => work),
    [registerOpenWorkCheck, work],
  );
  return <button onClick={() => leaveTo("/")}>Go home</button>;
}

function renderWorkspace(work: string[]) {
  render(
    <MemoryRouter initialEntries={["/connection/a"]}>
      <WorkspaceLeaveProvider>
        <Workspace work={work} />
        <Path />
      </WorkspaceLeaveProvider>
    </MemoryRouter>,
  );
}

const path = () => screen.getByLabelText("path").textContent;

describe("WorkspaceLeaveProvider", () => {
  it("leaves at once when nothing would be lost", async () => {
    renderWorkspace([]);
    await userEvent.click(screen.getByText("Go home"));
    expect(path()).toBe("/");
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("asks first when leaving would roll back open work", async () => {
    renderWorkspace(["Query 1 has an open transaction."]);
    await userEvent.click(screen.getByText("Go home"));

    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent).toContain("Query 1 has an open transaction.");
    expect(dialog.textContent).toContain("rolls back any open transaction");
    expect(path()).toBe("/connection/a");
  });

  it("stays when the user says Stay", async () => {
    renderWorkspace(["Query 1 has an open transaction."]);
    await userEvent.click(screen.getByText("Go home"));
    await userEvent.click(await screen.findByText("Stay"));

    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(path()).toBe("/connection/a");
  });

  it("leaves when the user confirms", async () => {
    renderWorkspace(["Query 1 has an open transaction."]);
    await userEvent.click(screen.getByText("Go home"));
    await userEvent.click(await screen.findByText("Leave and roll back"));

    expect(screen.queryByRole("alertdialog")).toBeNull();
    expect(path()).toBe("/");
  });

  it("keeps a remounted workspace's check when the old one unregisters", async () => {
    const { result } = renderHook(() => useWorkspaceLeave(), {
      wrapper: ({ children }) => (
        <MemoryRouter>
          <WorkspaceLeaveProvider>{children}</WorkspaceLeaveProvider>
        </MemoryRouter>
      ),
    });

    const unregisterOld = result.current.registerOpenWorkCheck(async () => [
      "old",
    ]);
    const unregisterNew = result.current.registerOpenWorkCheck(async () => [
      "new",
    ]);
    // The old mount's cleanup runs after the new mount registered.
    unregisterOld();
    await act(async () => {
      expect(await result.current.findOpenWork()).toEqual(["new"]);
    });

    unregisterNew();
    await act(async () => {
      expect(await result.current.findOpenWork()).toEqual([]);
    });
  });
});
