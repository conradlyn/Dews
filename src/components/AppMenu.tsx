import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Account } from "../types";
import Icon from "./icons";

interface Props {
  accounts: Account[];
  activeAccountId: number | null;
  onSwitchAccount: (id: number) => void;
  onSettings: () => void;
  onAddFeed: () => void;
  onSearch: () => void;
  updateAvailable: boolean;
}

function AppMenu({
  accounts,
  activeAccountId,
  onSwitchAccount,
  onSettings,
  onAddFeed,
  onSearch,
  updateAvailable,
}: Props) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const triggerRef = useRef<HTMLButtonElement | null>(null);
  const popoverRef = useRef<HTMLDivElement | null>(null);
  const [position, setPosition] = useState<{ left: number; top: number } | null>(null);
  const leaveTimer = useRef<number | null>(null);

  const clearLeaveTimer = () => {
    if (leaveTimer.current !== null) {
      window.clearTimeout(leaveTimer.current);
      leaveTimer.current = null;
    }
  };

  // Same interaction as the reading outline: clicking opens it, lingering
  // keeps it open, and moving the pointer away folds it back after a short
  // grace period so a glance across the pane does not close it immediately.
  const scheduleClose = () => {
    clearLeaveTimer();
    leaveTimer.current = window.setTimeout(() => setOpen(false), 220);
  };

  useEffect(() => clearLeaveTimer, []);

  useEffect(() => {
    if (!open) return;
    const close = (event: MouseEvent) => {
      const target = event.target as Node;
      if (!rootRef.current?.contains(target) && !popoverRef.current?.contains(target)) {
        clearLeaveTimer();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  // The popover is portaled out of the feed pane so the pane's clipping and
  // stacking cannot cover it. Anchor it under the trigger, opening left/down
  // like the reading outline, and keep it inside the window.
  useLayoutEffect(() => {
    if (!open) return;
    const place = () => {
      const trigger = triggerRef.current;
      const popover = popoverRef.current;
      if (!trigger || !popover) return;
      const rect = trigger.getBoundingClientRect();
      const width = popover.offsetWidth;
      const height = popover.offsetHeight;
      const left = Math.max(8, Math.min(rect.right - width, window.innerWidth - width - 8));
      const top =
        rect.bottom + 6 + height > window.innerHeight - 8
          ? Math.max(8, rect.top - height - 6)
          : rect.bottom + 6;
      setPosition({ left, top });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [open]);

  const run = (action: () => void) => {
    clearLeaveTimer();
    setOpen(false);
    action();
  };

  const popover = open
    ? createPortal(
        <div
          ref={popoverRef}
          className="app-menu-popover"
          role="menu"
          style={{ left: position?.left ?? 0, top: position?.top ?? 0 }}
          onMouseEnter={clearLeaveTimer}
          onMouseLeave={scheduleClose}
        >
          <div className="app-menu-label">账户</div>
          {accounts.map((account) => {
            const active = account.id === activeAccountId;
            return (
              <button
                key={account.id}
                role="menuitemradio"
                aria-checked={active}
                className={`app-menu-item${active ? " active" : ""}`}
                onClick={() => run(() => onSwitchAccount(account.id))}
              >
                <span className="app-menu-dot" aria-hidden="true" />
                <span className="app-menu-name">{account.name}</span>
              </button>
            );
          })}
          <div className="app-menu-divider" />
          <button className="app-menu-item" onClick={() => run(onSettings)}>
            <Icon name="settings" className="app-menu-icon" />
            <span className="app-menu-name">选项</span>
            {updateAvailable && <span className="app-menu-badge">可更新</span>}
          </button>
          <button className="app-menu-item" onClick={() => run(onAddFeed)}>
            <Icon name="add-feed" className="app-menu-icon" />
            <span className="app-menu-name">增加订阅</span>
          </button>
          <button className="app-menu-item" onClick={() => run(onSearch)}>
            <Icon name="search" className="app-menu-icon" />
            <span className="app-menu-name">搜索</span>
          </button>
        </div>,
        document.querySelector(".app-shell") ?? document.body,
      )
    : null;

  return (
    <>
      {popover}
      <div
        className="app-menu"
        ref={rootRef}
        onMouseEnter={clearLeaveTimer}
        onMouseLeave={scheduleClose}
      >
        <button
          ref={triggerRef}
          className={`app-menu-trigger${open ? " open" : ""}`}
          onClick={() => {
            clearLeaveTimer();
            setPosition(null);
            setOpen((value) => !value);
          }}
          data-tip="设置"
          aria-label="设置"
          aria-haspopup="menu"
          aria-expanded={open}
        >
          <Icon name="menu" />
        </button>
      </div>
    </>
  );
}

export default memo(AppMenu);
