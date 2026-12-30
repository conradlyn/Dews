//! Local JSON document store + platform-native password protection
//! (Windows DPAPI / macOS Keychain).
//!
//! Metadata lives in `data.json` (no bodies). Article bodies are stored one
//! file per article in `bodies/`, so startup reads only metadata and bodies
//! are loaded on demand into a bounded LRU cache in `AppState`. Legacy
//! `content.json` / `content.log` sidecars are migrated once on load.
//! Metadata is snapshotted atomically to `data.json` (Windows `MoveFileExW`
//! replace, POSIX `rename`) and small changes are appended as single-line
//! deltas to `meta.log`, so one read/star click never rewrites the whole
//! library. The log is compacted on startup and when it grows past a cap.

use crate::data::model::{
    Account, AccountKind, AppData, AppSettings, Article, Feed, FeedGroup, PendingMark,
    PendingFeedEdit, PendingSubscription, PendingUnsubscribe,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

// macOS-only Keychain helpers hash the secret into a 16-hex account name.
#[cfg(target_os = "macos")]
use std::collections::hash_map::DefaultHasher;
#[cfg(target_os = "macos")]
use std::hash::{Hash, Hasher};

/// A single delta line stays small so startup replay is cheap; bigger changes
/// (e.g. a sync ingesting hundreds of articles) compact into `data.json`.
const DELTA_MAX_LINE: usize = 32 * 1024;
const LOG_COMPACT_BYTES: u64 = 2 * 1024 * 1024;

/// Metadata written to data.json / meta.log. Deliberately omits article bodies.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct ArticleMetaOwned {
    id: String,
    account_id: i32,
    feed_id: String,
    remote_id: String,
    title: String,
    author: Option<String>,
    link: Option<String>,
    published: i64,
    is_read: bool,
    is_starred: bool,
    is_archived: bool,
    snippet: Option<String>,
    thumbnail_url: Option<String>,
    #[serde(default)]
    gallery_override: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct DataMeta {
    #[serde(default)]
    accounts: Vec<Account>,
    #[serde(default)]
    groups: Vec<FeedGroup>,
    #[serde(default)]
    feeds: Vec<Feed>,
    #[serde(default)]
    articles: Vec<ArticleMetaOwned>,
    #[serde(default)]
    settings: AppSettings,
    #[serde(default)]
    pending_marks: Vec<PendingMark>,
    #[serde(default)]
    pending_subscriptions: Vec<PendingSubscription>,
    #[serde(default)]
    pending_feed_edits: Vec<PendingFeedEdit>,
    #[serde(default)]
    pending_unsubscribes: Vec<PendingUnsubscribe>,
}

/// One append-only line in `meta.log`. Whole blocks are replaced only when
/// they change; articles are stored as an id-keyed set/delete diff.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct MetaDelta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    accounts: Option<Vec<Account>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    groups: Option<Vec<FeedGroup>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    feeds: Option<Vec<Feed>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    settings: Option<AppSettings>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_marks: Option<Vec<PendingMark>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_subscriptions: Option<Vec<PendingSubscription>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_feed_edits: Option<Vec<PendingFeedEdit>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_unsubscribes: Option<Vec<PendingUnsubscribe>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    articles_set: Vec<ArticleMetaOwned>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    articles_del: Vec<String>,
}

impl MetaDelta {
    fn is_empty(&self) -> bool {
        self.accounts.is_none()
            && self.groups.is_none()
            && self.feeds.is_none()
            && self.settings.is_none()
            && self.pending_marks.is_none()
            && self.pending_subscriptions.is_none()
            && self.pending_feed_edits.is_none()
            && self.pending_unsubscribes.is_none()
            && self.articles_set.is_empty()
            && self.articles_del.is_empty()
    }
}

impl DataMeta {
    fn from_app(data: &AppData) -> Self {
        Self {
            accounts: data.accounts.clone(),
            groups: data.groups.clone(),
            feeds: data.feeds.clone(),
            articles: data
                .articles
                .iter()
                .map(|a| ArticleMetaOwned {
                    id: a.id.clone(),
                    account_id: a.account_id,
                    feed_id: a.feed_id.clone(),
                    remote_id: a.remote_id.clone(),
                    title: a.title.clone(),
                    author: a.author.clone(),
                    link: a.link.clone(),
                    published: a.published,
                    is_read: a.is_read,
                    is_starred: a.is_starred,
                    is_archived: a.is_archived,
                    snippet: a.snippet.clone(),
                    thumbnail_url: a.thumbnail_url.clone(),
                    gallery_override: a.gallery_override,
                })
                .collect(),
            settings: data.settings.clone(),
            pending_marks: data.pending_marks.clone(),
            pending_subscriptions: data.pending_subscriptions.clone(),
            pending_feed_edits: data.pending_feed_edits.clone(),
            pending_unsubscribes: data.pending_unsubscribes.clone(),
        }
    }

