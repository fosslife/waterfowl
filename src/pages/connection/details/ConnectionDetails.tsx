import { useParams } from "react-router-dom";
import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  Trash2,
  Edit,
  AlertTriangle,
  RefreshCw,
  Database,
  LogOut,
  Terminal,
  Lock,
  Fingerprint,
} from "lucide-react";
import { TabBar } from "@components/ui/tabs/TabBar";
import { Button } from "@components/ui/button/Button";
import { SchemaSidebar, SchemaObjects } from "@components/SchemaSidebar";
import { DatabaseDashboard, DatabaseInfo } from "@components/DatabaseDashboard";
import { SqlEditorTab } from "@components/SqlEditorTab";
import { useConnections } from "@context/ConnectionsContext";
import { useConnectionActions } from "@context/ConnectionActionsContext";
import { useToast } from "@context/ToastContext";
import { useWorkspaceLeave } from "@context/WorkspaceLeaveContext";
import {
  useReportWorkspace,
  WorkspaceStatus,
} from "../../../layouts/AppLayout";
import { recordConnectionUsage, getConnection } from "@services/connections";
import {
  closeLive,
  establishLive,
  sessionsWithOpenWork,
} from "@services/liveConnection";
import {
  connectErrorMessage,
  trustHostKey,
  unknownHostKey,
  type UnknownHostKey,
} from "@services/ssh";
import {
  TabProvider,
  useTabs,
  TableTab,
  ViewTab,
  FunctionTab,
  SequenceTab,
  SqlTab,
} from "@context/TabContext";
import styles from "./ConnectionDetails.module.css";

// Import Panels
import { TablePanel } from "./TablePanel";
import { ViewPanel } from "./ViewPanel";
import { FunctionPanel } from "./FunctionPanel";
import { SequencePanel } from "./SequencePanel";

