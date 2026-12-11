import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { ToastProvider } from "@context/ToastContext";
import { ConnectionsProvider } from "@context/ConnectionsContext";
import { ConnectionModal } from "./ConnectionModal";
import {
  getConnection,
  getConnections,
  saveConnection,
} from "@services/connections";
import type { StoredConnection } from "@services/connections";
import { getPasswordStorage, getSavedPassword } from "@services/secrets";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import { invoke } from "@tauri-apps/api/core";
import { trustHostKey } from "@services/ssh";

vi.mock("@services/connections", () => ({
  getConnections: vi.fn(),
  getConnection: vi.fn(),
  saveConnection: vi.fn(),
  deleteConnection: vi.fn(),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

vi.mock("@services/ssh", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@services/ssh")>()),
  trustHostKey: vi.fn(),
}));

vi.mock("@services/secrets", () => ({
  getSavedPassword: vi.fn(),
  getPasswordStorage: vi.fn(),
}));

const SAVED: StoredConnection = {
  id: "c1",
  name: "Prod",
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
};

const OPEN_WORK = "Query 1 has an open transaction.";

beforeEach(() => {
  vi.mocked(getConnections).mockResolvedValue([SAVED]);
  vi.mocked(getConnection).mockResolvedValue(SAVED);
  vi.mocked(saveConnection).mockResolvedValue("c1");
  vi.mocked(getSavedPassword).mockReset().mockResolvedValue("secret");
  vi.mocked(getPasswordStorage).mockResolvedValue({ kind: "keychain" });
});

function renderModal({
  open = true,
  work = [OPEN_WORK],
}: { open?: boolean; work?: string[] } = {}) {
  const findOpenWork = vi.fn(async () => work);
  const onSaved = vi.fn();
  const onClose = vi.fn();
  render(
    <ToastProvider>
      <ConnectionsProvider>
        <ConnectionModal
          mode={{ kind: "edit", id: "c1" }}
          isOpenInWorkspace={open}
          findOpenWork={findOpenWork}
          onClose={onClose}
          onSaved={onSaved}
        />
      </ConnectionsProvider>
    </ToastProvider>,
  );
  return { findOpenWork, onSaved, onClose };
}

async function renderEdit(options: { open?: boolean; work?: string[] } = {}) {
  const handlers = renderModal(options);
  // The form appears once the saved connection has loaded.
  await screen.findByDisplayValue("db.local");
  return handlers;
}

async function retype(label: string, value: string) {
  const input = screen.getByLabelText(label);
  await userEvent.clear(input);
  await userEvent.type(input, value);
}

const save = (name: string | RegExp) =>
  userEvent.click(screen.getByRole("button", { name }));

describe("ConnectionModal when editing", () => {
  it("warns before a save that would reconnect and roll back open work", async () => {
    const { findOpenWork, onSaved } = await renderEdit();
    await retype("Host", "db2.local");
    await save("Save Changes");

    expect(findOpenWork).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(new RegExp(OPEN_WORK))).toBeTruthy();
    expect(saveConnection).not.toHaveBeenCalled();
    expect(onSaved).not.toHaveBeenCalled();
    expect(
      screen.getByRole("button", { name: "Save and reconnect" }),
    ).toBeTruthy();
  });

  it("saves and reconnects once the warning is accepted", async () => {
    const { onSaved, onClose } = await renderEdit();
    await retype("Host", "db2.local");
    await save("Save Changes");
    await screen.findByText("Save and reconnect");
    await save("Save and reconnect");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({ id: "c1", host: "db2.local" }),
    );
    expect(onClose).toHaveBeenCalled();
  });

  it("asks again if the form changes after the warning", async () => {
    const { findOpenWork } = await renderEdit();
    await retype("Host", "db2.local");
    await save("Save Changes");
    await screen.findByText("Save and reconnect");

    await retype("Port", "5433");
    expect(screen.queryByText(new RegExp(OPEN_WORK))).toBeNull();
    await save("Save Changes");

    await waitFor(() => expect(findOpenWork).toHaveBeenCalledTimes(2));
    expect(saveConnection).not.toHaveBeenCalled();
  });

  it("saves without asking when only the name changes", async () => {
    const { findOpenWork, onSaved } = await renderEdit();
    await retype("Connection Name (Alias)", "Production");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", false));
    expect(findOpenWork).not.toHaveBeenCalled();
  });

  it("saves without asking when there is no open work", async () => {
    const { onSaved } = await renderEdit({ work: [] });
    await retype("Host", "db2.local");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
  });

  it("doesn't ask when the connection isn't open", async () => {
    const { findOpenWork, onSaved } = await renderEdit({ open: false });
    await retype("Password", "new-secret");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
    expect(findOpenWork).not.toHaveBeenCalled();
  });
});

