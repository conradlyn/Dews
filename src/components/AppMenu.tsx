import { memo, useEffect, useRef, useState } from "react";
import type { Account } from "../types";

interface Props {
  accounts: Account[];
  activeAccountId: number | null;
  unreadByAccount: Map<number, number>;
  accountKindLabel: (kind: Account["kind"]) => string;
  onSwitchAccount: (id: number) => void;
  onSettings: () => void;
  onAddFeed: () => void;
  onSearch: () => void;
  updateAvailable: boolean;
}

function AppMenu({
  accounts,
  activeAccountId,
  unreadByAccount,
  accountKindLabel,
  onSwitchAccount,
  onSettings,
  onAddFeed,
  onSearch,
  updateAvailable,
}: Props) {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!open) return;
    const close = (event: MouseEvent) => {
      if (!rootRef.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  const run = (action: () => void) => {
    setOpen(false);
    action();
  };

  return (
    <div className="app-menu" ref={rootRef}>
      <button
        className={`app-menu-trigger${open ? " open" : ""}`}
        onClick={() => setOpen((value) => !value)}
        title="菜单"
        aria-haspopup="menu"
        aria-expanded={open}
      >
        ☰
      </button>
      {open && (
        <div className="app-menu-popover" role="menu">
          <div className="app-menu-label">账户</div>
          {accounts.map((account) => {
            const count = unreadByAccount.get(account.id) ?? 0;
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
                <span className="app-menu-kind">{accountKindLabel(account.kind)}</span>
                {count > 0 && <span className="app-menu-count">{count}</span>}
              </button>
            );
          })}
          <div className="app-menu-divider" />
          <button className="app-menu-item" onClick={() => run(onSettings)}>
            <span className="app-menu-name">选项</span>
            {updateAvailable && <span className="app-menu-badge">可更新</span>}
          </button>
          <button className="app-menu-item" onClick={() => run(onAddFeed)}>
            <span className="app-menu-name">增加订阅</span>
          </button>
          <button className="app-menu-item" onClick={() => run(onSearch)}>
            <span className="app-menu-name">搜索</span>
          </button>
        </div>
      )}
    </div>
  );
}

export default memo(AppMenu);
