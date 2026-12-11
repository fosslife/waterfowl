import { useState, useEffect, useCallback } from "react";
import { createPortal } from "react-dom";
import { invoke } from "@tauri-apps/api/core";
import { open as openFileDialog } from "@tauri-apps/plugin-dialog";
import {
  Database,
  Server,
  Key,
  Zap,
  X,
  Plus,
  Pencil,
  Copy,
  Info,
  AlertTriangle,
  ShieldCheck,
  FolderOpen,
  Network,
  Fingerprint,
} from "lucide-react";
import { Button } from "@components/ui/button/Button";
import { Input } from "@components/ui/input/Input";
import { FormSkeleton } from "@components/ui/skeleton/Skeleton";
import { useConnections } from "@context/ConnectionsContext";
import { useToast } from "@context/ToastContext";
import {
  saveConnection,
  getConnection,
  StoredConnection,
  type SslMode,
  type SshAuth,
} from "@services/connections";
import {
  getPasswordStorage,
  getSavedPassword,
  type PasswordStorage,
} from "@services/secrets";
import {
  connectErrorMessage,
  trustHostKey,
  unknownHostKey,
  type UnknownHostKey,
} from "@services/ssh";
import styles from "./ConnectionModal.module.css";

export type ConnectionModalMode =
  | { kind: "new" }
  | { kind: "edit"; id: string }
  | { kind: "duplicate"; id: string };

interface FormData {
  name: string;
  host: string;
  port: string;
  user: string;
  password: string;
  database: string;
  driver: string;
  default_schema: string;
  ssl_mode: SslMode;
  ssl_root_cert: string;
  read_only: boolean;
  ssh_enabled: boolean;
  ssh_host: string;
  ssh_port: string;
  ssh_user: string;
  ssh_auth: SshAuth;
  ssh_key_path: string;
  /** The SSH password, or the key's passphrase. */
  ssh_secret: string;
}

const SSL_MODES: { value: SslMode; label: string; hint: string }[] = [
  {
    value: "disable",
    label: "Disable",
    hint: "Never encrypts. Only for servers on this machine or a network you trust.",
  },
  {
    value: "prefer",
    label: "Prefer",
    hint: "Encrypts if the server offers TLS, and silently connects without it if not. The certificate isn't checked.",
  },
  {
    value: "require",
    label: "Require",
    hint: "Always encrypts, but accepts any certificate, so it can't tell the real server from an impostor.",
  },
  {
    value: "verify-ca",
    label: "Verify CA",
    hint: "Always encrypts, and the certificate must be signed by a trusted CA.",
  },
  {
    value: "verify-full",
    label: "Verify Full",
    hint: "Always encrypts, the certificate must be signed by a trusted CA, and it must name this host. The safest.",
  },
];

const SSH_AUTHS: { value: SshAuth; label: string }[] = [
  { value: "password", label: "Password" },
  { value: "key", label: "Private key file" },
  { value: "agent", label: "SSH agent" },
];

const verifies = (mode: SslMode) =>
  mode === "verify-ca" || mode === "verify-full";

/** A Unix socket directory, where TLS doesn't apply. */
const isSocket = (host: string) => host.trim().startsWith("/");

const INITIAL_FORM_DATA: FormData = {
  name: "My Postgres",
  host: "localhost",
  port: "5432",
  user: "postgres",
  password: "",
  database: "postgres",
  driver: "postgres",
  default_schema: "public",
  ssl_mode: "prefer",
  ssl_root_cert: "",
  read_only: false,
  ssh_enabled: false,
  ssh_host: "",
  ssh_port: "22",
  ssh_user: "",
  ssh_auth: "password",
  ssh_key_path: "",
  ssh_secret: "",
};

