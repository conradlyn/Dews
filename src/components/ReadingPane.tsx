import { memo, useCallback, useEffect, useRef } from "react";
import type { Article } from "../types";

interface Props {
  article: Article | null;
  html: string;
  onScrolledChange: (scrolled: boolean) => void;
}

function ReadingPane({ article, html, onScrolledChange }: Props) {
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);

  // The title block lives in the toolbar above the workspace, so the iframe
  // only reports scroll state for the frosted header there.
  const onFrameLoad = useCallback(() => {
    cleanupRef.current?.();
    cleanupRef.current = null;
    const frame = frameRef.current;
    try {
      const doc = frame?.contentDocument;
      const win = frame?.contentWindow;
      if (!doc || !win) return;
      const onScroll = () => {
        const top = win.scrollY || doc.documentElement.scrollTop || doc.body?.scrollTop || 0;
        onScrolledChange(top > 1);
      };
      win.addEventListener("scroll", onScroll, { passive: true });
      cleanupRef.current = () => win.removeEventListener("scroll", onScroll);
    } catch {
      // Cross-origin srcDoc: leave the header in its normal state.
    }
  }, [onScrolledChange]);

  useEffect(() => {
    return () => cleanupRef.current?.();
  }, []);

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
