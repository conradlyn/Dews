import { invoke } from "@tauri-apps/api/core";
import type {
  Account,
  AccountInput,
  AccountKind,
  AppData,
  AppSettings,
  ArticleLayout,
  FeedCheck,
  SyncReport,
  SyncPlan,
  FeedSyncResult,
  MarkReadReport,
} from "./types";

export const api = {
  bootstrap: () => invoke<AppData>("bootstrap"),
  saveSettings: (settings: AppSettings) => invoke<void>("save_settings", { settings }),
  /** Re-evaluate keyword rules against existing articles; returns rows changed. */
  applyFilterRules: () => invoke<number>("apply_filter_rules"),
  getFonts: () => invoke<string[]>("get_fonts"),
  isPortable: () => invoke<boolean>("is_portable"),
  isWindows: () => invoke<boolean>("is_windows"),
  /**
   * Dock badge (macOS) / taskbar star overlay (Windows).
   * `alert` only affects Windows, where the star means "new articles you have
   * not opened yet" and is cleared once the reader picks an article.
   */
  setUnreadBadge: (count: number, alert: boolean) =>
    invoke<void>("set_unread_badge", { count, alert }),
  /** Relaunch into the freshly installed build (macOS needs this). */
  restartApp: () => invoke<void>("restart_app"),

  searchArticles: (query: string) => invoke<string[]>("search_articles", { query }),
  getArticleHtml: (id: string, settings?: AppSettings) =>
    invoke<string>("get_article_html", { id, settingsOverride: settings ?? null }),
  /** Whether an article is an image-first candidate and its effective layout. */
  getArticleLayout: (id: string) =>
    invoke<ArticleLayout>("get_article_layout", { id }),
  /** Persist a manual gallery on/off choice for one article. */
  setArticleGallery: (id: string, enabled: boolean) =>
    invoke<void>("set_article_gallery", { id, enabled }),
  /** Download a single hotlink-protected image on demand (no render delay). */
  fetchImageData: (url: string, referer?: string) =>
    invoke<string>("fetch_image_data", { url, referer: referer ?? null }),
  /** Resolve a feed icon from the site's declared rel=icon link as a local image URL. */
  fetchFavicon: (origin: string) => invoke<string>("fetch_favicon", { origin }),
  fetchFullText: (id: string, settings?: AppSettings) =>
    invoke<string>("fetch_full_text", { id, settingsOverride: settings ?? null }),
  markArticle: (id: string, read?: boolean, starred?: boolean) =>
    invoke<void>("mark_article", {
      id,
      read: read === undefined ? null : read,
      starred: starred === undefined ? null : starred,
    }),
  markArticlesRead: (ids: string[]) =>
    invoke<MarkReadReport>("mark_articles_read", { ids }),

  syncAll: () => invoke<SyncReport>("sync_all"),
  syncSubscriptions: () => invoke<SyncPlan>("sync_subscriptions"),
  syncFeedArticles: (feedId: string) =>
    invoke<FeedSyncResult>("sync_feed_articles", { feedId }),
  addFeed: (url: string, groupId: string | null, galleryDisabled?: boolean) =>
    invoke<string>("add_feed", {
      url,
      groupId,
      galleryDisabled: galleryDisabled ?? null,
    }),
  checkFeed: (url: string) => invoke<FeedCheck>("check_feed", { url }),
  removeFeed: (id: string) => invoke<void>("remove_feed", { id }),
  updateFeed: (args: {
    id: string;
    title?: string;
    url?: string;
    groupId?: string | null;
    website?: string | null;
    galleryDisabled?: boolean | null;
  }) =>
    invoke<void>("update_feed", {
      id: args.id,
      title: args.title ?? null,
      url: args.url ?? null,
      groupId: args.groupId === undefined ? null : args.groupId,
      website: args.website === undefined ? null : args.website,
      galleryDisabled: args.galleryDisabled === undefined ? null : args.galleryDisabled,
    }),
  batchMoveFeeds: (ids: string[], groupId: string | null) =>
    invoke<number>("batch_move_feeds", { ids, groupId }),
  batchDeleteFeeds: (ids: string[]) =>
    invoke<number>("batch_delete_feeds", { ids }),
  createGroup: (name: string) => invoke<void>("create_group", { name }),
  renameGroup: (id: string, name: string) => invoke<void>("rename_group", { id, name }),
  reorderGroups: (ids: string[]) => invoke<void>("reorder_groups", { ids }),
  deleteGroup: (id: string) => invoke<void>("delete_group", { id }),
  setFeedGroup: (feedId: string, groupId: string | null) =>
    invoke<void>("set_feed_group", { feedId, groupId }),
  importOpml: (xml: string) => invoke<string>("import_opml", { xml }),
  exportOpml: () => invoke<string>("export_opml"),
  /** Native Save As dialog; returns the saved path, or null when cancelled. */
  saveTextFile: (args: {
    content: string;
    defaultName: string;
    filterName: string;
    extensions: string[];
  }) =>
    invoke<string | null>("save_text_file", {
      content: args.content,
      defaultName: args.defaultName,
      filterName: args.filterName,
      extensions: args.extensions,
    }),

  validateAccount: (
    kind: AccountKind,
    endpoint: string,
    username: string,
    password: string,
  ) =>
    invoke<void>("validate_account", { kind, endpoint, username, password }),
  saveAccount: (input: AccountInput) => invoke<Account[]>("save_account", { input }),
  /** Make one account the active one; the whole view follows it. */
  switchAccount: (id: number) => invoke<Account[]>("switch_account", { id }),
  deleteAccount: (id: number) => invoke<Account[]>("delete_account", { id }),
  openExternal: (url: string) => invoke<void>("open_external", { url }),
};