function fromStored(
  conn: StoredConnection,
  password: string | null,
  sshSecret: string | null,
): FormData {
  return {
    name: conn.name,
    host: conn.host,
    port: conn.port,
    user: conn.username,
    password: password ?? "",
    database: conn.database_name,
    driver: conn.driver,
    default_schema: conn.default_schema || "public",
    ssl_mode: conn.ssl_mode || "prefer",
    ssl_root_cert: conn.ssl_root_cert ?? "",
    read_only: conn.read_only,
    ssh_enabled: conn.ssh_enabled,
    ssh_host: conn.ssh_host,
    ssh_port: conn.ssh_port || "22",
    ssh_user: conn.ssh_user,
    ssh_auth: conn.ssh_auth || "password",
    ssh_key_path: conn.ssh_key_path ?? "",
    ssh_secret: sshSecret ?? "",
  };
}

/** Whether the SSH secret field means anything for these settings. */
const usesSshSecret = (f: FormData) => f.ssh_enabled && f.ssh_auth !== "agent";

/** The tunnel as the backend takes it, or `null` without one. */
function sshConfig(f: FormData) {
  if (!f.ssh_enabled) return null;
  return {
    host: f.ssh_host,
    port: f.ssh_port,
    user: f.ssh_user,
    auth: f.ssh_auth,
    key_path: f.ssh_auth === "key" ? f.ssh_key_path.trim() || null : null,
    secret: usesSshSecret(f) ? f.ssh_secret || null : null,
  };
}

/**
 * Whether two configurations reach the server differently, or start their
 * sessions differently. The name and the default schema don't count: neither
 * affects an established connection.
 */
function endpointChanged(a: FormData, b: FormData): boolean {
  return (
    a.host !== b.host ||
    a.port !== b.port ||
    a.user !== b.user ||
    a.password !== b.password ||
    a.database !== b.database ||
    a.driver !== b.driver ||
    a.ssl_mode !== b.ssl_mode ||
    a.ssl_root_cert !== b.ssl_root_cert ||
    a.read_only !== b.read_only ||
    JSON.stringify(sshConfig(a)) !== JSON.stringify(sshConfig(b))
  );
}

const COPY: Record<
  ConnectionModalMode["kind"],
  { title: string; subtitle: string; submit: string; saved: string }
> = {
  new: {
    title: "New Connection",
    subtitle: "Configure a new PostgreSQL database connection",
    submit: "Save Connection",
    saved: "Connection saved",
  },
  edit: {
    title: "Edit Connection",
    subtitle: "Change how this connection reaches its database",
    submit: "Save Changes",
    saved: "Connection updated",
  },
  duplicate: {
    title: "Duplicate Connection",
    subtitle: "Save a copy of this connection under a new name",
    submit: "Save Copy",
    saved: "Connection duplicated",
  },
};

const HEADER_ICON = {
  new: Plus,
  edit: Pencil,
  duplicate: Copy,
} as const;

interface ConnectionModalProps {
  /** What the modal is doing; `null` means it is closed. */
  mode: ConnectionModalMode | null;
  /**
   * The connection being edited is open in the workspace right now, so
   * changing how it reaches the server will reconnect it.
   */
  isOpenInWorkspace: boolean;
  /**
   * What closing the open workspace's connection would roll back. Asked
   * before a save that would reconnect it.
   */
  findOpenWork: () => Promise<string[]>;
  onClose: () => void;
  /**
   * Called after a successful save. `reconnect` is true when an existing
   * connection's endpoint or credentials changed, so any live connection
   * built from the old settings is now stale.
   */
  onSaved: (id: string, reconnect: boolean) => void;
}

