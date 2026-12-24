import { useEffect, useRef, useState } from "react";
import { api } from "../api";
import type {
  Account,
  AccountKind,
  AppSettings,
  Feed,
  FeedGroup,
  FilterRule,
  UpdateState,
} from "../types";

type Category = "appearance" | "reading" | "filters" | "feeds" | "sync" | "data" | "about";

const CATEGORIES: { id: Category; label: string }[] = [
  { id: "appearance", label: "外观与字体" },
  { id: "reading", label: "阅读" },
  { id: "filters", label: "过滤规则" },
  { id: "feeds", label: "订阅管理" },
  { id: "sync", label: "账户与同步" },
  { id: "data", label: "导入与导出" },
  { id: "about", label: "关于" },
];

const KINDS: { value: AccountKind; label: string }[] = [
  { value: "Local", label: "本地订阅（RSS/Atom）" },
  { value: "FreshRSS", label: "FreshRSS" },
  { value: "GoogleReader", label: "Google Reader 兼容服务" },
];

const KIND_LABELS: Record<AccountKind, string> = {
  Local: "本地订阅",
  FreshRSS: "FreshRSS",
  GoogleReader: "Google Reader",
};

const APPEARANCE_DEFAULTS: Partial<AppSettings> = {
  dark_theme: false,
  theme_mode: "",
  feed_font_family: "Microsoft YaHei",
  feed_font_size: 13,
  article_title_font_family: "Microsoft YaHei",
  article_title_font_size: 13,
  article_title_bold: true,
  article_font_family: "Microsoft YaHei",
  article_font_size: 13,
  summary_lines: 2,
  thumbnail_size: 1,
};

const READING_DEFAULTS: Partial<AppSettings> = {
  reading_font_family: "Microsoft YaHei",
  reading_title_font_family: "Microsoft YaHei",
  reading_title_font_size: 19,
  reading_title_bold: true,
  font_size: 15,
  reading_margin: 34,
  reading_line_height: 1.85,
  reading_indent: 0,
  toc_mode: "auto",
  gallery_columns: 3,
  mark_as_read_on_open: true,
  mark_as_read_when_next: true,
  filter: "all",
};

interface Props {
  settings: AppSettings;
  fonts: string[];
  accounts: Account[];
  activeAccount: Account | null;
  onAccounts: (accounts: Account[]) => void;
  onAccountSaved: (accounts: Account[], savedId: number) => void;
  groups: FeedGroup[];
  feeds: Feed[];
  onChange: (patch: Partial<AppSettings>) => void;
  onApplyFilterRules: () => Promise<number>;
  onSwitchAccount: (id: number) => void | Promise<void>;
  onCreateGroup: (name: string) => Promise<void>;
  onRenameGroup: (id: string, name: string) => Promise<void>;
  onReorderGroups: (ids: string[]) => Promise<void>;
  onDeleteGroup: (id: string) => Promise<void>;
  onSetFeedGroup: (feedId: string, groupId: string | null) => Promise<void>;
  onBatchMoveFeeds: (ids: string[], groupId: string | null) => Promise<void>;
  onBatchDeleteFeeds: (ids: string[]) => Promise<void>;
  onEditFeed: (feed: Feed) => void;
  onImportOpml: (file: File) => void;
  onExportOpml: () => void;
  version: string;
  update: UpdateState;
  onCheckUpdate: () => void;
  onInstallUpdate: () => void;
  notify: (message: string, error?: boolean) => void;
  onClose: () => void;
}

function FontSelect({
  value,
  fonts,
  onSelect,
}: {
  value: string;
  fonts: string[];
  onSelect: (value: string) => void;
}) {
  const options = fonts.includes(value) ? fonts : [value, ...fonts];
  return (
    <select value={value} onChange={(e) => onSelect(e.target.value)}>
      {options.map((font) => (
        <option key={font} value={font}>
          {font}
        </option>
      ))}
    </select>
  );
}

function RangeField({
  value,
  min,
  max,
  step = 1,
  onChange,
}: {
  value: number;
  min: number;
  max: number;
  step?: number;
  onChange: (value: number) => void;
}) {
  return (
    <div className="range-row">
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
      />
      <input
        type="number"
        className="range-num"
        min={min}
        max={max}
        step={step}
        value={value}
        onChange={(e) => onChange(Number(e.target.value))}
      />
    </div>
  );
}

const SETTINGS_FORMAT = "dews-settings";