    fn into_app(self) -> AppData {
        AppData {
            accounts: self.accounts,
            groups: self.groups,
            feeds: self.feeds,
            articles: self
                .articles
                .into_iter()
                .map(|a| Article {
                    id: a.id,
                    account_id: a.account_id,
                    feed_id: a.feed_id,
                    remote_id: a.remote_id,
                    title: a.title,
                    author: a.author,
                    link: a.link,
                    published: a.published,
                    is_read: a.is_read,
                    is_starred: a.is_starred,
                    is_archived: a.is_archived,
                    snippet: a.snippet,
                    thumbnail_url: a.thumbnail_url,
                    gallery_override: a.gallery_override,
                    ..Article::default()
                })
                .collect(),
            settings: self.settings,
            pending_marks: self.pending_marks,
            pending_subscriptions: self.pending_subscriptions,
            pending_feed_edits: self.pending_feed_edits,
            pending_unsubscribes: self.pending_unsubscribes,
        }
    }

    fn diff(&self, next: &Self) -> MetaDelta {
        let mut delta = MetaDelta::default();
        if self.accounts != next.accounts {
            delta.accounts = Some(next.accounts.clone());
        }
        if self.groups != next.groups {
            delta.groups = Some(next.groups.clone());
        }
        if self.feeds != next.feeds {
            delta.feeds = Some(next.feeds.clone());
        }
        if self.settings != next.settings {
            delta.settings = Some(next.settings.clone());
        }
        if self.pending_marks != next.pending_marks {
            delta.pending_marks = Some(next.pending_marks.clone());
        }
        if self.pending_subscriptions != next.pending_subscriptions {
            delta.pending_subscriptions = Some(next.pending_subscriptions.clone());
        }
        if self.pending_feed_edits != next.pending_feed_edits {
            delta.pending_feed_edits = Some(next.pending_feed_edits.clone());
        }
        if self.pending_unsubscribes != next.pending_unsubscribes {
            delta.pending_unsubscribes = Some(next.pending_unsubscribes.clone());
        }
        let old: HashMap<&str, &ArticleMetaOwned> =
            self.articles.iter().map(|a| (a.id.as_str(), a)).collect();
        let current: HashSet<&str> = next.articles.iter().map(|a| a.id.as_str()).collect();
        delta.articles_del = old
            .keys()
            .filter(|id| !current.contains(*id))
            .map(|id| (*id).to_string())
            .collect();
        delta.articles_set = next
            .articles
            .iter()
            .filter(|a| old.get(a.id.as_str()).copied() != Some(a))
            .cloned()
            .collect();
        delta
    }

    fn apply_delta(&mut self, delta: MetaDelta) {
        if let Some(v) = delta.accounts {
            self.accounts = v;
        }
        if let Some(v) = delta.groups {
            self.groups = v;
        }
        if let Some(v) = delta.feeds {
            self.feeds = v;
        }
        if let Some(v) = delta.settings {
            self.settings = v;
        }
        if let Some(v) = delta.pending_marks {
            self.pending_marks = v;
        }
        if let Some(v) = delta.pending_subscriptions {
            self.pending_subscriptions = v;
        }
        if let Some(v) = delta.pending_feed_edits {
            self.pending_feed_edits = v;
        }
        if let Some(v) = delta.pending_unsubscribes {
            self.pending_unsubscribes = v;
        }
        if !delta.articles_del.is_empty() {
            let removed: HashSet<String> = delta.articles_del.into_iter().collect();
            self.articles.retain(|a| !removed.contains(&a.id));
        }
        for mut row in delta.articles_set {
            if let Some(existing) = self.articles.iter_mut().find(|a| a.id == row.id) {
                std::mem::swap(existing, &mut row);
            } else {
                self.articles.push(row);
            }
        }
    }
}

/// Bodies of one article, stored as `bodies/<id-hash>.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ArticleContent {
    #[serde(default)]
    pub summary_html: Option<String>,
    #[serde(default)]
    pub content_html: Option<String>,
    #[serde(default)]
    pub content_text: Option<String>,
}

impl ArticleContent {
    pub fn is_empty(&self) -> bool {
        self.summary_html.is_none()
            && self.content_html.is_none()
            && self.content_text.is_none()
    }

    pub fn from_article(article: &Article) -> Self {
        Self {
            summary_html: article.summary_html.clone(),
            content_html: article.content_html.clone(),
            content_text: article.content_text.clone(),
        }
    }

    pub fn clear_from(article: &mut Article) {
        article.summary_html = None;
        article.content_html = None;
        article.content_text = None;
    }
}

/// Legacy sidecar shape, used only for one-time migration.
#[derive(Serialize, Deserialize, Default)]
struct LegacyContentFile {
    articles: HashMap<String, ArticleContent>,
}

/// One line of legacy `content.log`.
#[derive(Serialize, Deserialize)]
struct LegacyContentDelta {
    id: String,
    #[serde(default)]
    summary_html: Option<String>,
    #[serde(default)]
    content_html: Option<String>,
    #[serde(default)]
    content_text: Option<String>,
}

