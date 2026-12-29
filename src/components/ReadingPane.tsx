import { memo, useCallback, useEffect, useRef } from "react";
import type { AppSettings, Article } from "../types";
import { modKeyAction, singleKeyAction } from "../shortcuts";
import type { KeyInput } from "../shortcuts";
import ReadingHeader from "./ReadingHeader";

interface Props {
  article: Article | null;
  settings: AppSettings;
  feedTitle: string;
  html: string;
  /** Unload the article document while the native window is hidden. */
  windowHidden: boolean;
  fetching: boolean;
  fullTextFetched: boolean;
  scrolled: boolean;
  showGalleryToggle: boolean;
  galleryActive: boolean;
  onScrolledChange: (scrolled: boolean) => void;
  onToggleGallery: (article: Article) => void;
  onFetchFullText: (article: Article) => void;
  onOpenOriginal: (url: string) => void;
  onToggleStar: (article: Article) => void;
}

function ReadingPane({
  article,
  settings,
  feedTitle,
  html,
  windowHidden,
  fetching,
  fullTextFetched,
  scrolled,
  showGalleryToggle,
  galleryActive,
  onScrolledChange,
  onToggleGallery,
  onFetchFullText,
  onOpenOriginal,
  onToggleStar,
}: Props) {
  const headRef = useRef<HTMLDivElement | null>(null);
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);

  // The title block floats above the iframe so scrolled text can pass under
  // it. Reserve its height inside the document and expose the same value to
  // the outline pill, then report scroll state for the frosted background.
  const onFrameLoad = useCallback(() => {
    cleanupRef.current?.();
    cleanupRef.current = null;
    const head = headRef.current;
    const frame = frameRef.current;
    if (!head || !frame) return;
    try {
      const doc = frame.contentDocument;
      const win = frame.contentWindow;
      if (!doc || !win || !doc.body) return;
      let lastPad = -1;
      const pad = () => {
        const height = Math.ceil(head.getBoundingClientRect().height);
        if (height === lastPad) return;
        lastPad = height;
        doc.documentElement.style.setProperty("--dews-header-height", `${height}px`);
        doc.body.style.paddingTop = `${height + 8}px`;
      };
      pad();
      const ro = new ResizeObserver(pad);
      ro.observe(head);
      const onScroll = () => {
        const top = win.scrollY || doc.documentElement.scrollTop || doc.body!.scrollTop || 0;
        onScrolledChange(top > 24);
      };
      win.addEventListener("scroll", onScroll, { passive: true });
      // The article body lives in its own document, so its context menu is
      // captured here and handed to the app, which draws the real menu.
      const onContextMenu = (event: MouseEvent) => {
        event.preventDefault();
        const node = event.target as HTMLElement | null;
        const anchor = node?.closest?.("a") as HTMLAnchorElement | null;
        const selection = doc.getSelection()?.toString().trim() ?? "";
        const rect = frame.getBoundingClientRect();
        window.parent.postMessage(
          {
            type: "dews://context-menu",
            x: rect.left + event.clientX,
            y: rect.top + event.clientY,
            href: anchor?.href ?? "",
            selection,
          },
          "*",
        );
      };
      doc.addEventListener("contextmenu", onContextMenu);
      // Keys pressed while the article iframe has focus never reach the app
      // window, so forward the shortcut keys to the parent. Space and the
      // up/down arrows stay native so the article still scrolls normally.
      const onKeyDown = (event: KeyboardEvent) => {
        const input: KeyInput = {
          key: event.key,
          shiftKey: event.shiftKey,
          metaKey: event.metaKey,
          ctrlKey: event.ctrlKey,
          altKey: event.altKey,
          isComposing: event.isComposing,
        };
        const mod = modKeyAction(input);
        const action = mod ? null : singleKeyAction(input);
        if (!mod && !action) return;
        if (!mod) {
          if (action === "pageDown" || action === "pageUp") return;
          if (
            (action === "next" || action === "prev") &&
            (event.key === "ArrowUp" || event.key === "ArrowDown")
          ) {
            return;
          }
        }
        event.preventDefault();
        win.parent.postMessage(
          {
            type: "dews://shortcut",
            key: event.key,
            shiftKey: event.shiftKey,
            metaKey: event.metaKey,
            ctrlKey: event.ctrlKey,
            altKey: event.altKey,
          },
          "*",
        );
      };
      doc.addEventListener("keydown", onKeyDown);
      cleanupRef.current = () => {
        ro.disconnect();
        win.removeEventListener("scroll", onScroll);
        doc.removeEventListener("contextmenu", onContextMenu);
        doc.removeEventListener("keydown", onKeyDown);
      };
    } catch {
      // Cross-origin srcDoc: leave the header in its normal state.
    }
  }, [onScrolledChange]);

  useEffect(() => () => cleanupRef.current?.(), []);

  useEffect(() => {
    onScrolledChange(false);
  }, [article?.id, onScrolledChange]);

  if (!article) {
    return (
      <section className="reading-pane">
        <div className="empty">
          <div className="big">📖</div>
          <div>选择一篇文章开始阅读</div>
          <div className="hint">支持 RSS / Atom 与 FreshRSS（Google Reader API）</div>
        </div>
      </section>
    );
  }

  return (
    <section className="reading-pane">
      <ReadingHeader
        article={article}
        settings={settings}
        feedTitle={feedTitle}
        fetching={fetching}
        fullTextFetched={fullTextFetched}
        scrolled={scrolled}
        showGalleryToggle={showGalleryToggle}
        galleryActive={galleryActive}
        containerRef={headRef}
        onToggleGallery={onToggleGallery}
        onFetchFullText={onFetchFullText}
        onOpenOriginal={onOpenOriginal}
        onToggleStar={onToggleStar}
      />
      {html ? (
        <iframe
          key={article.id}
          ref={frameRef}
          className="reading-frame"
          title="文章正文"
          srcDoc={windowHidden ? "" : html}
          onLoad={onFrameLoad}
        />
      ) : (
        <div className="reading-loading">正在加载正文…</div>
      )}
    </section>
  );
}

export default memo(ReadingPane);
