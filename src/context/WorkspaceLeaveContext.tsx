import {
  createContext,
  useCallback,
  useContext,
  useRef,
  useState,
  ReactNode,
} from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { ConfirmDialog } from "@components/ui/dialog/ConfirmDialog";

/**
 * Describes what leaving would throw away, one sentence per item, or nothing
 * if leaving is free.
 */
export type OpenWorkCheck = () => Promise<string[]>;

interface WorkspaceLeaveContextType {
  /**
   * Navigate to `to`. Leaving a connection's workspace closes the connection
   * and its editor sessions, so when the open workspace reports work that
   * would be lost, ask first.
   */
  leaveTo: (to: string) => void;
  /**
   * What closing the open workspace's connection would throw away, without
   * asking anything. For actions that close it some other way (deleting the
   * connection, reconnecting with new settings) and confirm in their own UI.
   */
  findOpenWork: () => Promise<string[]>;
  /** The open workspace says how to find its open work. Returns an unregister. */
  registerOpenWorkCheck: (check: OpenWorkCheck) => () => void;
}

const WorkspaceLeaveContext = createContext<
  WorkspaceLeaveContextType | undefined
>(undefined);

interface PendingLeave {
  to: string;
  items: string[];
}

/** Must sit inside the router. */
export function WorkspaceLeaveProvider({ children }: { children: ReactNode }) {
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const checkRef = useRef<OpenWorkCheck | null>(null);
  const [pending, setPending] = useState<PendingLeave | null>(null);

  const registerOpenWorkCheck = useCallback((check: OpenWorkCheck) => {
    checkRef.current = check;
    return () => {
      // A remounting workspace may have registered its replacement already.
      if (checkRef.current === check) checkRef.current = null;
    };
  }, []);

  const findOpenWork = useCallback(
    async () => (checkRef.current ? await checkRef.current() : []),
    [],
  );

  const leaveTo = useCallback(
    async (to: string) => {
      if (to === pathname) return;
      const items = await findOpenWork();
      if (items.length === 0) navigate(to);
      else setPending({ to, items });
    },
    [navigate, pathname, findOpenWork],
  );

  const confirm = useCallback(() => {
    if (pending) navigate(pending.to);
    setPending(null);
  }, [navigate, pending]);

  const cancel = useCallback(() => setPending(null), []);

  return (
    <WorkspaceLeaveContext.Provider
      value={{ leaveTo, findOpenWork, registerOpenWorkCheck }}
    >
      {children}
      <ConfirmDialog
        isOpen={pending !== null}
        title="Close this connection?"
        message={
          pending
            ? `${pending.items.join(" ")} Leaving closes the connection, which rolls back any open transaction.`
            : ""
        }
        confirmLabel="Leave and roll back"
        cancelLabel="Stay"
        variant="warning"
        onConfirm={confirm}
        onCancel={cancel}
      />
    </WorkspaceLeaveContext.Provider>
  );
}

export function useWorkspaceLeave() {
  const context = useContext(WorkspaceLeaveContext);
  if (!context) {
    throw new Error(
      "useWorkspaceLeave must be used within WorkspaceLeaveProvider",
    );
  }
  return context;
}
