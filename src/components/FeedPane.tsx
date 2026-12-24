import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { ReactNode } from "react";
import { api } from "../api";
import {
  faviconUrl as buildFaviconUrl,
  feedOrigin,
  secureOrigin,
} from "../favicon";
import type { AppSettings, Article, Feed, FeedGroup, Scope } from "../types";

interface Props {
  /** Feeds of the active account only. */
  feeds: Feed[];
  /** Groups of the active account only. */
  groups: FeedGroup[];
  /** Articles of the active account only, used for the unread counters. */
  articles: Article[];
  settings: AppSettings;
  scope: Scope;
  onScope: (scope: Scope) => void;
  onRemoveFeed: (id: string) => void;
  onEditFeed: (feed: Feed) => void;
  onShareFeed: (feed: Feed) => void;
  menuSlot?: ReactNode;
  syncSlot?: ReactNode;
}

function sameScope(a: Scope, b: Scope): boolean {
  if (a.type !== b.type) return false;
  if ("id" in a && "id" in b) return a.id === b.id;
  return true;
}

function FeedPane({
  feeds,
  groups,
  articles,
  settings,
  scope,
  onScope,
  onRemoveFeed,
  onEditFeed,
  onShareFeed,
  menuSlot,
  syncSlot,
}: Props) {
  const [collapsed, setCollapsed] = useState<Record<string, boolean>>({});
  const [scrolled, setScrolled] = useState(false);
  const [failedIcons, setFailedIcons] = useState<Set<string>>(new Set());
  const [resolvedIcons, setResolvedIcons] = useState<Record<string, string>>({});
  const attemptedIcons = useRef<Set<string>>(new Set());
  const [contextMenu, setContextMenu] = useState<{
    feedId: string;
    x: number;
    y: number;
  } | null>(null);
  const menuRef = useRef<HTMLDivElement | null>(null);
  const [menuPos, setMenuPos] = useState<{ left: number; top: number } | null>(null);
  /**
   * Inline delete confirmation. The first click turns the button into a red
   * "确定删除？" chip; leaving the chip cancels it, a second click deletes.
   */
  const [confirmRowDeleteId, setConfirmRowDeleteId] = useState<string | null>(null);
  const [confirmMenuDelete, setConfirmMenuDelete] = useState(false);

  useEffect(() => {
    if (!contextMenu) {
      setConfirmMenuDelete(false);
      return;
    }
    const close = () => { setContextMenu(null); setConfirmMenuDelete(false); };
    const onKey = (e: KeyboardEvent) => { if (e.key === "Escape") close(); };
    document.addEventListener("mousedown", close);
    window.addEventListener("resize", close);
    window.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", close);
      window.removeEventListener("resize", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [contextMenu]);

  useLayoutEffect(() => {
    if (!contextMenu || !menuRef.current) return;
    const el = menuRef.current;
    const left = Math.max(8, Math.min(contextMenu.x, window.innerWidth - el.offsetWidth - 8));
    const top = Math.max(8, Math.min(contextMenu.y, window.innerHeight - el.offsetHeight - 8));
    setMenuPos({ left, top });
  }, [contextMenu]);

  // FreshRSS subscription data often has no website field and feeds are
  // identified as "feed/2". Article links still carry the real site origin,
  // so derive one per feed as a fallback for favicon lookup.
  const siteOriginByFeed = useMemo(() => {
    const needed = new Set(feeds.map((f) => f.id));
    const map = new Map<string, string>();
    for (const article of articles) {
      if (needed.size === 0) break;
      if (!needed.has(article.feed_id) || !article.link) continue;
      try {
        const url = new URL(article.link);
        if (url.protocol !== "http:" && url.protocol !== "https:") continue;
        map.set(article.feed_id, url.origin);
        needed.delete(article.feed_id);
      } catch {
        // Ignore malformed article links.
      }
    }
    return map;
  }, [articles, feeds]);

  const faviconFor = (feed: Feed): string | null =>
    buildFaviconUrl(feed, siteOriginByFeed.get(feed.id));

  const unreadByFeed = useMemo(() => {
    const map = new Map<string, number>();
    for (const article of articles) {
      if (article.is_read) continue;
      map.set(article.feed_id, (map.get(article.feed_id) ?? 0) + 1);
    }
    return map;
  }, [articles]);

  const unreadTotal = articles.filter((a) => !a.is_read).length;
  const starredTotal = articles.filter((a) => a.is_starred).length;

  const unreadInGroup = (groupId: string) =>
    feeds
      .filter((f) => f.group_id === groupId)
      .reduce((sum, f) => sum + (unreadByFeed.get(f.id) ?? 0), 0);

  const feedRow = (feed: Feed, nested = false) => {
    const count = unreadByFeed.get(feed.id) ?? 0;
    const icon = resolvedIcons[feed.id] ?? faviconFor(feed);
    const showIcon = !!icon && !failedIcons.has(feed.id);
    const confirming = confirmRowDeleteId === feed.id;
    return (
      <div
        key={feed.id}
        className={`feed-row${nested ? " nested" : ""}${sameScope(scope, { type: "feed", id: feed.id }) ? " selected" : ""}${confirming ? " confirm-delete" : ""}`}
        onClick={() => onScope({ type: "feed", id: feed.id })}
        onContextMenu={(e) => {
          e.preventDefault();
          e.stopPropagation();
          setMenuPos(null);
          setConfirmRowDeleteId(null);
          setConfirmMenuDelete(false);
          setContextMenu({ feedId: feed.id, x: e.clientX, y: e.clientY });
        }}
        title={feed.url}
      >
        {showIcon ? (
          <img
            className="favicon icon-img"
            src={icon}
            alt=""
            onError={() => {
              setFailedIcons((prev) => new Set(prev).add(feed.id));
              const origin = feedOrigin(feed, siteOriginByFeed.get(feed.id));
              if (!origin || attemptedIcons.current.has(feed.id)) return;
              attemptedIcons.current.add(feed.id);
              void api
                .fetchFavicon(secureOrigin(origin))
                .then((dataUrl) => {
                  setResolvedIcons((prev) => ({ ...prev, [feed.id]: dataUrl }));
                  setFailedIcons((prev) => {
                    const next = new Set(prev);
                    next.delete(feed.id);
                    return next;
                  });
                })
                .catch(() => {
                  // Keep the neutral placeholder if the site has no icon.
                });
            }}
          />
        ) : (
          <span className="favicon">📰</span>
        )}
        <span className="label">{feed.title || "(无标题)"}</span>
        {count > 0 && <span className="count">{count}</span>}
        {feed.failure_count > 0 && <span className="count" title="同步失败">⚠</span>}
        <button
          className={`remove${confirming ? " confirming" : ""}`}
          title={confirming ? "再次点击确认删除" : "删除此订阅源"}
          onClick={(e) => {
            e.stopPropagation();
            if (!confirming) {
              setConfirmRowDeleteId(feed.id);
              return;
            }
            setConfirmRowDeleteId(null);
            onRemoveFeed(feed.id);
          }}
          onMouseLeave={() => {
            // Leaving the chip cancels the pending deletion.
            if (confirming) setConfirmRowDeleteId(null);
          }}
        >
          {confirming ? "确定删除？" : "×"}
        </button>
      </div>
    );
  };

  const visibleGroups = groups.filter((g) => feeds.some((f) => f.group_id === g.id));
  const ungrouped = feeds.filter(
    (f) => !f.group_id || !groups.some((g) => g.id === f.group_id),
  );

  const contextFeed = contextMenu ? feeds.find((f) => f.id === contextMenu.feedId) ?? null : null;
  const contextPopover = contextFeed
    ? createPortal(
        <div
          ref={menuRef}
          className="app-menu-popover feed-context-menu"
          role="menu"
          style={{ left: menuPos?.left ?? contextMenu!.x, top: menuPos?.top ?? contextMenu!.y }}
          onMouseDown={(e) => e.stopPropagation()}
          onMouseLeave={() => {
            // Moving the pointer out of the menu dismisses it.
            setContextMenu(null);
            setConfirmMenuDelete(false);
          }}
          onContextMenu={(e) => e.preventDefault()}
        >
          <button
            className="app-menu-item"
            onClick={() => { setContextMenu(null); onEditFeed(contextFeed); }}
          >
            <span className="app-menu-name">编辑</span>
          </button>
          <button
            className="app-menu-item"
            onClick={() => { setContextMenu(null); onShareFeed(contextFeed); }}
          >
            <span className="app-menu-name">共享</span>
          </button>
          <div className="app-menu-divider" />
          <button
            className={`app-menu-item danger${confirmMenuDelete ? " confirming" : ""}`}
            onClick={() => {
              if (!confirmMenuDelete) {
                setConfirmMenuDelete(true);
                return;
              }
              setContextMenu(null);
              setConfirmMenuDelete(false);
              onRemoveFeed(contextFeed.id);
            }}
            onMouseLeave={() => {
              // Leaving the item cancels the pending deletion.
              if (confirmMenuDelete) setConfirmMenuDelete(false);
            }}
          >
            <span className="app-menu-name">{confirmMenuDelete ? "确定删除？" : "删除"}</span>
          </button>
        </div>,
        document.querySelector(".app-shell") ?? document.body,
      )
    : null;

  return (
    <>
      {contextPopover}
    <aside
      className="feed-pane"
      style={{
        fontFamily: `"${settings.feed_font_family}", "Microsoft YaHei", sans-serif`,
        fontSize: settings.feed_font_size,
      }}
    >
      <div className={`feed-head${scrolled ? " frosted" : ""}`}>
        <div className="feed-menu-slot" data-tauri-drag-region>
          {(menuSlot || syncSlot) && (
            <div className="feed-head-actions">
              {syncSlot}
              {menuSlot}
            </div>
          )}
        </div>
      </div>
      <div
        className="scroll"
        onScroll={(event) => {
          setScrolled(event.currentTarget.scrollTop > 1);
          if (contextMenu) setContextMenu(null);
          if (confirmRowDeleteId) setConfirmRowDeleteId(null);
        }}
      >
        <div
          className={`feed-row${sameScope(scope, { type: "all" }) ? " selected" : ""}`}
          onClick={() => onScope({ type: "all" })}
        >
          <span className="favicon">🗂</span>
          <span className="label">全部文章</span>
          {unreadTotal > 0 && <span className="count">{unreadTotal}</span>}
        </div>
        <div
          className={`feed-row${sameScope(scope, { type: "unread" }) ? " selected" : ""}`}
          onClick={() => onScope({ type: "unread" })}
        >
          <span className="favicon">📥</span>
          <span className="label">未读</span>
          {unreadTotal > 0 && <span className="count">{unreadTotal}</span>}
        </div>
        <div
          className={`feed-row${sameScope(scope, { type: "starred" }) ? " selected" : ""}`}
          onClick={() => onScope({ type: "starred" })}
        >
          <span className="favicon">⭐</span>
          <span className="label">星标</span>
          {starredTotal > 0 && <span className="count">{starredTotal}</span>}
        </div>

        <div className="section-label">订阅源</div>
        {visibleGroups.map((group) => {
          const isCollapsed = collapsed[group.id] ?? false;
          const groupFeeds = feeds.filter((f) => f.group_id === group.id);
          const count = unreadInGroup(group.id);
          return (
            <div key={group.id}>
              <div
                className={`feed-row group${sameScope(scope, { type: "group", id: group.id }) ? " selected" : ""}`}
                onClick={() => onScope({ type: "group", id: group.id })}
              >
                <span
                  className="twisty"
                  onClick={(e) => {
                    e.stopPropagation();
                    setCollapsed((prev) => ({ ...prev, [group.id]: !isCollapsed }));
                  }}
                >
                  {isCollapsed ? "▶" : "▼"}
                </span>
                <span className="label">{group.name}</span>
                {count > 0 && <span className="count">{count}</span>}
              </div>
              {!isCollapsed && groupFeeds.map((feed) => feedRow(feed, true))}
            </div>
          );
        })}
        {ungrouped.map((feed) => feedRow(feed))}

        {feeds.length === 0 && (
          <div className="empty">
            <div className="big">📡</div>
            <div>还没有订阅源</div>
            <div className="hint">点击工具栏「添加订阅」开始，或先同步 FreshRSS 账户</div>
          </div>
        )}
      </div>
    </aside>
    </>
  );
}

export default memo(FeedPane);
