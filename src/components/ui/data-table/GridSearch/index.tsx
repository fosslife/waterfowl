import { useEffect, useRef } from "react";
import { ChevronDown, ChevronUp, X } from "lucide-react";
import { formatValue } from "@utils/sql";
import styles from "./GridSearch.module.css";

export interface SearchMatch {
  rowIndex: number;
  columnId: string;
}

/**
 * Every cell whose displayed text contains `query`, ignoring case, in reading
 * order: row by row, and left to right within a row in `columnIds` order.
 * Searches the data rather than the DOM because rows are virtualized.
 */
export function findMatches(
  rows: readonly Record<string, unknown>[],
  columnIds: readonly string[],
  query: string,
): SearchMatch[] {
  const needle = query.toLowerCase();
  if (needle === "") return [];
  const matches: SearchMatch[] = [];
  for (let rowIndex = 0; rowIndex < rows.length; rowIndex++) {
    const row = rows[rowIndex];
    for (const columnId of columnIds) {
      if (formatValue(row[columnId]).toLowerCase().includes(needle)) {
        matches.push({ rowIndex, columnId });
      }
    }
  }
  return matches;
}

/** True for Ctrl+F, or Cmd+F on macOS. */
export function isFindShortcut(e: {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}): boolean {
  return (e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "f";
}

interface GridSearchProps {
  query: string;
  onQueryChange: (query: string) => void;
  matchCount: number;
  /** Index into the matches of the current one; ignored when none. */
  activeIndex: number;
  onNext: () => void;
  onPrevious: () => void;
  onClose: () => void;
  /** Bumped each time Ctrl+F is pressed, to refocus an already open bar. */
  focusToken: number;
}

export function GridSearch({
  query,
  onQueryChange,
  matchCount,
  activeIndex,
  onNext,
  onPrevious,
  onClose,
  focusToken,
}: GridSearchProps) {
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, [focusToken]);

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") {
      e.preventDefault();
      if (e.shiftKey) onPrevious();
      else onNext();
    } else if (e.key === "Escape") {
      e.preventDefault();
      onClose();
    }
  };

  const status =
    query === ""
      ? ""
      : matchCount === 0
        ? "No results"
        : `${activeIndex + 1} of ${matchCount}`;

  return (
    <div className={styles.bar} role="search">
      <div className={styles.controls}>
        <input
          ref={inputRef}
          className={styles.input}
          type="text"
          value={query}
          placeholder="Find in results"
          aria-label="Find in results"
          spellCheck={false}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={handleKeyDown}
        />
        <span
          className={`${styles.status} ${
            query !== "" && matchCount === 0 ? styles.statusEmpty : ""
          }`}
          aria-live="polite"
        >
          {status}
        </span>
        <button
          type="button"
          className={styles.button}
          onClick={onPrevious}
          disabled={matchCount === 0}
          title="Previous match (Shift+Enter)"
          aria-label="Previous match"
        >
          <ChevronUp size={14} />
        </button>
        <button
          type="button"
          className={styles.button}
          onClick={onNext}
          disabled={matchCount === 0}
          title="Next match (Enter)"
          aria-label="Next match"
        >
          <ChevronDown size={14} />
        </button>
        <button
          type="button"
          className={styles.button}
          onClick={onClose}
          title="Close (Escape)"
          aria-label="Close search"
        >
          <X size={14} />
        </button>
      </div>
      <div className={styles.hint}>
        <kbd>Enter</kbd> next · <kbd>Shift+Enter</kbd> previous · <kbd>Esc</kbd>{" "}
        close
      </div>
    </div>
  );
}
