import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, PointerEvent as ReactPointerEvent } from "react";
import { getVersion } from "@tauri-apps/api/app";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { check as checkForUpdate } from "@tauri-apps/plugin-updater";
import type { Update } from "@tauri-apps/plugin-updater";
import { api } from "./api";
import AppMenu from "./components/AppMenu";
import ArticleList from "./components/ArticleList";
import ArticleListHeader from "./components/ArticleListHeader";
import ContextMenu from "./components/ContextMenu";
import type { ContextMenuItem } from "./components/ContextMenu";
import Icon from "./components/icons";
import FeedEditDialog from "./components/FeedEditDialog";
import type { FeedEditValue } from "./components/FeedEditDialog";
import FeedPane from "./components/FeedPane";
import ReadingPane from "./components/ReadingPane";
import SearchDialog from "./components/SearchDialog";
import SettingsDialog from "./components/SettingsDialog";
import WindowsTitleBar from "./components/WindowsTitleBar";
import { modKeyAction, singleKeyAction } from "./shortcuts";
import type { KeyInput } from "./shortcuts";
import type {
  AppData,
  AppSettings,
  Article,
  ArticleLayout,
  Feed,
  FeedCheck,
  FeedSyncResult,
  Scope,
  SyncPlan,
  UpdateState,
} from "./types";
import "./styles.css";

type Dialog = "settings" | "addFeed" | null;

/// Number of feeds fetched in parallel. High enough to hide per-request
/// latency, low enough not to flood a self-hosted FreshRSS instance.
const SYNC_CONCURRENCY = 6;

/// Emitted by the Windows tray menu ("设置…").
const OPEN_SETTINGS_EVENT = "dews://open-settings";
/// Emitted by the Windows tray menu ("同步") for a background sync.
const SYNC_EVENT = "dews://sync";
/// Emitted by the native shell when the window is hidden / restored.
const WINDOW_HIDDEN_EVENT = "dews://window-hidden";
const WINDOW_SHOWN_EVENT = "dews://window-shown";

type SyncStage = "subscriptions" | "articles" | "done";
type PaneFocus = "feed" | "list" | "reading";

function sameScope(a: Scope, b: Scope): boolean {
  if (a.type !== b.type) return false;
  if ("id" in a && "id" in b) return a.id === b.id;
  return true;
}

function isEditableTarget(target: EventTarget | null): boolean {
  const el = target as HTMLElement | null;
  if (!el || typeof el.closest !== "function") return false;
  if (el.isContentEditable) return true;
  return !!el.closest("input, textarea, select, [contenteditable='true'], [contenteditable='']");
}

/** Which pane currently holds keyboard focus (null when focus is on the body). */
function activePane(): PaneFocus | null {
  const active = document.activeElement as HTMLElement | null;
  if (!active || active === document.body) return null;
  if (active.classList.contains("reading-frame") || active.closest(".reading-pane")) {
    return "reading";
  }
  if (active.closest(".article-pane")) return "list";
  if (active.closest(".feed-pane")) return "feed";
  return null;
}

function focusPane(pane: PaneFocus): void {
  if (pane === "reading") {
    const frame = document.querySelector<HTMLIFrameElement>(".reading-frame");
    try {
      frame?.contentWindow?.focus();
    } catch {
      // Cross-origin frames cannot be focused from here; ignore.
    }
    return;
  }
  const selector = pane === "feed" ? ".feed-pane > .scroll" : ".article-pane > .scroll";
  document.querySelector<HTMLElement>(selector)?.focus({ preventScroll: true });
}

interface SyncState {
  stage: SyncStage;
  plan: SyncPlan | null;
  index: number;
  total: number;
  current: string;
  articles: number;
  errors: string[];
}