// Keep only keys that already exist in the current settings, with a matching
// value type. This lets a settings file be applied wholesale while a broken or
// hand-edited file can never inject unknown fields or corrupt the app state.
function sanitizeSettings(raw: unknown, base: AppSettings): Partial<AppSettings> | null {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
  const src = raw as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  const enums: Record<string, string[]> = {
    button_style: ["icon-text", "icon"],
    toc_mode: ["auto", "button", "off"],
    theme_mode: ["light", "dark", "system", ""],
  };
  for (const key of Object.keys(base)) {
    if (!(key in src)) continue;
    const value = src[key];
    const sample = (base as unknown as Record<string, unknown>)[key];
    if (key === "filter_rules") {
      if (Array.isArray(value)) {
        out[key] = value
          .filter(
            (item): item is Record<string, unknown> =>
              !!item && typeof item === "object" && !Array.isArray(item),
          )
          .map((item) => ({
            pattern: typeof item.pattern === "string" ? item.pattern : "",
            action: ["hide", "read", "star"].includes(String(item.action))
              ? String(item.action)
              : "hide",
          }))
          .filter((rule) => rule.pattern.trim() !== "");
      }
      continue;
    }
    if (key in enums) {
      if (typeof value === "string" && enums[key].includes(value)) out[key] = value;
    } else if (typeof sample === "number") {
      if (typeof value === "number" && Number.isFinite(value)) {
        out[key] = key === "gallery_columns"
          ? Math.min(4, Math.max(2, Math.round(value)))
          : value;
      }
    } else if (typeof sample === "boolean") {
      if (typeof value === "boolean") out[key] = value;
    } else if (typeof sample === "string" && typeof value === "string") {
      out[key] = value;
    }
  }
  return out as Partial<AppSettings>;
}

