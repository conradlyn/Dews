import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { CSSProperties, ReactNode } from "react";
import type { AppData, Article, Scope } from "../types";

interface Props {
  data: AppData;
  scope: Scope;
  articles: Article[];
  selectedId: string | null;
  /** Active search term; changing it resets the scroll position. */
  searchQuery?: string;
  onSelect: (id: string) => void;
  onToggleStar: (article: Article) => void;
  onScrolledChange: (scrolled: boolean) => void;
  headerSlot?: ReactNode;
}

const THUMB_PX: Record<number, number> = { 1: 48, 2: 72, 3: 104 };
/** Extra list height rendered above and below the viewport, in CSS pixels. */
const OVERSCAN = 700;
/** Rows that play the rise-in animation after a scope/filter change. */
const ENTER_ROWS = 16;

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
  animate: boolean;
  onSelect: (id: string) => void;
  onToggleStar: (article: Article) => void;
  onThumbError: (id: string) => void;
}

// Selecting or marking an article read changes two rows at most; memo keeps
// the other mounted rows from re-rendering their whole subtree.
const ArticleRow = memo(function ArticleRow({
  article,
  selected,
  index,
  feedTitle,
  thumbUrl,
  showThumb,
  look,
  animate,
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
      className={`article-row${article.is_read ? " read" : ""}${selected ? " selected" : ""}${largeThumb ? " thumb-large" : ""}${animate ? " enter" : ""}`}
      data-article-id={article.id}
      style={
        {
          animationDelay: animate ? `${Math.min(index, 9) * 52}ms` : undefined,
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

/**
 * Height of a row before it has ever been measured, derived from the same
 * settings the row renders with. Only affects the size of unvisited regions
 * of the scrollbar; once a row mounts its real height replaces this.
 */
function estimateRowHeight(article: Article, look: RowLook, paneWidth: number): number {
  const fs = look.titleFontSize;
  const titleH = fs * 1.4 * 2 + 5; // up to two title lines + margin
  const metaH = 11 * 1.4 + 5; // meta line + margin
  const snippetH = look.showSnippet ? look.summaryLines * fs * 1.5 : 0;
  const padding = 22; // 11px top + 11px bottom
  if (look.largeThumb && secureThumbUrl(article.thumbnail_url)) {
    const imageW = Math.max(0, paneWidth - 27); // 24px row padding + 3px border
    const imageH = Math.min(190, (imageW * 9) / 16);
    return padding + imageH + 7 + titleH + metaH + snippetH;
  }
  const textH = padding + titleH + metaH + snippetH;
  return Math.max(textH, look.thumbPx > 0 ? look.thumbPx + padding : 0);
}

/**
 * Row indices [start, end) covering the vertical band [y0, y1) of the list,
 * using the prefix-sum offsets array.
 */
function rangeFor(
  offsets: Float64Array,
  count: number,
  y0: number,
  y1: number,
): { start: number; end: number } {
  if (count === 0) return { start: 0, end: 0 };
  // First row whose bottom edge is below y0.
  let lo = 0;
  let hi = count;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid + 1] <= y0) lo = mid + 1;
    else hi = mid;
  }
  const start = Math.min(lo, count - 1);
  // First row whose top edge is at or past y1.
  lo = start;
  hi = count;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid] < y1) lo = mid + 1;
    else hi = mid;
  }
  const end = Math.min(count, Math.max(start + 1, lo));
  return { start, end };
}

