import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { CSSProperties, ReactNode } from "react";
import type { AppData, Article, Scope } from "../types";

interface Props {
  data: AppData;
  scope: Scope;
  articles: Article[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onToggleStar: (article: Article) => void;
  onScrolledChange: (scrolled: boolean) => void;
  headerSlot?: ReactNode;
}

const THUMB_PX: Record<number, number> = { 1: 48, 2: 72, 3: 104 };
const PAGE_SIZE = 150;

// WKWebView's App Transport Security blocks plain HTTP and protocol-relative
// images. Upgrade them to HTTPS so list thumbnails load directly; https
// sources stay untouched.
function secureThumbUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  if (url.startsWith("//")) return `https:${url}`;
  if (/^http:\/\//i.test(url)) return `https://${url.slice(7)}`;
  return url;
}

// toLocaleString on every row is surprisingly costly with 5000 articles.
const dateCache = new Map<number, string>();
function shortDate(seconds: number): string {
  if (!seconds) return "";
  const cached = dateCache.get(seconds);
  if (cached !== undefined) return cached;
  const value = new Date(seconds * 1000).toLocaleString("zh-CN", {
    month: "2-digit",
    day: "2-digit",
    hour: "2-digit",
    minute: "2-digit",
  });
  if (dateCache.size > 4096) dateCache.clear();
  dateCache.set(seconds, value);
  return value;
}

// Presentation values that only change when the reader edits settings. Kept in
// one memoized object so memoized rows do not re-render on every click.
interface RowLook {
  thumbPx: number;
  showSnippet: boolean;
  summaryLines: number;
  titleFontFamily: string;
  titleFontSize: number;
  titleBold: boolean;
  largeThumb: boolean;
}

interface RowProps {
  article: Article;
  selected: boolean;
  index: number;
  feedTitle: string;
  thumbUrl: string | null;
  showThumb: boolean;
  look: RowLook;
  onSelect: (id: string) => void;
  onToggleStar: (article: Article) => void;
  onThumbError: (id: string) => void;
}

// Selecting or marking an article read changes two rows at most; memo keeps
// the other 150+ mounted rows from re-rendering their whole subtree.
const ArticleRow = memo(function ArticleRow({
  article,
  selected,
  index,
  feedTitle,
  thumbUrl,
  showThumb,
  look,
  onSelect,
  onToggleStar,
  onThumbError,
}: RowProps) {
  // In large mode the image sits above the text instead of beside it.
  const largeThumb = look.largeThumb && showThumb;
  const starButton = (
    <button
      className={`star${article.is_starred ? " on" : ""}`}
      title={article.is_starred ? "取消星标" : "加星标"}
      onClick={(e) => {
        e.stopPropagation();
        onToggleStar(article);
      }}
    >
      {article.is_starred ? "★" : "☆"}
    </button>
  );
  return (
    <article
      className={`article-row${article.is_read ? " read" : ""}${selected ? " selected" : ""}${largeThumb ? " thumb-large" : ""}`}
      data-article-id={article.id}
      style={
        {
          animationDelay: `${Math.min(index, 9) * 52}ms`,
          "--title-fs": `${look.titleFontSize}px`,
        } as CSSProperties
      }
      onClick={() => onSelect(article.id)}
    >
      {showThumb ? (
        <img
          className="thumb"
          src={thumbUrl ?? ""}
          alt=""
          width={look.thumbPx}
          height={look.thumbPx}
          style={largeThumb ? undefined : { width: look.thumbPx, height: look.thumbPx }}
          loading="lazy"
          onError={() => onThumbError(article.id)}
        />
      ) : null}
      <div className="body">
        <div
          className="title"
          style={{
            WebkitLineClamp: 2,
            fontFamily: `"${look.titleFontFamily}", "Microsoft YaHei", sans-serif`,
            fontSize: look.titleFontSize,
            fontWeight: look.titleBold ? 800 : 400,
          }}
          title={article.title}
        >
          {article.title || "(无标题)"}
        </div>
        <div className="meta">
          <span className="source">{feedTitle}</span>
          <span>{shortDate(article.published)}</span>
          {article.author && <span>{article.author}</span>}
          {/* With a full-width image above, the star rides on the meta line
              (far right) instead of occupying a row below the snippet. */}
          {largeThumb && starButton}
        </div>
        {look.showSnippet && (
          <div className="snippet" style={{ WebkitLineClamp: look.summaryLines }}>
            {article.snippet || "（无摘要）"}
          </div>
        )}
      </div>
      {!largeThumb && starButton}
    </article>
  );
});

function ArticleList({
  data,
  scope,
  articles,
  selectedId,
  onSelect,
  onToggleStar,
  onScrolledChange,
  headerSlot,
}: Props) {
  const settings = data.settings;
  const thumbPx = THUMB_PX[settings.thumbnail_size] ?? 0;
  const showSnippet = settings.summary_lines > 0;
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [limit, setLimit] = useState(PAGE_SIZE);
  const [failedThumbs, setFailedThumbs] = useState<Set<string>>(() => new Set());

  // Reset the rendered window whenever the visible article set changes, so a
  // new scope/filter starts fast instead of inheriting a huge previous limit.
  const scopeKey = `${scope.type}:${"id" in scope ? scope.id : ""}|${settings.filter}|${articles.length}`;
  useEffect(() => {
    setLimit(PAGE_SIZE);
    if (scrollRef.current) scrollRef.current.scrollTop = 0;
    onScrolledChange(false);
  }, [scopeKey, onScrolledChange]);

  const feedById = useMemo(
    () => new Map(data.feeds.map((f) => [f.id, f] as const)),
    [data.feeds],
  );

  const look = useMemo<RowLook>(
    () => ({
      thumbPx,
      showSnippet,
      summaryLines: settings.summary_lines,
      titleFontFamily: settings.article_title_font_family,
      titleFontSize: settings.article_title_font_size,
      titleBold: settings.article_title_bold,
      largeThumb: settings.thumbnail_size >= 3,
    }),
    [
      thumbPx,
      showSnippet,
      settings.summary_lines,
      settings.article_title_font_family,
      settings.article_title_font_size,
      settings.article_title_bold,
      settings.thumbnail_size,
    ],
  );

  const onThumbError = useCallback((id: string) => {
    setFailedThumbs((prev) => (prev.has(id) ? prev : new Set(prev).add(id)));
  }, []);

  // Incrementally reveal rows as the user nears the bottom. Rendering all
  // 7000+ rows at once creates tens of thousands of DOM nodes and freezes the
  // WebView on launch; this keeps the initial mount bounded.
  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    onScrolledChange(el.scrollTop > 24);
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 600) {
      setLimit((prev) => Math.min(prev + PAGE_SIZE, articles.length));
    }
  };

  const visible = useMemo(() => articles.slice(0, limit), [articles, limit]);

  // Keep the selected row mounted and visible when selection moves by
  // keyboard (J/K/N) past the rendered window. Only reacts to a selection
  // change so sync-driven list refreshes never yank the scroll position back.
  const limitRef = useRef(limit);
  limitRef.current = limit;
  const articlesRef = useRef(articles);
  articlesRef.current = articles;
  useEffect(() => {
    if (!selectedId) return;
    const list = articlesRef.current;
    const index = list.findIndex((a) => a.id === selectedId);
    if (index < 0) return;
    if (index >= limitRef.current) {
      setLimit(Math.min(list.length, index + 1));
    }
    let raf2 = 0;
    const raf = requestAnimationFrame(() => {
      raf2 = requestAnimationFrame(() => {
        const row = scrollRef.current?.querySelector<HTMLElement>(
          `[data-article-id="${CSS.escape(selectedId)}"]`,
        );
        row?.scrollIntoView({ block: "nearest" });
      });
    });
    return () => {
      cancelAnimationFrame(raf);
      cancelAnimationFrame(raf2);
    };
  }, [selectedId]);

  return (
    <section
      className="article-pane"
      style={{
        fontFamily: `"${settings.article_font_family}", "Microsoft YaHei", sans-serif`,
        fontSize: settings.article_font_size,
      }}
    >
      <div className="scroll" ref={scrollRef} tabIndex={-1} onScroll={onScroll}>
        {headerSlot}
        {visible.map((article, index) => {
          const thumbUrl = secureThumbUrl(article.thumbnail_url);
          const showThumb = thumbPx > 0 && !!thumbUrl && !failedThumbs.has(article.id);
          return (
            <ArticleRow
              key={`${scopeKey}:${article.id}`}
              article={article}
              selected={selectedId === article.id}
              index={index}
              feedTitle={feedById.get(article.feed_id)?.title ?? ""}
              thumbUrl={thumbUrl}
              showThumb={showThumb}
              look={look}
              onSelect={onSelect}
              onToggleStar={onToggleStar}
              onThumbError={onThumbError}
            />
          );
        })}
        {limit < articles.length && (
          <div className="load-more">已显示 {limit} / {articles.length} 篇，向下滚动加载更多</div>
        )}
        {articles.length === 0 && (
          <div className="empty">
            <div className="big">📭</div>
            <div>这里没有文章</div>
            <div className="hint">换个分类，或点击工具栏「同步」拉取新文章</div>
          </div>
        )}
      </div>
    </section>
  );
}

export default memo(ArticleList);
