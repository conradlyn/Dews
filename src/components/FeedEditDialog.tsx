import { useState } from "react";
import type { Feed, FeedGroup } from "../types";

export interface FeedEditValue {
  title: string;
  url: string;
  groupId: string;
  website: string;
}

interface Props {
  feed: Feed;
  groups: FeedGroup[];
  isLocal: boolean;
  onSave: (value: FeedEditValue) => Promise<void>;
  onClose: () => void;
}

/** Edit a single subscription. Shares the frosted frame and edge shadow of
 *  the settings dialog so it reads as part of the same surface. */
export default function FeedEditDialog({ feed, groups, isLocal, onSave, onClose }: Props) {
  const [title, setTitle] = useState(feed.title);
  const [url, setUrl] = useState(feed.url);
  const [groupId, setGroupId] = useState(feed.group_id ?? "");
  const [website, setWebsite] = useState(feed.website ?? "");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const groupOptions =
    groupId && !groups.some((g) => g.id === groupId)
      ? [{ id: groupId, name: "（当前分类）" }, ...groups]
      : groups;

  const submit = async () => {
    const name = title.trim();
    const address = url.trim();
    if (!name) {
      setError("订阅源名称不能为空。");
      return;
    }
    if (isLocal && !(address.startsWith("http://") || address.startsWith("https://"))) {
      setError("订阅地址必须以 http:// 或 https:// 开头。");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave({
        title: name,
        url: isLocal ? address : feed.url,
        groupId,
        website: website.trim(),
      });
    } catch (e) {
      setError(String(e));
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop settings-backdrop feed-edit-backdrop" onMouseDown={onClose}>
      <div
        className="modal narrow feed-edit-modal"
        onMouseDown={(e) => e.stopPropagation()}
        role="dialog"
        aria-label="编辑订阅源"
      >
        <div className="modal-head">
          <span>编辑订阅源</span>
          <button className="modal-close" onClick={onClose} title="关闭" aria-label="关闭">×</button>
        </div>
        <div className="modal-body">
          <div className="form-grid">
            <label htmlFor="edit-feed-title">名称</label>
            <input
              id="edit-feed-title"
              type="text"
              autoFocus
              value={title}
              onChange={(e) => setTitle(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") void submit(); }}
            />

            <label htmlFor="edit-feed-url">订阅地址</label>
            <input
              id="edit-feed-url"
              type="text"
              value={url}
              disabled={!isLocal}
              title={isLocal ? undefined : "远程账户的订阅地址由服务器管理"}
              onChange={(e) => setUrl(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") void submit(); }}
            />

            <label htmlFor="edit-feed-group">归类</label>
            <select
              id="edit-feed-group"
              value={groupId}
              disabled={!isLocal}
              onChange={(e) => setGroupId(e.target.value)}
            >
              <option value="">未分组</option>
              {groupOptions.map((g) => (
                <option key={g.id} value={g.id}>{g.name}</option>
              ))}
            </select>

            <label htmlFor="edit-feed-website">网站地址</label>
            <input
              id="edit-feed-website"
              type="text"
              placeholder="可选，用于获取站点图标"
              value={website}
              onChange={(e) => setWebsite(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") void submit(); }}
            />

            {!isLocal && (
              <p className="about-hint span-all" style={{ margin: 0 }}>
                远程账户的订阅地址与分类由服务器管理；名称和归类的本地修改会在下次同步时被覆盖。
              </p>
            )}
            {error && <p className="feed-check span-all" style={{ color: "var(--icon-hover)" }}>{error}</p>}
          </div>
        </div>
        <div className="modal-foot">
          <button className="tool-btn" onClick={onClose} disabled={saving}>取消</button>
          <button className="tool-btn primary" onClick={() => void submit()} disabled={saving}>
            {saving ? "保存中…" : "保存"}
          </button>
        </div>
      </div>
    </div>
  );
}