describe("ConnectionModal and the saved password", () => {
  const passwordField = () =>
    screen.getByLabelText("Password") as HTMLInputElement;

  it("fills in the password from the keychain", async () => {
    await renderEdit();
    expect(getSavedPassword).toHaveBeenCalledWith("c1");
    expect(passwordField().value).toBe("secret");
  });

  it("uses a password not yet moved out of the database", async () => {
    vi.mocked(getConnection).mockResolvedValue({
      ...SAVED,
      password: "legacy",
    });
    await renderEdit();
    expect(getSavedPassword).not.toHaveBeenCalled();
    expect(passwordField().value).toBe("legacy");
  });

  it("sends the unchanged password back when saving", async () => {
    const { onSaved } = await renderEdit();
    await retype("Connection Name (Alias)", "Production");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", false));
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({ id: "c1", password: "secret" }),
    );
  });

  it("closes instead of showing a blank password the keychain wouldn't give", async () => {
    vi.mocked(getSavedPassword).mockRejectedValue(
      "Couldn't use the system keychain: locked",
    );
    const { onClose } = renderModal();

    await waitFor(() => expect(onClose).toHaveBeenCalled());
    expect(
      await screen.findByText(/Couldn't use the system keychain: locked/),
    ).toBeTruthy();
    expect(saveConnection).not.toHaveBeenCalled();
  });
});

describe("ConnectionModal without a system keychain", () => {
  it("says where passwords go and that the file isn't encrypted", async () => {
    vi.mocked(getPasswordStorage).mockResolvedValue({
      kind: "file",
      path: "/home/me/.config/com.fosslife.waterfowl/passwords.json",
    });
    await renderEdit();

    expect(
      await screen.findByText(
        "/home/me/.config/com.fosslife.waterfowl/passwords.json",
      ),
    ).toBeTruthy();
    expect(screen.getByText(/It isn't encrypted/)).toBeTruthy();
  });

  it("says nothing when passwords go in the keychain", async () => {
    await renderEdit();
    await waitFor(() => expect(getPasswordStorage).toHaveBeenCalled());
    expect(screen.queryByText(/No system keychain/)).toBeNull();
  });
});

describe("ConnectionModal TLS settings", () => {
  const CA_LABEL = "CA Certificate File (optional)";
  const chooseMode = (mode: string) =>
    userEvent.selectOptions(screen.getByLabelText("TLS Mode"), mode);

  it("asks for a CA file only in the verifying modes", async () => {
    await renderEdit();
    expect((screen.getByLabelText("TLS Mode") as HTMLSelectElement).value).toBe(
      "prefer",
    );
    expect(screen.queryByLabelText(CA_LABEL)).toBeNull();

    await chooseMode("require");
    expect(screen.queryByLabelText(CA_LABEL)).toBeNull();
    await chooseMode("verify-ca");
    expect(screen.getByLabelText(CA_LABEL)).toBeTruthy();
    await chooseMode("verify-full");
    expect(screen.getByLabelText(CA_LABEL)).toBeTruthy();
  });

  it("reconnects when the TLS mode changes", async () => {
    const { findOpenWork } = await renderEdit();
    await chooseMode("verify-full");
    await save("Save Changes");

    expect(findOpenWork).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(new RegExp(OPEN_WORK))).toBeTruthy();
  });

  it("saves the mode and the CA file", async () => {
    const { onSaved } = await renderEdit({ open: false });
    await chooseMode("verify-ca");
    await userEvent.type(screen.getByLabelText(CA_LABEL), " /certs/ca.pem ");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({
        ssl_mode: "verify-ca",
        ssl_root_cert: "/certs/ca.pem",
      }),
    );
  });

  it("fills in the CA file chosen in the file dialog", async () => {
    vi.mocked(openFileDialog).mockResolvedValue("/Users/me/rds-ca.pem");
    await renderEdit();
    await chooseMode("verify-full");
    await userEvent.click(screen.getByRole("button", { name: /Browse/ }));

    await waitFor(() =>
      expect((screen.getByLabelText(CA_LABEL) as HTMLInputElement).value).toBe(
        "/Users/me/rds-ca.pem",
      ),
    );
  });

  it("doesn't keep a CA file the mode wouldn't use", async () => {
    vi.mocked(getConnection).mockResolvedValue({
      ...SAVED,
      ssl_mode: "verify-full",
      ssl_root_cert: "/certs/ca.pem",
    });
    const { onSaved } = await renderEdit({ open: false });
    expect((screen.getByLabelText(CA_LABEL) as HTMLInputElement).value).toBe(
      "/certs/ca.pem",
    );

    await chooseMode("require");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({ ssl_mode: "require", ssl_root_cert: null }),
    );
  });

  it("has no TLS settings for a Unix socket", async () => {
    await renderEdit();
    await retype("Host", "/var/run/postgresql");
    expect(screen.queryByLabelText("TLS Mode")).toBeNull();
    expect(screen.getByText(/don't use TLS/)).toBeTruthy();
  });
});

describe("ConnectionModal and read-only mode", () => {
  const checkbox = () =>
    screen.getByRole("checkbox", { name: "Read-only" }) as HTMLInputElement;

  it("shows the saved setting", async () => {
    vi.mocked(getConnection).mockResolvedValue({ ...SAVED, read_only: true });
    await renderEdit();
    expect(checkbox().checked).toBe(true);
  });

  it("saves it and reconnects, since the server enforces it per session", async () => {
    const { onSaved } = await renderEdit({ open: false });
    await userEvent.click(checkbox());
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({ read_only: true }),
    );
  });

  it("warns before turning it on rolls back open work", async () => {
    const { findOpenWork } = await renderEdit();
    await userEvent.click(checkbox());
    await save("Save Changes");

    expect(findOpenWork).toHaveBeenCalledTimes(1);
    expect(await screen.findByText(new RegExp(OPEN_WORK))).toBeTruthy();
    expect(saveConnection).not.toHaveBeenCalled();
  });
});

