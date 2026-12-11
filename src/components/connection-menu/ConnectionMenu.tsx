import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Copy, Pencil, Trash2 } from "lucide-react";
import { useConnectionActions } from "@context/ConnectionActionsContext";
import styles from "./ConnectionMenu.module.css";

const MENU_WIDTH = 180;
const MENU_HEIGHT = 120;

/** Spread onto a "…" button that opens the menu with `openFromButton`. */
export const TRIGGER_ATTR = "data-connection-menu-trigger";
export const triggerProps = { [TRIGGER_ATTR]: "" };

interface MenuState {
  x: number;
  y: number;
  connectionId: string;
}

function ConnectionMenu({
  x,
  y,
  connectionId,
  onClose,
}: MenuState & { onClose: () => void }) {
  const {
    openEditConnection,
    openDuplicateConnection,
    requestDeleteConnection,
  } = useConnectionActions();
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    menuRef.current?.querySelector("button")?.focus();

    const handleClick = (e: MouseEvent) => {
      const target = e.target as HTMLElement;
      // A trigger toggles the menu on click; closing here on mousedown first
      // would make that click reopen it.
      if (target.closest(`[${TRIGGER_ATTR}]`)) return;
      if (menuRef.current && !menuRef.current.contains(target)) onClose();
    };
    const handleKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        onClose();
        return;
      }
      if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
      e.preventDefault();
      const items = Array.from(
        menuRef.current?.querySelectorAll("button") ?? [],
      );
      const current = items.indexOf(
        document.activeElement as HTMLButtonElement,
      );
      const step = e.key === "ArrowDown" ? 1 : -1;
      items[(current + step + items.length) % items.length]?.focus();
    };
    const close = () => onClose();

    document.addEventListener("mousedown", handleClick);
    document.addEventListener("keydown", handleKey);
    window.addEventListener("blur", close);
    window.addEventListener("resize", close);
    return () => {
      document.removeEventListener("mousedown", handleClick);
      document.removeEventListener("keydown", handleKey);
      window.removeEventListener("blur", close);
      window.removeEventListener("resize", close);
    };
  }, [onClose]);

  const run = (action: (id: string) => void) => () => {
    onClose();
    action(connectionId);
  };

  return createPortal(
    <div
      ref={menuRef}
      role="menu"
      className={styles.menu}
      style={{
        left: Math.max(8, Math.min(x, window.innerWidth - MENU_WIDTH - 8)),
        top: Math.max(8, Math.min(y, window.innerHeight - MENU_HEIGHT - 8)),
      }}
      onContextMenu={(e) => e.preventDefault()}
    >
      <button
        role="menuitem"
        className={styles.item}
        onClick={run(openEditConnection)}
      >
        <Pencil size={14} />
        <span>Edit…</span>
      </button>
      <button
        role="menuitem"
        className={styles.item}
        onClick={run(openDuplicateConnection)}
      >
        <Copy size={14} />
        <span>Duplicate…</span>
      </button>
      <div className={styles.divider} />
      <button
        role="menuitem"
        className={styles.item}
        data-variant="danger"
        onClick={run(requestDeleteConnection)}
      >
        <Trash2 size={14} />
        <span>Delete…</span>
      </button>
    </div>,
    document.body,
  );
}

/**
 * Edit / Duplicate / Delete for a saved connection, opened either by
 * right-clicking a connection or from its "…" button.
 */
export function useConnectionMenu() {
  const [menu, setMenu] = useState<MenuState | null>(null);
  const close = useCallback(() => setMenu(null), []);

  /** For `onContextMenu`: opens at the pointer. */
  const openAtPointer = useCallback(
    (e: React.MouseEvent, connectionId: string) => {
      e.preventDefault();
      e.stopPropagation();
      setMenu({ x: e.clientX, y: e.clientY, connectionId });
    },
    [],
  );

  /** For a trigger button: opens below it, aligned to its right edge. */
  const openFromButton = useCallback(
    (e: React.MouseEvent<HTMLElement>, connectionId: string) => {
      e.preventDefault();
      e.stopPropagation();
      const rect = e.currentTarget.getBoundingClientRect();
      setMenu((prev) =>
        prev?.connectionId === connectionId
          ? null
          : {
              x: rect.right - MENU_WIDTH,
              y: rect.bottom + 4,
              connectionId,
            },
      );
    },
    [],
  );

  const element = menu ? <ConnectionMenu {...menu} onClose={close} /> : null;

  return {
    openAtPointer,
    openFromButton,
    menuFor: menu?.connectionId,
    element,
  };
}
