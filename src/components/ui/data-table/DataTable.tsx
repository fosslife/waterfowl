import {
  useMemo,
  useRef,
  useState,
  useCallback,
  useEffect,
  useLayoutEffect,
  useDeferredValue,
} from "react";
import { createPortal } from "react-dom";
import {
  Loader2,
  Database,
  ArrowUp,
  ArrowDown,
  Check,
  Minus,
  ArrowUpRight,
} from "lucide-react";
import {
  useTable,
  tableFeatures,
  columnOrderingFeature,
  columnPinningFeature,
  columnVisibilityFeature,
  rowSortingFeature,
  createSortedRowModel,
  sortFn_alphanumeric,
  sortFn_basic,
  sortFn_datetime,
  sortFn_text,
  flexRender,
  type ColumnDef,
  type SortingState,
  type ColumnSizingState,
  type ColumnPinningState as TablePinningState,
  type Updater,
} from "@tanstack/react-table";
import { useVirtualizer } from "@tanstack/react-virtual";
import styles from "./DataTable.module.css";
import { TableRow } from "./TableRow";
import { useToast } from "@context/ToastContext";
import {
  cellEditText,
  formatAsSqlLiteral,
  formatValue,
  inferType,
  isNumericColumn,
} from "@utils/sql";
import { SelectionSidebarPanel } from "./SelectionSidebar";
import { PaginationControls } from "./Pagination";
import { CellSidebarPanel } from "./CellSidebarPanel";
import { ContextMenu } from "./ContextMenu";
import { GridSearch, findMatches, isFindShortcut } from "./GridSearch";
import {
  FilterCell,
  FilterBar,
  useColumnFilters,
  type ColumnFilter,
} from "./ColumnFilter";
import filterStyles from "./ColumnFilter/ColumnFilter.module.css";
import {
  ColumnVisibilityMenu,
  useColumnVisibility,
  useColumnPinning,
  useColumnOrder,
  applyColumnOrder,
} from "./ColumnVisibility";
import {
  ExportDialog,
  type ExportDialogSource,
} from "@components/export/ExportDialog";
import { Download, RefreshCw, RotateCcw } from "lucide-react";

// TanStack Table features the grid uses. Column sizing and resizing are
// deliberately absent: widths live in our own state and CSS variables (see the
// resize handler), so TanStack never needs to know about them.
//
// `sortFns` holds every function the 'auto' sort can pick from a column's
// values; v9 only resolves registered names.
const tableFeatureSet = tableFeatures({
  columnOrderingFeature,
  columnPinningFeature,
  columnVisibilityFeature,
  rowSortingFeature,
  sortedRowModel: createSortedRowModel(),
  sortFns: {
    alphanumeric: sortFn_alphanumeric,
    basic: sortFn_basic,
    datetime: sortFn_datetime,
    text: sortFn_text,
  },
});

type GridRow = Record<string, any>;

/** Apply a TanStack updater (value or function) to the previous value. */
function applyUpdater<T>(updater: Updater<T>, prev: T): T {
  return typeof updater === "function"
    ? (updater as (old: T) => T)(prev)
    : updater;
}

export interface PaginationState {
  page: number;
  pageSize: number;
  totalCount: number;
}

export interface SelectionActions {
  onCopyRows?: (rows: Record<string, any>[]) => void;
  onDeleteRows?: (rows: Record<string, any>[]) => void;
}

export interface CellPosition {
  rowIndex: number;
  columnId: string;
}

export interface CellActions {
  onCellUpdate?: (
    row: Record<string, any>,
    columnId: string,
    newValue: string | null,
  ) => Promise<void>;
}

/** Where a single-column foreign key points. */
export interface ColumnReference {
  schema: string;
  table: string;
  column: string;
}

export interface ColumnInfo {
  name: string;
  pg_type: string;
  ordinal_position?: number;
  /** Set when the column is the whole of a foreign key. */
  references?: ColumnReference;
}

export interface FilterActions {
  onFiltersChange: (filters: ColumnFilter[]) => void;
  enumValues?: Record<string, string[]>;
  /** Filters already applied when the table mounts; shown as active. */
  initialFilters?: ColumnFilter[];
}

interface DataTableProps {
  data: Record<string, any>[];
  columnInfo?: ColumnInfo[];
  isLoading?: boolean;
  emptyMessage?: string;
  pagination?: PaginationState;
  onPageChange?: (page: number) => void;
  onPageSizeChange?: (pageSize: number) => void;
  selectable?: boolean;
  selectionActions?: SelectionActions;
  cellActions?: CellActions;
  tableName?: string;
  schemaName?: string;
  filterActions?: FilterActions;
  /**
   * When set, column visibility is persisted in localStorage under this key.
   * When omitted, visibility is in-memory only.
   */
  columnVisibilityKey?: string;
  /**
   * When provided, an "Export" button is shown in the footer and
   * "Export Rows" is added to the selection sidebar. Omit to disable
   * export entirely (e.g. for ad-hoc query results we can't address by
   * table name).
   */
  exportConfig?: {
    source: ExportDialogSource;
    /** Active filters used by the "filtered" scope. Defaults to []. */
    activeFilters?: ColumnFilter[];
    /** Total row count of the table/view (label only). */
    totalCount?: number;
    /** Total matching rows when filters are active (label only). */
    filteredCount?: number;
  };
  /** When provided, a refresh button is shown in the footer. */
  onRefresh?: () => void;
  /**
   * Open the row a foreign-key value points at. When provided, cells of
   * columns with `references` get a jump button and a context-menu entry.
   */
  onFollowReference?: (reference: ColumnReference, value: unknown) => void;
}

