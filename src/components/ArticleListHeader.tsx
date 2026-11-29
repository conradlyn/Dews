import { memo, useEffect, useRef, useState } from "react";
import { api } from "../api";
import {
  faviconUrl as buildFaviconUrl,
  feedOrigin,
  secureOrigin,
} from "../favicon";
import type { AppData, Scope } from "../types";
import Icon from "./icons";

interface Props {
  data: AppData;
  scope: Scope;
  scopeTitle: string;
  articleCount: number;
  hasUnread: boolean;
  scrolled: boolean;
  onAddFeed: () => void;
  onSync: () => void;
  syncing: boolean;
  query: string;
  onQueryChange: (query: string) => void;
  onFilter: (filter: string) => void;
  onMarkAllRead: () => void;
}

function ArticleListHeader({
  data,
  scope,
  scopeTitle,
  articleCount,
  hasUnread,
  scrolled,
  onAddFeed,
  onSync,
  syncing,
  query,
  onQueryChange,
  onFilter,
  onMarkAllRead,
}: Props) {
  const settings = data.settings;
  const compactButtons = settings.button_style === "icon";
  const feedById = new Map(data.feeds.map((f) => [f.id, f] as const));
  const scopeFeed = scope.type === "feed" ? feedById.get(scope.id) ?? null : null;
  const scopeLabel = scopeFeed?.title
    ?? (scope.type === "group"
      ? data.groups.find((g) => g.id === scope.id)?.name ?? scopeTitle
      : scopeTitle);

  // Same favicon source and native fallback as the sidebar rows.
  const directIcon = scopeFeed ? buildFaviconUrl(scopeFeed) : null;
  const [resolvedIcon, setResolvedIcon] = useState<string | null>(null);
  const [iconFailed, setIconFailed] = useState(false);
  const attempted = useRef(false);
  useEffect(() => {
    setResolvedIcon(null);
    setIconFailed(false);
    attempted.current = false;
  }, [scopeFeed?.id]);
  const icon = resolvedIcon ?? (iconFailed ? null : directIcon);
  const fallback = scope.type === "unread" ? "📥" : scope.type === "starred" ? "⭐" : "🗂";

  const onIconError = () => {
    setIconFailed(true);
    if (!scopeFeed || attempted.current) return;
    const origin = feedOrigin(scopeFeed);
    if (!origin) return;
    attempted.current = true;
    void api
      .fetchFavicon(secureOrigin(origin))
      .then((dataUrl) => {
        setResolvedIcon(dataUrl);
        setIconFailed(false);
      })
      .catch(() => {
        // Keep the neutral glyph when the site has no usable icon.
      });
  };

  return (
    <div className={`pane-head${scrolled ? " frosted" : ""}`}>
      <div className="pane-title">
        <span className="pane-title-label">
          {icon ? (
            <img className="pane-favicon" src={icon} alt="" onError={onIconError} />
          ) : (
            <span className="pane-favicon-fallback">{fallback}</span>
          )}
          <span className="pane-title-text" title={scopeLabel}>{scopeLabel}</span>
        </span>
        <small>{articleCount} 篇</small>
      </div>
      <div className="pane-tools">
        <button
          className={`tool-btn quiet pane-tool${compactButtons ? " icon-only" : ""}`}
          onClick={onAddFeed}
          title="添加订阅"
        >
          <Icon name="add-feed" size={14} />
          {!compactButtons && <span>添加订阅</span>}
        </button>
        <button
          className={`tool-btn quiet pane-tool${compactButtons ? " icon-only" : ""}`}
          disabled={syncing}
          onClick={onSync}
          title={syncing ? "同步中…" : "同步"}
        >
          <Icon name="sync" size={14} className={syncing ? "spinning" : undefined} />
          {!compactButtons && <span>{syncing ? "同步中…" : "同步"}</span>}
        </button>
        <input
          className="search-box pane-search"
          type="text"
          placeholder="搜索标题 / 摘要 / 正文"
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
        />
      </div>
      <div className="pane-actions">
        <div className="segmented">
          {([
            ["all", "全部", "all"],
            ["unread", "未读", "unread"],
            ["read", "已读", "read"],
          ] as const).map(([value, label, icon]) => (
            <button
              key={value}
              className={`filter-chip${settings.filter === value ? " on" : ""}`}
              onClick={() => onFilter(value)}
              title={label}
            >
              <Icon name={icon} />
              <span>{label}</span>
            </button>
          ))}
        </div>
        <button
          className="filter-chip mark-all-read"
          onClick={onMarkAllRead}
          disabled={!hasUnread}
          title="将当前列表中的文章全部标为已读"
        >
          <Icon name="check-all" />
          <span>全部已读</span>
        </button>
      </div>
    </div>
  );
}

export default memo(ArticleListHeader);