export function ConnectionModal({
  mode,
  isOpenInWorkspace,
  findOpenWork,
  onClose,
  onSaved,
}: ConnectionModalProps) {
  const { refreshConnections } = useConnections();
  const toast = useToast();
  const [formData, setFormData] = useState<FormData>({ ...INITIAL_FORM_DATA });
  // The saved settings an edit started from, to tell whether saving changes
  // anything a live connection depends on.
  const [original, setOriginal] = useState<FormData | null>(null);
  const [isFetching, setIsFetching] = useState(false);
  const [isLoading, setIsLoading] = useState(false);
  const [isTesting, setIsTesting] = useState(false);
  // Set when saving would reconnect the open workspace and roll back the
  // work listed. The next save goes ahead; changing the form asks again.
  const [reconnectWarning, setReconnectWarning] = useState<string[] | null>(
    null,
  );
  const [passwordStorage, setPasswordStorage] =
    useState<PasswordStorage | null>(null);
  // An SSH server Test Connection met whose host key isn't trusted yet.
  const [hostKey, setHostKey] = useState<UnknownHostKey | null>(null);

  const isOpen = mode !== null;
  const kind = mode?.kind;
  const sourceId = mode && mode.kind !== "new" ? mode.id : null;

  useEffect(() => {
    if (!isOpen) return;
    setIsLoading(false);
    setIsTesting(false);
    setOriginal(null);
    setReconnectWarning(null);
    setHostKey(null);

    if (!sourceId) {
      setFormData({ ...INITIAL_FORM_DATA });
      setIsFetching(false);
      return;
    }

    let cancelled = false;
    setIsFetching(true);
    getConnection(sourceId)
      .then(async (conn) => {
        if (cancelled) return;
        if (!conn) {
          toast.error("That connection no longer exists");
          onClose();
          return;
        }
        // The password is in the system keychain, unless it is one an
        // earlier version saved that hasn't been moved there yet. If the
        // keychain can't be read this fails, rather than showing a blank
        // password that saving would write back over the real one.
        const password = conn.password ?? (await getSavedPassword(conn.id));
        const sshSecret =
          conn.ssh_enabled && conn.ssh_auth !== "agent"
            ? await getSavedPassword(conn.id, "ssh")
            : null;
        if (cancelled) return;
        const loaded = fromStored(conn, password, sshSecret);
        if (kind === "duplicate") {
          setFormData({ ...loaded, name: `${loaded.name} (copy)` });
        } else {
          setFormData(loaded);
          setOriginal(loaded);
        }
      })
      .catch((e) => {
        if (cancelled) return;
        console.error("Failed to load connection:", e);
        toast.error(`Failed to load connection: ${e}`);
        onClose();
      })
      .finally(() => {
        if (!cancelled) setIsFetching(false);
      });

    return () => {
      cancelled = true;
    };
    // toast and onClose are stable; reloading only when the target changes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isOpen, kind, sourceId]);

  // Only to explain where a password goes when there is no keychain; if
  // asking fails, saving will report the real problem.
  useEffect(() => {
    if (!isOpen) return;
    let cancelled = false;
    getPasswordStorage()
      .then((storage) => {
        if (!cancelled) setPasswordStorage(storage);
      })
      .catch((e) => console.error("Failed to check password storage:", e));
    return () => {
      cancelled = true;
    };
  }, [isOpen]);

  const busy = isLoading || isTesting || isFetching;

  const handleEscape = useCallback(
    (e: KeyboardEvent) => {
      if (e.key === "Escape" && !isLoading && !isTesting) onClose();
    },
    [onClose, isLoading, isTesting],
  );

  useEffect(() => {
    if (!isOpen) return;
    window.addEventListener("keydown", handleEscape);
    return () => window.removeEventListener("keydown", handleEscape);
  }, [isOpen, handleEscape]);

  if (!mode) return null;

  const copy = COPY[mode.kind];
  const HeaderIcon = HEADER_ICON[mode.kind];

  const handleChange = (
    e: React.ChangeEvent<HTMLInputElement | HTMLSelectElement>,
  ) => {
    setFormData((prev) => ({ ...prev, [e.target.id]: e.target.value }));
    setReconnectWarning(null);
    setHostKey(null);
  };

  const setChecked =
    (field: "read_only" | "ssh_enabled") =>
    (e: React.ChangeEvent<HTMLInputElement>) => {
      const checked = e.target.checked;
      setFormData((prev) => ({ ...prev, [field]: checked }));
      setReconnectWarning(null);
      setHostKey(null);
    };

  const chooseFile = async (
    title: string,
    field: "ssl_root_cert" | "ssh_key_path",
  ) => {
    try {
      const path = await openFileDialog({
        title,
        multiple: false,
        directory: false,
      });
      if (typeof path === "string") {
        setFormData((prev) => ({ ...prev, [field]: path }));
        setReconnectWarning(null);
      }
    } catch (e) {
      console.error("Failed to choose a file:", e);
      toast.error(`Couldn't open the file chooser: ${e}`);
    }
  };

  // The CA file only means something to the verifying modes; don't keep one
  // the connection wouldn't use.
  const tls = {
    ssl_mode: formData.ssl_mode,
    ssl_root_cert: verifies(formData.ssl_mode)
      ? formData.ssl_root_cert.trim() || null
      : null,
  };
  const modeHint = SSL_MODES.find((m) => m.value === formData.ssl_mode)?.hint;

  const handleTestConnection = async () => {
    setIsTesting(true);
    setHostKey(null);
    try {
      await invoke("test_connection", {
        connection: {
          name: formData.name,
          host: formData.host,
          port: formData.port,
          user: formData.user,
          password: formData.password || null,
          database: formData.database,
          driver: formData.driver,
          default_schema: formData.default_schema,
          ...tls,
          // Starting read-only is a startup option some poolers refuse, so
          // test it too.
          read_only: formData.read_only,
          ssh: sshConfig(formData),
        },
      });
      toast.success(
        `Successfully connected to ${formData.host}:${formData.port}/${formData.database}`,
      );
    } catch (error: unknown) {
      const key = unknownHostKey(error);
      if (key) {
        setHostKey(key);
      } else {
        toast.error(`Connection failed: ${connectErrorMessage(error)}`);
      }
    } finally {
      setIsTesting(false);
    }
  };

  const trustAndTest = async () => {
    if (!hostKey) return;
    try {
      await trustHostKey(hostKey);
    } catch (e) {
      toast.error(`Couldn't trust the host key: ${e}`);
      return;
    }
    await handleTestConnection();
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    setIsLoading(true);
    const reconnect =
      mode.kind === "edit" &&
      original !== null &&
      endpointChanged(original, formData);
    try {
      if (reconnect && isOpenInWorkspace && reconnectWarning === null) {
        const openWork = await findOpenWork();
        if (openWork.length > 0) {
          setReconnectWarning(openWork);
          return;
        }
      }
      const id = await saveConnection({
        id: mode.kind === "edit" ? mode.id : undefined,
        name: formData.name,
        host: formData.host,
        port: formData.port,
        username: formData.user,
        password: formData.password || null,
        database_name: formData.database,
        driver: formData.driver,
        default_schema: formData.default_schema,
        ...tls,
        read_only: formData.read_only,
        ssh_enabled: formData.ssh_enabled,
        ssh_host: formData.ssh_host.trim(),
        ssh_port: formData.ssh_port.trim(),
        ssh_user: formData.ssh_user.trim(),
        ssh_auth: formData.ssh_auth,
        ssh_key_path: sshConfig(formData)?.key_path ?? null,
        ssh_secret: usesSshSecret(formData) ? formData.ssh_secret : null,
      });
      await refreshConnections();
      toast.success(copy.saved);
      onSaved(id, reconnect);
      onClose();
    } catch (error: any) {
      console.error("Failed to save connection:", error);
      toast.error(`Failed to save connection: ${error}`);
    } finally {
      setIsLoading(false);
    }
  };

  return createPortal(
    <div
      className={styles.overlay}
      onClick={() => {
        if (!isLoading && !isTesting) onClose();
      }}
    >
      <div
        className={styles.modal}
        onClick={(e) => e.stopPropagation()}
        role="dialog"
        aria-labelledby="connection-modal-title"
      >
        <div className={styles.header}>
          <div className={styles.headerIcon}>
            <HeaderIcon size={16} />
          </div>
          <div className={styles.titleGroup}>
            <h2 id="connection-modal-title" className={styles.title}>
              {copy.title}
            </h2>
            <p className={styles.subtitle}>{copy.subtitle}</p>
          </div>
          <button
            className={styles.closeBtn}
            onClick={onClose}
            disabled={isLoading || isTesting}
            title="Close"
          >
            <X size={16} />
          </button>
        </div>

        <div className={styles.body}>
          {isFetching ? (
            <FormSkeleton fields={6} />
          ) : (
            <form
              id="connection-form"
              onSubmit={handleSubmit}
              className={styles.form}
            >
              {reconnectWarning ? (
                <div className={styles.notice} data-variant="warning">
                  <AlertTriangle size={14} className={styles.noticeIcon} />
                  <span>
                    {reconnectWarning.join(" ")} Saving reconnects with the new
                    settings, which rolls back any open transaction.
                  </span>
                </div>
              ) : (
                mode.kind === "edit" &&
                isOpenInWorkspace && (
                  <div className={styles.notice}>
                    <Info size={14} className={styles.noticeIcon} />
                    <span>
                      This connection is open. Changing anything but its name or
                      default schema reconnects it when you save: open tabs
                      close and any uncommitted transaction is rolled back.
                    </span>
                  </div>
                )
              )}

              <div className={styles.card}>
                <div className={styles.cardHeader}>
                  <div className={styles.cardIconWrapper}>
                    <Database size={14} className={styles.cardIcon} />
                  </div>
                  <h3 className={styles.cardTitle}>General Info</h3>
                </div>
                <Input
                  id="name"
                  label="Connection Name (Alias)"
                  placeholder="e.g. Production DB"
                  value={formData.name}
                  autoComplete="off"
                  autoFocus
                  onChange={handleChange}
                />
              </div>

              <div className={styles.card}>
                <div className={styles.cardHeader}>
                  <div className={styles.cardIconWrapper}>
                    <Server size={14} className={styles.cardIcon} />
                  </div>
                  <h3 className={styles.cardTitle}>Server Connection</h3>
                </div>
                <div className={styles.gridTwoThird}>
                  <Input
                    id="host"
                    label="Host"
                    placeholder="localhost"
                    value={formData.host}
                    onChange={handleChange}
                  />
                  <Input
                    id="port"
                    label="Port"
                    placeholder="5432"
                    value={formData.port}
                    onChange={handleChange}
                  />
                </div>
                <div className={styles.gridHalf}>
                  <Input
                    id="database"
                    label="Database Name"
                    placeholder="postgres"
                    autoComplete="off"
                    value={formData.database}
                    onChange={handleChange}
                  />
                  <Input
                    id="default_schema"
                    label="Default Schema"
                    placeholder="public"
                    autoComplete="off"
                    value={formData.default_schema}
                    onChange={handleChange}
                  />
                </div>
              </div>

              <div className={styles.card}>
                <div className={styles.cardHeader}>
                  <div className={styles.cardIconWrapper}>
                    <Key size={14} className={styles.cardIcon} />
                  </div>
                  <h3 className={styles.cardTitle}>Authentication</h3>
                </div>
                <div className={styles.gridHalf}>
                  <Input
                    id="user"
                    label="User"
                    placeholder="postgres"
                    value={formData.user}
                    onChange={handleChange}
                  />
                  <Input
                    id="password"
                    label="Password"
                    type="password"
                    placeholder="••••••••"
                    value={formData.password}
                    onChange={handleChange}
                  />
                </div>
                {passwordStorage?.kind === "file" && (
                  <div className={styles.notice}>
                    <Info size={14} className={styles.noticeIcon} />
                    <span>
                      No system keychain was found, so passwords are saved in{" "}
                      <code>{passwordStorage.path}</code>, which only you can
                      read (like <code>~/.pgpass</code>). It isn't encrypted. To
                      keep them in a keychain, run a Secret Service such as
                      KeePassXC or GNOME Keyring; saved passwords move there the
                      next time Waterfowl starts.
                    </span>
                  </div>
                )}
              </div>

              <div className={styles.card}>
                <div className={styles.cardHeader}>
                  <div className={styles.cardIconWrapper}>
                    <Network size={14} className={styles.cardIcon} />
                  </div>
                  <h3 className={styles.cardTitle}>SSH Tunnel</h3>
                </div>
                <label className={styles.checkboxField}>
                  <input
                    id="ssh_enabled"
                    type="checkbox"
                    checked={formData.ssh_enabled}
                    onChange={setChecked("ssh_enabled")}
                  />
                  Connect through an SSH server
                </label>
                {formData.ssh_enabled && (
                  <>
                    <p className={styles.hint}>
                      The host and port above are then the database as the SSH
                      server sees it, such as <code>localhost</code> for one
                      running on the SSH server itself.
                    </p>
                    <div className={styles.gridTwoThird}>
                      <Input
                        id="ssh_host"
                        label="SSH Host"
                        placeholder="bastion.example.com"
                        autoComplete="off"
                        spellCheck={false}
                        value={formData.ssh_host}
                        onChange={handleChange}
                      />
                      <Input
                        id="ssh_port"
                        label="SSH Port"
                        placeholder="22"
                        value={formData.ssh_port}
                        onChange={handleChange}
                      />
                    </div>
                    <div className={styles.gridHalf}>
                      <Input
                        id="ssh_user"
                        label="SSH User"
                        autoComplete="off"
                        spellCheck={false}
                        value={formData.ssh_user}
                        onChange={handleChange}
                      />
                      <div className={styles.field}>
                        <label htmlFor="ssh_auth" className={styles.fieldLabel}>
                          Log In With
                        </label>
                        <select
                          id="ssh_auth"
                          className={styles.select}
                          value={formData.ssh_auth}
                          onChange={handleChange}
                        >
                          {SSH_AUTHS.map((a) => (
                            <option key={a.value} value={a.value}>
                              {a.label}
                            </option>
                          ))}
                        </select>
                      </div>
                    </div>
                    {formData.ssh_auth === "password" && (
                      <Input
                        id="ssh_secret"
                        label="SSH Password"
                        type="password"
                        placeholder="••••••••"
                        value={formData.ssh_secret}
                        onChange={handleChange}
                      />
                    )}
                    {formData.ssh_auth === "key" && (
                      <>
                        <div className={styles.fileRow}>
                          <Input
                            id="ssh_key_path"
                            label="Private Key File"
                            placeholder="~/.ssh/id_ed25519"
                            autoComplete="off"
                            spellCheck={false}
                            value={formData.ssh_key_path}
                            onChange={handleChange}
                          />
                          <Button
                            type="button"
                            variant="secondary"
                            onClick={() =>
                              chooseFile(
                                "Choose a private key file",
                                "ssh_key_path",
                              )
                            }
                            title="Choose a private key file"
                          >
                            <FolderOpen size={14} />
                            Browse
                          </Button>
                        </div>
                        <Input
                          id="ssh_secret"
                          label="Key Passphrase (if it has one)"
                          type="password"
                          value={formData.ssh_secret}
                          onChange={handleChange}
                        />
                      </>
                    )}
                    {formData.ssh_auth === "agent" && (
                      <p className={styles.hint}>
                        Tries each key your running SSH agent holds (the ones{" "}
                        <code>ssh-add -l</code> lists). Nothing is saved.
                      </p>
                    )}
                    {hostKey && (
                      <div className={styles.notice} data-variant="warning">
                        <Fingerprint size={14} className={styles.noticeIcon} />
                        <div className={styles.noticeBody}>
                          <span>
                            Waterfowl hasn't connected to the SSH server{" "}
                            {hostKey.host}:{hostKey.port} before. Its host key
                            fingerprint is
                          </span>
                          <code className={styles.fingerprint}>
                            {hostKey.fingerprint}
                          </code>
                          <span>
                            Trust it only if it matches the one the server's
                            administrator gives you, or that{" "}
                            <code>ssh-keygen -lf</code> shows for the server's
                            host key file.
                          </span>
                          <div>
                            <Button
                              type="button"
                              variant="secondary"
                              onClick={trustAndTest}
                              disabled={busy}
                            >
                              Trust and test again
                            </Button>
                          </div>
                        </div>
                      </div>
                    )}
                  </>
                )}
              </div>

              <div className={styles.card}>
                <div className={styles.cardHeader}>
                  <div className={styles.cardIconWrapper}>
                    <ShieldCheck size={14} className={styles.cardIcon} />
                  </div>
                  <h3 className={styles.cardTitle}>Security</h3>
                </div>
                {isSocket(formData.host) ? (
                  <p className={styles.hint}>
                    Connections over a Unix socket stay on this machine and
                    don't use TLS.
                  </p>
                ) : (
                  <>
                    <div className={styles.field}>
                      <label htmlFor="ssl_mode" className={styles.fieldLabel}>
                        TLS Mode
                      </label>
                      <select
                        id="ssl_mode"
                        className={styles.select}
                        value={formData.ssl_mode}
                        onChange={handleChange}
                        aria-describedby="ssl_mode_hint"
                      >
                        {SSL_MODES.map((m) => (
                          <option key={m.value} value={m.value}>
                            {m.label}
                          </option>
                        ))}
                      </select>
                      <p id="ssl_mode_hint" className={styles.hint}>
                        {modeHint}
                      </p>
                    </div>
                    {verifies(formData.ssl_mode) && (
                      <div className={styles.field}>
                        <div className={styles.fileRow}>
                          <Input
                            id="ssl_root_cert"
                            label="CA Certificate File (optional)"
                            placeholder="/path/to/ca.pem"
                            autoComplete="off"
                            spellCheck={false}
                            value={formData.ssl_root_cert}
                            onChange={handleChange}
                            aria-describedby="ssl_root_cert_hint"
                          />
                          <Button
                            type="button"
                            variant="secondary"
                            onClick={() =>
                              chooseFile(
                                "Choose a CA certificate file",
                                "ssl_root_cert",
                              )
                            }
                            title="Choose a CA certificate file"
                          >
                            <FolderOpen size={14} />
                            Browse
                          </Button>
                        </div>
                        <p id="ssl_root_cert_hint" className={styles.hint}>
                          A PEM file. Leave empty if the server's certificate is
                          signed by a public CA, such as Let's Encrypt. Some
                          managed databases, such as Amazon RDS, Cloud SQL and
                          Supabase, use their own CA and give out its file.
                        </p>
                      </div>
                    )}
                  </>
                )}
                <div className={styles.field}>
                  <label className={styles.checkboxField}>
                    <input
                      id="read_only"
                      type="checkbox"
                      checked={formData.read_only}
                      onChange={setChecked("read_only")}
                      aria-describedby="read_only_hint"
                    />
                    Read-only
                  </label>
                  <p id="read_only_hint" className={styles.hint}>
                    The server refuses changes from the grid and the SQL editor.
                    It guards against mistakes: a statement such as{" "}
                    <code>SET default_transaction_read_only = off</code> can
                    still turn it off for one editor tab. To make sure nothing
                    is changed, connect as a user without write privileges.
                  </p>
                </div>
              </div>
            </form>
          )}
        </div>

        <div className={styles.footer}>
          <Button
            type="button"
            variant="secondary"
            onClick={handleTestConnection}
            disabled={busy}
            isLoading={isTesting}
          >
            <Zap size={14} />
            Test Connection
          </Button>
          <div className={styles.actionGroup}>
            <Button
              type="button"
              variant="ghost"
              onClick={onClose}
              disabled={isLoading || isTesting}
            >
              Cancel
            </Button>
            <Button
              type="submit"
              form="connection-form"
              isLoading={isLoading}
              disabled={isTesting || isFetching}
            >
              {reconnectWarning ? "Save and reconnect" : copy.submit}
            </Button>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}
