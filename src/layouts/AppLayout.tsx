import {
  Database,
  Plus,
  Settings,
  Circle,
  PanelLeftClose,
  PanelLeft,
  MoreHorizontal,
} from "lucide-react";
import { NavLink, Outlet, useOutletContext } from "react-router-dom";
import { useState, useEffect } from "react";
import clsx from "clsx";
import { useConnections } from "../context/ConnectionsContext";
import { useConnectionActions } from "../context/ConnectionActionsContext";
import { useWorkspaceLeave } from "../context/WorkspaceLeaveContext";
import {
  useConnectionMenu,
  triggerProps,
} from "../components/connection-menu/ConnectionMenu";
import logoImg from "../assets/logo.png";
import styles from "./AppLayout.module.css";

/** How the open connection workspace is doing. */
export interface WorkspaceStatus {
  connectionId: string;
  state: "connecting" | "connected" | "failed";
}

interface LayoutOutletContext {
  reportWorkspace: (status: WorkspaceStatus | null) => void;
}

/**
 * For the connection workspace: tell the layout how the connection is doing,
 * or `null` when the workspace goes away. A no-op outside the layout.
 */
export function useReportWorkspace() {
  return (
    useOutletContext<LayoutOutletContext | undefined>()?.reportWorkspace ??
    (() => {})
  );
}

export function AppLayout() {
  const { connections } = useConnections();
  const { openNewConnection } = useConnectionActions();
  const { leaveTo } = useWorkspaceLeave();
  const connectionMenu = useConnectionMenu();
  const [workspace, setWorkspace] = useState<WorkspaceStatus | null>(null);

  // Leaving a connection closes it, which may roll back a transaction, so
  // links out of a workspace go through leaveTo instead of navigating.
  const guardedClick = (to: string) => (e: React.MouseEvent) => {
    e.preventDefault();
    leaveTo(to);
  };
  const [isCollapsed, setIsCollapsed] = useState(false);

  // Make room for a workspace once it has connected, not on entering the
  // route: a connection that failed shows only an error card, and the way
  // out of it is another connection in this list, so open the list back up.
  const workspaceState = workspace?.state;
  useEffect(() => {
    if (workspaceState === "connected") setIsCollapsed(true);
    if (workspaceState === "failed") setIsCollapsed(false);
  }, [workspaceState]);

  return (
    <div className={styles.layout}>
      <aside className={clsx(styles.sidebar, isCollapsed && styles.collapsed)}>
        <div className={styles.brand}>
          <NavLink
            to="/"
            className={styles.logo}
            onClick={guardedClick("/")}
            aria-label="Waterfowl home"
          >
            <img src={logoImg} alt="Waterfowl" className={styles.logoImg} />
          </NavLink>
          {!isCollapsed && <span className={styles.brandName}>Waterfowl</span>}

          {!isCollapsed && (
            <button
              className={styles.collapseBtn}
              onClick={() => setIsCollapsed(true)}
              title="Collapse sidebar"
            >
              <PanelLeftClose size={14} />
            </button>
          )}
        </div>

        <nav className={styles.nav}>
          {isCollapsed && (
            <button
              className={styles.navItem}
              onClick={() => setIsCollapsed(false)}
              title="Expand sidebar"
            >
              <PanelLeft size={18} />
            </button>
          )}

          {!isCollapsed && (
            <div className={styles.sectionTitle}>
              <span>Actions</span>
            </div>
          )}

          <button
            className={clsx(styles.navItem, styles.addNew)}
            onClick={openNewConnection}
            title="New Connection"
          >
            <Plus size={18} />
            {!isCollapsed && <span>New Connection</span>}
          </button>

          {!isCollapsed && (
            <div
              className={`${styles.sectionTitle} ${styles.connectionsSectionTitle}`}
            >
              <span>Connections</span>
              {connections.length > 0 && (
                <span className={styles.connectionCount}>
                  {connections.length}
                </span>
              )}
            </div>
          )}

          {!isCollapsed && connections.length === 0 && (
            <div className={styles.emptyState}>
              <Database size={20} className={styles.emptyIcon} />
              <span>No connections yet</span>
            </div>
          )}

          <div className={styles.connectionsList}>
            {connections.map((conn) => (
              <div key={conn.id} className={styles.connectionRow}>
                <NavLink
                  to={`/connection/${conn.id}`}
                  onClick={guardedClick(`/connection/${conn.id}`)}
                  onContextMenu={(e) =>
                    connectionMenu.openAtPointer(e, conn.id)
                  }
                  className={({ isActive }) =>
                    clsx(
                      styles.navItem,
                      styles.connectionItem,
                      isActive && styles.active,
                    )
                  }
                  title={
                    isCollapsed
                      ? `${conn.name} (${conn.host}:${conn.port})`
                      : undefined
                  }
                >
                  <div className={styles.connectionIcon}>
                    <Database size={16} />
                    <Circle
                      size={6}
                      className={clsx(
                        styles.statusDot,
                        workspace?.connectionId === conn.id &&
                          workspace.state === "connected" &&
                          styles.statusConnected,
                        workspace?.connectionId === conn.id &&
                          workspace.state === "failed" &&
                          styles.statusFailed,
                      )}
                    />
                  </div>
                  {!isCollapsed && (
                    <div className={styles.connectionInfo}>
                      <span className={styles.connectionName}>{conn.name}</span>
                      <span className={styles.connectionHost}>
                        {conn.host}:{conn.port}
                      </span>
                    </div>
                  )}
                </NavLink>
                {!isCollapsed && (
                  <button
                    {...triggerProps}
                    className={styles.moreBtn}
                    data-open={connectionMenu.menuFor === conn.id || undefined}
                    onClick={(e) => connectionMenu.openFromButton(e, conn.id)}
                    title="Connection actions"
                    aria-label={`Actions for ${conn.name}`}
                    aria-haspopup="menu"
                  >
                    <MoreHorizontal size={14} />
                  </button>
                )}
              </div>
            ))}
          </div>
          {connectionMenu.element}
        </nav>

        <div className={styles.footer}>
          <button className={styles.navItem} title="Settings">
            <Settings size={16} />
            {!isCollapsed && <span>Settings</span>}
          </button>
          {!isCollapsed && <div className={styles.version}>v0.2.0</div>}
        </div>
      </aside>

      <main
        className={clsx(
          styles.content,
          isCollapsed && styles.contentWithCollapsedSidebar,
        )}
      >
        <Outlet
          context={
            { reportWorkspace: setWorkspace } satisfies LayoutOutletContext
          }
        />
      </main>
    </div>
  );
}
