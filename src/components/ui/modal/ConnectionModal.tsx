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
} from "@services/connections";
import {
  getPasswordStorage,
  getSavedPassword,
  type PasswordStorage,
} from "@services/secrets";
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
};

function fromStored(conn: StoredConnection, password: string | null): FormData {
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
    a.read_only !== b.read_only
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

  const isOpen = mode !== null;
  const kind = mode?.kind;
  const sourceId = mode && mode.kind !== "new" ? mode.id : null;

  useEffect(() => {
    if (!isOpen) return;
    setIsLoading(false);
    setIsTesting(false);
    setOriginal(null);
    setReconnectWarning(null);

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
        if (cancelled) return;
        const loaded = fromStored(conn, password);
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
  };

  const chooseCaFile = async () => {
    try {
      const path = await openFileDialog({
        title: "Choose a CA certificate file",
        multiple: false,
        directory: false,
      });
      if (typeof path === "string") {
        setFormData((prev) => ({ ...prev, ssl_root_cert: path }));
        setReconnectWarning(null);
      }
    } catch (e) {
      console.error("Failed to choose a CA file:", e);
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
        },
      });
      toast.success(
        `Successfully connected to ${formData.host}:${formData.port}/${formData.database}`,
      );
    } catch (error: any) {
      toast.error(`Connection failed: ${error}`);
    } finally {
      setIsTesting(false);
    }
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
                      This connection is open. Changing the host, port,
                      database, credentials, TLS settings or read-only mode
                      reconnects it when you save: open tabs close and any
                      uncommitted transaction is rolled back.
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
                            onClick={chooseCaFile}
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
                      onChange={(e) => {
                        const checked = e.target.checked;
                        setFormData((prev) => ({
                          ...prev,
                          read_only: checked,
                        }));
                        setReconnectWarning(null);
                      }}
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
