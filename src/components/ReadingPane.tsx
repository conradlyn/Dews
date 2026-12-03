import { memo, useCallback, useEffect, useRef } from "react";
import type { AppSettings, Article } from "../types";
import ReadingHeader from "./ReadingHeader";

interface Props {
  article: Article | null;
  settings: AppSettings;
  feedTitle: string;
  html: string;
  fetching: boolean;
  fullTextFetched: boolean;
  scrolled: boolean;
  onScrolledChange: (scrolled: boolean) => void;
  onFetchFullText: (article: Article) => void;
  onOpenOriginal: (url: string) => void;
  onToggleStar: (article: Article) => void;
}

function ReadingPane({
  article,
  settings,
  feedTitle,
  html,
  fetching,
  fullTextFetched,
  scrolled,
  onScrolledChange,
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
      const pad = () => {
        const height = Math.ceil(head.getBoundingClientRect().height);
        doc.documentElement.style.setProperty("--dews-header-height", `${height}px`);
        doc.body.style.paddingTop = `${height + 8}px`;
      };
      pad();
      const ro = new ResizeObserver(pad);
      ro.observe(head);
      const onScroll = () => {
        const top = win.scrollY || doc.documentElement.scrollTop || doc.body!.scrollTop || 0;
        onScrolledChange(top > 1);
      };
      win.addEventListener("scroll", onScroll, { passive: true });
      cleanupRef.current = () => {
        ro.disconnect();
        win.removeEventListener("scroll", onScroll);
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
      <div className="reading-top">
        <ReadingHeader
          article={article}
          settings={settings}
          feedTitle={feedTitle}
          fetching={fetching}
          fullTextFetched={fullTextFetched}
          scrolled={scrolled}
          containerRef={headRef}
          onFetchFullText={onFetchFullText}
          onOpenOriginal={onOpenOriginal}
          onToggleStar={onToggleStar}
        />
        <div className="reading-veil" aria-hidden="true" />
      </div>
      {html ? (
        <iframe
          key={article.id}
          ref={frameRef}
          className="reading-frame"
          title="文章正文"
          srcDoc={html}
          onLoad={onFrameLoad}
        />
      ) : (
        <div className="reading-loading">正在加载正文…</div>
      )}
    </section>
  );
}

export default memo(ReadingPane);
