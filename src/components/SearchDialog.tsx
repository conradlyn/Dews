import { memo, useEffect, useRef } from "react";

interface Props {
  query: string;
  resultCount: number | null;
  onQueryChange: (query: string) => void;
  onClose: () => void;
}

function SearchDialog({ query, resultCount, onQueryChange, onClose }: Props) {
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    inputRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  return (
    <div className="search-overlay" onMouseDown={onClose}>
      <div
        className="search-dialog"
        role="dialog"
        aria-label="搜索文章"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="search-dialog-row">
          <span className="search-dialog-icon" aria-hidden="true">⌕</span>
          <input
            ref={inputRef}
            className="search-dialog-input"
            type="text"
            placeholder="搜索标题 / 摘要 / 正文"
            value={query}
            onChange={(event) => onQueryChange(event.target.value)}
          />
          <button className="search-dialog-close" onClick={onClose} title="关闭搜索">
            ×
          </button>
        </div>
        <div className="search-dialog-hint">
          {query
            ? resultCount === null
              ? "搜索中…"
              : `找到 ${resultCount} 篇匹配文章`
            : "输入关键词后自动搜索当前账户的文章"}
        </div>
      </div>
    </div>
  );
}

export default memo(SearchDialog);
