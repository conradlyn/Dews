/**
 * Keyboard shortcut definitions shared by the app-level key handler, the
 * reading iframe forwarder and the cheat sheet in Settings.
 *
 * Two tiers:
 *  - single keys (no modifiers) drive the reading flow: J/K next/prev article,
 *    N next unread, M read toggle, S star, A mark all read, O open original,
 *    F fetch full text, G toggle gallery layout, [ ] previous/next scope,
 *    Space/Shift+Space page the article, R sync, ←/→ move pane focus.
 *  - Cmd (macOS) / Ctrl (Windows, Linux) combos open app-level surfaces:
 *    search, settings, add feed, sync and the article-list filters.
 */
export interface KeyInput {
  key: string;
  shiftKey: boolean;
  metaKey: boolean;
  ctrlKey: boolean;
  altKey: boolean;
  isComposing?: boolean;
}

export type SingleKeyAction =
  | "next"
  | "prev"
  | "nextUnread"
  | "toggleRead"
  | "toggleStar"
  | "markAllRead"
  | "openOriginal"
  | "fetchFullText"
  | "toggleGallery"
  | "prevScope"
  | "nextScope"
  | "sync"
  | "focusLeft"
  | "focusRight"
  | "pageDown"
  | "pageUp";

export type ModKeyAction =
  | "search"
  | "settings"
  | "addFeed"
  | "sync"
  | "filterAll"
  | "filterUnread"
  | "filterRead";

export function modKeyAction(e: KeyInput): ModKeyAction | null {
  if (!(e.metaKey || e.ctrlKey) || e.altKey || e.isComposing) return null;
  switch (e.key.length === 1 ? e.key.toLowerCase() : e.key) {
    case "f":
      return "search";
    case ",":
      return "settings";
    case "n":
      return "addFeed";
    case "r":
      return "sync";
    case "1":
      return "filterAll";
    case "2":
      return "filterUnread";
    case "3":
      return "filterRead";
    default:
      return null;
  }
}

export function singleKeyAction(e: KeyInput): SingleKeyAction | null {
  if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing) return null;
  if (e.key === " ") return e.shiftKey ? "pageUp" : "pageDown";
  if (e.shiftKey) return null;
  // Caps Lock yields an uppercase key with shiftKey false; fold it so the
  // letter shortcuts keep working.
  switch (e.key.length === 1 ? e.key.toLowerCase() : e.key) {
    case "j":
    case "ArrowDown":
      return "next";
    case "k":
    case "ArrowUp":
      return "prev";
    case "n":
      return "nextUnread";
    case "m":
      return "toggleRead";
    case "s":
      return "toggleStar";
    case "a":
      return "markAllRead";
    case "o":
      return "openOriginal";
    case "f":
      return "fetchFullText";
    case "g":
      return "toggleGallery";
    case "[":
      return "prevScope";
    case "]":
      return "nextScope";
    case "r":
      return "sync";
    case "ArrowLeft":
      return "focusLeft";
    case "ArrowRight":
      return "focusRight";
    default:
      return null;
  }
}

/** Rows shown in Settings → 快捷键. */
export const SHORTCUT_SHEET: { group: string; items: [string, string][] }[] = [
  {
    group: "阅读",
    items: [
      ["J / ↓", "下一篇（较旧）"],
      ["K / ↑", "上一篇（较新）"],
      ["N", "下一篇未读"],
      ["M", "切换当前文章已读 / 未读"],
      ["S", "切换星标"],
      ["A", "当前列表全部标为已读（需确认）"],
      ["O", "在浏览器打开原文"],
      ["F", "获取全文"],
      ["G", "切换图片文章瀑布流 / 普通排版"],
      ["Space / Shift+Space", "阅读区向下 / 向上翻页"],
    ],
  },
  {
    group: "导航",
    items: [
      ["[ / ]", "上一个 / 下一个订阅源"],
      ["← / →", "在订阅源栏、文章列表、阅读区之间移动焦点"],
      ["R", "同步当前账户"],
    ],
  },
  {
    group: "全局（macOS 用 ⌘，Windows 用 Ctrl）",
    items: [
      ["⌘F / Ctrl+F", "搜索"],
      ["⌘, / Ctrl+,", "设置"],
      ["⌘N / Ctrl+N", "添加订阅"],
      ["⌘R / Ctrl+R", "同步当前账户"],
      ["⌘1 / ⌘2 / ⌘3", "文章列表筛选：全部 / 未读 / 已读"],
    ],
  },
];
