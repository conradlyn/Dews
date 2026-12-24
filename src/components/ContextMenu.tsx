import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface ContextMenuItem {
  key: string;
  label: string;
  danger?: boolean;
  onSelect: () => void;
}

interface Props {
  x: number;
  y: number;
  items: ContextMenuItem[];
  onClose: () => void;
}

/**
 * Application-owned context menu. The webview's own menu offers refresh,
 * print and view-source, none of which belong in a reader, so every context
 * menu is drawn here. Moving the pointer out dismisses it.
 */
export default function ContextMenu({ x, y, items, onClose }: Props) {
  const ref = useRef<HTMLDivElement | null>(null);
  const [pos, setPos] = useState({ left: x, top: y });

  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const left = Math.max(8, Math.min(x, window.innerWidth - el.offsetWidth - 8));
    const top = Math.max(8, Math.min(y, window.innerHeight - el.offsetHeight - 8));
    setPos({ left, top });
  }, [x, y, items]);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return createPortal(
    <div
      ref={ref}
      className="app-menu-popover article-context-menu"
      role="menu"
      style={{ left: pos.left, top: pos.top }}
      onMouseDown={(e) => e.stopPropagation()}
      onMouseLeave={onClose}
      onContextMenu={(e) => e.preventDefault()}
    >
      {items.map((item) => (
        <button
          key={item.key}
          className={`app-menu-item${item.danger ? " danger" : ""}`}
          onClick={() => {
            onClose();
            item.onSelect();
          }}
        >
          <span className="app-menu-name">{item.label}</span>
        </button>
      ))}
    </div>,
    document.querySelector(".app-shell") ?? document.body,
  );
}