function ArticleList({
  data,
  scope,
  articles,
  selectedId,
  searchQuery,
  onSelect,
  onToggleStar,
  onScrolledChange,
  headerSlot,
}: Props) {
  const settings = data.settings;
  const thumbPx = THUMB_PX[settings.thumbnail_size] ?? 0;
  const showSnippet = settings.summary_lines > 0;
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const [failedThumbs, setFailedThumbs] = useState<Set<string>>(() => new Set());
  const [paneWidth, setPaneWidth] = useState(0);
  const [range, setRange] = useState({ start: 0, end: 0 });
  const [measureVersion, setMeasureVersion] = useState(0);
  const [animateIn, setAnimateIn] = useState(true);

  // Only a change of scope, filter or search resets the list. Deliberately
  // not keyed on the article count: a background sync that appends articles
  // must not remount every row or yank the reader back to the top.
  const scopeKey = `${scope.type}:${"id" in scope ? scope.id : ""}|${settings.filter}|${searchQuery ?? ""}`;

  // Animate the list entrance on scope change. The scroll/window reset lives in
  // useLayoutEffect below so range is never overwritten with an empty window.
  useEffect(() => {
    setAnimateIn(true);
    const timer = window.setTimeout(() => setAnimateIn(false), 1400);
    return () => window.clearTimeout(timer);
  }, [scopeKey]);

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
    setFailedThumbs((prev) => {
      if (prev.has(id)) return prev;
      const next = new Set(prev);
      next.add(id);
      // A long-running session can accumulate thousands of dead thumbnail
      // URLs; evict the oldest failures so the set stays bounded.
      if (next.size > 1024) {
        let toRemove = next.size - 1024;
        for (const old of next) {
          next.delete(old);
          if (--toRemove === 0) break;
        }
      }
      return next;
    });
  }, []);

  // Measured row heights, keyed by article id. A new map (dropping every
  // measurement) is created whenever the row look or pane width changes,
  // because both alter how text wraps and how tall a row is.
  const heights = useMemo(() => new Map<string, number>(), [look, paneWidth]);

  // Prefix sums of row heights. Rows never rendered use the estimate above;
  // mounted rows contribute their measured height, so the scrollbar and the
  // spacer heights stay exact for everything the reader has seen.
  const offsets = useMemo(() => {
    const count = articles.length;
    const out = new Float64Array(count + 1);
    const width = paneWidth > 0 ? paneWidth : 404;
    let acc = 0;
    for (let i = 0; i < count; i++) {
      const article = articles[i];
      const measured = heights.get(article.id);
      acc += measured !== undefined ? measured : estimateRowHeight(article, look, width);
      out[i + 1] = acc;
    }
    return out;
    // measureVersion invalidates the memo after `heights` is mutated in place.
  }, [articles, heights, look, paneWidth, measureVersion]);

  const stickBottomRef = useRef(false);
  const articlesRef = useRef(articles);
  articlesRef.current = articles;
  const offsetsRef = useRef(offsets);
  offsetsRef.current = offsets;
  const rangeRef = useRef(range);
  rangeRef.current = range;

  const updateRange = useCallback((scrollTop: number, viewHeight: number) => {
    const next = rangeFor(
      offsetsRef.current,
      articlesRef.current.length,
      scrollTop - OVERSCAN,
      scrollTop + viewHeight + OVERSCAN,
    );
    const cur = rangeRef.current;
    if (cur.start !== next.start || cur.end !== next.end) {
      rangeRef.current = next;
      setRange(next);
    }
  }, []);

  // On scope/filter/search change, reset scroll to 0 and compute the real
  // visible window synchronously before paint. Previously a passive effect
  // called setRange({ start: 0, end: 0 }) after this layout pass, which rendered
  // zero rows; if no scroll or resize event followed to call updateRange again,
  // the list stayed blank until the reader scrolled manually.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (el) el.scrollTop = 0;
    rangeRef.current = { start: -1, end: -1 };
    updateRange(0, el ? el.clientHeight : 0);
    onScrolledChange(false);
  }, [scopeKey, updateRange, onScrolledChange]);

  // Recompute the window before paint whenever the offsets change (new
  // articles, new measurements, width change) so no blank frame appears.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    if (stickBottomRef.current) {
      // Rows near the bottom turned out taller/shorter than estimated: stay
      // pinned to the real bottom instead of leaving the last row cut off.
      stickBottomRef.current = false;
      el.scrollTop = Math.max(0, el.scrollHeight - el.clientHeight);
    }
    updateRange(el.scrollTop, el.clientHeight);
  }, [offsets, updateRange]);

  // Measure every mounted row and feed real heights back into the offsets.
  // Rows above the viewport that turn out taller/shorter than estimated shift
  // the content below them; compensate with scrollTop so what the reader is
  // looking at does not jump.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const nodes = el.querySelectorAll<HTMLElement>(".article-row[data-article-id]");
    if (nodes.length === 0) return;
    const off = offsetsRef.current;
    const start = Math.max(0, rangeRef.current.start);
    const scrollTop = el.scrollTop;
    const atBottom = el.scrollTop + el.clientHeight >= el.scrollHeight - 2;
    let changed = false;
    let deltaAbove = 0;
    nodes.forEach((node, k) => {
      const id = node.dataset.articleId;
      if (!id) return;
      const h = node.getBoundingClientRect().height;
      const prev = heights.get(id);
      const idx = start + k;
      if (prev === undefined) {
        heights.set(id, h);
        changed = true;
        if (off[idx + 1] <= scrollTop + 1) deltaAbove += h - (off[idx + 1] - off[idx]);
      } else if (Math.abs(prev - h) > 0.5) {
        heights.set(id, h);
        changed = true;
        if (off[idx + 1] <= scrollTop + 1) deltaAbove += h - prev;
      }
    });
    if (!changed) return;
    if (atBottom) stickBottomRef.current = true;
    else if (Math.abs(deltaAbove) > 0.5) el.scrollTop += deltaAbove;
    setMeasureVersion((v) => v + 1);
  }, [range, articles, heights, look, failedThumbs]);

  // Keep the window and estimates in sync with the pane's size.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    setPaneWidth(el.clientWidth);
    const observer = new ResizeObserver(() => {
      setPaneWidth(el.clientWidth);
      updateRange(el.scrollTop, el.clientHeight);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [updateRange]);

  // Keep the selected row mounted and visible when selection moves by
  // keyboard (J/K/N). Only reacts to a selection change so sync-driven list
  // refreshes never yank the scroll position back.
  useEffect(() => {
    if (!selectedId) return;
    const list = articlesRef.current;
    const index = list.findIndex((a) => a.id === selectedId);
    if (index < 0) return;
    const el = scrollRef.current;
    if (!el) return;
    // If the row is outside the mounted window, jump to its estimated offset
    // first so it mounts; the double rAF then fine-tunes against the real
    // measured height with the browser's own scrollIntoView.
    const off = offsetsRef.current;
    const top = off[index];
    const bottom = off[index + 1];
    const viewTop = el.scrollTop;
    const viewBottom = viewTop + el.clientHeight;
    if (top < viewTop - 1 || bottom > viewBottom + 1) {
      const target = bottom > viewBottom + 1 ? Math.max(0, bottom - el.clientHeight) : top;
      el.scrollTop = target;
      updateRange(target, el.clientHeight);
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
  }, [selectedId, updateRange]);

  const onScroll = () => {
    const el = scrollRef.current;
    if (!el) return;
    onScrolledChange(el.scrollTop > 24);
    updateRange(el.scrollTop, el.clientHeight);
  };

  const startIdx = Math.min(Math.max(0, range.start), articles.length);
  const endIdx = Math.min(Math.max(startIdx, range.end), articles.length);
  const visible = useMemo(
    () => articles.slice(startIdx, endIdx),
    [articles, startIdx, endIdx],
  );
  const topPad = startIdx > 0 ? (offsets[startIdx] ?? 0) : 0;
  const bottomPad = Math.max(
    0,
    (offsets[articles.length] ?? 0) - (endIdx > 0 ? (offsets[endIdx] ?? 0) : 0),
  );

  return (
    <section
      className="article-pane"
      style={{
        fontFamily: `"${settings.article_font_family}", "Microsoft YaHei", sans-serif`,
        fontSize: settings.article_font_size,
      }}
    >
      {headerSlot}
      <div className="scroll" ref={scrollRef} tabIndex={-1} onScroll={onScroll}>
        {topPad > 0 && <div aria-hidden style={{ height: topPad }} />}
        {visible.map((article, i) => {
          const index = startIdx + i;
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
              animate={animateIn && index < ENTER_ROWS}
              onSelect={onSelect}
              onToggleStar={onToggleStar}
              onThumbError={onThumbError}
            />
          );
        })}
        {bottomPad > 0 && <div aria-hidden style={{ height: bottomPad }} />}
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