export default function SettingsDialog({
  settings,
  fonts,
  accounts,
  activeAccount,
  onAccounts,
  onAccountSaved,
  groups,
  feeds,
  onChange,
  onApplyFilterRules,
  onSwitchAccount,
  onCreateGroup,
  onRenameGroup,
  onReorderGroups,
  onDeleteGroup,
  onSetFeedGroup,
  onBatchMoveFeeds,
  onBatchDeleteFeeds,
  onEditFeed,
  onImportOpml,
  onExportOpml,
  version,
  update,
  onCheckUpdate,
  onInstallUpdate,
  notify,
  onClose,
}: Props) {
  const [category, setCategory] = useState<Category>("appearance");
  const fileInput = useRef<HTMLInputElement | null>(null);
  const settingsFileInput = useRef<HTMLInputElement | null>(null);
  const [newGroupName, setNewGroupName] = useState("");
  const [draftNames, setDraftNames] = useState<Record<string, string>>({});
  const [applyingRules, setApplyingRules] = useState(false);
  const [confirmGroupId, setConfirmGroupId] = useState<string | null>(null);
  const [feedQuery, setFeedQuery] = useState("");
  const [selectedFeedIds, setSelectedFeedIds] = useState<Set<string>>(new Set());
  const [batchGroupId, setBatchGroupId] = useState("");
  const [confirmBatchDelete, setConfirmBatchDelete] = useState(false);
  const [confirmFeedDeleteId, setConfirmFeedDeleteId] = useState<string | null>(null);
  const [pendingSettings, setPendingSettings] = useState<Partial<AppSettings> | null>(null);
  const themeMode = settings.theme_mode || (settings.dark_theme ? "dark" : "light");

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  const updateRule = (index: number, patch: Partial<FilterRule>) => {
    onChange({
      filter_rules: settings.filter_rules.map((rule, i) =>
        i === index ? { ...rule, ...patch } : rule,
      ),
    });
  };
  const addRule = () =>
    onChange({
      filter_rules: [...settings.filter_rules, { pattern: "", action: "hide" }],
    });
  const removeRule = (index: number) =>
    onChange({
      filter_rules: settings.filter_rules.filter((_, i) => i !== index),
    });
  const invalidPattern = settings.filter_rules
    .map((rule) => rule.pattern.trim())
    .find((pattern) => {
      if (!pattern) return false;
      try {
        new RegExp(pattern);
        return false;
      } catch {
        return true;
      }
    });
  const applyRules = () => {
    setApplyingRules(true);
    void onApplyFilterRules()
      .then((count) =>
        notify(
          count > 0 ? `已应用规则，更新 ${count} 篇文章` : "规则已应用，没有文章需要变更",
        ),
      )
      .catch((e) => notify(String(e), true))
      .finally(() => setApplyingRules(false));
  };

  const initialAccount = activeAccount ?? accounts[0] ?? null;
  const [selectedAccountId, setSelectedAccountId] = useState<number | null>(
    initialAccount?.id ?? null,
  );
  const [accountKind, setAccountKind] = useState<AccountKind>(
    initialAccount?.kind ?? "Local",
  );
  const [accountName, setAccountName] = useState(initialAccount?.name ?? "本地账户");
  const [accountEndpoint, setAccountEndpoint] = useState(initialAccount?.endpoint ?? "");
  const [accountUsername, setAccountUsername] = useState(initialAccount?.username ?? "");
  const [accountPassword, setAccountPassword] = useState("");
  const [accountBusy, setAccountBusy] = useState(false);
  const [confirmAccountDelete, setConfirmAccountDelete] = useState(false);

  // Remote groups are server-owned and rebuilt on every sync, so group
  // management is exposed only while the local account is active.
  const isLocal = activeAccount?.kind === "Local";
  const localAccountId = isLocal && activeAccount ? activeAccount.id : null;
  const localGroups =
    localAccountId === null
      ? []
      : groups.filter((g) => g.account_id === localAccountId);
  // The subscription manager covers the active account (local or remote),
  // matching what the feed pane shows. Group management stays local-only.
  const activeAccountId = activeAccount?.id ?? null;
  const activeGroups =
    activeAccountId === null ? [] : groups.filter((g) => g.account_id === activeAccountId);
  const activeFeeds =
    activeAccountId === null ? [] : feeds.filter((f) => f.account_id === activeAccountId);
  const visibleFeeds = activeFeeds.filter((f) => {
    const q = feedQuery.trim().toLowerCase();
    return !q || f.title.toLowerCase().includes(q) || f.url.toLowerCase().includes(q);
  });
  const selectedIds = activeFeeds.filter((f) => selectedFeedIds.has(f.id)).map((f) => f.id);
  const allVisibleSelected =
    visibleFeeds.length > 0 && visibleFeeds.every((f) => selectedFeedIds.has(f.id));

  const toggleFeedSelection = (id: string) => {
    setConfirmBatchDelete(false);
    setSelectedFeedIds((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };
  const toggleAllVisible = () => {
    setConfirmBatchDelete(false);
    setSelectedFeedIds((prev) => {
      const next = new Set(prev);
      if (allVisibleSelected) visibleFeeds.forEach((f) => next.delete(f.id));
      else visibleFeeds.forEach((f) => next.add(f.id));
      return next;
    });
  };
  const applyBatchMove = () => {
    if (selectedIds.length === 0) return;
    if (!batchGroupId) {
      notify("请先选择目标分类", true);
      return;
    }
    void runAction(async () => {
      await onBatchMoveFeeds(selectedIds, batchGroupId === "__ungrouped__" ? null : batchGroupId);
      setSelectedFeedIds(new Set());
      notify(`已移动 ${selectedIds.length} 个订阅源${isLocal ? "" : "，将在下次同步时写入服务器"}`);
    });
  };
  const applyBatchDelete = () => {
    if (selectedIds.length === 0) return;
    if (!confirmBatchDelete) {
      setConfirmBatchDelete(true);
      return;
    }
    const count = selectedIds.length;
    void runAction(async () => {
      await onBatchDeleteFeeds(selectedIds);
      setSelectedFeedIds(new Set());
      setConfirmBatchDelete(false);
      notify(`已删除 ${count} 个订阅源`);
    });
  };

  const runAction = async (action: () => Promise<void>, success?: string) => {
    try {
      await action();
      if (success) notify(success);
    } catch (e) {
      notify(String(e), true);
    }
  };

  const exportSettings = async () => {
    try {
      const payload = JSON.stringify(
        { format: SETTINGS_FORMAT, version: 1, settings },
        null,
        2,
      );
      const path = await api.saveTextFile({
        content: payload,
        defaultName: "dews-settings.json",
        filterName: "JSON",
        extensions: ["json"],
      });
      if (path) notify("设置已导出");
    } catch (e) {
      notify(String(e), true);
    }
  };

  const importSettings = async (file: File) => {
    try {
      const parsed: unknown = JSON.parse(await file.text());
      // Accept both our own { format, version, settings } wrapper and a bare
      // settings object, so hand-edited / older files still work.
      const candidate =
        parsed && typeof parsed === "object" && "settings" in parsed
          ? (parsed as { settings: unknown }).settings
          : parsed;
      const patch = sanitizeSettings(candidate, settings);
      if (!patch || Object.keys(patch).length === 0) {
        notify("文件中没有可识别的设置", true);
        return;
      }
      // Ask for confirmation before overwriting the current settings.
      setPendingSettings(patch);
    } catch (e) {
      notify(`导入设置失败：${String(e)}`, true);
    }
  };

  const selectAccount = (account: Account) => {
    setSelectedAccountId(account.id);
    setAccountKind(account.kind);
    setAccountName(account.name);
    setAccountEndpoint(account.endpoint);
    setAccountUsername(account.username);
    setAccountPassword("");
    setConfirmAccountDelete(false);
  };

  const addNewAccount = () => {
    setSelectedAccountId(null);
    setAccountKind("FreshRSS");
    setAccountName("");
    setAccountEndpoint("");
    setAccountUsername("");
    setAccountPassword("");
    setConfirmAccountDelete(false);
  };

  const runAccountAction = async (action: () => Promise<void>) => {
    setAccountBusy(true);
    try {
      await action();
    } catch (e) {
      notify(String(e), true);
    } finally {
      setAccountBusy(false);
    }
  };

  const saveAccount = () =>
    void runAccountAction(async () => {
      const beforeIds = new Set(accounts.map((a) => a.id));
      const next = await api.saveAccount({
        id: selectedAccountId ?? 0,
        kind: accountKind,
        name: accountName,
        endpoint: accountKind === "Local" ? "" : accountEndpoint,
        username: accountKind === "Local" ? "" : accountUsername,
        password: accountKind === "Local" ? "" : accountPassword,
        // New accounts become current; edits keep whatever the list says.
        is_active:
          selectedAccountId === null
            ? true
            : (accounts.find((a) => a.id === selectedAccountId)?.is_active ?? false),
      });
      const saved =
        selectedAccountId === null
          ? next.find((a) => !beforeIds.has(a.id)) ?? next[next.length - 1]
          : next.find((a) => a.id === selectedAccountId) ?? next[0];
      onAccounts(next);
      notify("账户已保存");
      if (saved) {
        selectAccount(next.find((a) => a.id === saved.id) ?? saved);
        onAccountSaved(next, saved.id);
      }
    });

  const validateAccount = () =>
    void runAccountAction(async () => {
      await api.validateAccount(accountKind, accountEndpoint, accountUsername, accountPassword);
      notify("连接验证成功");
    });

  const removeAccount = () =>
    void runAccountAction(async () => {
      if (selectedAccountId === null) return;
      const next = await api.deleteAccount(selectedAccountId);
      onAccounts(next);
      if (next[0]) selectAccount(next[0]);
      setConfirmAccountDelete(false);
      notify("账户已删除");
    });

  const submitCreate = () => {
    const name = newGroupName.trim();
    if (!name) return;
    void runAction(async () => {
      await onCreateGroup(name);
      setNewGroupName("");
      notify("分组已创建");
    });
  };

  const commitRename = (group: FeedGroup) => {
    const draft = draftNames[group.id];
    const clearDraft = () =>
      setDraftNames((prev) => {
        const next = { ...prev };
        delete next[group.id];
        return next;
      });
    if (draft === undefined || !draft.trim() || draft.trim() === group.name) {
      clearDraft();
      return;
    }
    const name = draft.trim();
    void runAction(async () => {
      await onRenameGroup(group.id, name);
      clearDraft();
      notify("分组已重命名");
    });
  };

  const moveGroup = (index: number, delta: number) => {
    const ids = localGroups.map((g) => g.id);
    const target = index + delta;
    if (target < 0 || target >= ids.length) return;
    [ids[index], ids[target]] = [ids[target], ids[index]];
    void runAction(() => onReorderGroups(ids));
  };

  return (
    <div className="modal-backdrop settings-backdrop" onMouseDown={onClose}>
      <div className="modal settings-modal" onMouseDown={(e) => e.stopPropagation()}>
        <div className="modal-head">
          <span>设置</span>
          <button className="modal-close" onClick={onClose} title="关闭" aria-label="关闭设置">×</button>
        </div>
        <div className="modal-body settings-body">
          <nav className="settings-nav" role="tablist" aria-label="设置分类">
            {CATEGORIES.map((c) => (
              <button
                key={c.id}
                type="button"
                role="tab"
                aria-selected={category === c.id}
                className={category === c.id ? "on" : ""}
                onClick={() => setCategory(c.id)}
              >
                {c.label}
              </button>
            ))}
          </nav>
          <div className="settings-content" role="tabpanel">
            <div className="form-grid">
              {category === "appearance" && (
                <>
                  <div className="group-title">主题</div>
                  <label>外观</label>
                  <div className="field-row">
                    <div className="segmented" role="group" aria-label="主题">
                      {[
                        { value: "light", label: "浅色" },
                        { value: "dark", label: "深色" },
                        { value: "system", label: "跟随系统" },
                      ].map((mode) => (
                        <button
                          key={mode.value}
                          type="button"
                          className={`filter-chip${themeMode === mode.value ? " on" : ""}`}
                          aria-pressed={themeMode === mode.value}
                          onClick={() =>
                            onChange({ theme_mode: mode.value as AppSettings["theme_mode"] })
                          }
                        >
                          {mode.label}
                        </button>
                      ))}
                    </div>
                    <span style={{ color: "var(--muted)", fontSize: 12 }}>正文与界面同步切换</span>
                  </div>

                  <div className="group-title">订阅栏</div>
                  <label>字体</label>
                  <FontSelect
                    value={settings.feed_font_family}
                    fonts={fonts}
                    onSelect={(v) => onChange({ feed_font_family: v })}
                  />
                  <label>字号（px）</label>
                  <RangeField
                    min={10}
                    max={22}
                    value={settings.feed_font_size}
                    onChange={(v) => onChange({ feed_font_size: v })}
                  />

                  <div className="group-title">文章列表</div>
                  <label>标题字体</label>
                  <FontSelect
                    value={settings.article_title_font_family}
                    fonts={fonts}
                    onSelect={(v) => onChange({ article_title_font_family: v })}
                  />
                  <label>标题字号（px）</label>
                  <RangeField
                    min={10}
                    max={24}
                    value={settings.article_title_font_size}
                    onChange={(v) => onChange({ article_title_font_size: v })}
                  />
                  <label>标题粗体</label>
                  <div className="field-row">
                    <input
                      type="checkbox"
                      checked={settings.article_title_bold}
                      onChange={(e) => onChange({ article_title_bold: e.target.checked })}
                    />
                  </div>
                  <label>摘要字体</label>
                  <FontSelect
                    value={settings.article_font_family}
                    fonts={fonts}
                    onSelect={(v) => onChange({ article_font_family: v })}
                  />
                  <label>摘要字号（px）</label>
                  <RangeField
                    min={10}
                    max={22}
                    value={settings.article_font_size}
                    onChange={(v) => onChange({ article_font_size: v })}
                  />
                  <label>摘要行数</label>
                  <select
                    value={settings.summary_lines}
                    onChange={(e) => onChange({ summary_lines: Number(e.target.value) })}
                  >
                    {[0, 1, 2, 3, 4, 5].map((n) => (
                      <option key={n} value={n}>{n === 0 ? "不显示" : `${n} 行`}</option>
                    ))}
                  </select>
                  <label>缩略图</label>
                  <select
                    value={settings.thumbnail_size}
                    onChange={(e) => onChange({ thumbnail_size: Number(e.target.value) })}
                  >
                    <option value={0}>关闭</option>
                    <option value={1}>小（48px）</option>
                    <option value={2}>中（72px）</option>
                    <option value={3}>大（整行，文字在下）</option>
                  </select>

                  <div className="field-row span-all" style={{ justifyContent: "flex-end" }}>
                    <button className="tool-btn" onClick={() => onChange(APPEARANCE_DEFAULTS)}>
                      恢复默认
                    </button>
                  </div>
                </>
              )}

              {category === "reading" && (
                <>
                  <div className="group-title">阅读视图</div>
                  <div
                    className="reading-preview span-all"
                    style={{
                      fontFamily: settings.reading_font_family,
                      fontSize: settings.font_size,
                      lineHeight: settings.reading_line_height,
                      textIndent: settings.reading_indent ? `${settings.reading_indent}em` : undefined,
                    }}
                  >
                    预览：这是一段正文示例，用于查看字体、字号、行距与段首缩进的效果。
                  </div>
                  <label>标题字体</label>
                  <FontSelect
                    value={settings.reading_title_font_family}
                    fonts={fonts}
                    onSelect={(v) => onChange({ reading_title_font_family: v })}
                  />
                  <label>标题字号（px）</label>
                  <RangeField
                    min={12}
                    max={36}
                    value={settings.reading_title_font_size}
                    onChange={(v) => onChange({ reading_title_font_size: v })}
                  />
                  <label>标题粗体</label>
                  <div className="field-row">
                    <input
                      type="checkbox"
                      checked={settings.reading_title_bold}
                      onChange={(e) => onChange({ reading_title_bold: e.target.checked })}
                    />
                  </div>
                  <label>正文字体</label>
                  <FontSelect
                    value={settings.reading_font_family}
                    fonts={fonts}
                    onSelect={(v) => onChange({ reading_font_family: v })}
                  />
                  <label>正文字号（px）</label>
                  <RangeField
                    min={12}
                    max={26}
                    value={settings.font_size}
                    onChange={(v) => onChange({ font_size: v })}
                  />
                  <label>左右边距（px）</label>
                  <RangeField
                    min={0}
                    max={200}
                    value={settings.reading_margin}
                    onChange={(v) => onChange({ reading_margin: v })}
                  />
                  <label>行距（倍）</label>
                  <RangeField
                    min={1}
                    max={3}
                    step={0.05}
                    value={settings.reading_line_height}
                    onChange={(v) => onChange({ reading_line_height: v })}
                  />
                  <label>段首缩进（字符）</label>
                  <RangeField
                    min={0}
                    max={8}
                    value={settings.reading_indent}
                    onChange={(v) => onChange({ reading_indent: v })}
                  />
                  <label>正文目录</label>
                  <select
                    value={settings.toc_mode}
                    onChange={(e) =>
                      onChange({ toc_mode: e.target.value as AppSettings["toc_mode"] })
                    }
                  >
                    <option value="auto">自动（够宽时展开）</option>
                    <option value="button">仅悬浮按钮</option>
                    <option value="off">关闭</option>
                  </select>
                  <p className="about-hint span-all">
                    正文有三个以上标题时才生成目录；「自动」在阅读栏足够宽时直接展开，否则收成一个悬浮按钮。
                  </p>
                  <label>图片瀑布列数</label>
                  <select
                    value={settings.gallery_columns}
                    onChange={(e) =>
                      onChange({ gallery_columns: Number(e.target.value) })
                    }
                  >
                    <option value={2}>2 列</option>
                    <option value={3}>3 列</option>
                    <option value={4}>4 列</option>
                  </select>
                  <p className="about-hint span-all">
                    图片为主的文章（如每日图卦、摄影图集）自动改用图文瀑布流，每张图片与对应配文组成一张卡片；列数控制同时显示的列数。
                  </p>
                  <label>打开文章即已读</label>
                  <div className="field-row">
                    <input
                      type="checkbox"
                      checked={settings.mark_as_read_on_open}
                      onChange={(e) => onChange({ mark_as_read_on_open: e.target.checked })}
                    />
                  </div>
                  <label>切换下一篇时标记已读</label>
                  <div className="field-row">
                    <input
                      type="checkbox"
                      checked={settings.mark_as_read_when_next}
                      onChange={(e) => onChange({ mark_as_read_when_next: e.target.checked })}
                    />
                  </div>
                  <div className="group-title">文章列表</div>
                  <label>默认显示</label>
                  <select
                    value={settings.filter}
                    onChange={(e) => onChange({ filter: e.target.value })}
                  >
                    <option value="all">全部</option>
                    <option value="unread">仅未读</option>
                    <option value="read">仅已读</option>
                  </select>
                  <div className="field-row span-all" style={{ justifyContent: "flex-end" }}>
                    <button className="tool-btn" onClick={() => onChange(READING_DEFAULTS)}>
                      恢复默认
                    </button>
                  </div>
                </>
              )}

              {category === "filters" && (
                <>
                  <div className="group-title">过滤规则</div>
                  <p className="about-hint span-all" style={{ margin: 0 }}>
                    新文章标题、摘要或正文命中正则时自动执行动作（不区分大小写）。修改对之后同步的文章立即生效；已有文章请点「应用到现有文章」。
                  </p>
                  <div className="field-row manage-list span-all">
                    {settings.filter_rules.map((rule, index) => (
                      <div className="manage-row" key={index}>
                        <input
                          type="text"
                          className="grow"
                          placeholder="关键词或正则，例如：促销|优惠"
                          value={rule.pattern}
                          onChange={(e) => updateRule(index, { pattern: e.target.value })}
                        />
                        <select
                          value={rule.action}
                          onChange={(e) =>
                            updateRule(index, {
                              action: e.target.value as FilterRule["action"],
                            })
                          }
                        >
                          <option value="hide">隐藏</option>
                          <option value="read">标为已读</option>
                          <option value="star">加星标</option>
                        </select>
                        <button
                          className="tool-btn icon"
                          title="删除规则"
                          onClick={() => removeRule(index)}
                        >
                          ×
                        </button>
                      </div>
                    ))}
                    {settings.filter_rules.length === 0 && (
                      <span style={{ color: "var(--muted)", fontSize: 12 }}>暂无过滤规则</span>
                    )}
                  </div>
                  <div className="field-row span-all">
                    <button className="tool-btn" onClick={addRule}>
                      + 添加规则
                    </button>
                    <button
                      className="tool-btn"
                      disabled={applyingRules}
                      onClick={applyRules}
                    >
                      {applyingRules ? "应用中…" : "应用到现有文章"}
                    </button>
                  </div>
                  {invalidPattern && (
                    <p
                      className="about-hint span-all"
                      style={{ margin: 0, color: "var(--danger)" }}
                    >
                      规则「{invalidPattern}」不是有效的正则表达式，不会生效。
                    </p>
                  )}
                </>
              )}

              {category === "feeds" && (
                <>
                  <div className="group-title">批量管理订阅</div>
                  <div className="span-all feed-manager">
                    <div className="feed-manager-bar">
                      <input
                        type="text"
                        className="grow"
                        placeholder="搜索订阅源名称或地址…"
                        value={feedQuery}
                        onChange={(e) => setFeedQuery(e.target.value)}
                      />
                      <span className="feed-manager-count">
                        已选 {selectedIds.length} / {activeFeeds.length}
                      </span>
                    </div>
                    <div className="feed-manager-bar">
                      <label className="feed-manager-check">
                        <input
                          type="checkbox"
                          checked={allVisibleSelected}
                          disabled={visibleFeeds.length === 0}
                          onChange={toggleAllVisible}
                        />
                        全选
                      </label>
                      <select
                        value={batchGroupId}
                        disabled={selectedIds.length === 0}
                        onChange={(e) => setBatchGroupId(e.target.value)}
                      >
                        <option value="">移动到分类…</option>
                        <option value="__ungrouped__">未分组</option>
                        {activeGroups.map((g) => (
                          <option key={g.id} value={g.id}>{g.name}</option>
                        ))}
                      </select>
                      <button
                        className="tool-btn"
                        disabled={selectedIds.length === 0}
                        onClick={applyBatchMove}
                      >
                        移动
                      </button>
                      <button
                        className="tool-btn"
                        disabled={selectedIds.length === 0}
                        onClick={applyBatchDelete}
                      >
                        {confirmBatchDelete ? "确认删除" : "批量删除"}
                      </button>
                    </div>
                    <div className="feed-manager-list">
                      {visibleFeeds.map((feed) => (
                        <div className="feed-manager-row" key={feed.id}>
                          <input
                            type="checkbox"
                            checked={selectedFeedIds.has(feed.id)}
                            onChange={() => toggleFeedSelection(feed.id)}
                          />
                          <button
                            className="feed-manager-title"
                            title="点击编辑"
                            onClick={() => onEditFeed(feed)}
                          >
                            {feed.title || "(无标题)"}
                          </button>
                          <span className="feed-manager-url" title={feed.url}>{feed.url}</span>
                          <select
                            value={feed.group_id ?? ""}
                            onChange={(e) =>
                              void runAction(() => onSetFeedGroup(feed.id, e.target.value || null))
                            }
                          >
                            <option value="">未分组</option>
                            {activeGroups.map((g) => (
                              <option key={g.id} value={g.id}>{g.name}</option>
                            ))}
                          </select>
                          <button
                            className="tool-btn icon"
                            title="编辑"
                            onClick={() => onEditFeed(feed)}
                          >
                            ✎
                          </button>
                          <button
                            className="tool-btn icon"
                            title={confirmFeedDeleteId === feed.id ? "再次点击确认删除" : "删除"}
                            onClick={() => {
                              if (confirmFeedDeleteId !== feed.id) {
                                setConfirmFeedDeleteId(feed.id);
                                return;
                              }
                              setConfirmFeedDeleteId(null);
                              void runAction(async () => {
                                await onBatchDeleteFeeds([feed.id]);
                                notify("订阅源已删除");
                              });
                            }}
                          >
                            {confirmFeedDeleteId === feed.id ? "确认" : "×"}
                          </button>
                        </div>
                      ))}
                      {visibleFeeds.length === 0 && (
                        <div className="feed-manager-empty">
                          {activeFeeds.length === 0 ? "当前账户暂无订阅源" : "没有匹配的订阅源"}
                        </div>
                      )}
                    </div>
                  </div>

                  {isLocal && (
                    <>
                      <div className="group-title">分类管理</div>
                      <label>新建分类</label>
                      <div className="field-row">
                        <input
                          type="text"
                          className="grow"
                          placeholder="输入分类名称"
                          value={newGroupName}
                          onChange={(e) => setNewGroupName(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Enter") submitCreate();
                          }}
                        />
                        <button className="tool-btn" onClick={submitCreate}>新建</button>
                      </div>

                      <label>分类顺序 / 重命名</label>
                      <div className="field-row manage-list">
                        {localGroups.map((group, i) => (
                          <div className="manage-row" key={group.id}>
                            <input
                              type="text"
                              className="grow"
                              value={draftNames[group.id] ?? group.name}
                              onChange={(e) =>
                                setDraftNames((prev) => ({ ...prev, [group.id]: e.target.value }))
                              }
                              onBlur={() => commitRename(group)}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") e.currentTarget.blur();
                              }}
                            />
                            <button
                              className="tool-btn icon"
                              disabled={i === 0}
                              title="上移"
                              onClick={() => moveGroup(i, -1)}
                            >↑</button>
                            <button
                              className="tool-btn icon"
                              disabled={i === localGroups.length - 1}
                              title="下移"
                              onClick={() => moveGroup(i, 1)}
                            >↓</button>
                            <button
                              className={
                                confirmGroupId === group.id ? "tool-btn" : "tool-btn icon"
                              }
                              title={
                                confirmGroupId === group.id ? "再次点击确认删除" : "删除分类"
                              }
                              onClick={() => {
                                if (confirmGroupId === group.id) {
                                  setConfirmGroupId(null);
                                  void runAction(() => onDeleteGroup(group.id), "分类已删除");
                                } else {
                                  setConfirmGroupId(group.id);
                                }
                              }}
                            >
                              {confirmGroupId === group.id ? "确认删除" : "×"}
                            </button>
                          </div>
                        ))}
                        {localGroups.length === 0 && (
                          <span style={{ color: "var(--muted)", fontSize: 12 }}>暂无分类</span>
                        )}
                      </div>
                    </>
                  )}
                  {!isLocal && (
                    <p className="about-hint span-all" style={{ margin: 0 }}>
                      远程账户的修改将在下次同步时写入服务器；修改订阅地址会先按新地址重新订阅、再退订旧源，服务器上的历史文章与已读状态不会保留。
                    </p>
                  )}
                </>
              )}

              {category === "sync" && (
                <>
                  <div className="group-title">账户</div>
                  <div className="account-section account-list">
                    {accounts.map((account) => (
                      <div
                        key={account.id}
                        className={`account-item${selectedAccountId === account.id ? " on" : ""}`}
                        onClick={() => selectAccount(account)}
                      >
                        <span className="name">{account.name || KIND_LABELS[account.kind]}</span>
                        <span className="kind">{KIND_LABELS[account.kind]}</span>
                        {account.is_active ? (
                          <span className="kind">当前</span>
                        ) : (
                          <button
                            type="button"
                            disabled={accountBusy}
                            onClick={(e) => {
                              e.stopPropagation();
                              selectAccount(account);
                              void onSwitchAccount(account.id);
                            }}
                          >
                            切换
                          </button>
                        )}
                      </div>
                    ))}
                    <button
                      className="tool-btn"
                      disabled={accountBusy}
                      onClick={addNewAccount}
                      style={{ alignSelf: "flex-start" }}
                    >
                      + 新增账户
                    </button>
                  </div>

                  <label>账户类型</label>
                  <select
                    value={accountKind}
                    onChange={(e) => {
                      setAccountKind(e.target.value as AccountKind);
                      setAccountPassword("");
                    }}
                  >
                    {KINDS.map((k) => (
                      <option key={k.value} value={k.value}>{k.label}</option>
                    ))}
                  </select>
                  <label>名称</label>
                  <input
                    className="grow"
                    type="text"
                    value={accountName}
                    onChange={(e) => setAccountName(e.target.value)}
                  />
                  {accountKind !== "Local" && (
                    <>
                      <label>API 地址</label>
                      <input
                        className="grow"
                        type="text"
                        placeholder="https://rss.example.com/api/greader.php"
                        value={accountEndpoint}
                        onChange={(e) => setAccountEndpoint(e.target.value)}
                      />
                      <label>用户名</label>
                      <input
                        className="grow"
                        type="text"
                        value={accountUsername}
                        onChange={(e) => setAccountUsername(e.target.value)}
                      />
                      <label>密码 / API 密码</label>
                      <input
                        className="grow"
                        type="password"
                        placeholder={selectedAccountId !== null ? "留空表示不修改" : ""}
                        value={accountPassword}
                        onChange={(e) => setAccountPassword(e.target.value)}
                      />
                    </>
                  )}
                  <div className="field-row account-actions">
                    {selectedAccountId !== null && (
                      <button
                        className="tool-btn"
                        disabled={accountBusy}
                        onClick={() => {
                          if (confirmAccountDelete) void removeAccount();
                          else setConfirmAccountDelete(true);
                        }}
                        style={{ marginRight: "auto", color: "var(--danger)" }}
                      >
                        {confirmAccountDelete ? "确认删除？" : "删除账户"}
                      </button>
                    )}
                    {accountKind !== "Local" && (
                      <button
                        className="tool-btn"
                        disabled={accountBusy}
                        onClick={() => void validateAccount()}
                      >
                        验证连接
                      </button>
                    )}
                    <button
                      className="tool-btn primary"
                      disabled={accountBusy}
                      onClick={saveAccount}
                    >
                      保存账户
                    </button>
                  </div>

                  <label>自动同步间隔（分钟）</label>
                  <input
                    type="number"
                    min={0}
                    max={1440}
                    value={settings.sync_interval_minutes}
                    onChange={(e) => onChange({ sync_interval_minutes: Number(e.target.value) })}
                  />
                  <p className="about-hint span-all" style={{ margin: 0 }}>
                    订阅源的分类、批量移动与编辑已移至「订阅管理」。
                  </p>
                </>
              )}

              {category === "data" && (
                <>
                  <label>OPML 订阅</label>
                  <div className="field-row">
                    <button className="tool-btn" onClick={() => fileInput.current?.click()}>
                      导入 OPML
                    </button>
                    <button className="tool-btn" onClick={onExportOpml}>
                      导出 OPML
                    </button>
                    <input
                      ref={fileInput}
                      type="file"
                      accept=".opml,.xml,text/xml,application/xml"
                      style={{ display: "none" }}
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        if (file) onImportOpml(file);
                        e.target.value = "";
                      }}
                    />
                  </div>

                  <label>设置</label>
                  <div className="field-row">
                    <button
                      className="tool-btn"
                      onClick={() => settingsFileInput.current?.click()}
                    >
                      导入设置
                    </button>
                    <button className="tool-btn" onClick={() => void exportSettings()}>
                      导出设置
                    </button>
                    <input
                      ref={settingsFileInput}
                      type="file"
                      accept=".json,application/json"
                      style={{ display: "none" }}
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        if (file) void importSettings(file);
                        e.target.value = "";
                      }}
                    />
                  </div>
                  <p className="about-hint span-all" style={{ margin: 0 }}>
                    设置以 JSON 文件保存，包含外观、字体、布局等全部选项，Mac 与 Windows 通用。
                  </p>
                  {pendingSettings && (
                    <div className="field-row span-all">
                      <span style={{ color: "var(--muted)", fontSize: 12 }}>
                        将导入 {Object.keys(pendingSettings).length} 项设置并覆盖当前值
                      </span>
                      <button className="tool-btn" onClick={() => setPendingSettings(null)}>
                        取消
                      </button>
                      <button
                        className="tool-btn primary"
                        onClick={() => {
                          onChange(pendingSettings);
                          setPendingSettings(null);
                          notify("设置已导入并生效");
                        }}
                      >
                        确认导入
                      </button>
                    </div>
                  )}
                </>
              )}

              {category === "about" && (
                <>
                  <label>版本</label>
                  <div className="about-card">
                    <span className="about-name">Dews</span>
                    <span className="about-version">v{version || "—"}</span>
                  </div>
                  <p className="about-hint">
                    更新包来自 GitHub Releases，下载后校验签名并替换当前版本。
                  </p>

                  <label>更新</label>
                  <div className="field-row">
                    <button
                      className="tool-btn"
                      disabled={
                        update.status === "checking" ||
                        update.status === "downloading" ||
                        update.status === "installing"
                      }
                      onClick={onCheckUpdate}
                    >
                      {update.status === "checking" ? "检查中…" : "检查更新"}
                    </button>
                    {update.status === "available" && (
                      <button className="tool-btn primary" onClick={onInstallUpdate}>
                        更新到 v{update.version}
                      </button>
                    )}
                  </div>

                  {update.status === "downloading" && (
                    <div className="update-progress">
                      <div className="update-track">
                        <div
                          className="update-fill"
                          style={{
                            width: `${Math.round((update.progress ?? 0) * 100)}%`,
                          }}
                        />
                      </div>
                      <span className="update-percent">
                        {update.progress === undefined
                          ? "下载中…"
                          : `${Math.round(update.progress * 100)}%`}
                      </span>
                    </div>
                  )}

                  <p className={`update-status ${update.status}`}>
                    {update.status === "idle" && "尚未检查更新。"}
                    {update.status === "checking" && "正在检查 GitHub 上的最新版本…"}
                    {update.status === "latest" && "当前已是最新版本。"}
                    {update.status === "available" &&
                      `发现新版本 v${update.version}${update.date ? `（${update.date.slice(0, 10)} 发布）` : ""}。`}
                    {update.status === "downloading" && "正在下载更新包…"}
                    {update.status === "installing" && "正在安装，完成后会自动重启。"}
                    {update.status === "error" &&
                      `检查更新失败：${update.message ?? "未知错误"}`}
                  </p>

                  {update.status === "available" && update.notes && (
                    <pre className="update-notes">{update.notes}</pre>
                  )}
                </>
              )}
            </div>
          </div>
        </div>
        <div
          className="modal-foot"
          style={{ justifyContent: "space-between", alignItems: "center" }}
        >
          <span style={{ color: "var(--muted)", fontSize: 12 }}>更改会自动保存</span>
          <button className="tool-btn primary" onClick={onClose}>关闭</button>
        </div>
      </div>
    </div>
  );
}
