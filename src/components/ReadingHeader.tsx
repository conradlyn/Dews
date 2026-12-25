import { memo, useLayoutEffect, useRef, useState } from "react";
import type { CSSProperties, RefObject } from "react";
import type { AppSettings, Article } from "../types";
import Icon from "./icons";

interface Props {
  article: Article | null;
  settings: AppSettings;
  feedTitle: string;
  fetching: boolean;
  fullTextFetched: boolean;
  scrolled: boolean;
  /** Show the image-first layout toggle for image-heavy articles. */
  showGalleryToggle: boolean;
  galleryActive: boolean;
  onToggleGallery: (article: Article) => void;
  onFetchFullText: (article: Article) => void;
  onOpenOriginal: (url: string) => void;
  onToggleStar: (article: Article) => void;
  containerRef?: RefObject<HTMLDivElement | null>;
}

function ReadingHeader({
  article,
  settings,
  feedTitle,
  fetching,
  fullTextFetched,
  scrolled,
  showGalleryToggle,
  galleryActive,
  onToggleGallery,
  onFetchFullText,
  onOpenOriginal,
  onToggleStar,
  containerRef,
}: Props) {
  const date = article?.published
    ? new Date(article.published * 1000).toLocaleString("zh-CN", {
        year: "numeric",
        month: "long",
        day: "numeric",
        hour: "2-digit",
        minute: "2-digit",
      })
    : "";

  const titleRef = useRef<HTMLHeadingElement | null>(null);
  const [wrapped, setWrapped] = useState(false);

  // Measure the title against the full header width, independent of the
  // current grid layout, so the wrapped mode cannot oscillate. When the
  // title needs more than one line it gets the left column to itself, while
  // source/date move above the action buttons on the right.
  useLayoutEffect(() => {
    const head = containerRef?.current;
    const title = titleRef.current;
    if (!head || !title) return;
    let lastWidth = -1;
    const measure = () => {
      // Only a width change can affect whether the title wraps. The header's
      // height animates on scroll, so ignoring height-only ResizeObserver
      // notifications avoids a forced synchronous layout on every frame.
      const width = head.clientWidth;
      if (width === lastWidth) return;
      lastWidth = width;
      const style = getComputedStyle(head);
      const available =
        width - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const previous = title.style.whiteSpace;
      title.style.whiteSpace = "nowrap";
      const needed = title.scrollWidth;
      title.style.whiteSpace = previous;
      setWrapped(needed > available + 1);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(head);
    return () => observer.disconnect();
  }, [
    containerRef,
    article?.id,
    article?.title,
    settings.reading_title_font_size,
    settings.reading_title_font_family,
    settings.reading_title_bold,
  ]);

  return (
    <div
      key={article?.id ?? "empty"}
      ref={containerRef}
      className={`reading-head${wrapped ? " wrapped" : ""}${scrolled ? " frosted compact" : ""}`}
      style={{ "--reading-title-size": `${settings.reading_title_font_size}px` } as CSSProperties}
    >
      {article ? (
        <>
          <h2
            ref={titleRef}
            style={{
              fontFamily: `"${settings.reading_title_font_family}", "Microsoft YaHei", sans-serif`,
              fontWeight: settings.reading_title_bold ? 800 : 400,
            }}
          >
            {article.title || "(无标题)"}
          </h2>
          <div className="reading-meta">
            <span>{feedTitle}</span>
            {date && <span>· {date}</span>}
            {article.author && <span>· {article.author}</span>}
          </div>
          <div className="reading-actions">
            {showGalleryToggle && (
              <button
                className={`tool-btn reading-action gallery-toggle${galleryActive ? " on" : ""}`}
                onClick={() => onToggleGallery(article)}
                data-tip={galleryActive ? "按普通图文排版" : "按图片文章排版"}
                aria-label={galleryActive ? "按普通图文排版" : "按图片文章排版"}
                aria-pressed={galleryActive}
              >
                <Icon name="image" size={16} />
              </button>
            )}
            <button
              className={`tool-btn reading-action${fetching ? " is-fetching" : ""}${fullTextFetched ? " fetched" : ""}`}
              disabled={fetching || !article.link}
              onClick={() => onFetchFullText(article)}
              data-tip={!article.link ? "无原文链接" : fullTextFetched ? "已获取全文" : "获取全文"}
              aria-label={!article.link ? "无原文链接" : fullTextFetched ? "已获取全文" : "获取全文"}
              aria-pressed={fullTextFetched}
            >
              <Icon name="fetch" size={16} />
            </button>
            <button
              className={`tool-btn reading-action${article.is_starred ? " on" : ""}`}
              onClick={() => onToggleStar(article)}
              data-tip={article.is_starred ? "取消星标" : "加星标"}
              aria-label={article.is_starred ? "取消星标" : "加星标"}
            >
              <Icon name="star" size={16} className="star-glyph" />
            </button>
            <button
              className="tool-btn reading-action"
              disabled={!article.link}
              onClick={() => article.link && onOpenOriginal(article.link)}
              data-tip="打开原文"
              aria-label="打开原文"
            >
              <Icon name="external" size={16} />
            </button>
          </div>
        </>
      ) : (
        <div className="reading-head-empty">选择一篇文章开始阅读</div>
      )}
    </div>
  );
}

export default memo(ReadingHeader);
