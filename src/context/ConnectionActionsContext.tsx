import {
  createContext,
  useContext,
  useState,
  useCallback,
  ReactNode,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { invoke } from "@tauri-apps/api/core";
import {
  ConnectionModal,
  ConnectionModalMode,
} from "@components/ui/modal/ConnectionModal";
import { ConfirmDialog } from "@components/ui/dialog/ConfirmDialog";
import { useConnections, Connection } from "@context/ConnectionsContext";
import { useToast } from "@context/ToastContext";
import { deleteConnection } from "@services/connections";

interface ConnectionActionsContextType {
  openNewConnection: () => void;
  openEditConnection: (id: string) => void;
  openDuplicateConnection: (id: string) => void;
  /** Asks for confirmation, then closes and deletes the connection. */
  requestDeleteConnection: (id: string) => void;
  /**
   * Changes whenever the connection's saved endpoint or credentials change.
   * Key a workspace on it so it reconnects with the new settings.
   */
  connectionEpoch: (id: string) => number;
}

const ConnectionActionsContext = createContext<
  ConnectionActionsContextType | undefined
>(undefined);

/** Close the backend's live connection, if any. Never throws. */
async function closeLive(id: string) {
  try {
    await invoke("close_connection", { id });
  } catch (e) {
    console.error("Failed to close connection:", e);
  }
}

/**
 * Owns everything that creates, changes or removes a saved connection, so the
 * sidebar, the Welcome page and the connection workspace all offer the same
 * actions with the same behaviour. Must sit inside the router.
 */
export function ConnectionActionsProvider({
  children,
}: {
  children: ReactNode;
}) {
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const { connections, refreshConnections } = useConnections();
  const toast = useToast();

  const [modal, setModal] = useState<ConnectionModalMode | null>(null);
  const [pendingDelete, setPendingDelete] = useState<Connection | null>(null);
  const [epochs, setEpochs] = useState<Record<string, number>>({});

  const isViewing = useCallback(
    (id: string) => pathname === `/connection/${id}`,
    [pathname],
  );

  const openNewConnection = useCallback(() => setModal({ kind: "new" }), []);
  const openEditConnection = useCallback(
    (id: string) => setModal({ kind: "edit", id }),
    [],
  );
  const openDuplicateConnection = useCallback(
    (id: string) => setModal({ kind: "duplicate", id }),
    [],
  );
  const closeModal = useCallback(() => setModal(null), []);

  const requestDeleteConnection = useCallback(
    (id: string) => {
      const conn = connections.find((c) => c.id === id);
      if (conn) setPendingDelete(conn);
    },
    [connections],
  );

  const connectionEpoch = useCallback(
    (id: string) => epochs[id] ?? 0,
    [epochs],
  );

  const handleSaved = useCallback(async (id: string, reconnect: boolean) => {
    if (!reconnect) return;
    // The live connection still points at the old server or credentials.
    // Drop it, then bump the epoch so an open workspace remounts and connects
    // with what was just saved.
    await closeLive(id);
    setEpochs((prev) => ({ ...prev, [id]: (prev[id] ?? 0) + 1 }));
  }, []);

  const cancelDelete = useCallback(() => setPendingDelete(null), []);

  const confirmDelete = useCallback(async () => {
    const conn = pendingDelete;
    if (!conn) return;
    setPendingDelete(null);

    // Leave the workspace first so nothing keeps querying a connection that
    // is about to disappear.
    if (isViewing(conn.id)) navigate("/");

    // Closing is best effort: a connection that never opened has nothing to
    // close, and a failure there must not stop the delete.
    await closeLive(conn.id);
    try {
      await deleteConnection(conn.id);
      await refreshConnections();
      toast.success(`Deleted "${conn.name}"`);
    } catch (e) {
      console.error("Failed to delete connection:", e);
      toast.error(`Failed to delete connection: ${e}`);
    }
  }, [pendingDelete, isViewing, navigate, refreshConnections, toast]);

  return (
    <ConnectionActionsContext.Provider
      value={{
        openNewConnection,
        openEditConnection,
        openDuplicateConnection,
        requestDeleteConnection,
        connectionEpoch,
      }}
    >
      {children}
      <ConnectionModal
        mode={modal}
        isOpenInWorkspace={modal?.kind === "edit" && isViewing(modal.id)}
        onClose={closeModal}
        onSaved={handleSaved}
      />
      <ConfirmDialog
        isOpen={pendingDelete !== null}
        title="Delete connection?"
        message={
          pendingDelete
            ? `"${pendingDelete.name}" (${pendingDelete.host}:${pendingDelete.port}/${pendingDelete.database}) will be removed along with its saved password. The database itself is not touched.`
            : ""
        }
        confirmLabel="Delete"
        variant="danger"
        onConfirm={confirmDelete}
        onCancel={cancelDelete}
      />
    </ConnectionActionsContext.Provider>
  );
}

export function useConnectionActions() {
  const context = useContext(ConnectionActionsContext);
  if (!context) {
    throw new Error(
      "useConnectionActions must be used within ConnectionActionsProvider",
    );
  }
  return context;
}