export function DataTable({
  data,
  columnInfo,
  isLoading,
  emptyMessage = "No data found",
  pagination,
  onPageChange,
  onPageSizeChange,
  selectable = false,
  selectionActions,
  cellActions,
  tableName,
  schemaName,
  filterActions,
  columnVisibilityKey,
  exportConfig,
  onRefresh,
  onFollowReference,
}: DataTableProps) {
  const toastContext = useToast();
  const [sorting, setSorting] = useState<SortingState>([]);
  const [columnSizing, setColumnSizing] = useState<ColumnSizingState>({});
  const [selectedIndices, setSelectedIndices] = useState<Set<number>>(
    new Set(),
  );
  const [selectedCell, setSelectedCell] = useState<CellPosition | null>(null);
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    rowIndex: number;
    columnId: string;
  } | null>(null);
  const [editingCell, setEditingCell] = useState<{
    rowIndex: number;
    columnId: string;
    value: string;
  } | null>(null);
  // Open the filter row when the table starts filtered, so the filter that
  // brought the user here is visible and easy to clear.
  const [filtersVisible, setFiltersVisible] = useState(
    () => (filterActions?.initialFilters?.length ?? 0) > 0,
  );
  const [columnVisibility, setColumnVisibility] =
    useColumnVisibility(columnVisibilityKey);
  const [columnPinning, setColumnPinning] =
    useColumnPinning(columnVisibilityKey);
  const [columnOrder, setColumnOrder] = useColumnOrder(columnVisibilityKey);
  // null when the dialog is closed; "full" for the footer button and
  // "selection" when invoked from the selection sidebar (locks scope and
  // hides the page/filtered/all picker).
  const [exportMode, setExportMode] = useState<"full" | "selection" | null>(
    null,
  );
  const [searchOpen, setSearchOpen] = useState(false);
  const [searchQuery, setSearchQuery] = useState("");
  const [activeMatchIndex, setActiveMatchIndex] = useState(0);
  // Bumped on every Ctrl+F so an open search bar refocuses its input.
  const [searchFocusToken, setSearchFocusToken] = useState(0);
  const tableContainerRef = useRef<HTMLDivElement>(null);

  const {
    filterInputs,
    setFilterValue,
    setFilterOperator,
    clearFilter,
    clearAllFilters,
    activeFilterCount,
  } = useColumnFilters({
    onFiltersChange: filterActions?.onFiltersChange ?? (() => {}),
    debounceMs: 300,
    initialFilters: filterActions?.initialFilters,
  });

  // Read through a ref so the column definitions don't rebuild when the
  // parent passes a new callback.
  const followReferenceRef = useRef(onFollowReference);
  followReferenceRef.current = onFollowReference;
  const canFollowReferences = onFollowReference !== undefined;

  useEffect(() => {
    setSelectedIndices(new Set());
    setSelectedCell(null);
    setEditingCell(null);
    setContextMenu(null);
  }, [data]);

  useEffect(() => {
    setSelectedCell(null);
    setEditingCell(null);
  }, [sorting]);

  useEffect(() => {
    if (!contextMenu) return;
    const close = () => setContextMenu(null);
    const wrapper = tableContainerRef.current;
    wrapper?.addEventListener("scroll", close);
    return () => wrapper?.removeEventListener("scroll", close);
  }, [contextMenu]);

  const toggleRowSelection = useCallback((index: number) => {
    setSelectedIndices((prev) => {
      const next = new Set(prev);
      if (next.has(index)) {
        next.delete(index);
      } else {
        next.add(index);
      }
      return next;
    });
  }, []);

  const toggleAllSelection = useCallback(() => {
    if (selectedIndices.size === data.length) {
      setSelectedIndices(new Set());
    } else {
      setSelectedIndices(new Set(data.map((_, i) => i)));
    }
  }, [data, selectedIndices.size]);

  const clearSelection = useCallback(() => {
    setSelectedIndices(new Set());
  }, []);

  const getSelectedRows = useCallback(() => {
    return Array.from(selectedIndices).map((i) => data[i]);
  }, [selectedIndices, data]);

  const isAllSelected = useMemo(
    () => data.length > 0 && selectedIndices.size === data.length,
    [data.length, selectedIndices.size],
  );
  const isSomeSelected = useMemo(
    () => selectedIndices.size > 0 && selectedIndices.size < data.length,
    [data.length, selectedIndices.size],
  );

  const handleCellClick = useCallback((rowIndex: number, columnId: string) => {
    setSelectedCell({ rowIndex, columnId });
    tableContainerRef.current?.focus();
  }, []);

  const clearCellSelection = useCallback(() => {
    setSelectedCell(null);
  }, []);

  // True when the view deviates from defaults — sorting, resizing, hidden
  // columns, pinning, or active filters. Drives the "Reset view" button.
  const hasCustomView = useMemo(
    () =>
      sorting.length > 0 ||
      Object.keys(columnSizing).length > 0 ||
      Object.keys(columnVisibility).length > 0 ||
      columnPinning.left.length > 0 ||
      columnPinning.right.length > 0 ||
      columnOrder.length > 0 ||
      activeFilterCount > 0,
    [
      sorting,
      columnSizing,
      columnVisibility,
      columnPinning,
      columnOrder,
      activeFilterCount,
    ],
  );

  const resetView = useCallback(() => {
    setSorting([]);
    setColumnSizing({});
    setColumnVisibility({});
    setColumnPinning({ left: [], right: [] });
    setColumnOrder([]);
    clearAllFilters();
    setFiltersVisible(false);
    clearSelection();
    clearCellSelection();
  }, [
    setColumnVisibility,
    setColumnPinning,
    setColumnOrder,
    clearAllFilters,
    clearSelection,
    clearCellSelection,
  ]);

  const handleContextMenu = useCallback(
    (e: React.MouseEvent, rowIndex: number, columnId: string) => {
      e.preventDefault();
      setContextMenu({ x: e.clientX, y: e.clientY, rowIndex, columnId });
      setSelectedCell({ rowIndex, columnId });
    },
    [],
  );

  const closeContextMenu = useCallback(() => {
    setContextMenu(null);
  }, []);

  // Build a lookup map for column types from columnInfo
  const columnTypeMap = useMemo(() => {
    const map: Record<string, string> = {};
    if (columnInfo) {
      for (const col of columnInfo) {
        map[col.name] = col.pg_type;
      }
    }
    return map;
  }, [columnInfo]);

  // Generate columns dynamically - use columnInfo order if available (pre-sorted by ordinal_position)
  const columns = useMemo<ColumnDef<typeof tableFeatureSet, GridRow>[]>(() => {
    // Prefer columnInfo if available
    if (columnInfo && columnInfo.length > 0) {
      return columnInfo.map((col) => {
        const key = col.name;
        const type = columnTypeMap[key];
        const reference = canFollowReferences ? col.references : undefined;
        return {
          accessorKey: key,
          header: key,
          cell: ({ getValue }) => {
            const value = getValue();
            const text = formatValue(value);
            if (!reference || value === null || value === undefined) {
              return text;
            }
            const target = `${reference.table}.${reference.column} = ${text}`;
            return (
              <span className={styles.fkCell}>
                <span className={styles.fkValue}>{text}</span>
                <button
                  type="button"
                  className={styles.fkLink}
                  title={`Open ${target}`}
                  aria-label={`Open ${target}`}
                  onClick={(e) => {
                    e.stopPropagation();
                    followReferenceRef.current?.(reference, value);
                  }}
                  onDoubleClick={(e) => e.stopPropagation()}
                >
                  <ArrowUpRight size={12} />
                </button>
              </span>
            );
          },
          meta: { type: type || "unknown" }, // Pass original PG type down
        };
      });
    }

    // Fall back to inferring from data
    if (data.length === 0) return [];
    const keys = Object.keys(data[0]);

    return keys.map((key) => {
      const type = inferType(data, key);
      return {
        accessorKey: key,
        header: key,
        cell: ({ getValue }) => {
          const value = getValue();
          return formatValue(value);
        },
        meta: { type }, // Store inferred type in meta
      };
    });
  }, [data, columnInfo, columnTypeMap, canFollowReferences]);

  // All column ids in their declaration order. Used by the visibility menu.
  const allColumnIds = useMemo(
    () => columns.map((col) => (col as { accessorKey: string }).accessorKey),
    [columns],
  );

  // All column ids in the user's chosen order (declaration order when no
  // custom order). Includes hidden columns — drives the visibility menu list.
  const orderedColumnIds = useMemo(
    () => applyColumnOrder(allColumnIds, columnOrder),
    [allColumnIds, columnOrder],
  );

  // Only visible column ids, in render order: left-pinned, center, then
  // right-pinned — matching TanStack's getVisibleCells ordering (column order
  // applied first, then pinning splits the edges). Drives layout (CSS widths,
  // sticky offsets, filter row), keyboard nav, and copy/clipboard operations.
  const columnIds = useMemo(() => {
    const visible = orderedColumnIds.filter(
      (id) => columnVisibility[id] !== false,
    );
    const leftSet = new Set(columnPinning.left);
    const rightSet = new Set(columnPinning.right);
    const left = columnPinning.left.filter((id) => visible.includes(id));
    const right = columnPinning.right.filter((id) => visible.includes(id));
    const center = visible.filter(
      (id) => !leftSet.has(id) && !rightSet.has(id),
    );
    return [...left, ...center, ...right];
  }, [orderedColumnIds, columnVisibility, columnPinning]);

  // TanStack v9 names pinned regions logically (start/end); our persisted
  // state keeps left/right, so translate at the boundary. Memoized so the
  // table sees a stable object between renders.
  const tablePinning = useMemo<TablePinningState>(
    () => ({ start: columnPinning.left, end: columnPinning.right }),
    [columnPinning],
  );

  // Live column-resize is handled by us via CSS variables (see resize handler
  // below), so TanStack's sizing/resizing features are not registered: its
  // resize routes every mousemove through React state, which re-renders all
  // visible rows.
  const table = useTable({
    features: tableFeatureSet,
    data,
    columns,
    state: {
      sorting,
      columnVisibility,
      columnPinning: tablePinning,
      columnOrder,
    },
    onSortingChange: setSorting,
    onColumnOrderChange: (updater) => {
      setColumnOrder((prev) => applyUpdater(updater, prev));
    },
    onColumnVisibilityChange: (updater) => {
      setColumnVisibility((prev) => applyUpdater(updater, prev));
    },
    onColumnPinningChange: (updater) => {
      setColumnPinning((prev) => {
        const next = applyUpdater(updater, {
          start: prev.left,
          end: prev.right,
        });
        return { left: next.start ?? [], right: next.end ?? [] };
      });
    },
    enableColumnPinning: true,
  });

  const { rows } = table.getRowModel();

  // --- Column-width state via CSS variables --------------------------------
  // Each column has a CSS var `--dt-w-<i>` on the wrapper. The total table
  // width is `--dt-table-w`. During drag we mutate these vars directly on the
  // wrapper DOM node — no React state churn until mouseup.
  const DEFAULT_COL_W = 150;
  const MIN_COL_W = 50;
  const MAX_COL_W = 500;
  const CHECKBOX_W = 40;
  const ROW_INDEX_W = 60; // matches .rowIndex width in CSS
  const FIXED_PREFIX_W = (selectable ? CHECKBOX_W : 0) + ROW_INDEX_W;

  // Per-column inline styles keyed by columnId. Width is a CSS var (mutated on
  // resize without re-render); pinned columns also carry a sticky left/right
  // offset var and a pin class so the cell sticks to the frozen edge.
  const { colCellStyles, colPinClass } = useMemo(() => {
    const styleMap: Record<string, React.CSSProperties> = {};
    const classMap: Record<string, string> = {};
    const leftSet = new Set(columnPinning.left);
    const rightSet = new Set(columnPinning.right);
    for (let i = 0; i < columnIds.length; i++) {
      const id = columnIds[i];
      if (leftSet.has(id)) {
        styleMap[id] = {
          width: `var(--dt-w-${i})`,
          left: `var(--dt-pin-left-${i})`,
        };
        classMap[id] = styles.pinnedLeft;
      } else if (rightSet.has(id)) {
        styleMap[id] = {
          width: `var(--dt-w-${i})`,
          right: `var(--dt-pin-right-${i})`,
        };
        classMap[id] = styles.pinnedRight;
      } else {
        styleMap[id] = { width: `var(--dt-w-${i})` };
        classMap[id] = "";
      }
    }
    return { colCellStyles: styleMap, colPinClass: classMap };
  }, [columnIds, columnPinning]);

  // Mirror columnSizing in a ref so the resize handler can read current widths
  // without re-binding listeners.
  const sizingRef = useRef<Record<string, number>>({});

  useLayoutEffect(() => {
    const el = tableContainerRef.current;
    if (!el) return;
    // Left offset for the sticky row-index cell (sits after the checkbox).
    el.style.setProperty("--dt-checkbox-w", `${selectable ? CHECKBOX_W : 0}px`);

    const widths: number[] = [];
    let total = FIXED_PREFIX_W;
    for (let i = 0; i < columnIds.length; i++) {
      const id = columnIds[i];
      const w = columnSizing[id] ?? DEFAULT_COL_W;
      sizingRef.current[id] = w;
      widths[i] = w;
      el.style.setProperty(`--dt-w-${i}`, `${w}px`);
      total += w;
    }
    el.style.setProperty("--dt-table-w", `${total}px`);

    // Sticky offsets for pinned columns. Left-pinned stack rightward from the
    // frozen prefix; right-pinned stack leftward from the right edge.
    const leftSet = new Set(columnPinning.left);
    const rightSet = new Set(columnPinning.right);
    let leftAcc = FIXED_PREFIX_W;
    for (let i = 0; i < columnIds.length; i++) {
      if (leftSet.has(columnIds[i])) {
        el.style.setProperty(`--dt-pin-left-${i}`, `${leftAcc}px`);
        leftAcc += widths[i];
      }
    }
    let rightAcc = 0;
    for (let i = columnIds.length - 1; i >= 0; i--) {
      if (rightSet.has(columnIds[i])) {
        el.style.setProperty(`--dt-pin-right-${i}`, `${rightAcc}px`);
        rightAcc += widths[i];
      }
    }
  }, [columnIds, columnSizing, FIXED_PREFIX_W, selectable, columnPinning]);

  const handleResizeStart = useCallback(
    (colId: string, colIdx: number, e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      const el = tableContainerRef.current;
      if (!el) return;
      const startX = e.clientX;
      const startW = sizingRef.current[colId] ?? DEFAULT_COL_W;

      // Snapshot the total minus the dragged column so we can recompute it
      // cheaply on every mousemove (just one addition).
      let totalRest = FIXED_PREFIX_W;
      for (const id of columnIds) {
        if (id !== colId) totalRest += sizingRef.current[id] ?? DEFAULT_COL_W;
      }

      const cssVar = `--dt-w-${colIdx}`;
      document.documentElement.classList.add("is-col-resizing");

      let lastWidth = startW;
      const onMove = (ev: MouseEvent) => {
        const next = Math.max(
          MIN_COL_W,
          Math.min(MAX_COL_W, startW + (ev.clientX - startX)),
        );
        if (next === lastWidth) return;
        lastWidth = next;
        el.style.setProperty(cssVar, `${next}px`);
        el.style.setProperty("--dt-table-w", `${totalRest + next}px`);
      };

      const onUp = () => {
        document.removeEventListener("mousemove", onMove);
        document.removeEventListener("mouseup", onUp);
        document.documentElement.classList.remove("is-col-resizing");
        sizingRef.current[colId] = lastWidth;
        // Commit final width to React state so it persists across renders.
        // Only one state update for the whole drag.
        setColumnSizing((prev) => ({ ...prev, [colId]: lastWidth }));
      };

      document.addEventListener("mousemove", onMove);
      document.addEventListener("mouseup", onUp);
    },
    [columnIds, FIXED_PREFIX_W],
  );

  const rowVirtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => tableContainerRef.current,
    estimateSize: () => 36,
    overscan: 10,
  });

  // --- Find in results ------------------------------------------------------
  // Searches the current page as displayed: sorted row order, visible columns
  // in render order. Deferred so typing stays responsive on large pages.
  const deferredQuery = useDeferredValue(searchOpen ? searchQuery : "");
  const rowData = useMemo(() => rows.map((row) => row.original), [rows]);
  const matches = useMemo(
    () => findMatches(rowData, columnIds, deferredQuery),
    [rowData, columnIds, deferredQuery],
  );
  const activeIndex = Math.min(
    activeMatchIndex,
    Math.max(matches.length - 1, 0),
  );
  const activeMatch = matches[activeIndex] ?? null;
  // Per-row sets, so each TableRow gets a stable prop and stays memoized.
  const matchesByRow = useMemo(() => {
    const byRow = new Map<number, Set<string>>();
    for (const { rowIndex, columnId } of matches) {
      let set = byRow.get(rowIndex);
      if (!set) byRow.set(rowIndex, (set = new Set()));
      set.add(columnId);
    }
    return byRow;
  }, [matches]);

  const openSearch = useCallback(() => {
    setSearchOpen(true);
    setSearchFocusToken((t) => t + 1);
  }, []);

  // Closing leaves the current match selected, so arrow keys carry on from it.
  const closeSearch = useCallback(() => {
    if (activeMatch) setSelectedCell(activeMatch);
    setSearchOpen(false);
    tableContainerRef.current?.focus();
  }, [activeMatch]);

  const handleSearchQueryChange = useCallback((query: string) => {
    setSearchQuery(query);
    setActiveMatchIndex(0);
  }, []);

  const goToNextMatch = useCallback(() => {
    if (matches.length === 0) return;
    setActiveMatchIndex((activeIndex + 1) % matches.length);
  }, [activeIndex, matches.length]);

  const goToPreviousMatch = useCallback(() => {
    if (matches.length === 0) return;
    setActiveMatchIndex((activeIndex - 1 + matches.length) % matches.length);
  }, [activeIndex, matches.length]);

  // Ctrl+F (Cmd+F) anywhere in the grid opens the search bar. Bound here, not
  // on the window, so the SQL editor keeps Ctrl+F for its own search.
  const handleMainAreaKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (!isFindShortcut(e)) return;
      e.preventDefault();
      e.stopPropagation();
      openSearch();
    },
    [openSearch],
  );

  // Bring the current match into view: the virtualizer renders its row, then
  // the cell is scrolled to horizontally.
  const activeMatchRow = activeMatch?.rowIndex;
  const activeMatchColumn = activeMatch?.columnId;
  useEffect(() => {
    if (activeMatchRow === undefined || activeMatchColumn === undefined) return;
    rowVirtualizer.scrollToIndex(activeMatchRow);
    const timer = setTimeout(() => {
      // Compared through the dataset, not a selector: column names can hold
      // any character.
      const cells =
        tableContainerRef.current?.querySelectorAll<HTMLElement>(
          `[data-cell-row="${activeMatchRow}"]`,
        ) ?? [];
      for (const cell of cells) {
        if (cell.dataset.cellCol === activeMatchColumn) {
          cell.scrollIntoView({ block: "nearest", inline: "nearest" });
          break;
        }
      }
    }, 0);
    return () => clearTimeout(timer);
  }, [activeMatchRow, activeMatchColumn, rowVirtualizer]);

  const selectedCellInfo = useMemo(() => {
    if (!selectedCell) return null;
    const row = rows[selectedCell.rowIndex];
    if (!row) return null;
    const value = row.original[selectedCell.columnId];
    const type =
      columnTypeMap[selectedCell.columnId] ||
      inferType(data, selectedCell.columnId);
    return {
      columnName: selectedCell.columnId,
      columnType: type,
      formattedValue: formatValue(value),
    };
  }, [selectedCell, rows, columnTypeMap, data]);

  const handleCopyCell = useCallback(() => {
    if (selectedCellInfo) {
      navigator.clipboard.writeText(selectedCellInfo.formattedValue);
      toastContext.success("Cell value copied to clipboard");
    }
  }, [selectedCellInfo, toastContext]);

  const startEditing = useCallback(
    (rowIndex: number, columnId: string) => {
      if (!cellActions?.onCellUpdate) return;
      const row = rows[rowIndex];
      if (!row) return;
      const value = row.original[columnId];
      setEditingCell({
        rowIndex,
        columnId,
        value: cellEditText(value, columnTypeMap[columnId]),
      });
    },
    [cellActions, rows, columnTypeMap],
  );

  const handleEditChange = useCallback((value: string) => {
    setEditingCell((prev) => (prev ? { ...prev, value } : null));
  }, []);

  const handleEditConfirm = useCallback(async () => {
    const cell = editingCell;
    setEditingCell(null);
    if (!cell || !cellActions?.onCellUpdate) return;
    const row = rows[cell.rowIndex];
    if (!row) return;
    const original = cellEditText(
      row.original[cell.columnId],
      columnTypeMap[cell.columnId],
    );
    if (cell.value === original) return;
    try {
      await cellActions.onCellUpdate(row.original, cell.columnId, cell.value);
      toastContext.success("Cell updated successfully");
    } catch {
      toastContext.error("Failed to update cell");
      // Parent handles additional error display
    }
  }, [editingCell, cellActions, rows, columnTypeMap, toastContext]);

  const handleEditCancel = useCallback(() => {
    setEditingCell(null);
  }, []);

  const handleSetNull = useCallback(
    async (rowIndex: number, columnId: string) => {
      if (!cellActions?.onCellUpdate) return;
      const row = rows[rowIndex];
      if (!row) return;
      try {
        await cellActions.onCellUpdate(row.original, columnId, null);
        toastContext.success("Cell set to NULL");
      } catch {
        toastContext.error("Failed to set cell to NULL");
        // Parent handles error display
      }
    },
    [cellActions, rows, toastContext],
  );

  const handleCellDoubleClick = useCallback(
    (rowIndex: number, columnId: string) => {
      startEditing(rowIndex, columnId);
    },
    [startEditing],
  );

  const copyRow = useCallback(
    (rowIndex: number) => {
      const row = rows[rowIndex];
      if (!row) return;
      const values = columnIds.map((h) => {
        const val = row.original[h];
        if (val === null || val === undefined) return "";
        if (typeof val === "object") return JSON.stringify(val);
        return String(val);
      });
      navigator.clipboard.writeText(
        [columnIds.join("\t"), values.join("\t")].join("\n"),
      );
      toastContext.success("Row copied to clipboard");
    },
    [rows, columnIds, toastContext],
  );

  const copyAsInsert = useCallback(
    (rowIndex: number) => {
      const row = rows[rowIndex];
      if (!row || !tableName) return;
      const values = columnIds.map((col) =>
        formatAsSqlLiteral(row.original[col]),
      );
      const qualified = schemaName
        ? `"${schemaName}"."${tableName}"`
        : `"${tableName}"`;
      const sql = `INSERT INTO ${qualified} (${columnIds.map((c) => `"${c}"`).join(", ")}) VALUES (${values.join(", ")});`;
      navigator.clipboard.writeText(sql);
      toastContext.success("INSERT statement copied to clipboard");
    },
    [rows, tableName, schemaName, columnIds, toastContext],
  );

  const handleTableKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (editingCell) return;
      if (!selectedCell) return;

      const colIdx = columnIds.indexOf(selectedCell.columnId);

      switch (e.key) {
        case "Enter":
        case "F2":
          if (cellActions?.onCellUpdate) {
            e.preventDefault();
            startEditing(selectedCell.rowIndex, selectedCell.columnId);
          }
          break;
        case "ArrowUp":
          e.preventDefault();
          if (selectedCell.rowIndex > 0) {
            const idx = selectedCell.rowIndex - 1;
            setSelectedCell({ rowIndex: idx, columnId: selectedCell.columnId });
            rowVirtualizer.scrollToIndex(idx);
          }
          break;
        case "ArrowDown":
          e.preventDefault();
          if (selectedCell.rowIndex < rows.length - 1) {
            const idx = selectedCell.rowIndex + 1;
            setSelectedCell({ rowIndex: idx, columnId: selectedCell.columnId });
            rowVirtualizer.scrollToIndex(idx);
          }
          break;
        case "ArrowLeft":
          e.preventDefault();
          if (colIdx > 0) {
            setSelectedCell({
              ...selectedCell,
              columnId: columnIds[colIdx - 1],
            });
          }
          break;
        case "ArrowRight":
          e.preventDefault();
          if (colIdx < columnIds.length - 1) {
            setSelectedCell({
              ...selectedCell,
              columnId: columnIds[colIdx + 1],
            });
          }
          break;
        case "Tab":
          e.preventDefault();
          if (e.shiftKey) {
            if (colIdx > 0) {
              setSelectedCell({
                ...selectedCell,
                columnId: columnIds[colIdx - 1],
              });
            } else if (selectedCell.rowIndex > 0) {
              const idx = selectedCell.rowIndex - 1;
              setSelectedCell({
                rowIndex: idx,
                columnId: columnIds[columnIds.length - 1],
              });
              rowVirtualizer.scrollToIndex(idx);
            }
          } else {
            if (colIdx < columnIds.length - 1) {
              setSelectedCell({
                ...selectedCell,
                columnId: columnIds[colIdx + 1],
              });
            } else if (selectedCell.rowIndex < rows.length - 1) {
              const idx = selectedCell.rowIndex + 1;
              setSelectedCell({ rowIndex: idx, columnId: columnIds[0] });
              rowVirtualizer.scrollToIndex(idx);
            }
          }
          break;
        case "Escape":
          setSelectedCell(null);
          break;
        case "c":
          if (e.ctrlKey || e.metaKey) {
            e.preventDefault();
            handleCopyCell();
          }
          break;
      }
    },
    [
      editingCell,
      selectedCell,
      columnIds,
      rows.length,
      rowVirtualizer,
      handleCopyCell,
      cellActions,
      startEditing,
    ],
  );

  useEffect(() => {
    if (!selectedCell) return;
    const timer = setTimeout(() => {
      const cellEl = tableContainerRef.current?.querySelector(
        `[data-cell-row="${selectedCell.rowIndex}"][data-cell-col="${selectedCell.columnId}"]`,
      ) as HTMLElement;
      if (cellEl) {
        cellEl.scrollIntoView({ block: "nearest", inline: "nearest" });
      }
    }, 0);
    return () => clearTimeout(timer);
  }, [selectedCell]);

  if (isLoading && data.length === 0) {
    return (
      <div className={styles.loadingState}>
        <div className={styles.loadingSpinner}>
          <Loader2 className={styles.spinnerIcon} size={24} />
          <div className={styles.scanLine} />
        </div>
        <span className={styles.loadingText}>Fetching records...</span>
      </div>
    );
  }

  const virtualRows = rowVirtualizer.getVirtualItems();

  return (
    <div className={styles.container}>
      <div className={styles.mainArea} onKeyDown={handleMainAreaKeyDown}>
        {searchOpen && (
          <GridSearch
            query={searchQuery}
            onQueryChange={handleSearchQueryChange}
            matchCount={matches.length}
            activeIndex={activeIndex}
            onNext={goToNextMatch}
            onPrevious={goToPreviousMatch}
            onClose={closeSearch}
            focusToken={searchFocusToken}
          />
        )}
        <div
          className={styles.wrapper}
          ref={tableContainerRef}
          tabIndex={-1}
          onKeyDown={handleTableKeyDown}
        >
          <table className={styles.table}>
            <thead>
              {table.getHeaderGroups().map((headerGroup) => (
                <tr key={headerGroup.id}>
                  {selectable && (
                    <th className={styles.checkboxCell}>
                      <label className={styles.checkbox}>
                        <input
                          type="checkbox"
                          checked={isAllSelected}
                          ref={(el) => {
                            if (el) el.indeterminate = isSomeSelected;
                          }}
                          onChange={toggleAllSelection}
                        />
                        <span className={styles.checkboxIndicator}>
                          {isAllSelected ? (
                            <Check size={12} />
                          ) : isSomeSelected ? (
                            <Minus size={12} />
                          ) : null}
                        </span>
                      </label>
                    </th>
                  )}
                  <th className={styles.rowIndex}>#</th>
                  {headerGroup.headers.map((header, headerIdx) => {
                    const sortDirection = header.column.getIsSorted();
                    const columnMeta = header.column.columnDef.meta as
                      { type: string } | undefined;
                    const isNumericType = isNumericColumn(columnMeta?.type);
                    const colId = header.column.id;

                    return (
                      <th
                        key={header.id}
                        className={`${styles.sortableHeader} ${
                          isNumericType ? styles.headerRight : ""
                        } ${colPinClass[colId] ?? ""}`}
                        style={colCellStyles[colId]}
                      >
                        <div
                          className={styles.headerContent}
                          onClick={header.column.getToggleSortingHandler()}
                        >
                          <div>
                            <span className={styles.columnName}>
                              {flexRender(
                                header.column.columnDef.header,
                                header.getContext(),
                              )}
                            </span>
                            <span className={styles.columnType}>
                              {columnMeta?.type || "unknown"}
                            </span>
                          </div>
                          <span className={styles.sortIcon}>
                            {sortDirection === "asc" && <ArrowUp size={12} />}
                            {sortDirection === "desc" && (
                              <ArrowDown size={12} />
                            )}
                          </span>
                        </div>
                        {/* Column resize handle — custom handler mutates CSS
                            variables directly to avoid per-pixel re-renders. */}
                        <div
                          onMouseDown={(ev) =>
                            handleResizeStart(colId, headerIdx, ev)
                          }
                          className={styles.resizer}
                        />
                      </th>
                    );
                  })}
                </tr>
              ))}
              {filtersVisible && filterActions && (
                <tr>
                  {selectable && (
                    <th className={filterStyles.filterRowPlaceholder} />
                  )}
                  <th className={filterStyles.filterRowPlaceholder} />
                  {table.getHeaderGroups()[0]?.headers.map((header) => {
                    const columnMeta = header.column.columnDef.meta as
                      { type: string } | undefined;
                    const pgType = columnMeta?.type ?? "unknown";
                    const colId = (
                      header.column.columnDef as { accessorKey: string }
                    ).accessorKey;
                    const filterInput = filterInputs[colId];

                    return (
                      <th
                        key={`filter-${header.id}`}
                        className={`${filterStyles.filterCell} ${colPinClass[colId] ?? ""}`}
                        style={colCellStyles[colId]}
                      >
                        <FilterCell
                          column={colId}
                          pgType={pgType}
                          value={filterInput?.value}
                          operator={filterInput?.operator}
                          onValueChange={setFilterValue}
                          onOperatorChange={setFilterOperator}
                          onClear={clearFilter}
                          enumValues={filterActions.enumValues?.[colId]}
                        />
                      </th>
                    );
                  })}
                </tr>
              )}
            </thead>
            <tbody
              style={{
                height:
                  data.length === 0
                    ? "100%"
                    : `${rowVirtualizer.getTotalSize()}px`,
                position: "relative",
              }}
            >
              {data.length === 0 ? (
                <tr>
                  <td
                    colSpan={columns.length + (selectable ? 1 : 0) + 1}
                    style={{ padding: "40px" }}
                  >
                    <div className={styles.emptyState}>
                      <Database size={32} className={styles.emptyIcon} />
                      <span className={styles.emptyText}>{emptyMessage}</span>
                    </div>
                  </td>
                </tr>
              ) : (
                virtualRows.map((virtualRow) => {
                  const row = rows[virtualRow.index];
                  return (
                    <TableRow
                      key={row.id}
                      row={row}
                      virtualRow={virtualRow}
                      isSelected={selectedIndices.has(virtualRow.index)}
                      isOdd={virtualRow.index % 2 === 1}
                      selectable={selectable}
                      pagination={pagination}
                      colCellStyles={colCellStyles}
                      colPinClass={colPinClass}
                      onToggleSelection={toggleRowSelection}
                      selectedCellColumnId={
                        selectedCell?.rowIndex === virtualRow.index
                          ? selectedCell.columnId
                          : null
                      }
                      matchColumnIds={matchesByRow.get(virtualRow.index)}
                      activeMatchColumnId={
                        activeMatch?.rowIndex === virtualRow.index
                          ? activeMatch.columnId
                          : null
                      }
                      onCellClick={handleCellClick}
                      onCellDoubleClick={handleCellDoubleClick}
                      onContextMenu={handleContextMenu}
                    />
                  );
                })
              )}
            </tbody>
          </table>
        </div>
        <div className={styles.tableFooter}>
          {allColumnIds.length > 0 && (
            <ColumnVisibilityMenu
              columns={orderedColumnIds.map((id) => ({ id, label: id }))}
              visibility={columnVisibility}
              onChange={setColumnVisibility}
              pinning={columnPinning}
              onPinChange={setColumnPinning}
              onOrderChange={setColumnOrder}
            />
          )}
          {filterActions && (
            <FilterBar
              visible={filtersVisible}
              activeCount={activeFilterCount}
              onToggle={() => setFiltersVisible((v) => !v)}
              onClearAll={clearAllFilters}
            />
          )}
          {hasCustomView && (
            <button
              type="button"
              className={styles.footerBtn}
              onClick={resetView}
              title="Reset sorting, filters, sizing, visibility & pinning"
              aria-label="Reset view"
            >
              <RotateCcw size={13} />
              <span>Reset</span>
            </button>
          )}
          {onRefresh && (
            <button
              type="button"
              className={styles.footerBtn}
              onClick={onRefresh}
              disabled={isLoading}
              title="Refresh data"
              aria-label="Refresh"
            >
              <RefreshCw
                size={13}
                className={isLoading ? styles.spin : undefined}
              />
              <span>Refresh</span>
            </button>
          )}
          {exportConfig && (
            <button
              type="button"
              className={styles.footerBtn}
              onClick={() => setExportMode("full")}
              title="Export"
            >
              <Download size={13} />
              <span>Export</span>
            </button>
          )}
          {pagination ? (
            <PaginationControls
              pagination={pagination}
              onPageChange={onPageChange}
              onPageSizeChange={onPageSizeChange}
            />
          ) : (
            <span className={styles.rowCount}>{data.length} rows</span>
          )}
        </div>
      </div>

      {((selectable && selectedIndices.size > 0) ||
        (selectedCellInfo && selectedCell)) && (
        <div className={styles.sidebar}>
          {selectable && selectedIndices.size > 0 && (
            <SelectionSidebarPanel
              selectedCount={selectedIndices.size}
              onClear={clearSelection}
              onCopy={
                selectionActions?.onCopyRows
                  ? () => selectionActions.onCopyRows?.(getSelectedRows())
                  : undefined
              }
              onDelete={
                selectionActions?.onDeleteRows
                  ? () => selectionActions.onDeleteRows?.(getSelectedRows())
                  : undefined
              }
              onExport={
                exportConfig ? () => setExportMode("selection") : undefined
              }
            />
          )}

          {selectedCellInfo && selectedCell && (
            <CellSidebarPanel
              columnName={selectedCellInfo.columnName}
              columnType={selectedCellInfo.columnType}
              value={selectedCellInfo.formattedValue}
              onCopy={handleCopyCell}
              onClear={clearCellSelection}
              onEdit={
                cellActions?.onCellUpdate
                  ? () =>
                      startEditing(selectedCell.rowIndex, selectedCell.columnId)
                  : undefined
              }
              onSetNull={
                cellActions?.onCellUpdate
                  ? () =>
                      handleSetNull(
                        selectedCell.rowIndex,
                        selectedCell.columnId,
                      )
                  : undefined
              }
              onCopyAsInsert={
                tableName
                  ? () => copyAsInsert(selectedCell.rowIndex)
                  : undefined
              }
              isEditing={
                editingCell?.rowIndex === selectedCell.rowIndex &&
                editingCell?.columnId === selectedCell.columnId
              }
              editValue={
                editingCell?.rowIndex === selectedCell.rowIndex &&
                editingCell?.columnId === selectedCell.columnId
                  ? editingCell?.value
                  : undefined
              }
              onEditChange={handleEditChange}
              onEditConfirm={handleEditConfirm}
              onEditCancel={handleEditCancel}
            />
          )}
        </div>
      )}

      {contextMenu &&
        createPortal(
          <ContextMenu
            x={contextMenu.x}
            y={contextMenu.y}
            onCopyCell={() => {
              const row = rows[contextMenu.rowIndex];
              if (row) {
                navigator.clipboard.writeText(
                  formatValue(row.original[contextMenu.columnId]),
                );
              }
              closeContextMenu();
            }}
            onCopyRow={() => {
              copyRow(contextMenu.rowIndex);
              closeContextMenu();
            }}
            onCopyAsInsert={
              tableName
                ? () => {
                    copyAsInsert(contextMenu.rowIndex);
                    closeContextMenu();
                  }
                : undefined
            }
            onEdit={
              cellActions?.onCellUpdate
                ? () => {
                    startEditing(contextMenu.rowIndex, contextMenu.columnId);
                    closeContextMenu();
                  }
                : undefined
            }
            onSetNull={
              cellActions?.onCellUpdate
                ? () => {
                    handleSetNull(contextMenu.rowIndex, contextMenu.columnId);
                    closeContextMenu();
                  }
                : undefined
            }
            followReference={(() => {
              const reference = canFollowReferences
                ? columnInfo?.find((c) => c.name === contextMenu.columnId)
                    ?.references
                : undefined;
              const value =
                rows[contextMenu.rowIndex]?.original[contextMenu.columnId];
              if (!reference || value === null || value === undefined) {
                return undefined;
              }
              return {
                label: `Open ${reference.table}`,
                onSelect: () => {
                  closeContextMenu();
                  followReferenceRef.current?.(reference, value);
                },
              };
            })()}
            onClose={closeContextMenu}
          />,
          document.body,
        )}

      {exportConfig && exportMode !== null && (
        <ExportDialog
          isOpen
          onClose={() => setExportMode(null)}
          source={exportConfig.source}
          columns={columnIds.map((id) => ({
            name: id,
            pgType: columnTypeMap[id],
          }))}
          pageRows={data}
          activeFilters={exportConfig.activeFilters ?? []}
          totalCount={exportConfig.totalCount}
          filteredCount={exportConfig.filteredCount}
          selectedRows={
            exportMode === "selection" ? getSelectedRows() : undefined
          }
        />
      )}
    </div>
  );
}