pub struct JsonAppStore {
    pub path: PathBuf,
    log_path: PathBuf,
    bodies_dir: PathBuf,
    images_dir: PathBuf,
    write_lock: Mutex<()>,
    /// Metadata state as last written to disk, used to compute delta lines.
    last_state: Mutex<Option<DataMeta>>,
}

fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(not(target_os = "macos"))]
fn dir_is_writable(dir: &Path) -> bool {
    if fs::create_dir_all(dir).is_err() {
        return false;
    }
    let probe = dir.join(format!(".dews-write-test-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Decide whether the exe's own directory can hold the library. A legacy
/// `portable` marker still works, but is no longer required: an existing
/// `./data` folder or a writable exe directory is enough. macOS keeps the
/// old conservative behaviour because app bundles often live in shared
/// locations; `DEWS_DATA_DIR` can still force portable mode there.
fn portable_data_dir(base: &Path) -> Option<PathBuf> {
    let data = base.join("data");
    let legacy_marker = base.join("portable").exists();
    let existing = data.exists();
    #[cfg(not(target_os = "macos"))]
    let writable = dir_is_writable(base) || dir_is_writable(&data);
    #[cfg(target_os = "macos")]
    let writable = false;
    if legacy_marker || existing || writable {
        Some(data)
    } else {
        None
    }
}

fn os_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        // macOS apps launched from Finder have a read-only CWD (usually
        // "/"), so never fall back to "." here. Use the standard
        // per-user Application Support directory.
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join("Library/Application Support/dews")
    }
    #[cfg(target_os = "windows")]
    {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        // Renamed from ReadYouTauri: keep reading the old folder so an
        // existing install does not lose its library.
        let legacy = local.join("ReadYouTauri");
        let current = local.join("dews");
        if !current.exists() && legacy.exists() {
            legacy
        } else {
            current
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let data_home = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(|h| PathBuf::from(h).join(".local/share"))
            })
            .unwrap_or_else(|| PathBuf::from("."));
        data_home.join("dews")
    }
}

/// Explicit override first, then auto-portable beside the exe, then the
/// platform's per-user data directory.
fn resolve_data_dir(base: &Path) -> PathBuf {
    if let Some(dir) = std::env::var_os("DEWS_DATA_DIR") {
        PathBuf::from(dir)
    } else {
        portable_data_dir(base).unwrap_or_else(os_data_dir)
    }
}