export default function App() {
  const [data, setData] = useState<AppData | null>(null);
  const [fonts, setFonts] = useState<string[]>([]);
  const [scope, setScope] = useState<Scope>({ type: "all" });
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [html, setHtml] = useState("");
  const [articleLayout, setArticleLayout] = useState<ArticleLayout | null>(null);
  const [htmlNonce, setHtmlNonce] = useState(0);
  const [query, setQuery] = useState("");
  const [searchResult, setSearchResult] = useState<{ query: string; ids: string[] } | null>(null);
  const [toast, setToast] = useState<{ text: string; error: boolean } | null>(null);
  const [busy, setBusy] = useState(false);
  const [fetchingId, setFetchingId] = useState<string | null>(null);
  const [fullTextFetchedIds, setFullTextFetchedIds] = useState<Set<string>>(new Set());
  const [syncState, setSyncState] = useState<SyncState | null>(null);
  const syncingRef = useRef(false);
  const [dialog, setDialog] = useState<Dialog>(null);
  const [feedUrl, setFeedUrl] = useState("");
  const [feedGroupId, setFeedGroupId] = useState("");
  const [feedGalleryDisabled, setFeedGalleryDisabled] = useState(false);
  const [feedCheck, setFeedCheck] = useState<{ url: string; result: FeedCheck } | null>(null);
  const [checkingFeed, setCheckingFeed] = useState(false);
  const [editingFeed, setEditingFeed] = useState<Feed | null>(null);
  const [version, setVersion] = useState("");
  const [update, setUpdate] = useState<UpdateState>({ status: "idle" });
  const [searchOpen, setSearchOpen] = useState(false);
  // Unread count awaiting confirmation before the single-key "mark all read"
  // shortcut clears the list; null when no dialog is open.
  const [markAllConfirm, setMarkAllConfirm] = useState<number | null>(null);
  const [isWindows, setIsWindows] = useState(false);
  const [feedScrolled, setFeedScrolled] = useState(false);
  const [listScrolled, setListScrolled] = useState(false);
  const [readingScrolled, setReadingScrolled] = useState(false);
  const [systemDark, setSystemDark] = useState(
    () => window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false,
  );
  const [contextMenu, setContextMenu] = useState<{
    x: number;
    y: number;
    items: ContextMenuItem[];
  } | null>(null);

  useEffect(() => {
    const mq = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!mq) return;
    const onChange = (event: MediaQueryListEvent) => setSystemDark(event.matches);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, []);
  // The plugin's Update handle owns a Rust-side resource, so it cannot live in
  // React state; only its serialisable description does.
  const pendingUpdate = useRef<Update | null>(null);
  // All splitter drag state lives in refs so no re-render can tear down the
  // active drag. `dragging` only drives the visual highlight.
  type DragState = {
    which: "feed" | "article";
    startX: number;
    startW: number;
    target: HTMLElement;
    pointerId: number;
  };
  const dragRef = useRef<DragState | null>(null);
  const dragWidthRef = useRef<number | null>(null);
  // Column widths are written to the shell (the common ancestor of the title
  // bar and the panes) so the Windows title bar brand tint tracks the feed
  // column while it is being resized, not just after the drop.
  const shellRef = useRef<HTMLDivElement | null>(null);
  const rafRef = useRef<number | null>(null);
  const [dragging, setDragging] = useState<"feed" | "article" | null>(null);
  const toastTimer = useRef<number | null>(null);
  // The timers below are owned by refs so a repeated action replaces the
  // pending one and an unmount clears it, instead of leaving a timer that
  // fires into a dead component.
  const syncStateTimer = useRef<number | null>(null);
  useEffect(
    () => () => {
      if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
      if (syncStateTimer.current !== null) {
        window.clearTimeout(syncStateTimer.current);
      }
    },
    [],
  );

  // Keep the native title bar in step with the reading theme. Without this,
  // Windows keeps its own light caption above a dark window and the panes no
  // longer read as one surface.
  const darkTheme = data?.settings.dark_theme ?? null;
  useEffect(() => {
    if (darkTheme === null) return;
    const win = getCurrentWindow();
    void win.setTheme(darkTheme ? "dark" : "light").catch(() => {
      // Non-Windows hosts may not support per-window themes; the app theme
      // still applies to the whole client area.
    });
    void win
      .setBackgroundColor(darkTheme ? "#1b2129" : "#fbfcfd")
      .catch(() => {
        // The webview paints its own background; this only covers the native
        // frame while loading, so a rejection here is not user-visible.
      });
  }, [darkTheme]);

  const notify = useCallback((text: string, error = false) => {
    setToast({ text, error });
    if (toastTimer.current !== null) window.clearTimeout(toastTimer.current);
    toastTimer.current = window.setTimeout(() => setToast(null), 3600);
  }, []);

  // Initial load: bootstrap + installed fonts.
  useEffect(() => {
    void api.isWindows().then(setIsWindows).catch(() => setIsWindows(false));
  }, []);

  useEffect(() => {
    let cancelled = false;
    void Promise.all([api.bootstrap(), api.getFonts()])
      .then(([loaded, installed]) => {
        if (cancelled) return;
        setData(loaded);
        setFonts(installed);
      })
      .catch((e) => {
        if (!cancelled) notify(String(e), true);
      });
    return () => {
      cancelled = true;
    };
  }, [notify]);

  // Full-text search runs in Rust; debounce keystrokes so a 100 MB library is
  // never scanned more than once per pause.
  useEffect(() => {
    const term = query.trim();
    if (!term) {
      setSearchResult(null);
      return;
    }
    let cancelled = false;
    const timer = window.setTimeout(() => {
      void api
        .searchArticles(term)
        .then((ids) => {
          if (!cancelled) setSearchResult({ query: term, ids });
        })
        .catch((e) => {
          if (!cancelled) notify(String(e), true);
        });
    }, 200);
    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [query, notify]);

  // Persist settings after the user stops dragging / typing.
  useEffect(() => {
    if (!data) return;
    const snapshot = data.settings;
    const timer = window.setTimeout(() => {
      void api.saveSettings(snapshot).catch((e) => notify(String(e), true));
    }, 350);
    return () => window.clearTimeout(timer);
  }, [data?.settings, notify]);

  const patchSettings = useCallback((patch: Partial<AppSettings>) => {
    setData((prev) =>
      prev ? { ...prev, settings: { ...prev.settings, ...patch } } : prev,
    );
  }, []);

  // Resolve the three-state theme preference into the boolean `dark_theme`
  // consumed by the shell, native window chrome and reading CSS.
  useEffect(() => {
    const mode = data?.settings.theme_mode;
    const dark = data?.settings.dark_theme;
    if (mode !== "light" && mode !== "dark" && mode !== "system") return;
    const wantDark = mode === "dark" || (mode === "system" && systemDark);
    if (dark !== undefined && dark !== wantDark) patchSettings({ dark_theme: wantDark });
  }, [data?.settings.theme_mode, data?.settings.dark_theme, systemDark, patchSettings]);

  const refresh = useCallback(async () => {
    const fresh = await api.bootstrap();
    setData((prev) => (prev ? { ...fresh, settings: prev.settings } : fresh));
  }, []);

  const applyFilterRules = useCallback(async () => {
    if (!data) return 0;
    // Flush the debounced settings save first so Rust evaluates the rules
    // currently shown in the dialog, not a stale copy.
    await api.saveSettings(data.settings);
    const changed = await api.applyFilterRules();
    await refresh();
    return changed;
  }, [data, refresh]);

  // Fold one feed's sync outcome into the local copy. This is what makes the
  // unread counters and the list move while the remaining feeds are still
  // downloading, instead of jumping once at the very end.
  const applyFeedSync = useCallback((result: FeedSyncResult) => {
    const title = result.title.trim();
    if (result.changed.length === 0 && result.removed.length === 0 && !title) return;
    setData((prev) => {
      if (!prev) return prev;
      let next = prev;
      if (result.changed.length > 0 || result.removed.length > 0) {
        const removed = new Set(result.removed);
        const changedById = new Map(result.changed.map((a) => [a.id, a] as const));
        const replaced = new Set<string>();
        const articles = prev.articles
          .filter((a) => !removed.has(a.id))
          .map((a) => {
            const row = changedById.get(a.id);
            if (!row) return a;
            replaced.add(a.id);
            return row;
          });
        // Rows the library did not have yet are appended; the list re-sorts by
        // published time downstream.
        for (const article of result.changed) {
          if (!replaced.has(article.id)) articles.push(article);
        }
        next = { ...next, articles };
      }
      // A feed's own title can change upstream; sync reports it so the list
      // and sidebar stay current without a full bootstrap reload.
      if (title) {
        const index = next.feeds.findIndex((f) => f.id === result.feed_id);
        if (index >= 0 && next.feeds[index].title !== title) {
          const feeds = next.feeds.slice();
          feeds[index] = { ...feeds[index], title };
          next = { ...next, feeds };
        }
      }
      return next;
    });
  }, []);

  /**
   * The account the whole view belongs to. Feeds, groups, articles and every
   * counter are filtered by it, so two accounts never share one list.
   */
  const activeAccountId = data?.accounts.find((a) => a.is_active)?.id ?? null;

  const accountFeeds = useMemo(
    () =>
      data
        ? data.feeds.filter((f) => activeAccountId === null || f.account_id === activeAccountId)
        : [],
    [data?.feeds, activeAccountId],
  );

  const accountGroups = useMemo(
    () =>
      data
        ? data.groups.filter((g) => activeAccountId === null || g.account_id === activeAccountId)
        : [],
    [data?.groups, activeAccountId],
  );

  const accountArticles = useMemo(
    () =>
      data
        ? data.articles.filter(
            (a) =>
              (activeAccountId === null || a.account_id === activeAccountId) &&
              !a.is_archived,
          )
        : [],
    [data?.articles, activeAccountId],
  );

  const unreadTotal = useMemo(
    () => accountArticles.reduce((n, a) => (a.is_read ? n : n + 1), 0),
    [accountArticles],
  );

  /**
   * Windows taskbar star, kept per account: a sync only ever runs for the
   * active account, so the star has to survive switching away and coming
   * back — those articles are still unread. It is deliberately *not* derived
   * from `unreadTotal`, because an unread count can sit there for days
   * without meaning "look at this now", which is exactly the noise the star
   * should avoid.
   */
  const [alerts, setAlerts] = useState<Record<number, boolean>>({});
  const newAlert = activeAccountId === null ? false : (alerts[activeAccountId] ?? false);

  const raiseAlert = useCallback((accountId: number | null) => {
    if (accountId === null) return;
    setAlerts((prev) => (prev[accountId] ? prev : { ...prev, [accountId]: true }));
  }, []);

  const clearAlert = useCallback((accountId: number | null) => {
    if (accountId === null) return;
    setAlerts((prev) => (prev[accountId] ? { ...prev, [accountId]: false } : prev));
  }, []);

  // Keep the Dock badge / taskbar overlay in step with the visible count. The
  // UI owns this number because it also covers optimistic read/star updates
  // that never reach the server.
  useEffect(() => {
    // The star is pointless once nothing is unread (marking one article read
    // by hand can get there without opening anything).
    void api.setUnreadBadge(unreadTotal, newAlert && unreadTotal > 0).catch(() => {
      /* cosmetic only: a failed badge must never surface as an error toast */
    });
  }, [unreadTotal, newAlert]);

  // The Windows tray menu asks the UI to open the settings dialog.
  useEffect(() => {
    let dispose: (() => void) | null = null;
    let cancelled = false;
    void listen(OPEN_SETTINGS_EVENT, () => setDialog("settings"))
      .then((unlisten) => {
        if (cancelled) unlisten();
        else dispose = unlisten;
      })
      .catch(() => {
        /* running outside the Tauri shell */
      });
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, []);

  // Hidden window: unload the article iframe and disable glass blur so the
  // WebView does not hold a full article DOM (and its decoded images) while
  // syncing in the background for hours.
  const [windowHidden, setWindowHidden] = useState(false);
  useEffect(() => {
    document.body.classList.toggle("dews-window-hidden", windowHidden);
  }, [windowHidden]);
  useEffect(() => {
    let dispose: Array<() => void> = [];
    let cancelled = false;
    void Promise.all([
      listen(WINDOW_HIDDEN_EVENT, () => setWindowHidden(true)),
      listen(WINDOW_SHOWN_EVENT, () => setWindowHidden(false)),
    ])
      .then((unlisteners) => {
        if (cancelled) unlisteners.forEach((fn) => fn());
        else dispose = unlisteners;
      })
      .catch(() => {
        /* running outside the Tauri shell */
      });
    return () => {
      cancelled = true;
      dispose.forEach((fn) => fn());
    };
  }, []);

  // ---- 更新检查 -----------------------------------------------------------
  useEffect(() => {
    void getVersion()
      .then(setVersion)
      .catch(() => {
        /* the version is only displayed in the About pane */
      });
  }, []);

  const runUpdateCheck = useCallback(async (manual: boolean) => {
    setUpdate((prev) => ({ ...prev, status: "checking", message: undefined }));
    try {
      const found = await checkForUpdate({ timeout: 15000 });
      if (!found) {
        pendingUpdate.current = null;
        setUpdate({ status: "latest" });
        return;
      }
      pendingUpdate.current = found;
      setUpdate({
        status: "available",
        version: found.version,
        notes: found.body ?? undefined,
        date: found.date ?? undefined,
      });
    } catch (e) {
      // An automatic check stays silent: launching the app offline is not an
      // error worth interrupting the user for.
      setUpdate(manual ? { status: "error", message: String(e) } : { status: "idle" });
    }
  }, []);

  const installUpdate = useCallback(async () => {
    const found = pendingUpdate.current;
    if (!found) return;
    let total = 0;
    let received = 0;
    setUpdate((prev) => ({ ...prev, status: "downloading", progress: 0 }));
    try {
      await found.downloadAndInstall((event) => {
        if (event.event === "Started") {
          total = event.data.contentLength ?? 0;
        } else if (event.event === "Progress") {
          received += event.data.chunkLength;
          setUpdate((prev) => ({
            ...prev,
            status: "downloading",
            progress: total > 0 ? Math.min(1, received / total) : undefined,
          }));
        } else {
          setUpdate((prev) => ({ ...prev, status: "installing", progress: 1 }));
        }
      });
      // Windows hands over to the installer and exits on its own; macOS only
      // swaps the bundle on disk, so the new build has to be started here.
      await api.restartApp();
    } catch (e) {
      setUpdate((prev) => ({ ...prev, status: "error", message: String(e) }));
    }
  }, []);

  // One check at startup so the settings entry can advertise a new release.
  useEffect(() => {
    void runUpdateCheck(false);
  }, [runUpdateCheck]);

  const articles = useMemo(() => {
    if (!data) return [];
    let list = accountArticles.slice();
    switch (scope.type) {
      case "unread":
        list = list.filter((a) => !a.is_read);
        break;
      case "starred":
        list = list.filter((a) => a.is_starred);
        break;
      case "feed":
        list = list.filter((a) => a.feed_id === scope.id);
        break;
      case "group": {
        const ids = new Set(
          accountFeeds.filter((f) => f.group_id === scope.id).map((f) => f.id),
        );
        list = list.filter((a) => ids.has(a.feed_id));
        break;
      }
      default:
        break;
    }
    const filter = data.settings.filter;
    if (filter === "unread") list = list.filter((a) => !a.is_read);
    if (filter === "read") list = list.filter((a) => a.is_read);
    const term = query.trim().toLowerCase();
    if (term) {
      if (searchResult?.query === query.trim()) {
        const ids = new Set(searchResult.ids);
        list = list.filter((a) => ids.has(a.id));
      } else {
        // Instant title/snippet feedback while Rust scans full article text.
        list = list.filter(
          (a) =>
            a.title.toLowerCase().includes(term) ||
            (a.snippet ?? "").toLowerCase().includes(term),
        );
      }
    }
    return list.sort((a, b) => b.published - a.published);
  }, [data, accountArticles, accountFeeds, scope, query, searchResult]);

  // Scoped to the account as well: switching accounts must drop a selection
  // that belongs to the account the reader just left.
  const articleById = useMemo(
    () => new Map(accountArticles.map((a) => [a.id, a] as const)),
    [accountArticles],
  );
  const selected = selectedId ? articleById.get(selectedId) ?? null : null;
  const feedTitle = selected
    ? accountFeeds.find((f) => f.id === selected.feed_id)?.title ?? ""
    : "";
  const scopeTitle =
    scope.type === "all"
      ? "全部文章"
      : scope.type === "unread"
        ? "未读"
        : scope.type === "starred"
          ? "星标"
          : "";

  // Scope cycle for the [ / ] shortcuts, in the same order the feed pane
  // renders: smart views, then each visible group followed by its feeds, then
  // ungrouped feeds.
  const shortcutScopes = useMemo<Scope[]>(() => {
    if (!data) return [];
    const list: Scope[] = [{ type: "all" }, { type: "unread" }, { type: "starred" }];
    const visibleGroups = accountGroups.filter((g) =>
      accountFeeds.some((f) => f.group_id === g.id),
    );
    for (const group of visibleGroups) {
      list.push({ type: "group", id: group.id });
      for (const feed of accountFeeds.filter((f) => f.group_id === group.id)) {
        list.push({ type: "feed", id: feed.id });
      }
    }
    for (const feed of accountFeeds.filter(
      (f) => !f.group_id || !accountGroups.some((g) => g.id === f.group_id),
    )) {
      list.push({ type: "feed", id: feed.id });
    }
    return list;
  }, [data, accountFeeds, accountGroups]);

  // Context menus are drawn by the app: the webview menu only offers refresh,
  // print and view-source, none of which belong in a reader. The feed pane
  // keeps its own menu, the article list gets read/star/link actions and the
  // reading pane forwards its own menu from inside the article iframe.
  useEffect(() => {
    const copyText = (text: string, message: string) => {
      void navigator.clipboard
        .writeText(text)
        .then(() => notify(message))
        .catch(() => notify("复制失败", true));
    };
    const onContextMenu = (event: MouseEvent) => {
      const target = event.target as HTMLElement | null;
      if (!target) return;
      if (target.closest("input, textarea, [contenteditable='true']")) {
        // Text fields keep the native menu so cut/copy/paste still work.
        return;
      }
      event.preventDefault();
      if (target.closest(".feed-row")) {
        // The feed pane renders this menu itself.
        setContextMenu(null);
        return;
      }
      const row = target.closest<HTMLElement>(".article-row");
      const articleId = row?.dataset.articleId;
      if (articleId) {
        const article = articleById.get(articleId);
        if (!article) {
          setContextMenu(null);
          return;
        }
        const items: ContextMenuItem[] = [
          {
            key: "read",
            label: article.is_read ? "标记为未读" : "标记为已读",
            onSelect: () => {
              // Optimistic: the row updates now, the server copy follows.
              const next = !article.is_read;
              setData((current) =>
                current
                  ? {
                      ...current,
                      articles: current.articles.map((a) =>
                        a.id === article.id ? { ...a, is_read: next } : a,
                      ),
                    }
                  : current,
              );
              void api.markArticle(article.id, next);
            },
          },
          {
            key: "star",
            label: article.is_starred ? "取消收藏" : "收藏",
            onSelect: () => {
              const next = !article.is_starred;
              setData((current) =>
                current
                  ? {
                      ...current,
                      articles: current.articles.map((a) =>
                        a.id === article.id ? { ...a, is_starred: next } : a,
                      ),
                    }
                  : current,
              );
              void api.markArticle(article.id, undefined, next);
            },
          },
        ];
        if (article.link) {
          items.push({
            key: "copy",
            label: "复制链接地址",
            onSelect: () => copyText(article.link ?? "", "链接已复制"),
          });
          items.push({
            key: "open",
            label: "在浏览器中打开",
            onSelect: () => {
              void api.openExternal(article.link ?? "");
            },
          });
        }
        setContextMenu({ x: event.clientX, y: event.clientY, items });
        return;
      }
      setContextMenu(null);
    };
    const onMessage = (event: MessageEvent) => {
      const payload = event.data as
        | { type?: string; x?: number; y?: number; href?: string; selection?: string }
        | null;
      if (!payload || payload.type !== "dews://context-menu") return;
      const items: ContextMenuItem[] = [];
      if (payload.href) {
        items.push({
          key: "copy-link",
          label: "复制链接地址",
          onSelect: () => copyText(payload.href ?? "", "链接已复制"),
        });
        items.push({
          key: "open-link",
          label: "在浏览器中打开",
          onSelect: () => {
            void api.openExternal(payload.href ?? "");
          },
        });
      }
      if (payload.selection) {
        items.push({
          key: "copy-text",
          label: "复制",
          onSelect: () => copyText(payload.selection ?? "", "已复制"),
        });
      }
      if (items.length === 0) {
        setContextMenu(null);
        return;
      }
      setContextMenu({ x: payload.x ?? 0, y: payload.y ?? 0, items });
    };
    document.addEventListener("contextmenu", onContextMenu);
    window.addEventListener("message", onMessage);
    return () => {
      document.removeEventListener("contextmenu", onContextMenu);
      window.removeEventListener("message", onMessage);
    };
  }, [articleById, notify]);

  // Render the article in an isolated iframe with Rust-injected reading CSS.
  // A request id guards against a slow earlier response overwriting the newly
  // selected article; the pane is cleared immediately so no stale body shows.
  const htmlRequestId = useRef(0);
  useEffect(() => {
    const requestId = ++htmlRequestId.current;
    if (!selectedId) {
      setHtml("");
      setArticleLayout(null);
      return;
    }
    setHtml("");
    void Promise.all([
      api.getArticleHtml(selectedId, data?.settings),
      api.getArticleLayout(selectedId),
    ])
      .then(([page, layout]) => {
        if (requestId !== htmlRequestId.current) return;
        setHtml(page);
        setArticleLayout(layout);
      })
      .catch((e) => {
        if (requestId !== htmlRequestId.current) return;
        setHtml("");
        setArticleLayout(null);
        notify(String(e), true);
      });
    return () => {
      // Invalidate on cleanup so an in-flight render can never win a race.
      htmlRequestId.current += 1;
    };
  }, [
    selectedId,
    htmlNonce,
    data?.settings.dark_theme,
    data?.settings.font_size,
    data?.settings.reading_font_family,
    data?.settings.reading_margin,
    data?.settings.reading_line_height,
    data?.settings.reading_indent,
    data?.settings.toc_mode,
    data?.settings.gallery_columns,
    notify,
  ]);

  // Messages from the reading iframe: external links open in the OS browser;
  // failed images are retried through Rust (browser UA + Referer) and pushed
  // back as data URLs so hotlink-protected pictures still show — without ever
  // delaying the initial render. Deduplicate by URL so repeated error events
  // for the same image never start overlapping downloads.
  const inflightImages = useRef(new Set<string>());
  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const payload = event.data as {
        __readyou_open?: unknown;
        __dews_img_fail?: unknown;
        referer?: unknown;
      } | null;
      if (!payload) return;
      if (typeof payload.__readyou_open === "string") {
        void api
          .openExternal(payload.__readyou_open)
          .catch((e) => notify(String(e), true));
        return;
      }
      if (typeof payload.__dews_img_fail === "string") {
        const url = payload.__dews_img_fail;
        if (inflightImages.current.has(url)) return;
        inflightImages.current.add(url);
        const referer = typeof payload.referer === "string" ? payload.referer : undefined;
        const frame = event.source as Window | null;
        void api
          .fetchImageData(url, referer)
          .then((localUrl) => {
            frame?.postMessage({ __dews_img_fixed: true, url, localUrl }, "*");
          })
          .catch(() => {
            // Leave the original src in place if the retry fails.
          })
          .finally(() => {
            inflightImages.current.delete(url);
          });
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [notify]);

  // Column splitters use Pointer Events with pointer capture: once captured,
  // every move/up is delivered to the splitter even if the cursor leaves the
  // window or an iframe, so the drag can never get "stuck". All listeners are
  // bound once; the active drag is read from a ref, never from state.
  const finishDrag = useCallback(() => {
    if (!dragRef.current) return;
    const current = dragRef.current;
    if (rafRef.current !== null) {
      window.cancelAnimationFrame(rafRef.current);
      rafRef.current = null;
    }
    const width = dragWidthRef.current;
    if (width !== null) {
      const prop = current.which === "feed" ? "--feed-width" : "--article-width";
      shellRef.current?.style.setProperty(prop, `${width}px`);
      if (current.which === "feed") patchSettings({ feed_column_width: width });
      else patchSettings({ article_column_width: width });
    }
    // Release the pointer capture explicitly and restore the cursor. Without
    // this the captured element can keep the col-resize cursor after release.
    try {
      if (current.target.hasPointerCapture(current.pointerId)) {
        current.target.releasePointerCapture(current.pointerId);
      }
    } catch {
      /* capture may already be gone */
    }
    dragRef.current = null;
    dragWidthRef.current = null;
    setDragging(null);
    document.body.style.cursor = "";
    document.body.style.userSelect = "";
    // Freeze the splitter cursor as a normal arrow until the mouse moves.
    document.body.classList.add("splitter-idle");
  }, [patchSettings]);

  useEffect(() => {
    const onMove = (event: PointerEvent) => {
      const d = dragRef.current;
      if (!d) {
        // A real cursor move after release restores the resize affordance.
        document.body.classList.remove("splitter-idle");
        return;
      }
      const max = d.which === "feed" ? 520 : 900;
      const next = Math.round(
        Math.max(180, Math.min(max, d.startW + (event.clientX - d.startX))),
      );
      dragWidthRef.current = next;
      if (rafRef.current !== null) return;
      rafRef.current = window.requestAnimationFrame(() => {
        rafRef.current = null;
        const w = dragWidthRef.current;
        const active = dragRef.current;
        if (w !== null && active) {
          const prop = active.which === "feed" ? "--feed-width" : "--article-width";
          shellRef.current?.style.setProperty(prop, `${w}px`);
        }
      });
    };
    const onUp = () => finishDrag();
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onUp);
    window.addEventListener("blur", onUp);
    document.addEventListener("visibilitychange", onUp);
    return () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onUp);
      window.removeEventListener("blur", onUp);
      document.removeEventListener("visibilitychange", onUp);
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [finishDrag]);

  const startDrag =
    (which: "feed" | "article") =>
    (event: ReactPointerEvent<HTMLDivElement>) => {
      if (event.button !== 0) return;
      event.preventDefault();
      const startW =
        which === "feed"
          ? settings.feed_column_width
          : settings.article_column_width;
      dragRef.current = {
        which,
        startX: event.clientX,
        startW,
        target: event.currentTarget,
        pointerId: event.pointerId,
      };
      dragWidthRef.current = startW;
      setDragging(which);
      // Capture the pointer on the splitter so up/move events are guaranteed.
      event.currentTarget.setPointerCapture(event.pointerId);
      document.body.style.cursor = "col-resize";
      document.body.style.userSelect = "none";
    };

  const handleSelect = useCallback((id: string) => {
    // Opening an article is the reader acknowledging the new arrivals, so the
    // taskbar star goes away here rather than when everything is read.
    clearAlert(activeAccountId);
    if (!data) return;
    // Re-clicking the current article must re-render: it is the only recovery
    // path if a previous render raced and was discarded.
    if (id === selectedId) {
      setHtml("");
      const requestId = ++htmlRequestId.current;
      void Promise.all([
        api.getArticleHtml(id, data.settings),
        api.getArticleLayout(id),
      ])
        .then(([page, layout]) => {
          if (requestId !== htmlRequestId.current) return;
          setHtml(page);
          setArticleLayout(layout);
        })
        .catch((e) => notify(String(e), true));
      return;
    }
    const previous = selectedId ? articleById.get(selectedId) : undefined;
    const next = articleById.get(id);
    const markPrevious =
      data.settings.mark_as_read_when_next && !!previous && !previous.is_read;
    const markNext =
      data.settings.mark_as_read_on_open && !!next && !next.is_read;
    setSelectedId(id);
    if (markPrevious || markNext) {
      setData((current) =>
        current
          ? {
              ...current,
              articles: current.articles.map((a) => {
                if (markPrevious && a.id === previous?.id) return { ...a, is_read: true };
                if (markNext && a.id === next?.id) return { ...a, is_read: true };
                return a;
              }),
            }
          : current,
      );
      if (markPrevious && previous) {
        void api.markArticle(previous.id, true).catch((e) => {
          notify(String(e), true);
          void refresh();
        });
      }
      if (markNext && next) {
        void api.markArticle(next.id, true).catch((e) => {
          notify(String(e), true);
          void refresh();
        });
      }
    }
  }, [selectedId, data, articleById, notify, refresh, activeAccountId, clearAlert]);

  const toggleStar = useCallback((article: Article) => {
    const starred = !article.is_starred;
    setData((current) =>
      current
        ? {
            ...current,
            articles: current.articles.map((a) =>
              a.id === article.id ? { ...a, is_starred: starred } : a,
            ),
          }
        : current,
    );
    void api.markArticle(article.id, undefined, starred).catch((e) => {
      notify(String(e), true);
      void refresh();
    });
  }, [notify, refresh]);

  const setArticleRead = useCallback((article: Article, read: boolean) => {
    setData((current) =>
      current
        ? {
            ...current,
            articles: current.articles.map((a) =>
              a.id === article.id ? { ...a, is_read: read } : a,
            ),
          }
        : current,
    );
    void api.markArticle(article.id, read).catch((e) => {
      notify(String(e), true);
      void refresh();
    });
  }, [notify, refresh]);

  // Mark the current visible list as read in one backend call. The Rust side
  // queues remote marks instead of raising a toast per article.
  const markAllRead = useCallback(() => {
    // Marking the backlog read is a deliberate "I have dealt with this" too.
    clearAlert(activeAccountId);
    const ids = articles
      .filter((article) => !article.is_read)
      .map((article) => article.id);
    if (ids.length === 0) {
      notify("当前列表没有未读文章");
      return;
    }
    const wanted = new Set(ids);
    setData((current) =>
      current
        ? {
            ...current,
            articles: current.articles.map((a) =>
              wanted.has(a.id) ? { ...a, is_read: true } : a,
            ),
          }
        : current,
    );
    void api
      .markArticlesRead(ids)
      .then((report) => {
        const pending = report.pending
          ? `（${report.pending} 篇等待远程同步）`
          : "";
        notify(`已将 ${report.marked} 篇标为已读${pending}`);
      })
      .catch((e) => {
        notify(String(e), true);
        void refresh();
      });
  }, [articles, notify, refresh, activeAccountId, clearAlert]);

  // Download the original page and extract its full text. The Rust command
  // persists the result, so we update the iframe and reload article data.
  const fetchFullText = useCallback(async (article: Article) => {
    if (fetchingId) return;
    setFetchingId(article.id);
    try {
      const page = await api.fetchFullText(article.id, data?.settings);
      // Only apply if the user hasn't moved to another article meanwhile.
      if (selectedId === article.id) {
        setHtml(page);
        void api.getArticleLayout(article.id).then(setArticleLayout).catch(() => {});
      }
      await refresh();
      setFullTextFetchedIds((prev) => new Set(prev).add(article.id));
      notify("已获取全文");
    } catch (e) {
      notify(String(e), true);
    } finally {
      setFetchingId(null);
    }
  }, [fetchingId, selectedId, notify, refresh, data?.settings]);

  const openOriginal = useCallback((url: string) => {
    void api.openExternal(url).catch((e) => notify(String(e), true));
  }, [notify]);

  /** Flip an image-first article between waterfall and normal prose layout. */
  const toggleGallery = useCallback(async (article: Article) => {
    const enabled = !articleLayout?.gallery;
    try {
      await api.setArticleGallery(article.id, enabled);
      setArticleLayout((prev) => (prev ? { ...prev, gallery: enabled } : prev));
      setHtmlNonce((n) => n + 1);
    } catch (e) {
      notify(String(e), true);
    }
  }, [articleLayout?.gallery, notify]);

  /**
   * Switch the account the whole view belongs to. The backend makes it the
   * active one, so a later sync follows the same account.
   */
  const switchToAccount = useCallback(
    async (id: number) => {
      if (id === activeAccountId) return;
      try {
        const accounts = await api.switchAccount(id);
        setData((prev) => (prev ? { ...prev, accounts } : prev));
        // The current scope may name a feed or group that does not exist in
        // the other account, so start from the top again. Drop the selection
        // too: otherwise the reading pane would still fetch and show an
        // article belonging to the account just left.
        setScope({ type: "all" });
        setSelectedId(null);
      } catch (e) {
        notify(String(e), true);
      }
    },
    [activeAccountId, notify],
  );

  const runSync = useCallback(
    async (showToast = true, accountId?: number) => {
      if (syncingRef.current) return;
      syncingRef.current = true;
      setBusy(true);
      setSyncState({
        stage: "subscriptions",
        plan: null,
        index: 0,
        total: 0,
        current: "",
        articles: 0,
        errors: [],
      });
      const errors: string[] = [];
      let totalArticles = 0;
      let plan: SyncPlan | null = null;
      // A sync only ever runs for the account that is active when it starts.
      // Pin it here so the star lands on the right account even if the reader
      // switches away while the download is still running.
      const syncAccountId = accountId ?? activeAccountId;
      try {
        plan = await api.syncSubscriptions();
        errors.push(...plan.errors);
        setSyncState({
          stage: "articles",
          plan,
          index: 0,
          total: plan.feeds.length,
          current: "",
          articles: 0,
          errors: [...errors],
        });
        // 订阅源与分类已经入库：先重绘最左侧栏，再用有界并发拉文章。
        await refresh();
        const feeds = plan.feeds;
        let nextIndex = 0;
        let completed = 0;
        const active = new Set<string>();
        const publishProgress = () => {
          const current =
            [...active].slice(0, 3).join("、") + (active.size > 3 ? " 等" : "");
          setSyncState((prev) =>
            prev
              ? {
                  ...prev,
                  index: completed,
                  current,
                  articles: totalArticles,
                  errors: [...errors],
                }
              : prev,
          );
        };
        const worker = async () => {
          while (true) {
            const index = nextIndex++;
            if (index >= feeds.length) return;
            const feed = feeds[index];
            active.add(feed.title);
            publishProgress();
            try {
              const result = await api.syncFeedArticles(feed.id);
              totalArticles += result.articles;
              // Something new arrived: light up the taskbar star until the
              // reader opens an article.
              if (result.articles > 0) raiseAlert(syncAccountId);
              // Publish this feed immediately so its unread count appears
              // while the other workers are still running.
              applyFeedSync(result);
              if (result.error) errors.push(`${feed.title}：${result.error}`);
            } catch (e) {
              errors.push(`${feed.title}：${String(e)}`);
            } finally {
              active.delete(feed.title);
              completed++;
              publishProgress();
            }
          }
        };
        await Promise.all(
          Array.from(
            { length: Math.min(SYNC_CONCURRENCY, feeds.length) },
            () => worker(),
          ),
        );
        // Every feed's outcome (new/changed/removed rows and any renamed feed)
        // was already folded in by applyFeedSync, so no final full reload.
        setSyncState({
          stage: "done",
          plan,
          index: plan.feeds.length,
          total: plan.feeds.length,
          current: "",
          articles: totalArticles,
          errors: [...errors],
        });
        if (showToast) {
          notify(
            errors.length
              ? `同步完成（${errors.length} 项失败）：${plan.feeds.length} 个订阅源，${totalArticles} 篇新文章`
              : `同步完成：${plan.feeds.length} 个订阅源，${totalArticles} 篇新文章`,
            errors.length > 0,
          );
        }
      } catch (e) {
        errors.push(String(e));
        setSyncState((prev) =>
          prev ? { ...prev, stage: "done", errors: [...errors] } : prev,
        );
        if (showToast) notify(String(e), true);
      } finally {
        syncingRef.current = false;
        setBusy(false);
        if (syncStateTimer.current !== null) {
          window.clearTimeout(syncStateTimer.current);
        }
        syncStateTimer.current = window.setTimeout(() => {
          syncStateTimer.current = null;
          setSyncState(null);
        }, 2600);
      }
    },
    [notify, refresh, applyFeedSync, activeAccountId, raiseAlert],
  );

  // Windows tray "同步" asks the UI to sync without showing the window.
  useEffect(() => {
    let dispose: (() => void) | null = null;
    let cancelled = false;
    void listen(SYNC_EVENT, () => void runSync(false))
      .then((unlisten) => {
        if (cancelled) unlisten();
        else dispose = unlisten;
      })
      .catch(() => {
        /* running outside the Tauri shell */
      });
    return () => {
      cancelled = true;
      dispose?.();
    };
  }, [runSync]);

  useEffect(() => {
    const minutes = data?.settings.sync_interval_minutes ?? 0;
    if (!minutes) return;
    const timer = window.setInterval(() => {
      void runSync(false);
    }, minutes * 60_000);
    return () => window.clearInterval(timer);
  }, [data?.settings.sync_interval_minutes, runSync]);

  const openAddFeed = () => {
    const active = data?.accounts.find((a) => a.is_active);
    const firstGroup = data?.groups.find((g) => g.account_id === active?.id);
    setFeedGroupId(firstGroup?.id ?? "");
    setFeedCheck(null);
    setDialog("addFeed");
  };

  const verifyFeedUrl = async (): Promise<FeedCheck> => {
    const url = feedUrl.trim();
    if (!url) throw new Error("请输入订阅地址。");
    setCheckingFeed(true);
    try {
      const result = await api.checkFeed(url);
      setFeedCheck({ url, result });
      return result;
    } finally {
      setCheckingFeed(false);
    }
  };

  const submitFeed = async () => {
    const url = feedUrl.trim();
    if (!url || busy || checkingFeed) return;
    setBusy(true);
    try {
      // Re-validate on submit even if the user never pressed "验证连接",
      // unless the exact same URL was already checked successfully.
      const check =
        feedCheck?.url === url ? feedCheck.result : await api.checkFeed(url);
      if (feedCheck?.url !== url) setFeedCheck({ url, result: check });
      const message = await api.addFeed(url, feedGroupId || null, feedGalleryDisabled);
      notify(message);
      setFeedUrl("");
      setFeedGalleryDisabled(false);
      setFeedCheck(null);
      setDialog(null);
      await refresh();
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  };

  const removeFeed = async (id: string) => {
    try {
      await api.removeFeed(id);
      if (selected && selected.feed_id === id) setSelectedId(null);
      await refresh();
      notify("订阅源已删除");
    } catch (e) {
      notify(String(e), true);
    }
  };

  const saveFeedEdit = async (feed: Feed, value: FeedEditValue) => {
    await api.updateFeed({
      id: feed.id,
      title: value.title,
      url: value.url,
      groupId: value.groupId,
      website: value.website,
      galleryDisabled: value.galleryDisabled,
    });
    setEditingFeed(null);
    await refresh();
    const remote = data?.accounts.some((a) => a.is_active && a.kind !== "Local");
    notify(remote ? "订阅源已更新，将在下次同步时写入服务器" : "订阅源已更新");
  };

  const shareFeed = async (feed: Feed) => {
    try {
      await navigator.clipboard.writeText(feed.url);
      notify("订阅地址已复制，可直接分享");
    } catch {
      notify(feed.url);
    }
  };

  const importOpml = async (file: File) => {
    setBusy(true);
    try {
      const message = await api.importOpml(await file.text());
      notify(message);
      await refresh();
    } catch (e) {
      notify(String(e), true);
    } finally {
      setBusy(false);
    }
  };

  const exportOpml = async () => {
    try {
      const xml = await api.exportOpml();
      const path = await api.saveTextFile({
        content: xml,
        defaultName: "dews-subscriptions.opml",
        filterName: "OPML",
        extensions: ["opml", "xml"],
      });
      if (path) notify("OPML 已保存");
    } catch (e) {
      notify(String(e), true);
    }
  };

  // Keyboard shortcuts. The handler returns true when it consumed the key so
  // the window listener can preventDefault (blocking WebView defaults such as
  // Ctrl+R reload). Reading-iframe keys are forwarded as "dews://shortcut"
  // messages and run through the same handler.
  const handleShortcut = useCallback(
    (input: KeyInput): boolean => {
      const modalOpen =
        dialog !== null ||
        searchOpen ||
        editingFeed !== null ||
        contextMenu !== null ||
        markAllConfirm !== null ||
        !!document.querySelector(".app-menu-popover, .feed-context-menu");
      if (modalOpen) return false;

      const mod = modKeyAction(input);
      if (mod) {
        switch (mod) {
          case "search":
            setSearchOpen(true);
            return true;
          case "settings":
            setDialog("settings");
            return true;
          case "addFeed":
            openAddFeed();
            return true;
          case "sync":
            if (!busy) void runSync();
            return true;
          case "filterAll":
            patchSettings({ filter: "all" });
            return true;
          case "filterUnread":
            patchSettings({ filter: "unread" });
            return true;
          case "filterRead":
            patchSettings({ filter: "read" });
            return true;
        }
      }

      const action = singleKeyAction(input);
      if (!action) return false;
      const index = selectedId ? articles.findIndex((a) => a.id === selectedId) : -1;
      switch (action) {
        case "next":
        case "prev": {
          const target = action === "next" ? index + 1 : index < 0 ? 0 : index - 1;
          const article = articles[target];
          if (article) handleSelect(article.id);
          return true;
        }
        case "nextUnread": {
          const next = articles.slice(index + 1).find((a) => !a.is_read);
          if (next) handleSelect(next.id);
          else if (articles.some((a) => !a.is_read)) notify("已没有更多未读文章");
          else notify("当前列表没有未读文章");
          return true;
        }
        case "toggleRead":
          if (selected) setArticleRead(selected, !selected.is_read);
          return true;
        case "toggleStar":
          if (selected) toggleStar(selected);
          return true;
        case "markAllRead": {
          const unread = articles.filter((a) => !a.is_read).length;
          if (unread === 0) notify("当前列表没有未读文章");
          else setMarkAllConfirm(unread);
          return true;
        }
        case "openOriginal":
          if (selected) {
            if (selected.link) openOriginal(selected.link);
            else notify("当前文章没有原文链接");
          }
          return true;
        case "fetchFullText":
          if (selected) {
            if (!selected.link) notify("当前文章没有原文链接");
            else if (fullTextFetchedIds.has(selected.id)) notify("已获取全文");
            else if (!fetchingId) void fetchFullText(selected);
          }
          return true;
        case "toggleGallery":
          if (selected && articleLayout?.autoGallery) void toggleGallery(selected);
          return true;
        case "prevScope":
        case "nextScope": {
          if (shortcutScopes.length === 0) return true;
          const current = shortcutScopes.findIndex((s) => sameScope(s, scope));
          const step = action === "nextScope" ? 1 : -1;
          const nextIndex =
            (current + step + shortcutScopes.length) % shortcutScopes.length;
          setScope(shortcutScopes[nextIndex]);
          return true;
        }
        case "sync":
          if (!busy) void runSync();
          return true;
        case "focusLeft":
        case "focusRight": {
          const order: PaneFocus[] = ["feed", "list", "reading"];
          const current = activePane();
          let target: PaneFocus;
          if (current === null) {
            target = action === "focusRight" ? "list" : "feed";
          } else {
            const nextIndex = order.indexOf(current) + (action === "focusRight" ? 1 : -1);
            if (nextIndex < 0 || nextIndex >= order.length) return true;
            target = order[nextIndex];
          }
          focusPane(target);
          return true;
        }
        case "pageDown":
        case "pageUp": {
          const frame = document.querySelector<HTMLIFrameElement>(".reading-frame");
          try {
            const win = frame?.contentWindow;
            if (!win) return false;
            const step = Math.max(120, Math.round(win.innerHeight * 0.85));
            win.scrollBy({ top: action === "pageDown" ? step : -step, behavior: "smooth" });
            return true;
          } catch {
            return false;
          }
        }
      }
    },
    [
      dialog,
      searchOpen,
      editingFeed,
      contextMenu,
      markAllConfirm,
      busy,
      selectedId,
      selected,
      articles,
      handleSelect,
      setArticleRead,
      toggleStar,
      markAllRead,
      openOriginal,
      fetchFullText,
      fullTextFetchedIds,
      fetchingId,
      articleLayout,
      toggleGallery,
      shortcutScopes,
      scope,
      runSync,
      openAddFeed,
      patchSettings,
      notify,
    ],
  );

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.isComposing || event.keyCode === 229) return;
      const target = event.target as HTMLElement | null;
      if (modKeyAction(event)) {
        // Always swallow Cmd/Ctrl combos we own, even while a dialog is open:
        // otherwise WebView2 falls back to reload (Ctrl+R) or find (Ctrl+F).
        event.preventDefault();
        handleShortcut(event);
        return;
      }
      if (isEditableTarget(target)) return;
      const action = singleKeyAction(event);
      if (!action) return;
      // Up/down arrows scroll the feed list natively while it holds focus.
      if (
        (event.key === "ArrowUp" || event.key === "ArrowDown") &&
        target?.closest?.(".feed-pane")
      ) {
        return;
      }
      if (handleShortcut(event)) event.preventDefault();
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [handleShortcut]);

  // Shortcuts pressed inside the reading iframe are forwarded here.
  useEffect(() => {
    const onMessage = (event: MessageEvent) => {
      const payload = event.data as
        | {
            type?: string;
            key?: string;
            shiftKey?: boolean;
            metaKey?: boolean;
            ctrlKey?: boolean;
            altKey?: boolean;
          }
        | null;
      if (!payload || payload.type !== "dews://shortcut" || typeof payload.key !== "string") {
        return;
      }
      handleShortcut({
        key: payload.key,
        shiftKey: !!payload.shiftKey,
        metaKey: !!payload.metaKey,
        ctrlKey: !!payload.ctrlKey,
        altKey: !!payload.altKey,
      });
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
  }, [handleShortcut]);

  // Escape cancels the mark-all-read confirmation opened by the "A" shortcut.
  useEffect(() => {
    if (markAllConfirm === null) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setMarkAllConfirm(null);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [markAllConfirm]);

  if (!data) {
    return <div className="loading">正在加载 Dews…</div>;
  }

  const settings = data.settings;
  const activeAccount = data.accounts.find((a) => a.is_active) ?? null;
  const activeGroups = data.groups.filter((g) => g.account_id === activeAccount?.id);
  const shellClass = `app-shell${settings.dark_theme ? " dark" : ""}${isWindows ? " win-overlay" : ""}`;
  const workspaceStyle = {
    "--feed-width": `${settings.feed_column_width}px`,
    "--article-width": `${settings.article_column_width}px`,
  } as CSSProperties;

  // On Windows these two controls live in the overlay title bar, at the same
  // height as the window buttons. macOS keeps them in the feed pane header.
  const feedMenu = (
    <AppMenu
      accounts={data.accounts}
      activeAccountId={activeAccount?.id ?? null}
      onSwitchAccount={(id) => void switchToAccount(id)}
      onSettings={() => setDialog("settings")}
      onAddFeed={openAddFeed}
      onSearch={() => setSearchOpen(true)}
      updateAvailable={update.status === "available"}
    />
  );
  const feedSync = (
    <button
      className="tool-btn quiet feed-sync-btn icon-only"
      disabled={busy}
      onClick={() => void runSync()}
      data-tip={busy ? "同步中…" : "同步"}
      aria-label={busy ? "同步中…" : "同步"}
    >
      <Icon name="sync" size={14} className={busy ? "spinning" : undefined} />
    </button>
  );
  const feedActions = (
    <>
      {feedSync}
      {feedMenu}
    </>
  );

  return (
    <div className={shellClass} style={workspaceStyle} ref={shellRef}>
      {isWindows && <WindowsTitleBar feedActions={feedActions} feedCompact={feedScrolled} />}
      <div className="workspace">
        <FeedPane
          feeds={accountFeeds}
          groups={accountGroups}
          articles={accountArticles}
          settings={settings}
          scope={scope}
          onScope={setScope}
          onRemoveFeed={(id) => void removeFeed(id)}
          onEditFeed={setEditingFeed}
          onShareFeed={(feed) => void shareFeed(feed)}
          menuSlot={isWindows ? undefined : feedMenu}
          syncSlot={isWindows ? undefined : feedSync}
          onScrolledChange={setFeedScrolled}
        />
        <div
          className={`splitter${dragging === "feed" ? " dragging" : ""}`}
          data-splitter="feed"
          onPointerDown={startDrag("feed")}
        />
        <ArticleList
          data={data}
          scope={scope}
          articles={articles}
          selectedId={selectedId}
          searchQuery={query}
          onSelect={handleSelect}
          onToggleStar={toggleStar}
          onScrolledChange={setListScrolled}
          headerSlot={
            <ArticleListHeader
              data={data}
              scope={scope}
              scopeTitle={scopeTitle}
              articleCount={articles.length}
              hasUnread={articles.some((a) => !a.is_read)}
              scrolled={listScrolled}
              onFilter={(filter) => patchSettings({ filter })}
              onMarkAllRead={markAllRead}
            />
          }
        />
        <div
          className={`splitter${dragging === "article" ? " dragging" : ""}`}
          data-splitter="article"
          onPointerDown={startDrag("article")}
        />
        <ReadingPane
          article={selected}
          settings={settings}
          feedTitle={feedTitle}
          html={html}
          windowHidden={windowHidden}
          fetching={!!selected && fetchingId === selected.id}
          fullTextFetched={!!selected && fullTextFetchedIds.has(selected.id)}
          scrolled={readingScrolled}
          showGalleryToggle={!!articleLayout?.autoGallery}
          galleryActive={!!articleLayout?.gallery}
          onScrolledChange={setReadingScrolled}
          onToggleGallery={(a) => void toggleGallery(a)}
          onFetchFullText={(a) => void fetchFullText(a)}
          onOpenOriginal={openOriginal}
          onToggleStar={toggleStar}
        />
      </div>

      {syncState && (
        <div className="sync-statusbar">
          <span className={`sync-dot${syncState.stage === "done" ? " done" : ""}`} />
          <span className="sync-text">
            {syncState.stage === "subscriptions"
              ? "正在获取全部订阅源与分类…"
              : syncState.stage === "articles"
                ? `正在同步文章 ${syncState.index}/${syncState.total}${syncState.current ? `：${syncState.current}` : ""}`
                : syncState.errors.length
                  ? "同步完成（部分订阅源失败）"
                  : "同步完成"}
          </span>
          {syncState.errors.length > 0 && (
            <span
              className="sync-errors"
              title={syncState.errors.join("\n")}
            >
              ⚠ {syncState.errors.length} 项失败
            </span>
          )}
          <span className="sync-articles">新增 {syncState.articles} 篇</span>
          <div className="sync-track">
            <div
              className="sync-fill"
              style={{
                width:
                  syncState.stage === "subscriptions"
                    ? "6%"
                    : syncState.stage === "done"
                      ? "100%"
                      : `${6 + (syncState.total ? (syncState.index - 1) / syncState.total : 0) * 94}%`,
              }}
            />
          </div>
        </div>
      )}

      {searchOpen && (
        <SearchDialog
          query={query}
          resultCount={searchResult?.query === query.trim() ? searchResult.ids.length : null}
          onQueryChange={setQuery}
          onClose={() => setSearchOpen(false)}
        />
      )}

      {dialog === "settings" && (
        <SettingsDialog
          settings={settings}
          fonts={fonts}
          accounts={data.accounts}
          activeAccount={data.accounts.find((a) => a.is_active) ?? null}
          onAccounts={(accounts) => setData((prev) => (prev ? { ...prev, accounts } : prev))}
          onAccountSaved={(accounts, savedId) => {
            const saved = accounts.find((a) => a.id === savedId);
            if (saved?.is_active && saved.kind !== "Local") void runSync(true, savedId);
          }}
          groups={data.groups}
          feeds={data.feeds}
          onChange={patchSettings}
          onApplyFilterRules={applyFilterRules}
          onSwitchAccount={switchToAccount}
          onCreateGroup={async (name) => {
            await api.createGroup(name);
            await refresh();
          }}
          onRenameGroup={async (id, name) => {
            await api.renameGroup(id, name);
            await refresh();
          }}
          onReorderGroups={async (ids) => {
            await api.reorderGroups(ids);
            await refresh();
          }}
          onDeleteGroup={async (id) => {
            await api.deleteGroup(id);
            await refresh();
          }}
          onSetFeedGroup={async (feedId, groupId) => {
            await api.setFeedGroup(feedId, groupId);
            await refresh();
          }}
          onBatchMoveFeeds={async (ids, groupId) => {
            await api.batchMoveFeeds(ids, groupId);
            await refresh();
          }}
          onBatchDeleteFeeds={async (ids) => {
            await api.batchDeleteFeeds(ids);
            await refresh();
          }}
          onEditFeed={setEditingFeed}
          onImportOpml={(file) => void importOpml(file)}
          onExportOpml={() => void exportOpml()}
          version={version}
          update={update}
          onCheckUpdate={() => void runUpdateCheck(true)}
          onInstallUpdate={() => void installUpdate()}
          notify={notify}
          onClose={() => setDialog(null)}
        />
      )}
      {dialog === "addFeed" && (
        <div className="modal-backdrop" onMouseDown={() => setDialog(null)}>
          <div className="modal narrow" onMouseDown={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <span>添加订阅</span>
              <button className="modal-close" onClick={() => setDialog(null)}>×</button>
            </div>
            <div className="modal-body">
              <div className="form-grid">
                <label htmlFor="feed-url">订阅地址</label>
                <div className="field-row">
                  <input
                    id="feed-url"
                    className="grow"
                    type="text"
                    autoFocus
                    placeholder="https://example.com/feed.xml"
                    value={feedUrl}
                    onChange={(e) => {
                      setFeedUrl(e.target.value);
                      setFeedCheck(null);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") void submitFeed();
                    }}
                  />
                  <button
                    className="tool-btn"
                    disabled={!feedUrl.trim() || busy || checkingFeed}
                    onClick={() => {
                      void verifyFeedUrl()
                        .then((check) => notify(`连接正常：${check.title}`))
                        .catch((e) => notify(String(e), true));
                    }}
                  >
                    {checkingFeed ? "验证中…" : "验证连接"}
                  </button>
                </div>
                <label htmlFor="feed-group">
                  {activeAccount?.kind === "Local" ? "分类" : "远端分类"}
                </label>
                <select
                  id="feed-group"
                  value={feedGroupId}
                  onChange={(e) => setFeedGroupId(e.target.value)}
                >
                  <option value="">未分类</option>
                  {activeGroups.map((group) => (
                    <option key={group.id} value={group.id}>{group.name}</option>
                  ))}
                </select>
                <label htmlFor="feed-gallery">图片文章排版</label>
                <select
                  id="feed-gallery"
                  value={feedGalleryDisabled ? "disabled" : ""}
                  onChange={(e) => setFeedGalleryDisabled(e.target.value === "disabled")}
                >
                  <option value="">自动识别（图片为主时瀑布流展示）</option>
                  <option value="disabled">非图片订阅源（按普通图文排版）</option>
                </select>
              </div>
              {feedCheck?.url === feedUrl.trim() && (
                <p className="feed-check ok">
                  ✓ {feedCheck.result.title}：{feedCheck.result.message}
                </p>
              )}
              <p style={{ color: "var(--muted)", fontSize: 12, lineHeight: 1.6 }}>
                添加前会验证订阅地址与当前账户连接。
                {activeAccount?.kind === "Local"
                  ? "本地账户直接抓取 RSS / Atom。"
                  : `当前账户 ${activeAccount?.name ?? ""}：订阅将在下次同步时写入远端服务器，所选分类会一并创建。`}
                也可以导入 OPML 批量添加。
              </p>
            </div>
            <div className="modal-foot">
              <button className="tool-btn" onClick={() => setDialog(null)}>取消</button>
              <button
                className="tool-btn primary"
                disabled={busy || checkingFeed}
                onClick={() => void submitFeed()}
              >
                添加
              </button>
            </div>
          </div>
        </div>
      )}

      {editingFeed && (
        <FeedEditDialog
          feed={editingFeed}
          groups={activeGroups}
          isLocal={activeAccount?.kind === "Local"}
          onSave={(value) => saveFeedEdit(editingFeed, value)}
          onClose={() => setEditingFeed(null)}
        />
      )}

      {contextMenu && (
        <ContextMenu
          x={contextMenu.x}
          y={contextMenu.y}
          items={contextMenu.items}
          onClose={() => setContextMenu(null)}
        />
      )}

      {markAllConfirm !== null && (
        <div className="modal-backdrop" onMouseDown={() => setMarkAllConfirm(null)}>
          <div className="modal narrow" onMouseDown={(e) => e.stopPropagation()}>
            <div className="modal-head">
              <span>全部标为已读</span>
              <button
                className="modal-close"
                onClick={() => setMarkAllConfirm(null)}
                title="关闭"
                aria-label="关闭"
              >
                ×
              </button>
            </div>
            <div className="modal-body">
              <p style={{ margin: 0, lineHeight: 1.6 }}>
                将当前列表的 {markAllConfirm} 篇未读文章全部标为已读？
              </p>
            </div>
            <div className="modal-foot">
              <button className="tool-btn" onClick={() => setMarkAllConfirm(null)}>
                取消
              </button>
              <button
                className="tool-btn primary"
                autoFocus
                onClick={() => {
                  setMarkAllConfirm(null);
                  markAllRead();
                }}
              >
                全部已读
              </button>
            </div>
          </div>
        </div>
      )}

      {toast && (
        <div className={`toast${toast.error ? " error" : ""}`}>{toast.text}</div>
      )}
    </div>
  );
}
