import { memo, useCallback, useEffect, useRef, useState } from "react";
import type { AppSettings, Article } from "../types";

interface Props {
  article: Article | null;
  settings: AppSettings;
  feedTitle: string;
  html: string;
  fetching: boolean;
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
  onFetchFullText,
  onOpenOriginal,
  onToggleStar,
}: Props) {
  const headRef = useRef<HTMLDivElement | null>(null);
  const frameRef = useRef<HTMLIFrameElement | null>(null);
  const cleanupRef = useRef<(() => void) | null>(null);
  const [overlayReady, setOverlayReady] = useState(false);
  const [scrolled, setScrolled] = useState(false);

  // The header overlays the iframe so scrolled text can show through it. This
  // needs the iframe body to reserve space equal to the header height, and a
  // scroll listener inside the iframe. If either is unavailable (cross-origin
  // srcDoc), fall back to the normal stacked layout with no overlay.
  const onFrameLoad = useCallback(() => {
    cleanupRef.current?.();
    cleanupRef.current = null;
    const head = headRef.current;
    const frame = frameRef.current;
    if (!head || !frame) return;
    try {
      const doc = frame.contentDocument;
      const win = frame.contentWindow;
      if (!doc || !win || !doc.body) {
        setOverlayReady(false);
        return;
      }
      const pad = () => {
        // Header sits on top of the iframe. Reserve its height for the first
        // line and expose it to the article document so the TOC pill moves
        // below the glass instead of hiding underneath it.
        const headerHeight = Math.ceil(head.getBoundingClientRect().height);
        doc.documentElement.style.setProperty("--dews-header-height", `${headerHeight}px`);
        doc.body!.style.paddingTop = `${headerHeight + 26}px`;
      };
      pad();
      const ro = new ResizeObserver(pad);
      ro.observe(head);
      const onScroll = () => {
        const top = win.scrollY || doc.documentElement.scrollTop || doc.body!.scrollTop || 0;
        setScrolled(top > 1);
      };
      win.addEventListener("scroll", onScroll, { passive: true });
      cleanupRef.current = () => {
        ro.disconnect();
        win.removeEventListener("scroll", onScroll);
      };
      setOverlayReady(true);
    } catch {
      setOverlayReady(false);
    }
  }, []);

  useEffect(() => () => cleanupRef.current?.(), []);

  // A different article resets the frost state until the new iframe is ready.
  useEffect(() => {
    setScrolled(false);
    setOverlayReady(false);
  }, [article?.id]);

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

  const date = article.published
    ? new Date(article.published * 1000).toLocaleString("zh-CN", {
        year: "numeric",
        month: "long",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      })
    : "";

  return (
    <section className={`reading-pane${overlayReady ? " overlay" : ""}`}>
      <div ref={headRef} className={`reading-head${scrolled ? " frosted" : ""}`}>
        <h2
          style={{
            fontFamily: `"${settings.reading_title_font_family}", "Microsoft YaHei", sans-serif`,
            fontSize: settings.reading_title_font_size,
            fontWeight: settings.reading_title_bold ? 800 : 400,
          }}
        >
          {article.title || "(无标题)"}
        </h2>
        <div className="reading-meta">
          <span>{feedTitle}</span>
          {date && <span>· {date}</span>}
          {article.author && <span>· {article.author}</span>}
          <div className="reading-actions">
            <button
              className="tool-btn reading-action"
              disabled={fetching || !article.link}
              onClick={() => onFetchFullText(article)}
              title={article.link ? "抓取原文网页并提取正文" : "这篇文章没有原文链接"}
            >
              {fetching ? "获取中…" : "↧ 获取全文"}
            </button>
            <button
              className={`tool-btn reading-action${article.is_starred ? " on" : ""}`}
              onClick={() => onToggleStar(article)}
              title={article.is_starred ? "取消星标" : "加星标"}
            >
              {article.is_starred ? "★ 已星标" : "☆ 星标"}
            </button>
            <button
              className="tool-btn reading-action"
              disabled={!article.link}
              onClick={() => article.link && onOpenOriginal(article.link)}
              title="在浏览器中打开原文"
            >
              打开原文 ↗
            </button>
          </div>
        </div>
      </div>
      {html ? (
        <iframe
          key={article?.id ?? "empty"}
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