describe("ConnectionModal and SSH tunnels", () => {
  const TUNNELED: StoredConnection = {
    ...SAVED,
    ssh_enabled: true,
    ssh_host: "bastion.example.com",
    ssh_port: "22",
    ssh_user: "me",
    ssh_auth: "password",
    ssh_key_path: null,
  };
  const HOST_KEY = {
    host: "bastion.example.com",
    port: 22,
    fingerprint: "SHA256:k3yF1ngerpr1nt",
    key: "ssh-ed25519 AAAA",
  };

  it("loads the tunnel and its password, filed apart", async () => {
    vi.mocked(getConnection).mockResolvedValue(TUNNELED);
    vi.mocked(getSavedPassword).mockImplementation(async (_id, kind) =>
      kind === "ssh" ? "tunnel-pw" : "secret",
    );
    await renderEdit();

    expect(getSavedPassword).toHaveBeenCalledWith("c1", "ssh");
    expect((screen.getByLabelText("SSH Host") as HTMLInputElement).value).toBe(
      "bastion.example.com",
    );
    expect(
      (screen.getByLabelText("SSH Password") as HTMLInputElement).value,
    ).toBe("tunnel-pw");
  });

  it("saves a new tunnel and reconnects", async () => {
    const { onSaved } = await renderEdit({ open: false });
    expect(screen.queryByLabelText("SSH Host")).toBeNull();

    await userEvent.click(
      screen.getByRole("checkbox", { name: "Connect through an SSH server" }),
    );
    await userEvent.type(screen.getByLabelText("SSH Host"), "bastion");
    await userEvent.type(screen.getByLabelText("SSH User"), "me");
    await userEvent.selectOptions(screen.getByLabelText("Log In With"), "key");
    await userEvent.type(screen.getByLabelText("Private Key File"), "~/k");
    await save("Save Changes");

    await waitFor(() => expect(onSaved).toHaveBeenCalledWith("c1", true));
    expect(saveConnection).toHaveBeenCalledWith(
      expect.objectContaining({
        ssh_enabled: true,
        ssh_host: "bastion",
        ssh_port: "22",
        ssh_user: "me",
        ssh_auth: "key",
        ssh_key_path: "~/k",
        ssh_secret: "",
      }),
    );
  });

  it("offers to trust an unknown host key, then tests again", async () => {
    vi.mocked(getConnection).mockResolvedValue(TUNNELED);
    vi.mocked(invoke)
      .mockReset()
      .mockRejectedValueOnce({ unknown_host_key: HOST_KEY })
      .mockResolvedValueOnce("Connection successful");
    await renderEdit();

    await userEvent.click(
      screen.getByRole("button", { name: /Test Connection/ }),
    );
    expect(await screen.findByText(HOST_KEY.fingerprint)).toBeTruthy();
    expect(invoke).toHaveBeenCalledWith("test_connection", {
      connection: expect.objectContaining({
        ssh: expect.objectContaining({
          host: "bastion.example.com",
          auth: "password",
          secret: "secret",
        }),
      }),
    });

    await userEvent.click(
      screen.getByRole("button", { name: "Trust and test again" }),
    );
    await waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
    expect(trustHostKey).toHaveBeenCalledWith(HOST_KEY);
    await waitFor(() =>
      expect(screen.queryByText(HOST_KEY.fingerprint)).toBeNull(),
    );
  });
});
