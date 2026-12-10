import { memo } from "react";
import { Check } from "lucide-react";
import { flexRender } from "@tanstack/react-table";
import type { PaginationState } from "./DataTable";
import { isNumericColumn } from "@utils/sql";
import styles from "./DataTable.module.css";

interface TableRowProps {
  row: any;
  virtualRow: { index: number; size: number; start: number };
  isSelected: boolean;
  isOdd: boolean;
  selectable: boolean;
  pagination?: PaginationState;
  /** Stable per-column cell styles keyed by columnId (width CSS var plus, for
   *  pinned columns, a sticky left/right offset var). The vars are updated by
   *  the DataTable wrapper during resize, so the row never re-renders on width
   *  changes. */
  colCellStyles: Record<string, React.CSSProperties>;
  /** Pin class (left/right) per columnId; empty string for unpinned. */
  colPinClass: Record<string, string>;
  onToggleSelection: (index: number) => void;
  selectedCellColumnId?: string | null;
  /** Columns of this row whose text matches the grid search. */
  matchColumnIds?: ReadonlySet<string>;
  /** Column of the current search match, when it is in this row. */
  activeMatchColumnId?: string | null;
  onCellClick?: (rowIndex: number, columnId: string) => void;
  onCellDoubleClick?: (rowIndex: number, columnId: string) => void;
  onContextMenu?: (
    e: React.MouseEvent,
    rowIndex: number,
    columnId: string,
  ) => void;
}

/**
 * `pgType` matters for strings: an `int8` past 2^53 arrives as a string so it
 * stays exact, and `numeric` always does, but both should still read as
 * numbers.
 */
function getCellClass(val: any, pgType: string | undefined): string {
  if (val === null || val === undefined) return styles.cellNull;
  if (typeof val === "number") return styles.cellNumber;
  if (typeof val === "string" && isNumericColumn(pgType))
    return styles.cellNumber;
  if (typeof val === "boolean") return styles.cellBoolean;
  if (Array.isArray(val)) return styles.cellArray;
  if (typeof val === "object") return styles.cellJson;
  return "";
}

export const TableRow = memo(function TableRow({
  row,
  virtualRow,
  isSelected,
  isOdd,
  selectable,
  pagination,
  colCellStyles,
  colPinClass,
  onToggleSelection,
  selectedCellColumnId,
  matchColumnIds,
  activeMatchColumnId,
  onCellClick,
  onCellDoubleClick,
  onContextMenu,
}: TableRowProps) {
  return (
    <tr
      data-index={virtualRow.index}
      data-selected={isSelected}
      className={isOdd ? styles.zebraRow : undefined}
      style={{
        position: "absolute",
        top: 0,
        left: 0,
        height: `${virtualRow.size}px`,
        transform: `translateY(${virtualRow.start}px)`,
      }}
    >
      {selectable && (
        <td className={styles.checkboxCell}>
          <label className={styles.checkbox}>
            <input
              type="checkbox"
              checked={isSelected}
              onChange={() => onToggleSelection(virtualRow.index)}
            />
            <span className={styles.checkboxIndicator}>
              {isSelected && <Check size={12} />}
            </span>
          </label>
        </td>
      )}
      <td className={styles.rowIndex}>
        {pagination
          ? pagination.page * pagination.pageSize + virtualRow.index + 1
          : virtualRow.index + 1}
      </td>
      {row.getVisibleCells().map((cell: any) => {
        const value = cell.getValue();
        const columnId = cell.column.id;
        const isCellSelected = selectedCellColumnId === columnId;
        const cellClass = getCellClass(value, cell.column.columnDef.meta?.type);
        const pinClass = colPinClass[columnId] ?? "";
        return (
          <td
            key={cell.id}
            className={[
              cellClass,
              pinClass,
              isCellSelected ? styles.cellSelected : "",
              activeMatchColumnId === columnId
                ? styles.cellMatchActive
                : matchColumnIds?.has(columnId)
                  ? styles.cellMatch
                  : "",
            ]
              .filter(Boolean)
              .join(" ")}
            style={colCellStyles[columnId]}
            data-cell-row={virtualRow.index}
            data-cell-col={columnId}
            onClick={() => onCellClick?.(virtualRow.index, columnId)}
            onDoubleClick={() =>
              onCellDoubleClick?.(virtualRow.index, columnId)
            }
            onContextMenu={(e) =>
              onContextMenu?.(e, virtualRow.index, columnId)
            }
          >
            {flexRender(cell.column.columnDef.cell, cell.getContext())}
          </td>
        );
      })}
    </tr>
  );
});