impl JsonAppStore {
    /// Data location, in priority order:
    /// 1. `DEWS_DATA_DIR` when set explicitly;
    /// 2. `./data` beside the exe when that folder is writable or already holds a library;
    /// 3. the OS per-user data directory.
    ///
    /// The old `portable` marker is still honoured for existing installs, but
    /// it is no longer required.
    pub fn new(data_path: Option<PathBuf>) -> Self {
        let path = match data_path {
            Some(path) => path,
            None => resolve_data_dir(&exe_dir()).join("data.json"),
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).ok();
        }
        let content_dir = path.parent().unwrap_or(Path::new("."));
        let bodies_dir = content_dir.join("bodies");
        let images_dir = content_dir.join("images");
        let log_path = content_dir.join("meta.log");
        Self {
            path,
            log_path,
            bodies_dir,
            images_dir,
            write_lock: Mutex::new(()),
            last_state: Mutex::new(None),
        }
    }

    /// Content-addressed local image store served through the `dews-img`
    /// protocol instead of inlining multi-megabyte base64 into article bodies.
    pub fn images_dir(&self) -> &Path {
        &self.images_dir
    }

    pub fn is_portable() -> bool {
        std::env::var_os("DEWS_DATA_DIR").is_some() || portable_data_dir(&exe_dir()).is_some()
    }

    pub fn load(&self) -> AppData {
        if !self.path.exists() {
            let data = fresh_data();
            let _ = self.save(&data);
            return data;
        }
        let json = match fs::read_to_string(&self.path) {
            Ok(json) => json,
            Err(e) => {
                eprintln!("数据文件读取失败：{e}");
                return fresh_data();
            }
        };
        // `DataMeta` deliberately ignores body fields, so legacy inline bodies
        // must be detected from the raw snapshot before parsing it.
        let has_inline_bodies = json.contains("\"content_html\"")
            || json.contains("\"content_text\"")
            || json.contains("\"summary_html\"");
        let mut meta: DataMeta = match serde_json::from_str(&json) {
            Ok(d) => d,
            Err(e) => {
                let backup = self.path.with_extension(format!(
                    "bad.{}",
                    chrono::Utc::now().format("%Y%m%d%H%M%S")
                ));
                fs::copy(&self.path, &backup).ok();
                eprintln!("数据文件读取失败，已备份至 {backup:?}：{e}");
                return fresh_data();
            }
        };
        self.replay_log(&mut meta);
        // One atomic compact on startup: folds any pending deltas into
        // data.json and guarantees the snapshot has every current field.
        let _ = self.write_meta_snapshot(&meta);
        let _ = self.truncate_log();
        if let Ok(mut last) = self.last_state.lock() {
            *last = Some(meta.clone());
        }
        let mut data = meta.into_app();
        if data.accounts.is_empty() {
            data.accounts.push(local_account());
        }
        // Only metadata is loaded into memory. Bodies are read per article on
        // demand (with an LRU cache in AppState), so startup cost and resident
        // memory stay flat as the library grows.
        self.migrate_legacy_bodies(&mut data, has_inline_bodies, &json);
        data
    }

    fn replay_log(&self, meta: &mut DataMeta) {
        let Ok(text) = fs::read_to_string(&self.log_path) else {
            return;
        };
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<MetaDelta>(line) {
                Ok(delta) => meta.apply_delta(delta),
                Err(e) => eprintln!("元数据增量行解析失败，已跳过：{e}"),
            }
        }
    }

    fn append_log_line(&self, line: &str) -> Result<(), String> {
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .map_err(|e| e.to_string())?;
        file.write_all(line.as_bytes())
            .and_then(|_| file.write_all(b"\n"))
            .and_then(|_| file.flush())
            .map_err(|e| e.to_string())
    }

    fn truncate_log(&self) -> Result<(), String> {
        if self.log_path.exists() {
            File::create(&self.log_path).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn log_bytes(&self) -> u64 {
        fs::metadata(&self.log_path).map(|m| m.len()).unwrap_or(0)
    }

    /// Save metadata only. Bodies are independent per-article files managed by
    /// `read_body` / `write_body` / `delete_body`, so a read/star click never
    /// touches article bodies at all. Small changes append one delta line;
    /// large changes compact directly into `data.json`.
    pub fn save(&self, data: &AppData) -> Result<(), String> {
        let _guard = self.write_lock.lock().map_err(|e| e.to_string())?;
        let next = DataMeta::from_app(data);
        let mut last = self.last_state.lock().map_err(|e| e.to_string())?;
        match last.as_ref() {
            None => {
                self.write_meta_snapshot(&next)?;
                self.truncate_log()?;
                *last = Some(next);
                Ok(())
            }
            Some(current) => {
                let delta = current.diff(&next);
                if delta.is_empty() {
                    return Ok(());
                }
                let line = serde_json::to_string(&delta).map_err(|e| e.to_string())?;
                if line.len() > DELTA_MAX_LINE {
                    self.write_meta_snapshot(&next)?;
                    self.truncate_log()?;
                    *last = Some(next);
                    return Ok(());
                }
                self.append_log_line(&line)?;
                *last = Some(next);
                if self.log_bytes() > LOG_COMPACT_BYTES {
                    if let Some(snapshot) = last.as_ref() {
                        self.write_meta_snapshot(snapshot)?;
                        self.truncate_log()?;
                    }
                }
                Ok(())
            }
        }
    }

    fn body_path(&self, id: &str) -> PathBuf {
        self.bodies_dir.join(body_file_name(id))
    }

    pub fn bodies_dir(&self) -> &Path {
        &self.bodies_dir
    }

    /// Remove body files whose article no longer exists in metadata. Called
    /// once at startup; deletions never touch a live article's body.
    pub fn cleanup_orphan_bodies_in(
        bodies_dir: &Path,
        article_ids: &HashSet<String>,
        started: std::time::SystemTime,
    ) -> usize {
        let alive: HashSet<String> = article_ids.iter().map(|id| body_file_name(id)).collect();
        let Ok(entries) = fs::read_dir(bodies_dir) else {
            return 0;
        };
        let mut removed = 0;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !name.ends_with(".json") || alive.contains(&name) {
                continue;
            }
            // Never delete a file written during this session: the in-memory
            // `article_ids` snapshot is from startup and would not know about it.
            let fresh = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|mtime| mtime >= started);
            if !fresh && fs::remove_file(entry.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// Read one article's bodies on demand.
    pub fn read_body(&self, id: &str) -> Option<ArticleContent> {
        Self::read_body_in(&self.bodies_dir, id)
    }

    /// Lock-free body read, usable from a blocking thread once the caller has
    /// copied `bodies_dir()` out of the store.
    pub fn read_body_in(dir: &Path, id: &str) -> Option<ArticleContent> {
        let file = File::open(dir.join(body_file_name(id))).ok()?;
        serde_json::from_reader(BufReader::new(file)).ok()
    }

    fn write_body_inner(&self, id: &str, body: &ArticleContent) -> Result<(), String> {
        let path = self.body_path(id);
        if body.is_empty() {
            if path.exists() {
                fs::remove_file(&path).map_err(|e| e.to_string())?;
            }
            return Ok(());
        }
        atomic_write(&path, |w| serde_json::to_writer(w, body).map_err(Into::into))
    }

    /// Atomically write one article's bodies; empty content removes the file.
    pub fn write_body(&self, id: &str, body: &ArticleContent) -> Result<(), String> {
        let _guard = self.write_lock.lock().map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.bodies_dir).map_err(|e| e.to_string())?;
        self.write_body_inner(id, body)
    }

    /// Write a whole sync pass of article bodies under one lock and one
    /// directory creation instead of taking the lock per article.
    pub fn write_bodies_batch(&self, bodies: &[(String, ArticleContent)]) -> Result<(), String> {
        if bodies.is_empty() {
            return Ok(());
        }
        let _guard = self.write_lock.lock().map_err(|e| e.to_string())?;
        fs::create_dir_all(&self.bodies_dir).map_err(|e| e.to_string())?;
        for (id, body) in bodies {
            self.write_body_inner(id, body)?;
        }
        Ok(())
    }

    pub fn delete_body(&self, id: &str) {
        self.delete_bodies_batch(&[id.to_string()]);
    }

    pub fn delete_bodies_batch(&self, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let _guard = self.write_lock.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            let path = self.body_path(id);
            if path.exists() {
                let _ = fs::remove_file(path);
            }
        }
    }

    /// One-time migration from inline bodies / `content.json` + `content.log`
    /// to per-article body files. Runs once; subsequent startups only read
    /// `data.json` and never touch the old sidecars.
    fn migrate_legacy_bodies(&self, data: &mut AppData, has_inline_snapshot: bool, legacy_json: &str) {
        let content_path = self.path.parent().unwrap_or(Path::new(".")).join("content.json");
        let content_log_path = self.path.parent().unwrap_or(Path::new(".")).join("content.log");
        let has_legacy_sidecars = content_path.exists() || content_log_path.exists();
        let has_inline = has_inline_snapshot
            || data
                .articles
                .iter()
                .any(|a| !ArticleContent::from_article(a).is_empty());
        if !has_legacy_sidecars && !has_inline {
            return;
        }
        let mut legacy = HashMap::new();
        // Bodies in the old inline `data.json` shape are already dropped by
        // `DataMeta` parsing, so recover them from the raw snapshot.
        if has_inline_snapshot {
            if let Ok(old) = serde_json::from_str::<AppData>(legacy_json) {
                for article in old.articles {
                    let body = ArticleContent::from_article(&article);
                    if !body.is_empty() {
                        legacy.insert(article.id, body);
                    }
                }
            }
        }
        if has_legacy_sidecars {
            if let Ok(file) = File::open(&content_path) {
                if let Ok(parsed) =
                    serde_json::from_reader::<_, LegacyContentFile>(BufReader::new(file))
                {
                    legacy.extend(parsed.articles);
                } else {
                    eprintln!("旧正文数据读取失败，文章将只显示订阅摘要");
                }
            }
            if let Ok(text) = fs::read_to_string(&content_log_path) {
                for line in text.lines() {
                    if let Ok(delta) = serde_json::from_str::<LegacyContentDelta>(line) {
                        legacy.insert(
                            delta.id,
                            ArticleContent {
                                summary_html: delta.summary_html,
                                content_html: delta.content_html,
                                content_text: delta.content_text,
                            },
                        );
                    }
                }
            }
        }
        for article in &mut data.articles {
            let inline = ArticleContent::from_article(article);
            // Sidecars take precedence over inline bodies, matching the old
            // load order; either way the body leaves data.json for good.
            let body = legacy
                .remove(&article.id)
                .filter(|b| !b.is_empty())
                .unwrap_or(inline);
            if !body.is_empty() {
                let _ = self.write_body(&article.id, &body);
            }
            ArticleContent::clear_from(article);
        }
        let _ = self.save(data);
        if has_legacy_sidecars {
            let _ = fs::remove_file(&content_path);
            let _ = fs::remove_file(&content_log_path);
        }
    }

    fn write_meta_snapshot(&self, meta: &DataMeta) -> Result<(), String> {
        atomic_write(&self.path, |w| serde_json::to_writer(w, meta).map_err(Into::into))
    }
}

