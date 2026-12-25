import { memo, useCallback, useEffect, useState } from "react";
import type { ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";

interface Props {
  /** Sync + menu controls moved up from the feed pane header on Windows. */
  feedActions?: ReactNode;
  /** Feed pane is scrolled: shrink the two controls to 90% with a subtle lift. */
  feedCompact?: boolean;
}

/**
 * Windows-only title bar. Native decorations are disabled in
 * `tauri.windows.conf.json` so the client area reaches the window edge with no
 * separator line, matching the macOS Overlay title bar. This bar supplies the
 * drag region and the three window controls that decorations would normally
 * provide.
 *
 * The bar floats above the workspace (see `.win-overlay` in styles.css) and is
 * deliberately transparent: each column's header below paints its own frosted
 * glass, so scrolling content passes under the bar through a single layer of
 * glass. The two feed controls are hosted in the brand segment so they sit at
 * the same height as the window buttons. The hairlines line up with the
 * workspace splitters. macOS is untouched.
 */
function WindowsTitleBar({ feedActions, feedCompact }: Props) {
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    const win = getCurrentWindow();
    let alive = true;
    void win.isMaximized().then((value) => {
      if (alive) setMaximized(value);
    });
    let unlistenResize: (() => void) | null = null;
    void win.onResized(() => {
      void win.isMaximized().then((value) => {
        if (alive) setMaximized(value);
      });
    }).then((unlisten) => {
      if (alive) unlistenResize = unlisten;
      else unlisten();
    });
    return () => {
      alive = false;
      unlistenResize?.();
    };
  }, []);

  const minimize = useCallback(() => void getCurrentWindow().minimize(), []);
  const toggle = useCallback(() => {
    void getCurrentWindow().toggleMaximize();
  }, []);
  const close = useCallback(() => void getCurrentWindow().close(), []);

  return (
    <div className="win-titlebar">
      <div className="win-titlebar-brand">
        <div
          className="win-titlebar-brand-drag"
          data-tauri-drag-region
          onDoubleClick={toggle}
        >
          <img className="win-titlebar-logo" src="/dews-icon.png" alt="" />
          <span className="win-titlebar-name">Dews</span>
        </div>
        {feedActions && (
          <div className={`win-titlebar-feed-actions${feedCompact ? " compact" : ""}`}>
            <div className="win-titlebar-feed-actions-inner">{feedActions}</div>
          </div>
        )}
      </div>
      {/* Two hairlines mirror the workspace splitters so the column divisions
          run unbroken from the title bar down through the panes. Both follow
          the same CSS width variables that the splitter drag updates. */}
      <div className="win-titlebar-sep" data-splitter="feed" />
      <div
        className="win-titlebar-article"
        data-tauri-drag-region
        onDoubleClick={toggle}
      />
      <div className="win-titlebar-sep" data-splitter="article" />
      <div className="win-titlebar-drag" data-tauri-drag-region onDoubleClick={toggle} />
      <div className="win-titlebar-controls">
        <button className="win-titlebar-btn" onClick={minimize} title="最小化" aria-label="最小化">
          <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2 6h8" /></svg>
        </button>
        <button className="win-titlebar-btn" onClick={toggle} title={maximized ? "还原" : "最大化"} aria-label={maximized ? "还原" : "最大化"}>
          {maximized ? (
            <svg viewBox="0 0 12 12" aria-hidden="true">
              <path d="M4 1.5h6.5" />
              <path d="M1.5 4h6.5v6.5H1.5z" />
            </svg>
          ) : (
            <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M1.5 1.5h9v9h-9z" /></svg>
          )}
        </button>
        <button className="win-titlebar-btn close" onClick={close} title="关闭" aria-label="关闭">
          <svg viewBox="0 0 12 12" aria-hidden="true"><path d="M2.5 2.5l7 7M9.5 2.5l-7 7" /></svg>
        </button>
      </div>
    </div>
  );
}

export default memo(WindowsTitleBar);
