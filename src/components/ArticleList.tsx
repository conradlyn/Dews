import { memo, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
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

  // Incrementally reveal rows as the user nears the bottom. Rendering all
  // 7000+ rows at once creates tens of thousands of DOM nodes and freezes the
  // WebView on launch; this keeps the initial mount bounded.
  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    onScrolledChange(el.scrollTop > 1);
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 600) {
      setLimit((prev) => Math.min(prev + PAGE_SIZE, articles.length));
    }
  };

  const visible = useMemo(() => articles.slice(0, limit), [articles, limit]);

  return (
    <section
      className="article-pane"
      style={{
        fontFamily: `"${settings.article_font_family}", "Microsoft YaHei", sans-serif`,
        fontSize: settings.article_font_size,
      }}
    >
      <div className="scroll" ref={scrollRef} onScroll={onScroll}>
        <div className="pane-top">
          {headerSlot}
          <div className="pane-veil" aria-hidden="true" />
        </div>
        {visible.map((article, index) => {
          const feed = feedById.get(article.feed_id);
          const thumbUrl = secureThumbUrl(article.thumbnail_url);
          const showThumb = thumbPx > 0 && !!thumbUrl && !failedThumbs.has(article.id);
          // In large mode the image sits above the text instead of beside it.
          const largeThumb = settings.thumbnail_size >= 3 && showThumb;
          return (
            <article
              key={`${scopeKey}:${article.id}`}
              className={`article-row${article.is_read ? " read" : ""}${selectedId === article.id ? " selected" : ""}${largeThumb ? " thumb-large" : ""}`}
              style={{ animationDelay: `${Math.min(index, 9) * 52}ms` }}
              onClick={() => onSelect(article.id)}
            >
              {showThumb ? (
                <img
                  className="thumb"
                  src={thumbUrl ?? ""}
                  alt=""
                  width={thumbPx}
                  height={thumbPx}
                  style={largeThumb ? undefined : { width: thumbPx, height: thumbPx }}
                  loading="lazy"
                  onError={() =>
                    setFailedThumbs((prev) => new Set(prev).add(article.id))
                  }
                />
              ) : null}
              <div className="body">
                <div
                  className="title"
                  style={{
                    WebkitLineClamp: 2,
                    fontFamily: `"${settings.article_title_font_family}", "Microsoft YaHei", sans-serif`,
                    fontSize: settings.article_title_font_size,
                    fontWeight: settings.article_title_bold ? 800 : 400,
                  }}
                  title={article.title}
                >
                  {article.title || "(无标题)"}
                </div>
                <div className="meta">
                  <span className="source">{feed?.title ?? ""}</span>
                  <span>{shortDate(article.published)}</span>
                  {article.author && <span>{article.author}</span>}
                </div>
                {showSnippet && (
                  <div
                    className="snippet"
                    style={{ WebkitLineClamp: settings.summary_lines }}
                  >
                    {article.snippet || "（无摘要）"}
                  </div>
                )}
              </div>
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
            </article>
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