/// Deterministic, filesystem-safe filename for an article id, independent of
/// Rust's hasher implementation across toolchain versions.
fn body_file_name(id: &str) -> String {
    fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
        let mut h = seed;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
    let bytes = id.as_bytes();
    format!(
        "{:016x}{:016x}.json",
        fnv1a(bytes, 0xcbf29ce484222325),
        fnv1a(bytes, 0x84222325cbf29ce4)
    )
}

pub(crate) fn atomic_write<F>(path: &Path, write: F) -> Result<(), String>
where
    F: FnOnce(&mut BufWriter<File>) -> Result<(), std::io::Error>,
{
    // A unique temp name keeps concurrent writes to the same path isolated
    // (e.g. two articles downloading the same content-addressed image).
    static TMP_SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let tmp = path.with_extension(format!(
        "tmp.{}.{}",
        std::process::id(),
        TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    {
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        write(&mut writer).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
    }
    replace_atomic(&tmp, path)
}

/// Replace `to` with `from` without ever unlinking `to` first. On Windows
/// `MoveFileExW(MOVEFILE_REPLACE_EXISTING)` is a single kernel operation, so
/// a crash or antivirus scan cannot leave the library with no `data.json`.
#[cfg(windows)]
fn replace_atomic(from: &Path, to: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MOVEFILE_REPLACE_EXISTING, MoveFileExW};

    let from_w: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_w: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut last = String::new();
    for backoff_ms in [0u64, 10, 30, 60] {
        if backoff_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(backoff_ms));
        }
        let ok = unsafe {
            MoveFileExW(from_w.as_ptr(), to_w.as_ptr(), MOVEFILE_REPLACE_EXISTING)
        };
        if ok != 0 {
            return Ok(());
        }
        last = std::io::Error::last_os_error().to_string();
    }
    let _ = fs::remove_file(from);
    Err(format!("原子替换失败：{last}"))
}