// Inner component that uses tab context
function ConnectionWorkspace() {
  const { id } = useParams();
  const { connections } = useConnections();
  const { leaveTo, registerOpenWorkCheck } = useWorkspaceLeave();
  const { openEditConnection, requestDeleteConnection } =
    useConnectionActions();
  const toast = useToast();
  const {
    tabs,
    activeTabId,
    openTab,
    closeTab,
    setActiveTab,
    updateTab,
    getActiveTab,
  } = useTabs();

  // Schema and DB info
  const [schemas, setSchemas] = useState<string[]>([]);
  const [activeSchema, setActiveSchema] = useState<string>("public");
  const [schemaObjects, setSchemaObjects] = useState<SchemaObjects | null>(
    null,
  );
  const [dbInfo, setDbInfo] = useState<DatabaseInfo | null>(null);
  const [isSchemaLoading, setIsSchemaLoading] = useState(true);
  const [isDbInfoLoading, setIsDbInfoLoading] = useState(true);

  // UI state
  const [error, setError] = useState<string | null>(null);
  const [status, setStatus] = useState<WorkspaceStatus["state"]>("connecting");
  const [isRetrying, setIsRetrying] = useState(false);
  // What the live connection was opened with, which is what the server
  // enforces. Editing the setting reconnects, so the two can't drift apart.
  const [readOnly, setReadOnly] = useState(false);
  // Set when connecting failed because the SSH server's host key isn't
  // trusted yet.
  const [hostKey, setHostKey] = useState<UnknownHostKey | null>(null);

  const connection = connections.find((c) => c.id === id);
  const activeTab = getActiveTab();

  /**
   * `isCancelled` turns true once this workspace has let go of the
   * connection; a run that outlived it must not write its results (or the
   * error from finding the connection closed) over the current one's.
   */
  const initConnection = async (isCancelled: () => boolean = () => false) => {
    if (!id) return;
    setIsSchemaLoading(true);
    setIsDbInfoLoading(true);
    setError(null);
    setHostKey(null);
    setStatus("connecting");

    try {
      // The saved settings; the backend looks up the saved password itself.
      const connConfig = await getConnection(id);
      if (!connConfig) {
        throw new Error("Connection not found");
      }

      await establishLive(id, connConfig);
      if (isCancelled()) return;
      setReadOnly(connConfig.read_only);

      // Track this connection as recently used
      recordConnectionUsage(id).catch(console.error);

      const schemasData = await invoke<string[]>("get_schemas", { id });
      if (isCancelled()) return;
      setSchemas(schemasData);

      const initialSchema = connConfig.default_schema || "public";
      const validSchema = schemasData.includes(initialSchema)
        ? initialSchema
        : schemasData[0] || "public";
      setActiveSchema(validSchema);

      const [schemaData, dbInfoData] = await Promise.all([
        invoke<SchemaObjects>("get_schema_objects", {
          id,
          schema: validSchema,
        }),
        invoke<DatabaseInfo>("get_database_info", { id, schema: validSchema }),
      ]);
      if (isCancelled()) return;

      setSchemaObjects(schemaData);
      setDbInfo(dbInfoData);
      setStatus("connected");
    } catch (e: any) {
      if (isCancelled()) return;
      console.error(e);
      setHostKey(unknownHostKey(e));
      setError(connectErrorMessage(e));
      setStatus("failed");
    } finally {
      if (isCancelled()) return;
      setIsSchemaLoading(false);
      setIsDbInfoLoading(false);
      setIsRetrying(false);
    }
  };

  const refreshSchema = async () => {
    if (!id) return;
    setIsSchemaLoading(true);
    try {
      const [schemaData, dbInfoData] = await Promise.all([
        invoke<SchemaObjects>("get_schema_objects", {
          id,
          schema: activeSchema,
        }),
        invoke<DatabaseInfo>("get_database_info", { id, schema: activeSchema }),
      ]);
      setSchemaObjects(schemaData);
      setDbInfo(dbInfoData);
    } catch (e: any) {
      console.error(e);
      toast.error("Failed to refresh schema");
    } finally {
      setIsSchemaLoading(false);
    }
  };

  const handleSchemaChange = async (newSchema: string) => {
    if (!id || newSchema === activeSchema) return;
    setActiveSchema(newSchema);
    setIsSchemaLoading(true);
    setIsDbInfoLoading(true);

    try {
      const [schemaData, dbInfoData] = await Promise.all([
        invoke<SchemaObjects>("get_schema_objects", { id, schema: newSchema }),
        invoke<DatabaseInfo>("get_database_info", { id, schema: newSchema }),
      ]);
      setSchemaObjects(schemaData);
      setDbInfo(dbInfoData);
    } catch (e: any) {
      console.error(e);
      toast.error(`Failed to load schema: ${e}`);
    } finally {
      setIsSchemaLoading(false);
      setIsDbInfoLoading(false);
    }
  };

  // The workspace owns the live connection: it connects on mount and closes
  // on unmount, so switching to another connection (or home) never leaves
  // the previous pool open. Its SQL tabs' sessions close with it.
  useEffect(() => {
    if (!id) return;
    let cancelled = false;
    initConnection(() => cancelled);
    return () => {
      cancelled = true;
      closeLive(id);
    };
  }, [id]);

  // The sidebar collapses for a connected workspace and opens back up for a
  // failed one, and its status dot follows.
  const reportWorkspace = useReportWorkspace();
  useEffect(() => {
    if (id) reportWorkspace({ connectionId: id, state: status });
  }, [id, status, reportWorkspace]);
  useEffect(() => () => reportWorkspace(null), [reportWorkspace]);

  // Closing rolls back open transactions, so tell the sidebar and the Close
  // button what leaving would cost, by tab title.
  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  useEffect(() => {
    if (!id) return;
    return registerOpenWorkCheck(async () => {
      const work = await sessionsWithOpenWork(id);
      return work.map(({ session_id, activity }) => {
        const title =
          tabsRef.current.find((t) => t.id === session_id)?.title ??
          "A SQL tab";
        return activity === "running"
          ? `"${title}" is still running a statement.`
          : `"${title}" has an open transaction.`;
      });
    });
  }, [id, registerOpenWorkCheck]);

  const handleSelectItem = (type: string, name: string) => {
    if (type === "tables") {
      openTab({
        type: "table",
        title: name,
        schema: activeSchema,
        tableName: name,
      });
    } else if (type === "views") {
      openTab({
        type: "view",
        title: name,
        schema: activeSchema,
        viewName: name,
      });
    } else if (type === "functions") {
      openTab({
        type: "function",
        title: name,
        schema: activeSchema,
        functionName: name,
      });
    } else if (type === "sequences") {
      openTab({
        type: "sequence",
        title: name,
        schema: activeSchema,
        sequenceName: name,
      });
    }
  };

  const handleOpenSqlEditor = () => {
    openTab({
      type: "sql",
      title: `Query ${tabs.filter((t) => t.type === "sql").length + 1}`,
      queryContent: "",
    });
  };

  // Unmounting the workspace is what closes the connection.
  const handleCloseConnection = () => leaveTo("/");

  const handleEdit = () => openEditConnection(id!);
  const handleDelete = () => requestDeleteConnection(id!);

  const handleRetry = () => {
    setIsRetrying(true);
    initConnection();
  };

  const handleTrustAndConnect = async () => {
    if (!hostKey) return;
    try {
      await trustHostKey(hostKey);
    } catch (e) {
      toast.error(`Couldn't trust the host key: ${e}`);
      return;
    }
    handleRetry();
  };

  if (error) {
    return (
      <div className={styles.errorContainer}>
        <div className={styles.errorCard}>
          <div className={styles.errorHeader}>
            <div className={styles.errorIconWrapper}>
              <AlertTriangle size={20} className={styles.errorIcon} />
            </div>
            <div>
              <h2 className={styles.errorTitle}>Connection Failed</h2>
              <p className={styles.errorSubtitle}>
                Unable to establish database connection
              </p>
            </div>
          </div>
          <div className={styles.errorMessage}>
            {hostKey ? (
              <p className={styles.errorText}>
                Waterfowl hasn't connected to the SSH server {hostKey.host}:
                {hostKey.port} before. Its host key fingerprint is{" "}
                <code className={styles.fingerprint}>
                  {hostKey.fingerprint}
                </code>
                . Trust it only if it matches the one the server's administrator
                gives you, or that <code>ssh-keygen -lf</code> shows for the
                server's host key file.
              </p>
            ) : (
              <p className={styles.errorText}>{error}</p>
            )}
          </div>
          <div className={styles.errorActions}>
            {hostKey ? (
              <Button
                onClick={handleTrustAndConnect}
                isLoading={isRetrying}
                className={styles.errorActionBtn}
              >
                <Fingerprint size={14} /> Trust and connect
              </Button>
            ) : (
              <Button
                variant="secondary"
                onClick={handleRetry}
                isLoading={isRetrying}
                className={styles.errorActionBtn}
              >
                <RefreshCw size={14} /> Retry
              </Button>
            )}
            <Button
              variant="ghost"
              onClick={handleEdit}
              className={styles.errorActionBtn}
            >
              <Edit size={14} /> Edit
            </Button>
            <Button
              variant="danger"
              onClick={handleDelete}
              title="Delete Connection"
            >
              <Trash2 size={14} />
            </Button>
          </div>
        </div>
      </div>
    );
  }

  const connectionHost = connection
    ? `${connection.host}:${connection.port}/${connection.database}`
    : "";

  // Get display info for header
  const getHeaderInfo = () => {
    if (!activeTab || activeTab.type === "dashboard") {
      return null;
    }
    if (activeTab.type === "table") {
      return { name: (activeTab as TableTab).tableName, badge: "TABLE" };
    }
    if (activeTab.type === "sql") {
      return { name: activeTab.title, badge: "SQL" };
    }
    return null;
  };

  const headerInfo = getHeaderInfo();

  return (
    <div className={styles.page}>
      {/* Header Bar */}
      <header className={styles.header}>
        {/* Connection info */}
        <div className={styles.connectionInfo}>
          <div className={styles.connectionIconWrapper}>
            <Database size={14} className={styles.connectionIcon} />
          </div>
          <div>
            <div className={styles.connectionName}>
              {connection?.name || "Connection"}
              {readOnly && (
                <span
                  className={styles.readOnlyBadge}
                  title="The server refuses writes on this connection. Edit the connection to allow them."
                >
                  <Lock size={10} />
                  Read-only
                </span>
              )}
            </div>
            <div className={styles.connectionHost}>{connectionHost}</div>
          </div>
        </div>

        {/* Divider */}
        <div className={styles.divider} />

        {/* Current tab indicator */}
        {headerInfo && (
          <div className={styles.selectedItemIndicator}>
            <span className={styles.tableName}>{headerInfo.name}</span>
            <span className={styles.tableBadge}>{headerInfo.badge}</span>
          </div>
        )}

        {/* Spacer */}
        <div className={styles.spacer} />

        {/* Actions */}
        <div className={styles.actions}>
          <button
            onClick={handleOpenSqlEditor}
            className={styles.sqlEditorBtn}
            title="Open SQL Editor"
          >
            <Terminal size={14} />
            SQL Editor
          </button>
          <button
            onClick={handleCloseConnection}
            className={styles.closeBtn}
            title="Close Connection"
          >
            <LogOut size={14} />
            Close
          </button>
          <button
            onClick={handleEdit}
            title="Edit Connection"
            className={styles.actionBtn}
          >
            <Edit size={16} />
          </button>
          <button
            onClick={handleDelete}
            title="Delete Connection"
            className={styles.actionBtn}
          >
            <Trash2 size={16} />
          </button>
        </div>
      </header>

      {/* Tab Bar */}
      <TabBar
        tabs={tabs}
        activeTabId={activeTabId}
        onTabClick={setActiveTab}
        onTabClose={closeTab}
      />

      {/* Body with sidebar */}
      <div className={styles.body}>
        {/* Schema Sidebar */}
        <SchemaSidebar
          schema={schemaObjects}
          isLoading={isSchemaLoading}
          selectedItem={
            activeTab?.type === "table"
              ? { type: "tables", name: (activeTab as TableTab).tableName }
              : activeTab?.type === "view"
                ? { type: "views", name: (activeTab as ViewTab).viewName }
                : activeTab?.type === "function"
                  ? {
                      type: "functions",
                      name: (activeTab as FunctionTab).functionName,
                    }
                  : activeTab?.type === "sequence"
                    ? {
                        type: "sequences",
                        name: (activeTab as SequenceTab).sequenceName,
                      }
                    : null
          }
          onSelectItem={handleSelectItem}
          onRefresh={refreshSchema}
          schemas={schemas}
          activeSchema={activeSchema}
          onSchemaChange={handleSchemaChange}
        />

        {/* Main content panel */}
        <div className={styles.mainPanel}>
          {/* Dashboard tab */}
          {activeTab?.type === "dashboard" && (
            <DatabaseDashboard
              info={dbInfo}
              isLoading={isDbInfoLoading}
              connectionName={connection?.name || "Database"}
              connectionHost={connectionHost}
              onOpenSqlEditor={handleOpenSqlEditor}
            />
          )}

          {/* Table tab */}
          {activeTab?.type === "table" && (
            <div className={styles.tableView}>
              <div className={styles.tableContent}>
                {/* Keyed per tab so each keeps its own filters and page;
                    without it a second tab on the same table (or any other
                    table) inherited the previous tab's state. */}
                <TablePanel
                  key={activeTab.id}
                  connectionId={id!}
                  tab={activeTab as TableTab}
                  readOnly={readOnly}
                />
              </div>
            </div>
          )}

          {/* View tab - read-only data display */}
          {activeTab?.type === "view" && (
            <div className={styles.tableView}>
              <div className={styles.tableContent}>
                <ViewPanel
                  key={activeTab.id}
                  connectionId={id!}
                  tab={activeTab as ViewTab}
                />
              </div>
            </div>
          )}

          {/* Function tab */}
          {activeTab?.type === "function" && (
            <div className={styles.functionView}>
              <FunctionPanel
                connectionId={id!}
                tab={activeTab as FunctionTab}
              />
            </div>
          )}

          {/* Sequence tab */}
          {activeTab?.type === "sequence" && (
            <div className={styles.sequenceView}>
              <SequencePanel
                connectionId={id!}
                tab={activeTab as SequenceTab}
              />
            </div>
          )}

          {/* SQL Editor tab */}
          {activeTab?.type === "sql" && (
            <SqlEditorTab
              // Keyed so each SQL tab gets its own component instance: without
              // it, switching between two SQL tabs reuses the first one's
              // editor state and session.
              key={activeTab.id}
              connectionId={id!}
              sessionId={activeTab.id}
              initialQuery={(activeTab as SqlTab).queryContent}
              onQueryChange={(query) =>
                updateTab(activeTab.id, {
                  queryContent: query,
                } as Partial<SqlTab>)
              }
            />
          )}
        </div>
      </div>
    </div>
  );
}

// Main component with TabProvider wrapper
export function ConnectionDetails() {
  return (
    <TabProvider>
      <ConnectionWorkspace />
    </TabProvider>
  );
}