#[cfg(not(windows))]
fn replace_atomic(from: &Path, to: &Path) -> Result<(), String> {
    fs::rename(from, to).map_err(|e| {
        let _ = fs::remove_file(from);
        e.to_string()
    })
}

fn local_account() -> Account {
    Account {
        id: 1,
        kind: AccountKind::Local,
        name: "本地账户".to_string(),
        is_active: true,
        ..Account::default()
    }
}

fn fresh_data() -> AppData {
    AppData {
        accounts: vec![local_account()],
        groups: vec![FeedGroup::default()],
        settings: AppSettings::default(),
        ..AppData::default()
    }
}

#[cfg(windows)]
const ENTROPY: &[u8] = b"ReadYouDesktop.AccountPassword.v1";

/// Reference stored in `data.json` on macOS. The secret itself lives in the
/// login Keychain, keyed by a stable hash of the plaintext plus a fixed
/// account label; the JSON only ever holds this non-reversible marker.
#[cfg(target_os = "macos")]
const KEYCHAIN_SERVICE: &str = "com.dews.desktop.account";
#[cfg(target_os = "macos")]
const KEYCHAIN_MARKER: &str = "keychain:v1:";

/// Decrypted secrets are cached per process. Without this, every star/read
/// click and every sync step creates a GoogleReader client and re-reads the
/// Keychain, which can show the macOS authorization dialog repeatedly.
#[cfg(target_os = "macos")]
fn keychain_cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, String>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Platform-native secret protection: DPAPI on Windows, Keychain on macOS,
/// pass-through on other Unix (Linux dev only; no secure store available).
pub struct SecretProtector;

impl SecretProtector {
    pub fn protect(plain: Option<&str>) -> String {
        let plain = match plain {
            Some(p) if !p.is_empty() => p,
            _ => return String::new(),
        };
        #[cfg(target_os = "macos")]
        {
            return match keychain_protect(plain) {
                Ok(marker) => marker,
                Err(_) => String::new(),
            };
        }
        #[cfg(not(target_os = "macos"))]
        {
            match dpapi_protect(plain.as_bytes()) {
                Ok(bytes) => base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
                Err(_) => String::new(),
            }
        }
    }

    pub fn unprotect(cipher: Option<&str>) -> String {
        let cipher = match cipher {
            Some(c) if !c.is_empty() => c,
            _ => return String::new(),
        };
        #[cfg(target_os = "macos")]
        {
            if let Some(account) = cipher.strip_prefix(KEYCHAIN_MARKER) {
                return keychain_unprotect(account).unwrap_or_default();
            }
            // Backward compatibility: plaintext/base64 written by older builds.
        }
        let bytes = match base64::Engine::decode(&base64::engine::general_purpose::STANDARD, cipher) {
            Ok(b) => b,
            Err(_) => return String::new(),
        };
        match dpapi_unprotect(&bytes) {
            Ok(bytes) => String::from_utf8(bytes).unwrap_or_default(),
            Err(_) => String::new(),
        }
    }
}

#[cfg(windows)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            0, // CRYPT_CURRENT_USER
            &mut output,
        )
    };
    if ok == 0 {
        return Err("CryptProtectData 失败".to_string());
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
    };
    Ok(bytes)
}

#[cfg(windows)]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPT_INTEGER_BLOB,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            &entropy,
            std::ptr::null(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        return Err("CryptUnprotectData 失败".to_string());
    }
    let bytes = unsafe {
        std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
    };
    Ok(bytes)
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    Ok(cipher.to_vec())
}

// --- macOS Keychain -------------------------------------------------------

#[cfg(target_os = "macos")]
fn keychain_fingerprint(plain: &str) -> String {
    let mut hasher = DefaultHasher::new();
    plain.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(target_os = "macos")]
fn keychain_protect(plain: &str) -> Result<String, String> {
    use security_framework::passwords::set_generic_password;

    let account = keychain_fingerprint(plain);
    set_generic_password(KEYCHAIN_SERVICE, &account, plain.as_bytes())
        .map_err(|e| format!("Keychain 写入失败: {}", e))?;
    if let Ok(mut cache) = keychain_cache().lock() {
        cache.remove(&account);
    }
    Ok(format!("{}{}", KEYCHAIN_MARKER, account))
}

#[cfg(target_os = "macos")]
fn keychain_unprotect(account: &str) -> Result<String, String> {
    use security_framework::passwords::get_generic_password;

    if account.len() != 16 || !account.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("无效的 Keychain 引用".to_string());
    }
    // Hold the cache lock across the Keychain read so concurrent sync/mark
    // calls can only trigger one authorization dialog for the same secret.
    let mut cache = keychain_cache()
        .lock()
        .map_err(|e| format!("Keychain 缓存访问失败: {e}"))?;
    if let Some(cached) = cache.get(account) {
        return Ok(cached.clone());
    }
    let bytes = get_generic_password(KEYCHAIN_SERVICE, account)
        .map_err(|e| format!("Keychain 读取失败: {}", e))?;
    let value = String::from_utf8(bytes).map_err(|e| e.to_string())?;
    cache.insert(account.to_string(), value.clone());
    Ok(value)
}

#[cfg(all(test, target_os = "macos"))]
fn keychain_delete(account: &str) -> Result<(), String> {
    use security_framework::passwords::delete_generic_password;
    delete_generic_password(KEYCHAIN_SERVICE, account)
        .map_err(|e| format!("Keychain 删除失败: {}", e))?;
    if let Ok(mut cache) = keychain_cache().lock() {
        cache.remove(account);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::model::Article;

    #[test]
    fn secret_roundtrip() {
        let cipher = SecretProtector::protect(Some("api-pass"));
        assert!(!cipher.is_empty());
        assert_eq!(SecretProtector::unprotect(Some(&cipher)), "api-pass");
        assert!(SecretProtector::unprotect(Some("garbage!!!")).is_empty());
        #[cfg(target_os = "macos")]
        if let Some(account) = cipher.strip_prefix(KEYCHAIN_MARKER) {
            let _ = keychain_delete(account);
        }
    }

    #[test]
    fn legacy_portable_marker_is_still_honoured() {
        let base = std::env::temp_dir().join(format!("dews_marker_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        fs::write(base.join("portable"), "").unwrap();
        assert_eq!(portable_data_dir(&base), Some(base.join("data")));
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn writable_exe_dir_is_portable_without_marker() {
        let base =
            std::env::temp_dir().join(format!("dews_auto_portable_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        assert_eq!(portable_data_dir(&base), Some(base.join("data")));
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn default_store_dir_is_application_support() {
        let store = JsonAppStore::new(None);
        let path_str = store.path.to_string_lossy();
        assert!(
            path_str.contains("Library/Application Support/dews"),
            "unexpected store path: {path_str}"
        );
        assert!(
            store.path.parent().unwrap().exists(),
            "store directory was not created: {:?}",
            store.path.parent()
        );
    }

    #[test]
    fn store_creates_fresh_data_and_roundtrips() {
        let dir = std::env::temp_dir().join(format!("ry_store_test_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let data = store.load();
        assert_eq!(data.accounts.len(), 1);
        assert_eq!(data.accounts[0].kind, AccountKind::Local);
        assert_eq!(data.settings.summary_lines, 2);
        assert!(path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn data_without_pending_marks_still_loads() {
        let dir = std::env::temp_dir().join(format!("ry_store_pending_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut value = serde_json::to_value(AppData::default()).unwrap();
        let obj = value.as_object_mut().unwrap();
        let old_queues = obj.remove("pending_marks").is_some()
            && obj.remove("pending_subscriptions").is_some();
        assert!(old_queues);
        value
            .as_object_mut()
            .unwrap()
            .get_mut("settings")
            .unwrap()
            .as_object_mut()
            .unwrap()
            .remove("button_style");
        fs::write(&path, serde_json::to_string(&value).unwrap()).unwrap();

        let store = JsonAppStore::new(Some(path.clone()));
        let data = store.load();
        assert!(data.pending_marks.is_empty());
        assert!(data.pending_subscriptions.is_empty());
        assert_eq!(data.settings.button_style, "icon-text");
        let persisted: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert!(persisted.get("pending_marks").is_some());
        assert!(persisted.get("pending_subscriptions").is_some());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_inline_bodies_are_migrated_on_load() {
        let dir = std::env::temp_dir().join(format!("ry_store_migrate_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut article = Article::default();
        article.id = "legacy1".to_string();
        article.title = "旧数据".to_string();
        article.summary_html = Some("<p>旧摘要</p>".to_string());
        article.content_html = Some("<p>旧正文</p>".to_string());
        article.content_text = Some("旧正文".to_string());
        let legacy = AppData {
            articles: vec![article],
            ..AppData::default()
        };
        fs::write(&path, serde_json::to_string(&legacy).unwrap()).unwrap();

        let store = JsonAppStore::new(Some(path.clone()));
        let loaded = store.load();
        assert_eq!(loaded.articles[0].content_html, None);
        let meta = fs::read_to_string(&path).unwrap();
        assert!(!meta.contains("旧正文"), "legacy body must leave data.json");
        let body = store.read_body("legacy1").unwrap();
        assert_eq!(body.content_html.as_deref(), Some("<p>旧正文</p>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bodies_live_in_per_article_files_and_survive_reload() {
        let dir = std::env::temp_dir().join(format!("ry_store_body_test_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        let mut article = Article::default();
        article.id = "a1".to_string();
        article.title = "测试".to_string();
        data.articles.push(article);
        store.save(&data).unwrap();
        let body = ArticleContent {
            content_html: Some("<p>正文内容</p>".repeat(100)),
            content_text: Some("正文内容".repeat(100)),
            ..ArticleContent::default()
        };
        store.write_body("a1", &body).unwrap();

        let meta = fs::read_to_string(&path).unwrap();
        assert!(!meta.contains("正文内容"), "data.json must not hold bodies");
        assert!(store.bodies_dir.join(body_file_name("a1")).exists());
        let file = fs::read_to_string(store.bodies_dir.join(body_file_name("a1"))).unwrap();
        assert!(file.contains("正文内容"));

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles.len(), 1);
        assert_eq!(reloaded.articles[0].content_html, None, "load must be lazy");
        assert_eq!(store.read_body("a1").unwrap().content_html, body.content_html);
        let _ = fs::remove_dir_all(&dir);
    }

    fn body_article(_id: &str, html: &str) -> ArticleContent {
        ArticleContent {
            content_html: Some(html.to_string()),
            content_text: Some(html.to_string()),
            ..ArticleContent::default()
        }
    }

    #[test]
    fn body_overwrites_are_isolated_per_article() {
        let dir = std::env::temp_dir().join(format!("ry_store_delta_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        store.write_body("a1", &body_article("a1", "<p>第一版</p>")).unwrap();
        store.write_body("a1", &body_article("a1", "<p>第二版</p>")).unwrap();
        store.write_body("a2", &body_article("a2", "<p>新文章</p>")).unwrap();

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles.len(), 0);
        assert_eq!(store.read_body("a1").unwrap().content_html.as_deref(), Some("<p>第二版</p>"));
        assert_eq!(store.read_body("a2").unwrap().content_html.as_deref(), Some("<p>新文章</p>"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleared_body_removes_its_file() {
        let dir = std::env::temp_dir().join(format!("ry_store_clear_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        store.write_body("a1", &body_article("a1", "<p>正文</p>")).unwrap();
        assert!(store.bodies_dir.join(body_file_name("a1")).exists());
        store.write_body("a1", &ArticleContent::default()).unwrap();
        assert!(!store.bodies_dir.join(body_file_name("a1")).exists());
        assert!(store.read_body("a1").is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_sidecars_are_migrated_once() {
        let dir = std::env::temp_dir().join(format!("ry_store_compact_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let mut data = AppData::default();
        let mut article = Article::default();
        article.id = "a1".to_string();
        article.title = "旧版".to_string();
        data.articles.push(article);
        fs::write(&path, serde_json::to_string(&data).unwrap()).unwrap();
        let content_path = dir.join("content.json");
        let log_path = dir.join("content.log");
        fs::write(
            &content_path,
            r#"{"articles":{"a1":{"content_html":"<p>基线</p>"}}}"#,
        )
        .unwrap();
        fs::write(
            &log_path,
            "{\"id\":\"a1\",\"content_html\":\"<p>增量</p>\"}\n",
        )
        .unwrap();

        let store = JsonAppStore::new(Some(path.clone()));
        let loaded = store.load();
        assert_eq!(loaded.articles.len(), 1);
        assert_eq!(loaded.articles[0].content_html, None);
        assert_eq!(
            store.read_body("a1").unwrap().content_html.as_deref(),
            Some("<p>增量</p>")
        );
        assert!(!content_path.exists(), "legacy sidecar must be removed");
        assert!(!log_path.exists(), "legacy log must be removed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn metadata_deltas_append_and_replay_without_rewriting_snapshot() {
        let dir = std::env::temp_dir().join(format!("ry_store_delta_meta_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        for i in 0..500 {
            let mut article = Article::default();
            article.id = format!("a{i}");
            article.title = format!("文章 {i}");
            article.gallery_override = Some(i % 2 == 0);
            data.articles.push(article);
        }
        store.save(&data).unwrap();
        let baseline = fs::read_to_string(&path).unwrap();

        data.articles[7].is_read = true;
        data.articles[9].gallery_override = None;
        store.save(&data).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            baseline,
            "单篇标记变化不应重写 data.json"
        );
        let log = fs::read_to_string(&store.log_path).unwrap();
        assert!(log.len() < 1200, "增量日志应只包含变更行：{}", log.len());

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles.len(), 500);
        assert!(reloaded.articles[7].is_read);
        assert!(!reloaded.articles[8].is_read);
        assert_eq!(reloaded.articles[0].gallery_override, Some(true));
        assert_eq!(reloaded.articles[9].gallery_override, None);
        assert_eq!(
            fs::metadata(&store.log_path).unwrap().len(),
            0,
            "启动 compact 后增量日志应清空"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
