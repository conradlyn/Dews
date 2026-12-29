//! Tauri commands bridging the React UI to the ported data layer.

use crate::data::article_html;
use crate::data::fulltext;
use crate::data::fonts;
use crate::data::greader::{self, GReaderItem, GoogleReaderClient};
use crate::data::html;
use crate::data::http_limit::{self, MAX_FAVICON_PAGE, MAX_HTML_RESPONSE};
use crate::data::images;
use crate::data::model::{
    Account, AccountKind, AppData, AppSettings, Article, Feed, FeedGroup, FilterRule,
    PendingFeedEdit, PendingMark, PendingSubscription, PendingUnsubscribe, new_id,
};
use crate::data::opml;
use crate::data::rss::{self, ParsedFeed};
use crate::data::store::{ArticleContent, JsonAppStore, SecretProtector};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::State;

/// Bounded LRU of article bodies loaded on demand from `bodies/`. Keeps
/// resident memory flat regardless of library size while making back-and-forth
/// reading and searches over recent articles instantaneous.
const BODY_CACHE_MAX_ENTRIES: usize = 24;
const BODY_CACHE_MAX_BYTES: usize = 32 * 1024 * 1024;

struct BodyCache {
    /// Most-recently-used first.
    order: Vec<String>,
    entries: HashMap<String, (ArticleContent, usize)>,
    bytes: usize,
}

impl BodyCache {
    fn new() -> Self {
        Self {
            order: Vec::new(),
            entries: HashMap::new(),
            bytes: 0,
        }
    }

    fn get(&mut self, id: &str) -> Option<ArticleContent> {
        let (content, _) = self.entries.get(id)?;
        let content = content.clone();
        self.order.retain(|x| x != id);
        self.order.insert(0, id.to_string());
        Some(content)
    }

    fn insert(&mut self, id: &str, content: ArticleContent) {
        let size = content
            .summary_html
            .as_ref()
            .map_or(0, |s| s.len())
            + content.content_html.as_ref().map_or(0, |s| s.len())
            + content.content_text.as_ref().map_or(0, |s| s.len());
        self.remove(id);
        if size > BODY_CACHE_MAX_BYTES {
            return;
        }
        self.entries.insert(id.to_string(), (content, size));
        self.bytes += size;
        self.order.insert(0, id.to_string());
        while self.order.len() > BODY_CACHE_MAX_ENTRIES || self.bytes > BODY_CACHE_MAX_BYTES {
            let Some(oldest) = self.order.pop() else {
                break;
            };
            if let Some((_, bytes)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(bytes);
            }
        }
    }

    fn remove(&mut self, id: &str) {
        if let Some((_, bytes)) = self.entries.remove(id) {
            self.bytes = self.bytes.saturating_sub(bytes);
            self.order.retain(|x| x != id);
        }
    }
}

pub struct AppState {
    pub store: JsonAppStore,
    pub data: Mutex<AppData>,
    body_cache: Mutex<BodyCache>,
    /// Accounts that recently failed a remote call are skipped briefly so a
    /// single unavailable server cannot stall every click with a 12s timeout.
    remote_backoff: Mutex<HashMap<i32, Instant>>,
    /// Prevents the 2-second background pump from re-entering itself when a
    /// flush takes longer than one tick.
    pump_running: AtomicBool,
}

impl AppState {
    pub fn new() -> Self {
        let store = JsonAppStore::new(None);
        let data = store.load();
        // Startup housekeeping on a background thread: never delay the first
        // frame for cleanup of bodies / images left by deleted articles.
        {
            let bodies_dir = store.bodies_dir().to_path_buf();
            let images_dir = store.images_dir().to_path_buf();
            let alive: std::collections::HashSet<String> =
                data.articles.iter().map(|a| a.id.clone()).collect();
            let started = std::time::SystemTime::now();
            std::thread::spawn(move || {
                let _ = JsonAppStore::cleanup_orphan_bodies_in(&bodies_dir, &alive, started);
                let _ =
                    crate::data::images::gc_unreferenced_images(&bodies_dir, &images_dir, started);
            });
        }
        Self {
            store,
            data: Mutex::new(data),
            body_cache: Mutex::new(BodyCache::new()),
            remote_backoff: Mutex::new(HashMap::new()),
            pump_running: AtomicBool::new(false),
        }
    }

    /// Load one article's bodies via the LRU cache, hitting disk only on a miss.
    pub fn body_for(&self, id: &str) -> Option<ArticleContent> {
        if let Ok(mut cache) = self.body_cache.lock() {
            if let Some(body) = cache.get(id) {
                return Some(body);
            }
        }
        let body = self.store.read_body(id)?;
        if let Ok(mut cache) = self.body_cache.lock() {
            cache.insert(id, body.clone());
        }
        Some(body)
    }

    pub fn save_body(&self, id: &str, body: &ArticleContent) -> Result<(), String> {
        self.store.write_body(id, body)?;
        if let Ok(mut cache) = self.body_cache.lock() {
            cache.insert(id, body.clone());
        }
        invalidate_article_caches(id);
        Ok(())
    }

    /// Write a sync pass of bodies in one batch, called with the `AppData`
    /// lock released so hundreds of atomic file writes never block UI reads.
    pub fn save_bodies_batch(&self, bodies: &[(String, ArticleContent)]) -> Result<(), String> {
        self.store.write_bodies_batch(bodies)?;
        if let Ok(mut cache) = self.body_cache.lock() {
            for (id, body) in bodies {
                cache.insert(id, body.clone());
            }
        }
        for (id, _) in bodies {
            invalidate_article_caches(id);
        }
        Ok(())
    }

    pub fn delete_body(&self, id: &str) {
        self.store.delete_body(id);
        if let Ok(mut cache) = self.body_cache.lock() {
            cache.remove(id);
        }
        invalidate_article_caches(id);
    }

    pub fn delete_bodies_batch(&self, ids: &[String]) {
        self.store.delete_bodies_batch(ids);
        if let Ok(mut cache) = self.body_cache.lock() {
            for id in ids {
                cache.remove(id);
            }
        }
        for id in ids {
            invalidate_article_caches(id);
        }
    }

    fn remote_ready(&self, account_id: i32) -> bool {
        let Ok(backoff) = self.remote_backoff.lock() else {
            return true;
        };
        match backoff.get(&account_id) {
            Some(until) => Instant::now() >= *until,
            None => true,
        }
    }

    fn note_remote_failure(&self, account_id: i32) {
        if let Ok(mut backoff) = self.remote_backoff.lock() {
            backoff.insert(account_id, Instant::now() + Duration::from_secs(60));
        }
    }

    fn note_remote_success(&self, account_id: i32) {
        if let Ok(mut backoff) = self.remote_backoff.lock() {
            backoff.remove(&account_id);
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, AppData>, String> {
        self.data.lock().map_err(|e| format!("数据访问失败：{e}"))
    }

    fn persist(&self, data: &AppData) -> Result<(), String> {
        self.store.save(data)
    }
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct SyncReport {
    pub feeds: usize,
    pub articles: usize,
    pub errors: Vec<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncFeedInfo {
    pub id: String,
    pub title: String,
    pub account_name: String,
}

/// Result of phase 1. The UI refreshes immediately after receiving it.
#[derive(Debug, Clone, Serialize)]
pub struct SyncPlan {
    pub feeds: Vec<SyncFeedInfo>,
    pub errors: Vec<String>,
    pub message: String,
}

/// Result of synchronizing one feed (phase 2 step).
///
/// `changed` and `removed` let the UI fold one feed's outcome into its local
/// copy immediately. Without them the unread counters would only move after
/// every feed finished, which made a 50-feed sync look frozen.
#[derive(Debug, Clone, Serialize)]
pub struct FeedSyncResult {
    pub feed_id: String,
    pub title: String,
    pub articles: usize,
    pub total: usize,
    pub error: Option<String>,
    /// Rows that were inserted or whose read/starred flags moved.
    pub changed: Vec<ArticleView>,
    /// Article ids deleted because the server no longer has them.
    pub removed: Vec<String>,
}

/// Result of the preflight check in the "add feed" dialog.
#[derive(Debug, Clone, Serialize)]
pub struct FeedCheck {
    pub title: String,
    pub website: Option<String>,
    pub remote: bool,
    pub account_name: String,
    pub message: String,
}

/// Lightweight article row sent to the UI. Article bodies stay in Rust:
/// the reading pane is rendered here, and shipping 100+ MB over IPC on every
/// refresh was the main source of UI stalls during sync.
#[derive(Debug, Clone, Serialize)]
pub struct ArticleView {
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
}

#[derive(Debug, Clone, Serialize)]
pub struct AppDataView {
    accounts: Vec<Account>,
    groups: Vec<crate::data::model::FeedGroup>,
    feeds: Vec<crate::data::model::Feed>,
    articles: Vec<ArticleView>,
    settings: AppSettings,
}

#[derive(Debug, Deserialize)]
pub struct AccountInput {
    pub id: i32,
    pub kind: AccountKind,
    pub name: String,
    pub endpoint: String,
    pub username: String,
    /// Empty means "keep the previously stored password".
    pub password: String,
    pub is_active: bool,
}

const EXTERNAL_LINK_SCRIPT: &str = r##"<script>
document.addEventListener('click', function (e) {
  var a = e.target && e.target.closest ? e.target.closest('a[href]') : null;
  if (!a) return;
  var href = a.getAttribute('href');
  if (!href || href.charAt(0) === '#') return;
  e.preventDefault();
  window.parent.postMessage({ __readyou_open: href }, '*');
});
</script>
<script>
// Report images that fail to load so the host can retry them through Rust
// (browser UA + Referer) and push a local dews-img URL back. This covers
// hotlink-protected images without ever blocking the initial render.
(function () {
  var reported = Object.create(null);
  function isLocalImage(url) {
    return /^dews-img:\/\//i.test(url) || /^https?:\/\/dews-img\.localhost\//i.test(url);
  }
  function report(img) {
    var src = img.getAttribute('src') || img.getAttribute('data-src') || '';
    if (!src || reported[src] || /^data:/i.test(src) || isLocalImage(src)) return;
    if (!/^https?:\/\//i.test(src) && src.indexOf('//') !== 0) return;
    reported[src] = true;
    var ref = document.baseURI || location.href || '';
    window.parent.postMessage({ __dews_img_fail: src, referer: ref }, '*');
  }
  document.addEventListener('error', function (e) {
    var t = e.target;
    if (t && t.tagName === 'IMG') report(t);
  }, true);
  window.addEventListener('load', function () {
    Array.prototype.forEach.call(document.querySelectorAll('img'), function (img) {
      if (img.complete && img.naturalWidth === 0) report(img);
    });
  });
  window.addEventListener('message', function (e) {
    var d = e.data;
    if (!d || !d.__dews_img_fixed) return;
    var url = d.url, localUrl = d.localUrl;
    Array.prototype.forEach.call(document.querySelectorAll('img'), function (img) {
      var src = img.getAttribute('src') || img.getAttribute('data-src') || '';
      if (src === url) {
        img.removeAttribute('srcset');
        img.removeAttribute('data-src');
        img.src = localUrl;
      }
    });
  });
})();
</script>"##;

// ---------------------------------------------------------------------------
// Bootstrap / settings / fonts
// ---------------------------------------------------------------------------

/// Build the lightweight row the UI receives. Snippets fall back to the stored
/// plain text and finally to a stripped summary, so a row is never blank.
fn article_view(a: &Article) -> ArticleView {
    let snippet = if let Some(s) = a.snippet.as_deref().filter(|s| !s.trim().is_empty()) {
        Some(s.to_string())
    } else if let Some(t) = a.content_text.as_deref().filter(|t| !t.trim().is_empty()) {
        Some(t.chars().take(240).collect())
    } else {
        let text = html::to_text(a.summary_html.as_deref(), 240);
        if text.is_empty() { None } else { Some(text) }
    };
    ArticleView {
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
        snippet,
        thumbnail_url: a.thumbnail_url.clone(),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RuleAction {
    Hide,
    Read,
    Star,
}

struct CompiledRule {
    re: regex::Regex,
    action: RuleAction,
}

/// Compile the user's keyword rules once per pass. Invalid patterns and
/// unknown actions are skipped instead of aborting the sync.
fn compile_filter_rules(rules: &[FilterRule]) -> Vec<CompiledRule> {
    rules
        .iter()
        .filter_map(|rule| {
            let pattern = rule.pattern.trim();
            if pattern.is_empty() {
                return None;
            }
            let action = match rule.action.as_str() {
                "hide" => RuleAction::Hide,
                "read" => RuleAction::Read,
                "star" => RuleAction::Star,
                _ => return None,
            };
            regex::RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .ok()
                .map(|re| CompiledRule { re, action })
        })
        .collect()
}

fn rule_matches_meta(article: &Article, re: &regex::Regex) -> bool {
    re.is_match(&article.title)
        || article.snippet.as_deref().is_some_and(|s| re.is_match(s))
        || article.content_text.as_deref().is_some_and(|t| re.is_match(t))
}

/// Check a rule against metadata first, loading the body from disk only when
/// a rule might actually need it (and at most once per article).
fn rule_matches_with_body(
    article: &Article,
    re: &regex::Regex,
    body_slot: &mut Option<Option<ArticleContent>>,
    store: &JsonAppStore,
) -> bool {
    if rule_matches_meta(article, re) {
        return true;
    }
    let body = body_slot.get_or_insert_with(|| store.read_body(&article.id));
    body.as_ref()
        .and_then(|b| b.content_text.as_deref())
        .is_some_and(|t| re.is_match(t))
}

/// Apply rules to a freshly ingested article. Returns whether a read / star
/// rule matched, so remote callers can queue the corresponding pending mark.
fn apply_rules_on_ingest(article: &mut Article, rules: &[CompiledRule]) -> (bool, bool) {
    let mut matched_read = false;
    let mut matched_star = false;
    for rule in rules {
        if !rule_matches_meta(article, &rule.re) {
            continue;
        }
        match rule.action {
            RuleAction::Hide => article.is_archived = true,
            RuleAction::Read => {
                article.is_read = true;
                matched_read = true;
            }
            RuleAction::Star => {
                article.is_starred = true;
                matched_star = true;
            }
        }
    }
    (matched_read, matched_star)
}

/// Re-evaluate keyword rules against every stored article. Hide rules are
/// recomputed from scratch so removing a rule restores its articles; read and
/// star rules only ever escalate.
#[tauri::command]
pub fn apply_filter_rules(state: State<'_, AppState>) -> Result<usize, String> {
    let mut data = state.lock()?;
    let rules = compile_filter_rules(&data.settings.filter_rules);
    let remote_accounts: HashMap<i32, AccountKind> =
        data.accounts.iter().map(|a| (a.id, a.kind)).collect();
    let mut changed = 0usize;
    let mut to_queue: Vec<(String, bool, bool)> = Vec::new();
    for article in data.articles.iter_mut() {
        // Most rules hit the title or snippet; loading every article body from
        // disk here used to hold the AppData lock for thousands of file reads.
        let mut body_slot: Option<Option<ArticleContent>> = None;
        let hidden = rules.iter().any(|r| {
            r.action == RuleAction::Hide
                && rule_matches_with_body(article, &r.re, &mut body_slot, &state.store)
        });
        if article.is_archived != hidden {
            article.is_archived = hidden;
            changed += 1;
        }
        let read_hit = rules.iter().any(|r| {
            r.action == RuleAction::Read
                && rule_matches_with_body(article, &r.re, &mut body_slot, &state.store)
        });
        let star_hit = rules.iter().any(|r| {
            r.action == RuleAction::Star
                && rule_matches_with_body(article, &r.re, &mut body_slot, &state.store)
        });
        let mut became_read = false;
        let mut became_star = false;
        if read_hit && !article.is_read {
            article.is_read = true;
            became_read = true;
            changed += 1;
        }
        if star_hit && !article.is_starred {
            article.is_starred = true;
            became_star = true;
            changed += 1;
        }
        if (became_read || became_star)
            && remote_accounts
                .get(&article.account_id)
                .is_some_and(|kind| *kind != AccountKind::Local)
            && !article.remote_id.is_empty()
        {
            to_queue.push((article.id.clone(), became_read, became_star));
        }
    }
    for (id, read, star) in to_queue {
        queue_pending_mark(
            &mut data,
            &id,
            read.then_some(true),
            star.then_some(true),
        );
    }
    if changed > 0 {
        state.persist(&data)?;
    }
    Ok(changed)
}

#[tauri::command]
pub fn bootstrap(state: State<'_, AppState>) -> Result<AppDataView, String> {
    let data = state.lock()?;
    let articles = data.articles.iter().map(article_view).collect();
    Ok(AppDataView {
        accounts: data.accounts.clone(),
        groups: data.groups.clone(),
        feeds: data.feeds.clone(),
        articles,
        settings: data.settings.clone(),
    })
}

/// Push the unread total and the "new articles" hint to the native shell.
///
/// macOS renders the count as a Dock badge. Windows renders a star overlay,
/// which is driven by `alert` rather than by the count: the star is a nudge to
/// look at what just arrived, so the UI clears it as soon as the reader opens
/// an article. The UI owns both values because it also reflects optimistic
/// read/star updates that never touch the server.
#[tauri::command]
pub fn set_unread_badge(count: usize, alert: bool, app: tauri::AppHandle) {
    crate::desktop::set_badge(&app, count, alert);
}

/// Relaunch after an update was installed. The macOS updater only swaps the
/// bundle on disk, so the running process has to start the new build itself.
#[tauri::command]
pub fn restart_app(app: tauri::AppHandle) {
    crate::desktop::mark_quitting();
    app.restart();
}

/// Full-text search runs in Rust so the UI never has to receive article bodies.
/// A short metadata snapshot is taken under the AppData lock; all body reads
/// happen on a blocking thread afterwards, so typing a query never stalls sync
/// or the reader.
#[tauri::command]
pub async fn search_articles(
    query: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let term = query.trim();
    if term.is_empty() {
        return Ok(Vec::new());
    }
    let term = term.to_ascii_lowercase();
    let (candidates, bodies_dir) = {
        let data = state.lock()?;
        // Only the active account: a search must not surface articles the
        // reader cannot see in the current view.
        let active = active_account_id(&data);
        let candidates = data
            .articles
            .iter()
            .filter(|a| active.is_none_or(|id| a.account_id == id))
            .filter(|a| {
                a.title.to_ascii_lowercase().contains(&term)
                    || a.snippet
                        .as_deref()
                        .is_some_and(|s| s.to_ascii_lowercase().contains(&term))
                    || a.content_text
                        .as_deref()
                        .is_some_and(|t| t.to_ascii_lowercase().contains(&term))
            })
            .cloned()
            .collect::<Vec<_>>();
        (candidates, state.store.bodies_dir().to_path_buf())
    };
    let matching = tokio::task::spawn_blocking(move || {
        candidates
            .into_iter()
            .filter(|a| {
                JsonAppStore::read_body_in(&bodies_dir, &a.id)
                    .and_then(|b| b.content_text)
                    .is_some_and(|t| t.to_ascii_lowercase().contains(&term))
            })
            .map(|a| a.id)
            .collect()
    })
    .await
    .map_err(|e| e.to_string())?;
    Ok(matching)
}

/// The account the whole view belongs to.
fn active_account_id(data: &AppData) -> Option<i32> {
    data.accounts.iter().find(|a| a.is_active).map(|a| a.id)
}

/// Article ids matching the query, restricted to the active account. Metadata
/// is checked first; only remaining candidates load their body from disk.
#[cfg(test)]
fn search_in_account(
    data: &AppData,
    term: &str,
    body_loader: &dyn Fn(&str) -> Option<ArticleContent>,
) -> Vec<String> {
    let term = term.to_ascii_lowercase();
    let active = active_account_id(data);
    data.articles
        .iter()
        .filter(|a| active.is_none_or(|id| a.account_id == id))
        .filter(|a| {
            a.title.to_ascii_lowercase().contains(&term)
                || a
                    .snippet
                    .as_deref()
                    .is_some_and(|s| s.to_ascii_lowercase().contains(&term))
                || a
                    .content_text
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains(&term))
                || body_loader(&a.id)
                    .and_then(|b| b.content_text)
                    .is_some_and(|t| t.to_ascii_lowercase().contains(&term))
        })
        .map(|a| a.id.clone())
        .collect()
}

#[tauri::command]
pub fn save_settings(settings: AppSettings, state: State<'_, AppState>) -> Result<(), String> {
    let mut data = state.lock()?;
    data.settings = settings;
    state.persist(&data)
}

#[tauri::command]
pub fn get_fonts() -> Vec<String> {
    fonts::system_fonts()
}

#[tauri::command]
pub fn is_portable() -> bool {
    crate::data::store::JsonAppStore::is_portable()
}

/// The custom title bar is only rendered on Windows, where native window
/// decorations are disabled by `tauri.windows.conf.json`.
#[tauri::command]
pub fn is_windows() -> bool {
    cfg!(target_os = "windows")
}

// ---------------------------------------------------------------------------
// Reading pane
// ---------------------------------------------------------------------------

/// Layout state of one article: `auto_gallery` says whether the content
/// matches the image-first heuristic, `gallery` is the effective mode after
/// applying the article and feed overrides. The UI shows the toggle whenever
/// `auto_gallery` is true (or the article was manually enabled), and lights it
/// up when `gallery` is true.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArticleLayout {
    pub auto_gallery: bool,
    pub gallery: bool,
}

fn article_source(body: &ArticleContent) -> Option<&str> {
    body.content_html
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| body.summary_html.as_deref().filter(|s| !s.trim().is_empty()))
}

/// Manual override for one article, falling back to its feed's setting.
fn article_gallery_override(data: &AppData, article: &Article) -> Option<bool> {
    if let Some(value) = article.gallery_override {
        return Some(value);
    }
    let feed_disabled = data
        .feeds
        .iter()
        .any(|f| f.id == article.feed_id && f.gallery_disabled);
    if feed_disabled { Some(false) } else { None }
}

#[cfg(test)]
fn article_layout(data: &AppData, article: &Article, body: &ArticleContent) -> ArticleLayout {
    let prepared = article_html::prepare_body(article_source(body));
    let auto_gallery = article_html::is_gallery_article(&prepared);
    let gallery = article_gallery_override(data, article).unwrap_or(auto_gallery);
    ArticleLayout { auto_gallery, gallery }
}

/// Report whether an article is treated as an image-first gallery, so the
/// reading header can show and light the image toggle.
#[tauri::command]
pub fn get_article_layout(id: String, state: State<'_, AppState>) -> Result<ArticleLayout, String> {
    let data = state.lock()?;
    let article = data
        .articles
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| "找不到这篇文章".to_string())?;
    // Auto-gallery depends only on the body, so cache the expensive cleaning
    // and image-density pass once per article (invalidated when its body
    // changes).
    let auto_gallery = match gallery_cache().lock().ok().and_then(|mut c| c.get(&id)) {
        Some(value) => value == "1",
        None => {
            let body = state.body_for(&id).unwrap_or_default();
            let prepared = article_html::prepare_body(article_source(&body));
            let detected = article_html::is_gallery_article(&prepared);
            if let Ok(mut cache) = gallery_cache().lock() {
                cache.insert(id.clone(), if detected { "1" } else { "0" }.to_string());
            }
            detected
        }
    };
    let gallery = article_gallery_override(&data, article).unwrap_or(auto_gallery);
    Ok(ArticleLayout { auto_gallery, gallery })
}

/// Persist a manual image-gallery choice for one article.
#[tauri::command]
pub fn set_article_gallery(
    id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut data = state.lock()?;
    let article = data
        .articles
        .iter_mut()
        .find(|a| a.id == id)
        .ok_or_else(|| "找不到这篇文章".to_string())?;
    article.gallery_override = Some(enabled);
    state.persist(&data)
}

#[tauri::command]
pub fn get_article_html(
    id: String,
    settings_override: Option<AppSettings>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    // Pure, synchronous render: no network I/O. Images are served from the
    // local `dews-img` protocol, and the rendered page is cached by
    // (article id, settings, gallery override) so re-opening an article does
    // not re-clean HTML or re-allocate a large srcDoc string.
    let data = state.lock()?;
    let article = data
        .articles
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| "找不到这篇文章".to_string())?;
    let force_gallery = article_gallery_override(&data, article);
    // Prefer the caller's live settings so typography changes take effect
    // immediately, even before the debounced save reaches the backend.
    let settings = settings_override.as_ref().unwrap_or(&data.settings);
    let cache_key = format!(
        "{id}|{}|{force_gallery:?}",
        serde_json::to_string(settings).unwrap_or_default()
    );
    if let Ok(mut cache) = render_cache().lock() {
        if let Some(page) = cache.get(&cache_key) {
            return Ok(page);
        }
    }
    let body = state.body_for(&id).unwrap_or_default();
    let source = article_source(&body);
    let base = article.link.as_deref().filter(|s| !s.trim().is_empty());

    let mut page = article_html::render(
        source,
        base,
        settings.dark_theme,
        settings.font_size,
        Some(&settings.reading_font_family),
        article_html::ReadingStyle {
            margin_px: settings.reading_margin,
            line_height: settings.reading_line_height,
            indent_chars: settings.reading_indent,
            toc: article_html::TocMode::from_setting(&settings.toc_mode),
            gallery_columns: settings.gallery_columns,
            force_gallery,
        },
    );
    if page.contains("</body>") {
        page = page.replacen("</body>", &format!("{EXTERNAL_LINK_SCRIPT}</body>"), 1);
    } else {
        page.push_str(EXTERNAL_LINK_SCRIPT);
    }
    if let Ok(mut cache) = render_cache().lock() {
        cache.insert(cache_key, page.clone());
    }
    Ok(page)
}

/// Process-wide LRU of on-demand image fixes (remote image URL -> local
/// `dews-img` URL). Once an image has been fetched with a proper Referer,
/// re-opening the article makes no network call; because the cached value is
/// now a short URL instead of base64, thousands of entries cost only kilobytes.
const IMAGE_FIX_CACHE_MAX_ENTRIES: usize = 1024;
const IMAGE_FIX_CACHE_MAX_BYTES: usize = 1024 * 1024;

/// Byte- and entry-bounded LRU shared by rendered pages, auto-gallery
/// detection and on-demand image URL fixes.
struct StringLru {
    /// Most-recently-used first.
    order: Vec<String>,
    entries: HashMap<String, (String, usize)>,
    bytes: usize,
    max_entries: usize,
    max_bytes: usize,
}

impl StringLru {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            order: Vec::new(),
            entries: HashMap::new(),
            bytes: 0,
            max_entries,
            max_bytes,
        }
    }

    fn get(&mut self, key: &str) -> Option<String> {
        let (value, _) = self.entries.get(key)?;
        let value = value.clone();
        self.order.retain(|x| x != key);
        self.order.insert(0, key.to_string());
        Some(value)
    }

    fn insert(&mut self, key: String, value: String) {
        let size = value.len();
        self.remove(&key);
        if size > self.max_bytes {
            return;
        }
        self.entries.insert(key.clone(), (value, size));
        self.bytes += size;
        self.order.insert(0, key);
        while self.order.len() > self.max_entries || self.bytes > self.max_bytes {
            let Some(oldest) = self.order.pop() else {
                break;
            };
            if let Some((_, bytes)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(bytes);
            }
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some((_, bytes)) = self.entries.remove(key) {
            self.bytes = self.bytes.saturating_sub(bytes);
            self.order.retain(|x| x != key);
        }
    }

    fn invalidate_prefix(&mut self, prefix: &str) {
        let doomed: Vec<String> = self
            .order
            .iter()
            .filter(|key| key.starts_with(prefix))
            .cloned()
            .collect();
        for key in doomed {
            self.remove(&key);
        }
    }
}

const RENDER_CACHE_MAX_ENTRIES: usize = 8;
const RENDER_CACHE_MAX_BYTES: usize = 8 * 1024 * 1024;
const GALLERY_CACHE_MAX_ENTRIES: usize = 256;

fn image_fix_cache() -> &'static Mutex<StringLru> {
    static CACHE: std::sync::OnceLock<Mutex<StringLru>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(StringLru::new(
            IMAGE_FIX_CACHE_MAX_ENTRIES,
            IMAGE_FIX_CACHE_MAX_BYTES,
        ))
    })
}

fn render_cache() -> &'static Mutex<StringLru> {
    static CACHE: std::sync::OnceLock<Mutex<StringLru>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| {
        Mutex::new(StringLru::new(
            RENDER_CACHE_MAX_ENTRIES,
            RENDER_CACHE_MAX_BYTES,
        ))
    })
}

fn gallery_cache() -> &'static Mutex<StringLru> {
    static CACHE: std::sync::OnceLock<Mutex<StringLru>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(StringLru::new(GALLERY_CACHE_MAX_ENTRIES, 16 * 1024)))
}

/// Invalidate derived caches when an article's body changes on disk.
fn invalidate_article_caches(id: &str) {
    let prefix = format!("{id}|");
    if let Ok(mut cache) = render_cache().lock() {
        cache.invalidate_prefix(&prefix);
    }
    if let Ok(mut cache) = gallery_cache().lock() {
        cache.remove(id);
    }
}

fn browser_image_client() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(c) = CLIENT.get() {
        return Ok(c.clone());
    }
    let client = reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/122.0 Safari/537.36")
        .timeout(std::time::Duration::from_secs(12))
        .gzip(true)
        .deflate(true)
        .build()
        .map_err(|e| format!("创建图片下载客户端失败：{e}"))?;
    let _ = CLIENT.set(client.clone());
    Ok(client)
}

/// Download a single article image with a browser User-Agent and the article
/// page as Referer, store it in `images/`, and return its `dews-img` URL.
/// Called on demand when the WebView reports an image failed to load (hotlink
/// protection / ATS). Kept separate from rendering so opening an article is
/// always instant and no base64 payload ever crosses IPC.
#[tauri::command]
pub async fn fetch_image_data(
    url: String,
    referer: Option<String>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let lowered = url.to_ascii_lowercase();
    if images::is_stored_image_url(&lowered) {
        return Err("本地图片无需修复".to_string());
    }
    let normalized = if lowered.starts_with("//") {
        format!("https:{url}")
    } else if lowered.starts_with("http://") {
        format!("https://{}", &url[7..])
    } else {
        url.clone()
    };
    if !(normalized.to_ascii_lowercase().starts_with("https://")
        || normalized.to_ascii_lowercase().starts_with("http://"))
    {
        return Err("不支持的图片地址".to_string());
    }
    // Cache hit: no network, no wait.
    if let Ok(mut cache) = image_fix_cache().lock() {
        if let Some(local_url) = cache.get(&normalized) {
            return Ok(local_url);
        }
    }
    let client = browser_image_client()?;
    let ref_header = referer
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "https://localhost/".to_string());
    let local_url = images::download_image_ref(
        &client,
        &normalized,
        &ref_header,
        state.store.images_dir(),
    )
    .await
    .ok_or_else(|| "图片下载失败".to_string())?;
    if let Ok(mut cache) = image_fix_cache().lock() {
        cache.insert(normalized, local_url.clone());
    }
    Ok(local_url)
}

/// Serve a content-addressed image from `images/` through the `dews-img`
/// custom scheme registered in `lib.rs`.
pub fn serve_stored_image(state: &AppState, uri: &str) -> tauri::http::Response<Vec<u8>> {
    let path = uri.split('?').next().unwrap_or(uri);
    let key = path.rsplit('/').next().unwrap_or("");
    let not_found = || {
        tauri::http::Response::builder()
            .status(404)
            .body(Vec::new())
            .unwrap()
    };
    let Some((file, mime)) = images::stored_image_path(state.store.images_dir(), key) else {
        return not_found();
    };
    let Ok(bytes) = std::fs::read(&file) else {
        return not_found();
    };
    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Cache-Control", "public, max-age=31536000, immutable")
        .header("Access-Control-Allow-Origin", "*")
        .body(bytes)
        .unwrap()
}

fn favicon_cache() -> &'static Mutex<HashMap<String, Option<String>>> {
    static CACHE: std::sync::OnceLock<Mutex<HashMap<String, Option<String>>>> =
        std::sync::OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn favicon_link_re() -> &'static regex::Regex {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"(?is)<link\b[^>]*>").unwrap())
}

fn favicon_attr(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(r#"(?i)\b{name}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#);
    let re = regex::Regex::new(&pattern).ok()?;
    let caps = re.captures(tag)?;
    let raw = caps
        .get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))?
        .as_str();
    Some(
        raw.replace("&amp;", "&")
            .replace("&#038;", "&")
            .replace("&quot;", "\"")
            .trim()
            .to_string(),
    )
}

/// Resolve a URL to HTTPS so the WebView can use a data URL safely.
fn https_url(url: url::Url) -> Option<String> {
    match url.scheme() {
        "https" => Some(url.to_string()),
        "http" => {
            let raw = url.to_string();
            Some(format!("https://{}", &raw[7..]))
        }
        _ => None,
    }
}

fn favicon_candidates(html: &str, base: &url::Url) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in favicon_link_re().find_iter(html) {
        let tag = found.as_str();
        let is_icon = favicon_attr(tag, "rel")
            .map(|rel| {
                rel.split_whitespace().any(|part| {
                    matches!(
                        part.to_ascii_lowercase().as_str(),
                        "icon" | "shortcut" | "apple-touch-icon"
                    )
                })
            })
            .unwrap_or(false);
        if !is_icon {
            continue;
        }
        if let Some(href) = favicon_attr(tag, "href") {
            if let Ok(abs) = base.join(&href) {
                if let Some(url) = https_url(abs) {
                    if !out.contains(&url) {
                        out.push(url);
                    }
                }
            }
        }
        if out.len() >= 4 {
            break;
        }
    }
    for path in ["/favicon.ico", "/favicon.png", "/apple-touch-icon.png"] {
        if let Ok(abs) = base.join(path) {
            if let Some(url) = https_url(abs) {
                if !out.contains(&url) {
                    out.push(url);
                }
            }
        }
    }
    out
}

async fn fetch_favicon_inner(
    client: &reqwest::Client,
    origin: &str,
    images_dir: &std::path::Path,
) -> Option<String> {
    let base = url::Url::parse(&format!("{origin}/")).ok()?;
    let response = client
        .get(base.clone())
        .header(reqwest::header::ACCEPT, "text/html,application/xhtml+xml")
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?;
    let bytes = http_limit::read_limited_bytes(response, MAX_FAVICON_PAGE)
        .await
        .ok()?;
    let html = String::from_utf8_lossy(&bytes);
    let candidates = favicon_candidates(&html, &base);
    for url in candidates {
        if let Some(local_url) = images::download_image_ref(client, &url, origin, images_dir).await
        {
            return Some(local_url);
        }
    }
    None
}

/// Resolve a feed's icon from the site's declared <link rel="icon"> rather
/// than assuming /favicon.ico. Returns a local `dews-img` URL so WKWebView
/// never fetches a plain-HTTP or hotlink-protected icon itself.
#[tauri::command]
pub async fn fetch_favicon(
    origin: String,
    state: State<'_, AppState>,
) -> Result<String, String> {
    let parsed = url::Url::parse(&origin).map_err(|e| format!("无效的站点地址：{e}"))?;
    let secure = https_url(parsed).ok_or_else(|| "不支持的站点地址".to_string())?;
    let base = secure.trim_end_matches('/').to_string();
    if let Ok(cache) = favicon_cache().lock() {
        if let Some(cached) = cache.get(&base) {
            return cached.clone().ok_or_else(|| "未找到站点图标".to_string());
        }
    }
    let client = browser_image_client()?;
    let found = tokio::time::timeout(
        Duration::from_secs(9),
        fetch_favicon_inner(&client, &base, state.store.images_dir()),
    )
    .await
    .ok()
    .flatten();
    if let Ok(mut cache) = favicon_cache().lock() {
        if cache.len() >= 512 {
            cache.clear();
        }
        cache.insert(base, found.clone());
    }
    found.ok_or_else(|| "未找到站点图标".to_string())
}

/// Fetch the original web page for an article and extract its full text.
/// The result replaces `content_html` and is rendered with the reading-pane
/// CSS so the UI can show it immediately. Only http(s) links are followed.
#[tauri::command]
pub async fn fetch_full_text(
    id: String,
    settings_override: Option<AppSettings>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    // Snapshot everything needed under the lock, then release before awaiting.
    let (link, settings_dark, font_size, reading_font, reading_style) = {
        let data = state.lock()?;
        let article = data
            .articles
            .iter()
            .find(|a| a.id == id)
            .ok_or_else(|| "找不到这篇文章".to_string())?;
        let force_gallery = article_gallery_override(&data, article);
        let link = article
            .link
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "这篇文章没有原文链接，无法获取全文".to_string())?
            .to_string();
        if !(link.to_ascii_lowercase().starts_with("http://")
            || link.to_ascii_lowercase().starts_with("https://"))
        {
            return Err("原文链接不是有效的 http(s) 地址".to_string());
        }
        let s = settings_override.as_ref().unwrap_or(&data.settings);
        (
            link,
            s.dark_theme,
            s.font_size,
            s.reading_font_family.clone(),
            article_html::ReadingStyle {
                margin_px: s.reading_margin,
                line_height: s.reading_line_height,
                indent_chars: s.reading_indent,
                toc: article_html::TocMode::from_setting(&s.toc_mode),
                gallery_columns: s.gallery_columns,
                force_gallery,
            },
        )
    };

    let client = http_client()?;
    // Some sites require a Referer even for the article page itself; use its
    // site root rather than a self-referential URL.
    let page_referer = reqwest::Url::parse(&link)
        .ok()
        .map(|u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or("")))
        .unwrap_or_else(|| link.clone());
    let response = client
        .get(&link)
        .header(reqwest::header::REFERER, &page_referer)
        .header(
            reqwest::header::ACCEPT_LANGUAGE,
            "zh-CN,zh;q=0.9,en;q=0.8",
        )
        .send()
        .await
        .map_err(|e| format!("获取原文失败：{e}"))?;
    if !response.status().is_success() {
        return Err(format!("获取原文失败：服务器返回 {}", response.status().as_u16()));
    }
    let charset = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = http_limit::read_limited_bytes(response, MAX_HTML_RESPONSE)
        .await
        .map_err(|e| format!("读取原文失败：{e}"))?;
    let page = fulltext::decode_html(&bytes, charset.as_deref());
    let extracted = fulltext::extract(&page);
    if extracted.trim().is_empty() {
        return Err("未能从原文中提取到正文（页面可能需要登录或由脚本渲染）".to_string());
    }
    // Download in-article images with the article URL as Referer, then inline
    // them so the reading pane can show them without hotlink checks.
    let body = images::embed_images(&client, &link, &extracted, state.store.images_dir()).await;
    let text = html::to_text(Some(&body), 400_000);

    // Persist the extracted body as its own file so subsequent reads don't
    // refetch, without loading it into the metadata AppData.
    {
        let mut stored = state.body_for(&id).unwrap_or_default();
        stored.content_html = Some(body.clone());
        stored.content_text = Some(text);
        state.save_body(&id, &stored)?;
    }

    let mut page_html = article_html::render(
        Some(&body),
        Some(&link),
        settings_dark,
        font_size,
        Some(&reading_font),
        reading_style,
    );
    if page_html.contains("</body>") {
        page_html = page_html.replacen("</body>", &format!("{EXTERNAL_LINK_SCRIPT}</body>"), 1);
    } else {
        page_html.push_str(EXTERNAL_LINK_SCRIPT);
    }
    Ok(page_html)
}

/// Merge a click into the pending queue. Last write wins for each field.
fn queue_pending_mark(data: &mut AppData, article_id: &str, read: Option<bool>, starred: Option<bool>) {
    let now = chrono::Utc::now().timestamp_millis();
    if let Some(pending) = data
        .pending_marks
        .iter_mut()
        .find(|p| p.article_id == article_id)
    {
        if read.is_some() {
            pending.read = read;
        }
        if starred.is_some() {
            pending.starred = starred;
        }
        pending.updated_at = now;
    } else {
        data.pending_marks.push(PendingMark {
            article_id: article_id.to_string(),
            read,
            starred,
            updated_at: now,
        });
    }
}

fn remove_processed_pending(data: &mut AppData, processed: &[PendingMark]) {
    data.pending_marks.retain(|pending| {
        !processed.iter().any(|done| {
            done.article_id == pending.article_id
                && done.read == pending.read
                && done.starred == pending.starred
                && done.updated_at == pending.updated_at
        })
    });
}

/// Push queued local marks for one account. Failures leave the queue intact
/// and are reported through the normal sync summary instead of a toast per
/// article click.
async fn flush_pending_for_account(state: &AppState, account: &Account) -> Result<(), String> {
    if account.kind == AccountKind::Local || !state.remote_ready(account.id) {
        return Ok(());
    }
    // One O(n + m) snapshot replaces the old nested scan of every pending
    // mark against every article while holding the AppData lock.
    let (pending, remote_by_id): (Vec<PendingMark>, HashMap<String, String>) = {
        let data = state.lock()?;
        let remote_by_id: HashMap<String, String> = data
            .articles
            .iter()
            .filter(|a| a.account_id == account.id && !a.remote_id.is_empty())
            .map(|a| (a.id.clone(), a.remote_id.clone()))
            .collect();
        let pending = data
            .pending_marks
            .iter()
            .filter(|p| remote_by_id.contains_key(&p.article_id))
            .cloned()
            .collect();
        (pending, remote_by_id)
    };
    if pending.is_empty() {
        return Ok(());
    }

    let outcome: Result<(), String> = async {
        let mut client =
            GoogleReaderClient::with_timeout(account.clone(), Duration::from_secs(12))?;
        let mut groups: HashMap<(Option<bool>, Option<bool>), Vec<String>> = HashMap::new();
        let mut processed = Vec::new();
        for item in pending {
            let Some(remote_id) = remote_by_id.get(&item.article_id) else {
                continue;
            };
            groups
                .entry((item.read, item.starred))
                .or_default()
                .push(remote_id.clone());
            processed.push(item);
        }
        for ((read, starred), ids) in groups {
            if let Some(value) = read {
                client
                    .mark_many(
                        &ids,
                        value.then_some(greader::READ_TAG),
                        (!value).then_some(greader::READ_TAG),
                    )
                    .await
                    .map_err(|e| format!("同步已读状态失败：{e}"))?;
            }
            if let Some(value) = starred {
                client
                    .mark_many(
                        &ids,
                        value.then_some(greader::STARRED_TAG),
                        (!value).then_some(greader::STARRED_TAG),
                    )
                    .await
                    .map_err(|e| format!("同步星标状态失败：{e}"))?;
            }
        }
        if !processed.is_empty() {
            let mut data = state.lock()?;
            remove_processed_pending(&mut data, &processed);
            state.persist(&data)?;
        }
        Ok(())
    }
    .await;

    match outcome {
        Ok(()) => {
            state.note_remote_success(account.id);
            Ok(())
        }
        Err(e) => {
            // Do not retry a dead server on every star click. The queued mark
            // is retried by the next sync once the cooldown expires.
            state.note_remote_failure(account.id);
            Err(e)
        }
    }
}

fn pending_subscription_ids(data: &AppData, account_id: i32) -> HashSet<String> {
    data.pending_subscriptions
        .iter()
        .filter(|p| p.account_id == account_id)
        .map(|p| p.feed_id.clone())
        .collect()
}

/// Push queued remote unsubscribes. The entry leaves the queue before the
/// request, so a slow server cannot start a second attempt, and it goes back
/// into the queue when the call fails.
async fn flush_pending_unsubscribes_for_account(
    state: &AppState,
    account: &Account,
) -> Result<(), String> {
    if account.kind == AccountKind::Local || !state.remote_ready(account.id) {
        return Ok(());
    }
    let pending: Vec<PendingUnsubscribe> = {
        let data = state.lock()?;
        data.pending_unsubscribes
            .iter()
            .filter(|p| p.account_id == account.id)
            .cloned()
            .collect()
    };
    if pending.is_empty() {
        return Ok(());
    }

    let outcome: Result<(), String> = async {
        let mut client =
            GoogleReaderClient::with_timeout(account.clone(), Duration::from_secs(12))?;
        let mut errors: Vec<String> = Vec::new();
        for item in pending {
            {
                let mut data = state.lock()?;
                data.pending_unsubscribes.retain(|p| {
                    !(p.account_id == item.account_id && p.stream_id == item.stream_id)
                });
                state.persist(&data)?;
            }
            if let Err(e) = client.unsubscribe(&item.stream_id).await {
                {
                    let mut data = state.lock()?;
                    let known = data.pending_unsubscribes.iter().any(|p| {
                        p.account_id == item.account_id && p.stream_id == item.stream_id
                    });
                    if !known {
                        data.pending_unsubscribes.push(item.clone());
                    }
                    state.persist(&data)?;
                }
                errors.push(format!("退订 {} 失败：{e}", item.feed_title));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
    .await;

    match outcome {
        Ok(()) => {
            state.note_remote_success(account.id);
            Ok(())
        }
        Err(e) => {
            state.note_remote_failure(account.id);
            Err(e)
        }
    }
}

/// True when any remote account has queued writes waiting to be pushed.
/// Lets the background loop sleep longer when the queues are empty.
pub fn has_pending_remote_work(state: &AppState) -> bool {
    let Ok(data) = state.lock() else {
        return false;
    };
    !data.pending_marks.is_empty()
        || !data.pending_unsubscribes.is_empty()
        || !data.pending_subscriptions.is_empty()
        || !data.pending_feed_edits.is_empty()
}

struct PumpGuard<'a>(&'a AtomicBool);

impl Drop for PumpGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Background pump for all four remote write queues. The UI applies every
/// change locally and returns immediately; a failed request leaves its entry
/// queued for the next tick. `pump_running` prevents concurrent re-entry if
/// a flush takes longer than the loop interval.
pub async fn pump_remote_queue(state: &AppState) {
    if state
        .pump_running
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let _guard = PumpGuard(&state.pump_running);
    if !has_pending_remote_work(state) {
        return;
    }
    let accounts: Vec<Account> = {
        let data = match state.lock() {
            Ok(data) => data,
            Err(_) => return,
        };
        data.accounts.clone()
    };
    for account in accounts {
        if account.kind == AccountKind::Local {
            continue;
        }
        // Same order as sync_subscriptions_inner: add/edit subscriptions
        // before pushing marks or unsubscribes that reference them.
        if let Err(e) = flush_pending_subscriptions_for_account(state, &account).await {
            eprintln!("后台推送新增订阅失败：{e}");
        }
        if let Err(e) = flush_pending_feed_edits_for_account(state, &account).await {
            eprintln!("后台推送订阅修改失败：{e}");
        }
        if let Err(e) = flush_pending_unsubscribes_for_account(state, &account).await {
            eprintln!("后台推送退订失败：{e}");
        }
        if let Err(e) = flush_pending_for_account(state, &account).await {
            eprintln!("后台推送阅读状态失败：{e}");
        }
    }
}

/// Category label to write to a FreshRSS / Google Reader server. Local groups
/// are private to the local account and must never be pushed remotely.
fn category_label_for(
    data: &AppData,
    account: &Account,
    group_id: Option<&str>,
) -> Option<String> {
    if account.kind == AccountKind::Local {
        return None;
    }
    let group_id = group_id?;
    data.groups
        .iter()
        .find(|g| g.id == group_id && g.account_id == account.id)
        .map(|g| g.name.trim().to_string())
        .filter(|name| !name.is_empty())
}

/// Push locally added subscriptions to a remote account. One queue entry that
/// fails does not block the others; the failed entry stays queued for the next
/// sync, and its local feed is protected from server-side cleanup.
async fn flush_pending_subscriptions_for_account(
    state: &AppState,
    account: &Account,
) -> Result<(), String> {
    if account.kind == AccountKind::Local || !state.remote_ready(account.id) {
        return Ok(());
    }
    let pending: Vec<PendingSubscription> = {
        let data = state.lock()?;
        data.pending_subscriptions
            .iter()
            .filter(|p| p.account_id == account.id)
            .cloned()
            .collect()
    };
    if pending.is_empty() {
        return Ok(());
    }

    let outcome: Result<(), String> = async {
        let mut client =
            GoogleReaderClient::with_timeout(account.clone(), Duration::from_secs(12))?;
        let mut processed: Vec<PendingSubscription> = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        for item in pending {
            let one: Result<(), String> = async {
                let still_local = {
                    let data = state.lock()?;
                    data.feeds.iter().any(|f| f.id == item.feed_id)
                };
                if !still_local {
                    // The feed was deleted locally before the push happened.
                    return Ok(());
                }
                let stream_id = client
                    .subscribe(&item.url)
                    .await?
                    .filter(|id| !id.is_empty())
                    .ok_or_else(|| "服务器未返回订阅 ID".to_string())?;
                if let Some(label) = item.category_label.as_deref() {
                    client.set_subscription_category(&stream_id, label).await?;
                }
                let mut data = state.lock()?;
                if let Some(feed) = data.feeds.iter_mut().find(|f| f.id == item.feed_id) {
                    feed.remote_id = stream_id;
                }
                Ok(())
            }
            .await;
            match one {
                Ok(()) => processed.push(item),
                Err(e) => errors.push(format!("{}：{e}", item.url)),
            }
        }
        if !processed.is_empty() {
            let mut data = state.lock()?;
            data.pending_subscriptions.retain(|p| {
                !processed.iter().any(|done| {
                    done.feed_id == p.feed_id
                        && done.url == p.url
                        && done.category_label == p.category_label
                })
            });
            state.persist(&data)?;
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
    .await;

    match outcome {
        Ok(()) => {
            state.note_remote_success(account.id);
            Ok(())
        }
        Err(e) => {
            state.note_remote_failure(account.id);
            Err(e)
        }
    }
}

/// Queue (or merge into) a pending edit for an existing remote subscription.
fn queue_pending_feed_edit(
    data: &mut AppData,
    account: &Account,
    feed_id: &str,
    remote_id: &str,
    title: Option<String>,
    url: Option<String>,
    category_label: Option<String>,
) {
    if account.kind == AccountKind::Local || remote_id.is_empty() {
        return;
    }
    if title.is_none() && url.is_none() && category_label.is_none() {
        return;
    }
    if let Some(existing) = data
        .pending_feed_edits
        .iter_mut()
        .find(|p| p.feed_id == feed_id && p.account_id == account.id)
    {
        if title.is_some() {
            existing.title = title;
        }
        if url.is_some() {
            existing.url = url;
        }
        if category_label.is_some() {
            existing.category_label = category_label;
        }
    } else {
        data.pending_feed_edits.push(PendingFeedEdit {
            feed_id: feed_id.to_string(),
            account_id: account.id,
            remote_id: remote_id.to_string(),
            title,
            url,
            category_label,
        });
    }
}

/// Category label to push when the user explicitly changes a subscription's
/// category. `Some("")` clears the assignment (FreshRSS default category).
fn remote_category_for(
    data: &AppData,
    account: &Account,
    group_id: Option<&str>,
) -> Option<String> {
    match group_id {
        None => None,
        Some("") => Some(String::new()),
        Some(gid) => category_label_for(data, account, Some(gid)),
    }
}

/// Push queued edits of existing remote subscriptions. Called before the
/// subscription list is fetched so the server response immediately reflects
/// the changes and does not overwrite them with stale values.
async fn flush_pending_feed_edits_for_account(
    state: &AppState,
    account: &Account,
) -> Result<(), String> {
    if account.kind == AccountKind::Local || !state.remote_ready(account.id) {
        return Ok(());
    }
    let pending: Vec<PendingFeedEdit> = {
        let data = state.lock()?;
        data.pending_feed_edits
            .iter()
            .filter(|p| p.account_id == account.id)
            .cloned()
            .collect()
    };
    if pending.is_empty() {
        return Ok(());
    }

    let outcome: Result<(), String> = async {
        let mut client =
            GoogleReaderClient::with_timeout(account.clone(), Duration::from_secs(12))?;
        let mut errors: Vec<String> = Vec::new();
        for item in pending {
            let one: Result<(), String> = async {
                let feed = {
                    let data = state.lock()?;
                    data.feeds.iter().find(|f| f.id == item.feed_id).cloned()
                };
                let Some(feed) = feed else { return Ok(()); };
                if feed.account_id != account.id {
                    return Ok(());
                }

                // The GReader API cannot change a feed URL in place. Subscribe
                // to the new address first (so a duplicate/invalid URL fails
                // without deleting the old feed), then remove the old stream.
                if let Some(new_url) = item.url.as_deref() {
                    let new_url = new_url.trim();
                    if !new_url.is_empty() && new_url != feed.url {
                        let new_stream = client
                            .subscribe(new_url)
                            .await?
                            .filter(|id| !id.is_empty())
                            .ok_or_else(|| "服务器未返回新的订阅 ID".to_string())?;
                        let title = item.title.as_deref().unwrap_or(feed.title.as_str());
                        client
                            .edit_subscription(
                                &new_stream,
                                Some(title),
                                item.category_label.as_deref(),
                            )
                            .await?;
                        // Point the local feed at the new stream before
                        // unsubscribing: if the unsubscribe call fails, a retry
                        // will not call quickadd again on an existing URL.
                        {
                            let mut data = state.lock()?;
                            if let Some(f) = data.feeds.iter_mut().find(|f| f.id == item.feed_id) {
                                f.remote_id = new_stream;
                                f.url = new_url.to_string();
                                f.etag = None;
                                f.last_modified = None;
                                f.last_synced = None;
                                f.last_full_sync = None;
                                f.failure_count = 0;
                            }
                            data.pending_feed_edits.retain(|p| {
                                !(p.feed_id == item.feed_id && p.account_id == item.account_id)
                            });
                            state.persist(&data)?;
                        }
                        client.unsubscribe(&item.remote_id).await?;
                        return Ok(());
                    }
                }

                client
                    .edit_subscription(
                        &item.remote_id,
                        item.title.as_deref(),
                        item.category_label.as_deref(),
                    )
                    .await?;
                let mut data = state.lock()?;
                data.pending_feed_edits.retain(|p| {
                    !(p.feed_id == item.feed_id && p.account_id == item.account_id)
                });
                state.persist(&data)
            }
            .await;
            if let Err(e) = one {
                errors.push(format!(
                    "编辑 {} 失败：{e}",
                    item.title.as_deref().unwrap_or(item.remote_id.as_str())
                ));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("；"))
        }
    }
    .await;

    match outcome {
        Ok(()) => {
            state.note_remote_success(account.id);
            Ok(())
        }
        Err(e) => {
            state.note_remote_failure(account.id);
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn mark_article(
    id: String,
    read: Option<bool>,
    starred: Option<bool>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    {
        let mut data = state.lock()?;
        // Copy scalar fields first so the mutable borrow of `article` ends
        // before we borrow `data.accounts` immutably below.
        let (account_id, remote_id) = {
            let article = data
                .articles
                .iter_mut()
                .find(|a| a.id == id)
                .ok_or_else(|| "找不到这篇文章".to_string())?;
            if let Some(value) = read {
                article.is_read = value;
            }
            if let Some(value) = starred {
                article.is_starred = value;
            }
            (article.account_id, article.remote_id.clone())
        };
        let is_remote = data
            .accounts
            .iter()
            .find(|a| a.id == account_id)
            .is_some_and(|a| a.kind != AccountKind::Local)
            && !remote_id.is_empty();
        if is_remote {
            queue_pending_mark(&mut data, &id, read, starred);
        }
        state.persist(&data)?;
    }
    // The server copy is pushed by the background pump, so a click feels
    // instant even when the remote is slow or unreachable.
    Ok(())
}

#[derive(Debug, Clone, Serialize)]
pub struct MarkReadReport {
    pub marked: usize,
    /// Marks that could not be pushed yet and will be retried on next sync.
    pub pending: usize,
}

/// Mark a whole visible list as read with one disk write and one queued batch
/// per remote account. Remote failures stay in `pending_marks`; the UI does not
/// receive an error toast for them.
#[tauri::command]
pub async fn mark_articles_read(
    ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<MarkReadReport, String> {
    if ids.is_empty() {
        return Ok(MarkReadReport { marked: 0, pending: 0 });
    }
    let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let (marked, _account_ids, _accounts) = {
        let mut data = state.lock()?;
        let remote_accounts: HashMap<i32, AccountKind> = data
            .accounts
            .iter()
            .map(|a| (a.id, a.kind))
            .collect();
        let mut marked = 0usize;
        let mut queued_ids = Vec::new();
        let mut account_ids = HashSet::new();
        for article in data.articles.iter_mut() {
            if article.is_read || !wanted.contains(article.id.as_str()) {
                continue;
            }
            article.is_read = true;
            marked += 1;
            let is_remote = remote_accounts
                .get(&article.account_id)
                .is_some_and(|kind| *kind != AccountKind::Local)
                && !article.remote_id.is_empty();
            if is_remote {
                queued_ids.push(article.id.clone());
                account_ids.insert(article.account_id);
            }
        }
        for id in &queued_ids {
            queue_pending_mark(&mut data, id, Some(true), None);
        }
        if marked > 0 {
            state.persist(&data)?;
        }
        (marked, account_ids, data.accounts.clone())
    };

    // The queued marks are pushed by the background pump; the UI already
    // shows the articles as read.
    let pending = {
        let data = state.lock()?;
        data.pending_marks
            .iter()
            .filter(|p| wanted.contains(p.article_id.as_str()))
            .count()
    };
    Ok(MarkReadReport { marked, pending })
}

// ---------------------------------------------------------------------------
// Feeds / synchronization
// ---------------------------------------------------------------------------

fn http_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .user_agent("dews/1.0 (+desktop RSS reader)")
        .timeout(std::time::Duration::from_secs(30))
        .gzip(true)
        .deflate(true)
        .build()
        .map_err(|e| e.to_string())
}

enum FeedFetch {
    NotModified,
    Updated {
        parsed: ParsedFeed,
        etag: Option<String>,
        last_modified: Option<String>,
    },
}

/// Conditional GET for RSS/Atom. A 304 response means the feed has not
/// changed since the last sync, so we skip parsing and article upserts.
async fn fetch_rss_conditional(
    client: &reqwest::Client,
    url: &str,
    etag: Option<&str>,
    last_modified: Option<&str>,
) -> Result<FeedFetch, String> {
    let mut request = client.get(url);
    if let Some(tag) = etag.filter(|s| !s.trim().is_empty()) {
        request = request.header(reqwest::header::IF_NONE_MATCH, tag);
    }
    if let Some(date) = last_modified.filter(|s| !s.trim().is_empty()) {
        request = request.header(reqwest::header::IF_MODIFIED_SINCE, date);
    }
    let response = request
        .send()
        .await
        .map_err(|e| format!("请求订阅源失败：{e}"))?
        .error_for_status()
        .map_err(|e| format!("订阅源返回错误：{e}"))?;
    if response.status().as_u16() == 304 {
        return Ok(FeedFetch::NotModified);
    }
    let etag = response
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let last_modified = response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let body = http_limit::read_limited_text(response, MAX_HTML_RESPONSE).await?;
    Ok(FeedFetch::Updated {
        parsed: rss::parse(&body, Some(url))?,
        etag,
        last_modified,
    })
}

async fn fetch_rss(client: &reqwest::Client, url: &str) -> Result<ParsedFeed, String> {
    match fetch_rss_conditional(client, url, None, None).await? {
        FeedFetch::Updated { parsed, .. } => Ok(parsed),
        FeedFetch::NotModified => Err("订阅源未发生变化，但没有可解析的内容。".to_string()),
    }
}

fn article_from_parsed(
    account_id: i32,
    feed: &Feed,
    item: &rss::ParsedArticle,
) -> Article {
    let text = html::to_text(item.summary_html.as_deref(), 200_000);
    let id = format!("local{}:{}", feed.id, item.id);
    Article {
        id,
        account_id,
        feed_id: feed.id.clone(),
        remote_id: item.id.clone(),
        title: item.title.clone(),
        author: item.author.clone(),
        link: item.link.clone(),
        published: item.published,
        summary_html: item.summary_html.clone(),
        content_html: item.summary_html.clone(),
        content_text: Some(text),
        is_read: false,
        is_starred: false,
        is_archived: false,
        snippet: Some(html::snippet(item.summary_html.as_deref(), 240)),
        thumbnail_url: item.thumbnail_url.clone(),
        gallery_override: None,
    }
}

fn article_from_greader(account_id: i32, feed_id: &str, item: &GReaderItem) -> Article {
    let id = format!("gr{}:{}", account_id, item.id);
    let text = html::to_text(item.summary_html.as_deref(), 200_000);
    Article {
        id,
        account_id,
        feed_id: feed_id.to_string(),
        remote_id: item.id.clone(),
        title: item.title.clone(),
        author: item.author.clone(),
        link: item.link.clone(),
        published: item.published,
        summary_html: item.summary_html.clone(),
        content_html: item.summary_html.clone(),
        content_text: Some(text),
        is_read: item.is_read,
        is_starred: item.is_starred,
        is_archived: false,
        snippet: Some(html::snippet(item.summary_html.as_deref(), 240)),
        thumbnail_url: item.thumbnail_url.clone(),
        gallery_override: None,
    }
}

/// Insert or update while preserving the user's local read/starred/archived state.
fn upsert_article(data: &mut AppData, article: Article) -> bool {
    if let Some(existing) = data.articles.iter_mut().find(|a| a.id == article.id) {
        let (read, starred, archived) =
            (existing.is_read, existing.is_starred, existing.is_archived);
        *existing = article;
        existing.is_read = read;
        existing.is_starred = starred;
        existing.is_archived = archived;
        false
    } else {
        data.articles.push(article);
        true
    }
}

/// Hard ceiling for one full server pass. 1000 keeps the first sync of a
/// large FreshRSS feed bounded; reaching the cap leaves `complete = false`,
/// so no local article is deleted — the conservative behaviour is intentional.
const MAX_ARTICLES_PER_FEED: usize = 1000;
/// Re-fetch 24 hours of extra history on incremental syncs so backfilled /
/// late-published articles are not missed.
const INCREMENTAL_OVERLAP_SECS: i64 = 86400;
/// Incremental syncs never delete articles. Do one full server reconciliation
/// per day so read/star changes made on older items still converge.
const FULL_RECONCILE_HOURS: i64 = 24;
const MAX_INCREMENTAL_PER_FEED: usize = 1000;

/// Decide whether a feed needs a full reconciliation pass. Two conditions
/// force it: the feed has never had an article pass (`last_synced == None`),
/// or it has never completed a full pass / the last one is older than the
/// reconcile interval (`last_full_sync` missing or stale). Keeping this as a
/// pure function makes the first-install behaviour directly testable.
fn needs_full_sync(
    last_synced: Option<&str>,
    last_full_sync: Option<&str>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    let parse = |value: Option<&str>| {
        value
            .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&chrono::Utc))
    };
    let never_synced = parse(last_synced).is_none();
    let full_due = parse(last_full_sync)
        .map(|last| now.signed_duration_since(last) >= chrono::Duration::hours(FULL_RECONCILE_HOURS))
        .unwrap_or(true);
    never_synced || full_due
}

/// Insert or update from the server: the server's read/starred flags normally
/// win. Articles with an unsent local mark keep that flag, and local-only
/// archiving is always preserved because Google Reader has no archive bit.
fn upsert_article_synced(
    data: &mut AppData,
    article: Article,
    pending_ids: Option<&HashSet<String>>,
) -> bool {
    if let Some(existing) = data.articles.iter_mut().find(|a| a.id == article.id) {
        let archived = existing.is_archived;
        let keep_local = pending_ids.is_some_and(|ids| ids.contains(&article.id));
        let read = existing.is_read;
        let starred = existing.is_starred;
        *existing = article;
        existing.is_archived = archived;
        if keep_local {
            existing.is_read = read;
            existing.is_starred = starred;
        }
        false
    } else {
        data.articles.push(article);
        true
    }
}

/// Read/starred flags per article id for one feed. Diffing a snapshot taken
/// before a sync pass against the state afterwards yields exactly the rows the
/// UI must replace, without shipping the whole feed over IPC.
fn flag_snapshot(data: &AppData, feed_id: &str) -> HashMap<String, (bool, bool)> {
    data.articles
        .iter()
        .filter(|a| a.feed_id == feed_id)
        .map(|a| (a.id.clone(), (a.is_read, a.is_starred)))
        .collect()
}

/// Append the rows that were inserted or whose flags moved since `before`.
fn collect_changes(
    data: &AppData,
    feed_id: &str,
    before: &HashMap<String, (bool, bool)>,
    out: &mut Vec<ArticleView>,
) {
    for a in data.articles.iter().filter(|a| a.feed_id == feed_id) {
        let changed = match before.get(&a.id) {
            Some(flags) => *flags != (a.is_read, a.is_starred),
            None => true,
        };
        if changed {
            out.push(article_view(a));
        }
    }
}

/// Phase 1: refresh the subscription tree (groups + feeds) from every active
/// account. The UI refreshes the left pane immediately after this completes.
async fn sync_subscriptions_inner(state: &AppState) -> Result<SyncPlan, String> {
    let accounts: Vec<Account> = state
        .lock()?
        .accounts
        .iter()
        .filter(|a| a.is_active)
        .cloned()
        .collect();
    let mut plan = SyncPlan {
        feeds: Vec::new(),
        errors: Vec::new(),
        message: String::new(),
    };

    for account in accounts {
        if account.kind == AccountKind::Local {
            let local: Vec<SyncFeedInfo> = state
                .lock()?
                .feeds
                .iter()
                .filter(|f| f.account_id == account.id)
                .map(|f| SyncFeedInfo {
                    id: f.id.clone(),
                    title: f.title.clone(),
                    account_name: account.name.clone(),
                })
                .collect();
            plan.feeds.extend(local);
            continue;
        }

        // Push locally added subscriptions first so the server list below is
        // authoritative and does not delete feeds the user just added offline.
        if let Err(e) = flush_pending_subscriptions_for_account(state, &account).await {
            plan.errors.push(format!("{}：待推送订阅失败：{e}", account.name));
        }
        if let Err(e) = flush_pending_feed_edits_for_account(state, &account).await {
            plan.errors.push(format!("{}：待推送订阅修改失败：{e}", account.name));
        }
        // Push any locally queued read/star changes. If the remote is
        // unavailable, report it once here instead of on every article click.
        if let Err(e) = flush_pending_for_account(state, &account).await {
            plan.errors.push(format!("{}：待同步阅读状态推送失败：{e}", account.name));
        }

        let mut client = match GoogleReaderClient::new(account.clone()) {
            Ok(c) => c,
            Err(e) => {
                plan.errors.push(format!("{}：{e}", account.name));
                continue;
            }
        };
        let subscriptions = match client.get_subscriptions().await {
            Ok(s) => s,
            Err(e) => {
                plan.errors.push(format!("{}：{e}", account.name));
                continue;
            }
        };

        let removed_bodies = {
            let mut data = state.lock()?;
            // Every category reported by the server becomes a group.
            for sub in &subscriptions {
                if let Some(category) =
                    sub.category_label.as_ref().filter(|c| !c.trim().is_empty())
                {
                    let group_id = format!("gr{}:{}", account.id, category);
                    if let Some(group) = data.groups.iter_mut().find(|g| g.id == group_id) {
                        group.name = category.clone();
                        group.account_id = account.id;
                    } else {
                        data.groups.push(crate::data::model::FeedGroup {
                            id: group_id,
                            account_id: account.id,
                            name: category.clone(),
                        });
                    }
                }
            }
            // Subscriptions that were deleted locally but whose remote
            // unsubscribe has not landed yet must not come back from the
            // server list.
            let pending_unsub: HashSet<String> = data
                .pending_unsubscribes
                .iter()
                .filter(|p| p.account_id == account.id)
                .map(|p| p.stream_id.clone())
                .collect();
            // Update existing feeds in place, including their group assignment.
            for sub in &subscriptions {
                if pending_unsub.contains(&sub.stream_id) {
                    continue;
                }
                let id = format!("gr{}:{}", account.id, sub.stream_id);
                let group_id = sub
                    .category_label
                    .as_ref()
                    .filter(|c| !c.trim().is_empty())
                    .map(|c| format!("gr{}:{}", account.id, c));
                let website = if sub.website.is_empty() {
                    None
                } else {
                    Some(sub.website.clone())
                };
                // A feed added locally keeps its id and articles until the
                // subscription is pushed; after the push it is recognized by
                // its freshly assigned remote id and updated in place.
                let existing = data.feeds.iter().position(|f| {
                    f.id == id
                        || (f.account_id == account.id
                            && !f.remote_id.is_empty()
                            && f.remote_id == sub.stream_id)
                });
                if let Some(pos) = existing {
                    let feed = &mut data.feeds[pos];
                    feed.title = sub.title.clone();
                    feed.url = if sub.feed_url.is_empty() {
                        sub.stream_id.clone()
                    } else {
                        sub.feed_url.clone()
                    };
                    feed.remote_id = sub.stream_id.clone();
                    feed.website = website;
                    feed.group_id = group_id;
                    // Do not touch last_synced here: this phase only refreshes
                    // the subscription tree, and stamping "now" would shrink
                    // the article phase's incremental window to the overlap.
                    feed.failure_count = 0;
                } else {
                    data.feeds.push(Feed {
                        id,
                        account_id: account.id,
                        remote_id: sub.stream_id.clone(),
                        title: sub.title.clone(),
                        url: if sub.feed_url.is_empty() {
                            sub.stream_id.clone()
                        } else {
                            sub.feed_url.clone()
                        },
                        website,
                        group_id,
                        // First discovery: no article pass has run yet. A full
                        // reconciliation is required on the first sync.
                        last_synced: None,
                        last_full_sync: None,
                        etag: None,
                        last_modified: None,
                        failure_count: 0,
                        gallery_disabled: false,
                    });
                }
            }
            // Remove feeds unsubscribed on the server, together with their
            // articles. Locally added feeds whose remote push failed stay put,
            // otherwise a transient outage would delete the user's new feed.
            let live_ids: HashSet<String> = subscriptions
                .iter()
                .map(|s| format!("gr{}:{}", account.id, s.stream_id))
                .collect();
            let pending_feeds = pending_subscription_ids(&data, account.id);
            let removed: Vec<String> = data
                .feeds
                .iter()
                .filter(|f| {
                    f.account_id == account.id
                        && !live_ids.contains(&f.id)
                        && !live_ids.contains(&format!("gr{}:{}", account.id, f.remote_id))
                        && !pending_feeds.contains(&f.id)
                })
                .map(|f| f.id.clone())
                .collect();
            data.feeds.retain(|f| !removed.contains(&f.id));
            let removed_bodies: Vec<String> = data
                .articles
                .iter()
                .filter(|a| removed.contains(&a.feed_id))
                .map(|a| a.id.clone())
                .collect();
            data.articles.retain(|a| !removed.contains(&a.feed_id));
            let live_articles: HashSet<String> =
                data.articles.iter().map(|a| a.id.clone()).collect();
            data.pending_marks
                .retain(|p| live_articles.contains(&p.article_id));
            // Drop groups left empty by the removal.
            let active_groups: std::collections::HashSet<String> =
                data.feeds.iter().filter_map(|f| f.group_id.clone()).collect();
            data.groups
                .retain(|g| g.account_id != account.id || active_groups.contains(&g.id));
            state.persist(&data)?;
            removed_bodies
        };
        if !removed_bodies.is_empty() {
            state.delete_bodies_batch(&removed_bodies);
        }

        let infos: Vec<SyncFeedInfo> = {
            let data = state.lock()?;
            data.feeds
                .iter()
                .filter(|f| f.account_id == account.id)
                .map(|f| SyncFeedInfo {
                    id: f.id.clone(),
                    title: f.title.clone(),
                    account_name: account.name.clone(),
                })
                .collect()
        };
        plan.feeds.extend(infos);
    }
    plan.message = if plan.errors.is_empty() {
        format!("已获取 {} 个订阅源", plan.feeds.len())
    } else {
        format!(
            "已获取 {} 个订阅源（{} 项失败）",
            plan.feeds.len(),
            plan.errors.len()
        )
    };
    Ok(plan)
}

#[tauri::command]
pub async fn sync_subscriptions(state: State<'_, AppState>) -> Result<SyncPlan, String> {
    sync_subscriptions_inner(&state).await
}

/// Phase 2: synchronize one feed. The server's read/starred flags win.
async fn sync_feed_inner(state: &AppState, feed_id: &str) -> FeedSyncResult {
    let (feed, account, rules) = {
        let data = match state.lock() {
            Ok(d) => d,
            Err(e) => {
                return FeedSyncResult {
                    feed_id: feed_id.to_string(),
                    title: String::new(),
                    articles: 0,
                    total: 0,
                    error: Some(e),
                    changed: Vec::new(),
                    removed: Vec::new(),
                }
            }
        };
        let Some(feed) = data.feeds.iter().find(|f| f.id == feed_id).cloned() else {
            return FeedSyncResult {
                feed_id: feed_id.to_string(),
                title: String::new(),
                articles: 0,
                total: 0,
                error: Some("找不到该订阅源".to_string()),
                changed: Vec::new(),
                removed: Vec::new(),
            };
        };
        let account = data.accounts.iter().find(|a| a.id == feed.account_id).cloned();
        let rules = compile_filter_rules(&data.settings.filter_rules);
        (feed, account, rules)
    };
    let mut result = FeedSyncResult {
        feed_id: feed.id.clone(),
        title: feed.title.clone(),
        articles: 0,
        total: 0,
        error: None,
        changed: Vec::new(),
        removed: Vec::new(),
    };
    let mut added = 0usize;

    // Queued marks are flushed once per account in phase 1. Doing it here as
    // well would fire duplicate edit-tag requests when feeds sync in parallel.
    // `pending_ids` still keeps local flags authoritative if that push failed.
    let pending_ids = match state.lock() {
        Ok(data) => data
            .pending_marks
            .iter()
            .map(|p| p.article_id.clone())
            .collect::<HashSet<String>>(),
        Err(e) => {
            result.error = Some(e);
            return result;
        }
    };

    let sync = async {
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(account) = account {
            if account.kind == AccountKind::Local {
                let client = http_client()?;
                let fetched = fetch_rss_conditional(
                    &client,
                    &feed.url,
                    feed.etag.as_deref(),
                    feed.last_modified.as_deref(),
                )
                .await?;
                match fetched {
                    FeedFetch::NotModified => {
                        // ETag/Last-Modified say nothing changed: skip parsing
                        // and article upserts entirely.
                    }
                    FeedFetch::Updated {
                        parsed,
                        etag,
                        last_modified,
                    } => {
                        result.total = parsed.items.len();
                        let mut bodies = Vec::new();
                        let mut articles = Vec::new();
                        for item in &parsed.items {
                            let mut article = article_from_parsed(account.id, &feed, item);
                            apply_rules_on_ingest(&mut article, &rules);
                            let content = ArticleContent::from_article(&article);
                            if !content.is_empty() {
                                bodies.push((article.id.clone(), content));
                                ArticleContent::clear_from(&mut article);
                            }
                            articles.push(article);
                        }
                        // Disk I/O stays outside the AppData lock.
                        state.save_bodies_batch(&bodies)?;
                        let mut data = state.lock()?;
                        let before = flag_snapshot(&data, &feed.id);
                        for article in articles {
                            if upsert_article(&mut data, article) {
                                added += 1;
                            }
                        }
                        collect_changes(&data, &feed.id, &before, &mut result.changed);
                        if let Some(stored) = data.feeds.iter_mut().find(|f| f.id == feed.id) {
                            stored.title = parsed.title.clone();
                            stored.website = parsed.site_url.clone();
                            stored.etag = etag;
                            stored.last_modified = last_modified;
                            // Report the refreshed title so the UI can fold it
                            // into its local feed list without a full reload.
                            result.title = stored.title.clone();
                        }
                    }
                }
                {
                    let mut data = state.lock()?;
                    if let Some(stored) = data.feeds.iter_mut().find(|f| f.id == feed.id) {
                        stored.last_synced = Some(now);
                        stored.failure_count = 0;
                    }
                    state.persist(&data)?;
                }
            } else {
                let mut client = GoogleReaderClient::new(account.clone())?;
                let stream_id = if feed.remote_id.is_empty() {
                    feed.url.as_str()
                } else {
                    feed.remote_id.as_str()
                };
                // Fetch only the pages newer than the last sync. A full pass
                // is kept for the first sync of a feed and once per day so
                // server-side changes to older articles still converge.
                let parse_ts = |value: Option<&str>| {
                    value
                        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                        .map(|d| d.with_timezone(&chrono::Utc))
                };
                let last_sync = parse_ts(feed.last_synced.as_deref());
                let full_sync =
                    needs_full_sync(feed.last_synced.as_deref(), feed.last_full_sync.as_deref(), chrono::Utc::now());
                let (items, complete) = if full_sync {
                    let all = client
                        .get_stream_all(stream_id, MAX_ARTICLES_PER_FEED)
                        .await?;
                    let complete = all.len() < MAX_ARTICLES_PER_FEED;
                    (all, complete)
                } else {
                    let cutoff = last_sync.unwrap().timestamp() - INCREMENTAL_OVERLAP_SECS;
                    let recent = client
                        .get_stream_since(stream_id, cutoff, MAX_INCREMENTAL_PER_FEED)
                        .await?;
                    (recent, false)
                };
                result.total = items.len();
                // Only a complete full pass is authoritative. Incremental
                // results deliberately leave older articles untouched.
                let remote_ids: std::collections::HashSet<String> =
                    items.iter().map(|item| item.id.clone()).collect();
                let mut bodies = Vec::new();
                let mut articles = Vec::new();
                for item in &items {
                    let mut article = article_from_greader(account.id, &feed.id, item);
                    let marks = apply_rules_on_ingest(&mut article, &rules);
                    let content = ArticleContent::from_article(&article);
                    if !content.is_empty() {
                        bodies.push((article.id.clone(), content));
                        ArticleContent::clear_from(&mut article);
                    }
                    articles.push((article, marks));
                }
                // Disk I/O stays outside the AppData lock.
                state.save_bodies_batch(&bodies)?;
                let removed_now = {
                    let mut data = state.lock()?;
                    let before = flag_snapshot(&data, &feed.id);
                    for (article, (rule_read, rule_star)) in articles {
                        let article_id = article.id.clone();
                        if upsert_article_synced(&mut data, article, Some(&pending_ids)) {
                            added += 1;
                            if rule_read {
                                queue_pending_mark(&mut data, &article_id, Some(true), None);
                            }
                            if rule_star {
                                queue_pending_mark(&mut data, &article_id, None, Some(true));
                            }
                        }
                    }
                    let mut removed_now = Vec::new();
                    if complete {
                        data.articles.retain(|a| {
                            let keep = a.feed_id != feed.id || remote_ids.contains(&a.remote_id);
                            if !keep {
                                removed_now.push(a.id.clone());
                            }
                            keep
                        });
                    }
                    collect_changes(&data, &feed.id, &before, &mut result.changed);
                    if let Some(stored) = data.feeds.iter_mut().find(|f| f.id == feed.id) {
                        stored.last_synced = Some(now.clone());
                        if complete || stored.last_full_sync.is_none() {
                            stored.last_full_sync = Some(now);
                        }
                        stored.failure_count = 0;
                    }
                    state.persist(&data)?;
                    removed_now
                };
                if !removed_now.is_empty() {
                    state.delete_bodies_batch(&removed_now);
                    result.removed = removed_now;
                }
            }
        }
        Ok::<(), String>(())
    }
    .await;

    match sync {
        Ok(()) => result.articles = added,
        Err(e) => {
            if let Ok(mut data) = state.lock() {
                if let Some(stored) = data.feeds.iter_mut().find(|f| f.id == feed.id) {
                    stored.failure_count += 1;
                }
                let _ = state.persist(&data);
            }
            result.error = Some(e);
        }
    }
    result
}

#[tauri::command]
pub async fn sync_feed_articles(
    feed_id: String,
    state: State<'_, AppState>,
) -> Result<FeedSyncResult, String> {
    Ok(sync_feed_inner(&state, &feed_id).await)
}

#[tauri::command]
pub async fn sync_all(state: State<'_, AppState>) -> Result<SyncReport, String> {
    // Single-shot compatibility command; the UI uses the two phased commands
    // so it can redraw the feed tree before article synchronization starts.
    let SyncPlan { feeds, errors, .. } = sync_subscriptions_inner(&state).await?;
    let mut report = SyncReport {
        feeds: feeds.len(),
        articles: 0,
        errors,
        message: String::new(),
    };
    for info in &feeds {
        let result = sync_feed_inner(&state, &info.id).await;
        report.articles += result.articles;
        if let Some(error) = result.error {
            report.errors.push(format!("{}：{error}", info.title));
        }
    }
    report.message = if report.errors.is_empty() {
        format!("同步完成：{} 个订阅源，{} 篇新文章", report.feeds, report.articles)
    } else {
        format!(
            "同步完成（{} 项失败）：{} 个订阅源，{} 篇新文章",
            report.errors.len(),
            report.feeds,
            report.articles
        )
    };
    Ok(report)
}

async fn add_feed_inner(
    url: &str,
    group_id: Option<String>,
    gallery_disabled: bool,
    state: &AppState,
) -> Result<String, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("请输入订阅地址。".to_string());
    }
    let account = state
        .lock()?
        .accounts
        .iter()
        .find(|a| a.is_active)
        .cloned()
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    let remote = account.kind != AccountKind::Local;

    let (group_id, category_label) = {
        let data = state.lock()?;
        if data
            .feeds
            .iter()
            .any(|f| f.account_id == account.id && f.url == url)
        {
            return Err("该订阅源已存在。".to_string());
        }
        let chosen = group_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty());
        if let Some(id) = chosen {
            if !data
                .groups
                .iter()
                .any(|g| g.id == id && g.account_id == account.id)
            {
                return Err("所选分类不属于当前账户。".to_string());
            }
        }
        // Only groups owned by this account may hold its feeds; taking the
        // global first group could assign a local feed to a remote group.
        let group_id = chosen
            .map(str::to_string)
            .or_else(|| {
                data.groups
                    .iter()
                    .find(|g| g.account_id == account.id)
                    .map(|g| g.id.clone())
            });
        let category_label = category_label_for(&data, &account, group_id.as_deref());
        (group_id, category_label)
    };

    // Preflight: a bad URL must fail here, before anything is stored. Remote
    // accounts additionally verify that the FreshRSS / GReader API is usable.
    let client = http_client()?;
    let parsed = fetch_rss(&client, url).await?;
    if remote {
        let mut remote_client = GoogleReaderClient::new(account.clone())?;
        remote_client.validate().await?;
        state.note_remote_success(account.id);
    }

    let title = parsed.title.clone();
    let website = parsed.site_url.clone();
    let feed = Feed {
        id: new_id(),
        account_id: account.id,
        remote_id: String::new(),
        title: title.clone(),
        url: url.to_string(),
        website,
        group_id,
        last_synced: Some(chrono::Utc::now().to_rfc3339()),
        last_full_sync: None,
        etag: None,
        last_modified: None,
        failure_count: 0,
        gallery_disabled,
    };
    let articles: Vec<Article> = parsed
        .items
        .iter()
        .map(|item| article_from_parsed(account.id, &feed, item))
        .collect();

    let rules = {
        let data = state.lock()?;
        compile_filter_rules(&data.settings.filter_rules)
    };
    let mut bodies = Vec::new();
    let mut prepared = Vec::new();
    for mut article in articles {
        apply_rules_on_ingest(&mut article, &rules);
        let content = ArticleContent::from_article(&article);
        if !content.is_empty() {
            bodies.push((article.id.clone(), content));
            ArticleContent::clear_from(&mut article);
        }
        prepared.push(article);
    }
    state.save_bodies_batch(&bodies)?;
    let mut data = state.lock()?;
    data.feeds.push(feed.clone());
    for article in prepared {
        upsert_article(&mut data, article);
    }
    if remote {
        data.pending_subscriptions.push(PendingSubscription {
            feed_id: feed.id.clone(),
            account_id: account.id,
            url: url.to_string(),
            category_label,
        });
    }
    state.persist(&data)?;
    if remote {
        Ok(format!(
            "已添加：{title}（将在下次同步时写入 {}）",
            account.display_name()
        ))
    } else {
        Ok(format!("已添加：{title}"))
    }
}

/// Preflight used by the add-feed dialog. Rejects unreachable feeds, invalid
/// RSS/Atom payloads, duplicates and unusable remote accounts before the user
/// commits the subscription.
#[tauri::command]
pub async fn check_feed(url: String, state: State<'_, AppState>) -> Result<FeedCheck, String> {
    let url = url.trim();
    if url.is_empty() {
        return Err("请输入订阅地址。".to_string());
    }
    let account = state
        .lock()?
        .accounts
        .iter()
        .find(|a| a.is_active)
        .cloned()
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    if state
        .lock()?
        .feeds
        .iter()
        .any(|f| f.account_id == account.id && f.url == url)
    {
        return Err("该订阅源已存在。".to_string());
    }
    let client = http_client()?;
    let parsed = fetch_rss(&client, url).await?;
    let remote = account.kind != AccountKind::Local;
    if remote {
        let mut remote_client = GoogleReaderClient::new(account.clone())?;
        remote_client.validate().await?;
        state.note_remote_success(account.id);
    }
    let message = if remote {
        format!("可连接；添加后将在下次同步时写入 {}", account.display_name())
    } else {
        "可连接；已读取到有效的 RSS / Atom 订阅".to_string()
    };
    Ok(FeedCheck {
        title: parsed.title,
        website: parsed.site_url,
        remote,
        account_name: account.name.clone(),
        message,
    })
}

/// Group management is only valid for the local account. Remote (FreshRSS /
/// GoogleReader) groups are owned by the server and rebuilt on every sync.
fn active_local_account_id(data: &AppData) -> Result<i32, String> {
    let active = data
        .accounts
        .iter()
        .find(|a| a.is_active)
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    if active.kind != AccountKind::Local {
        return Err("分组管理仅在本地账户下可用。".to_string());
    }
    Ok(active.id)
}

/// Reorder one account's groups in place while leaving other accounts' groups
/// at their existing positions in the vector.
fn reorder_groups_for(
    groups: &mut Vec<FeedGroup>,
    account_id: i32,
    ids: &[String],
) -> Result<(), String> {
    let owned: Vec<String> = groups
        .iter()
        .filter(|g| g.account_id == account_id)
        .map(|g| g.id.clone())
        .collect();
    if ids.len() != owned.len() || !owned.iter().all(|id| ids.contains(id)) {
        return Err("分组顺序参数无效。".to_string());
    }
    let slots: Vec<usize> = groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.account_id == account_id)
        .map(|(i, _)| i)
        .collect();
    let ordered: Vec<FeedGroup> = ids
        .iter()
        .map(|id| groups.iter().find(|g| &g.id == id).cloned().unwrap())
        .collect();
    for (slot, group) in slots.into_iter().zip(ordered) {
        groups[slot] = group;
    }
    Ok(())
}

#[tauri::command]
pub fn create_group(name: String, state: State<'_, AppState>) -> Result<(), String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("分组名称不能为空。".to_string());
    }
    let mut data = state.lock()?;
    let account_id = active_local_account_id(&data)?;
    if data
        .groups
        .iter()
        .any(|g| g.account_id == account_id && g.name == name)
    {
        return Err("分组名称已存在。".to_string());
    }
    data.groups.push(FeedGroup {
        id: format!("local:{}", new_id()),
        account_id,
        name,
    });
    state.persist(&data)
}

#[tauri::command]
pub fn rename_group(id: String, name: String, state: State<'_, AppState>) -> Result<(), String> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err("分组名称不能为空。".to_string());
    }
    let mut data = state.lock()?;
    let account_id = active_local_account_id(&data)?;
    if data.groups.iter().any(|g| {
        g.id != id && g.account_id == account_id && g.name == name
    }) {
        return Err("分组名称已存在。".to_string());
    }
    let group = data
        .groups
        .iter_mut()
        .find(|g| g.id == id && g.account_id == account_id)
        .ok_or_else(|| "找不到该分组。".to_string())?;
    group.name = name;
    state.persist(&data)
}

#[tauri::command]
pub fn reorder_groups(ids: Vec<String>, state: State<'_, AppState>) -> Result<(), String> {
    let mut data = state.lock()?;
    let account_id = active_local_account_id(&data)?;
    reorder_groups_for(&mut data.groups, account_id, &ids)?;
    state.persist(&data)
}

#[tauri::command]
pub fn delete_group(id: String, state: State<'_, AppState>) -> Result<(), String> {
    let mut data = state.lock()?;
    let account_id = active_local_account_id(&data)?;
    if !data.groups.iter().any(|g| g.id == id && g.account_id == account_id) {
        return Err("找不到该分组。".to_string());
    }
    // Move the deleted group's feeds to the first remaining local group, or
    // leave them ungrouped when no group is left.
    let fallback = data
        .groups
        .iter()
        .find(|g| g.account_id == account_id && g.id != id)
        .map(|g| g.id.clone());
    for feed in data.feeds.iter_mut() {
        if feed.account_id == account_id && feed.group_id.as_deref() == Some(id.as_str()) {
            feed.group_id = fallback.clone();
        }
    }
    data.groups.retain(|g| g.id != id || g.account_id != account_id);
    state.persist(&data)
}

#[tauri::command]
pub fn set_feed_group(
    feed_id: String,
    group_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut data = state.lock()?;
    let active_id = active_account_id(&data).ok_or_else(|| "没有可用的活动账户".to_string())?;
    let account = data
        .accounts
        .iter()
        .find(|a| a.id == active_id)
        .cloned()
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    if let Some(ref gid) = group_id {
        if !data.groups.iter().any(|g| g.id == *gid && g.account_id == active_id) {
            return Err("分组不存在。".to_string());
        }
    }
    let remote_id = {
        let feed = data
            .feeds
            .iter_mut()
            .find(|f| f.id == feed_id && f.account_id == active_id)
            .ok_or_else(|| "找不到该订阅源。".to_string())?;
        feed.group_id = group_id.clone();
        feed.remote_id.clone()
    };
    if account.kind != AccountKind::Local {
        // `None` means "ungrouped" here (the UI sends null for 未分组), so map
        // it to the empty label = FreshRSS default category.
        let label = remote_category_for(&data, &account, Some(group_id.as_deref().unwrap_or("")));
        queue_pending_feed_edit(&mut data, &account, &feed_id, &remote_id, None, None, label);
    }
    state.persist(&data)
}

#[tauri::command]
pub async fn add_feed(
    url: String,
    group_id: Option<String>,
    gallery_disabled: Option<bool>,
    state: State<'_, AppState>,
) -> Result<String, String> {
    add_feed_inner(&url, group_id, gallery_disabled.unwrap_or(false), &state).await
}

/// Remove a subscription. The local row disappears right away; the remote
/// unsubscribe is queued and pushed by the background pump, so the UI never
/// waits for the server round-trip.
async fn remove_feed_inner(id: &str, state: &State<'_, AppState>) -> Result<(), String> {
    let removed_bodies = {
        let mut data = state.lock()?;
        let feed = data
            .feeds
            .iter()
            .find(|f| f.id == id)
            .ok_or_else(|| "找不到该订阅源".to_string())?;
        let account = data
            .accounts
            .iter()
            .find(|a| a.id == feed.account_id)
            .cloned();
        let remote_id = feed.remote_id.clone();
        let title = feed.title.clone();
        data.feeds.retain(|f| f.id != id);
        let removed_bodies: Vec<String> = data
            .articles
            .iter()
            .filter(|a| a.feed_id == id)
            .map(|a| a.id.clone())
            .collect();
        data.articles.retain(|a| a.feed_id != id);
        data.pending_subscriptions.retain(|p| p.feed_id != id);
        data.pending_feed_edits.retain(|p| p.feed_id != id);
        if let Some(account) = account {
            if account.kind != AccountKind::Local && !remote_id.is_empty() {
                data.pending_unsubscribes.push(PendingUnsubscribe {
                    account_id: account.id,
                    stream_id: remote_id,
                    feed_title: title,
                });
            }
        }
        state.persist(&data)?;
        removed_bodies
    };
    if !removed_bodies.is_empty() {
        state.delete_bodies_batch(&removed_bodies);
    }
    Ok(())
}

#[tauri::command]
pub async fn remove_feed(id: String, state: State<'_, AppState>) -> Result<(), String> {
    remove_feed_inner(&id, &state).await
}

/// Edit a single subscription's title, URL, group or website. `None` means the
/// field is left untouched; an empty `group_id` clears the assignment. Remote
/// edits are queued and written to the server at the start of the next sync.
#[tauri::command]
pub async fn update_feed(
    id: String,
    title: Option<String>,
    url: Option<String>,
    group_id: Option<String>,
    website: Option<String>,
    gallery_disabled: Option<bool>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let mut data = state.lock()?;
    let active_id = active_account_id(&data).ok_or_else(|| "没有可用的活动账户".to_string())?;
    let account = data
        .accounts
        .iter()
        .find(|a| a.id == active_id)
        .cloned()
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    let pos = data
        .feeds
        .iter()
        .position(|f| f.id == id && f.account_id == active_id)
        .ok_or_else(|| "找不到该订阅源".to_string())?;

    let url = url.map(|u| u.trim().to_string());
    if let Some(ref u) = url {
        if !(u.starts_with("http://") || u.starts_with("https://")) {
            return Err("订阅地址必须以 http:// 或 https:// 开头。".to_string());
        }
        if data.feeds.iter().any(|f| f.id != id && f.url == u.as_str()) {
            return Err("已存在相同地址的订阅源。".to_string());
        }
    }
    let title = title.map(|t| t.trim().to_string());
    if let Some(ref t) = title {
        if t.is_empty() {
            return Err("订阅源名称不能为空。".to_string());
        }
    }
    // None = untouched; Some(None) = clear; Some(Some(gid)) = move to group.
    let group_update: Option<Option<String>> = match group_id.as_deref().map(str::trim) {
        None => None,
        Some("") => Some(None),
        Some(gid) => {
            if !data.groups.iter().any(|g| g.id == gid && g.account_id == active_id) {
                return Err("分组不存在。".to_string());
            }
            Some(Some(gid.to_string()))
        }
    };
    let website = website.map(|w| {
        let w = w.trim();
        if w.is_empty() { None } else { Some(w.to_string()) }
    });
    let old_url = data.feeds[pos].url.clone();
    let url_changed = url.as_ref().filter(|u| u.as_str() != old_url).cloned();

    let remote_id = {
        let feed = &mut data.feeds[pos];
        if let Some(ref t) = title {
            feed.title = t.clone();
        }
        if let Some(ref g) = group_update {
            feed.group_id = g.clone();
        }
        if let Some(ref w) = website {
            feed.website = w.clone();
        }
        if let Some(disabled) = gallery_disabled {
            feed.gallery_disabled = disabled;
        }
        if let Some(ref u) = url_changed {
            // Re-fetch from the new address on the next sync.
            feed.url = u.clone();
            feed.etag = None;
            feed.last_modified = None;
            feed.last_synced = None;
            feed.last_full_sync = None;
            feed.failure_count = 0;
        }
        feed.remote_id.clone()
    };

    if account.kind != AccountKind::Local {
        let label = group_update
            .as_ref()
            .and_then(|g| remote_category_for(&data, &account, g.as_deref()));
        if remote_id.is_empty() {
            // A locally added remote feed that has not been pushed yet: adjust
            // its pending subscription instead of queueing an edit.
            if let Some(p) = data
                .pending_subscriptions
                .iter_mut()
                .find(|p| p.feed_id == id && p.account_id == active_id)
            {
                if let Some(ref u) = url_changed {
                    p.url = u.clone();
                }
                if group_update.is_some() {
                    p.category_label = label;
                }
            }
        } else {
            queue_pending_feed_edit(
                &mut data,
                &account,
                &id,
                &remote_id,
                title,
                url_changed,
                label,
            );
        }
    }
    state.persist(&data)
}

/// Move several subscriptions into one category (or ungroup them).
#[tauri::command]
pub fn batch_move_feeds(
    ids: Vec<String>,
    group_id: Option<String>,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let mut data = state.lock()?;
    let active_id = active_account_id(&data).ok_or_else(|| "没有可用的活动账户".to_string())?;
    let account = data
        .accounts
        .iter()
        .find(|a| a.id == active_id)
        .cloned()
        .ok_or_else(|| "没有可用的活动账户".to_string())?;
    let gid = match group_id.as_deref().map(str::trim) {
        Some("") | None => None,
        Some(g) => {
            if !data.groups.iter().any(|g_item| g_item.id == g && g_item.account_id == active_id) {
                return Err("分组不存在。".to_string());
            }
            Some(g.to_string())
        }
    };
    let targets: Vec<(String, String)> = data
        .feeds
        .iter()
        .filter(|f| ids.contains(&f.id) && f.account_id == active_id)
        .map(|f| (f.id.clone(), f.remote_id.clone()))
        .collect();
    let mut changed = 0;
    for feed in data.feeds.iter_mut() {
        if ids.contains(&feed.id) && feed.account_id == active_id {
            feed.group_id = gid.clone();
            changed += 1;
        }
    }
    if account.kind != AccountKind::Local {
        let label = remote_category_for(&data, &account, Some(gid.as_deref().unwrap_or("")));
        for (feed_id, remote_id) in targets {
            queue_pending_feed_edit(
                &mut data,
                &account,
                &feed_id,
                &remote_id,
                None,
                None,
                label.clone(),
            );
        }
    }
    if changed > 0 {
        state.persist(&data)?;
    }
    Ok(changed)
}

/// Unsubscribe from several feeds, including remote unsubscribe calls.
#[tauri::command]
pub async fn batch_delete_feeds(
    ids: Vec<String>,
    state: State<'_, AppState>,
) -> Result<usize, String> {
    let mut deleted = 0;
    for id in ids {
        remove_feed_inner(&id, &state).await?;
        deleted += 1;
    }
    Ok(deleted)
}

#[tauri::command]
pub async fn import_opml(xml: String, state: State<'_, AppState>) -> Result<String, String> {
    let subscriptions = opml::import(&xml)?;
    let mut ok = 0;
    let mut errors = Vec::new();
    for sub in subscriptions {
        match add_feed_inner(&sub.xml_url, None, false, &state).await {
            Ok(_) => ok += 1,
            Err(e) => errors.push(format!("{}：{e}", sub.title)),
        }
    }
    if errors.is_empty() {
        Ok(format!("已导入 {ok} 个订阅源"))
    } else {
        Ok(format!(
            "已导入 {ok} 个订阅源，{} 个失败：{}",
            errors.len(),
            errors.join("；")
        ))
    }
}

#[tauri::command]
pub fn export_opml(state: State<'_, AppState>) -> Result<String, String> {
    let data = state.lock()?;
    // Export the active account only. Mixing accounts into one file would
    // undo the separation the reader just asked for.
    let (feeds, groups) = account_scope(&data);
    Ok(opml::export(&feeds, &groups))
}

/// Show a native "Save As" dialog and write `content` to the chosen path.
/// Returns the saved path, or `None` when the user cancels. Desktop-only
/// (macOS / Windows), which is all this reader ships for; `blocking_save_file`
/// must run off the main thread, so this command is async.
#[tauri::command]
pub async fn save_text_file(
    app: tauri::AppHandle,
    content: String,
    default_name: String,
    filter_name: String,
    extensions: Vec<String>,
) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let ext_refs: Vec<&str> = extensions.iter().map(|s| s.as_str()).collect();
    let picked = app
        .dialog()
        .file()
        .set_file_name(default_name)
        .add_filter(filter_name, &ext_refs)
        .blocking_save_file();

    let Some(file_path) = picked else {
        return Ok(None);
    };
    let path = file_path
        .into_path()
        .map_err(|e| format!("无法解析保存路径：{e}"))?;
    std::fs::write(&path, content.as_bytes()).map_err(|e| format!("写入文件失败：{e}"))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

/// The feeds and groups that belong to the active account.
fn account_scope(data: &AppData) -> (Vec<Feed>, Vec<FeedGroup>) {
    match active_account_id(data) {
        Some(id) => (
            data.feeds
                .iter()
                .filter(|f| f.account_id == id)
                .cloned()
                .collect(),
            data.groups
                .iter()
                .filter(|g| g.account_id == id)
                .cloned()
                .collect(),
        ),
        None => (data.feeds.clone(), data.groups.clone()),
    }
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn validate_account(
    kind: AccountKind,
    endpoint: String,
    username: String,
    password: String,
) -> Result<(), String> {
    let account = Account {
        id: 0,
        kind,
        name: String::new(),
        endpoint,
        username,
        password_protected: SecretProtector::protect(Some(&password)),
        is_active: true,
    };
    let mut client = GoogleReaderClient::new(account)?;
    client.validate().await
}

#[tauri::command]
pub fn save_account(input: AccountInput, state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    let mut data = state.lock()?;
    let previous = if input.id > 0 {
        data.accounts.iter().find(|a| a.id == input.id).cloned()
    } else {
        None
    };
    let protected = if input.password.trim().is_empty() {
        previous
            .as_ref()
            .map(|a| a.password_protected.clone())
            .unwrap_or_default()
    } else {
        SecretProtector::protect(Some(&input.password))
    };
    let id = if input.id > 0 {
        input.id
    } else {
        data.accounts.iter().map(|a| a.id).max().unwrap_or(0) + 1
    };
    let account = Account {
        id,
        kind: input.kind,
        name: input.name.trim().to_string(),
        endpoint: input.endpoint.trim().to_string(),
        username: input.username.trim().to_string(),
        password_protected: protected,
        is_active: input.is_active,
    };
    if input.is_active {
        for item in data.accounts.iter_mut() {
            item.is_active = false;
        }
    }
    if let Some(existing) = data.accounts.iter_mut().find(|a| a.id == id) {
        *existing = account;
    } else {
        data.accounts.push(account);
    }
    if !data.accounts.iter().any(|a| a.is_active) {
        if let Some(first) = data.accounts.first_mut() {
            first.is_active = true;
        }
    }
    greader::invalidate_session(id);
    state.persist(&data)?;
    Ok(data.accounts.clone())
}

#[tauri::command]
pub fn switch_account(id: i32, state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    let mut data = state.lock()?;
    // One account is active at a time. The UI follows the active account, and
    // a sync only ever touches it, so this is what keeps two accounts from
    // sharing one list of feeds.
    switch_account_in(&mut data, id)?;
    state.persist(&data)?;
    Ok(data.accounts.clone())
}

/// Move the active flag to one account.
fn switch_account_in(data: &mut AppData, id: i32) -> Result<(), String> {
    if !data.accounts.iter().any(|a| a.id == id) {
        return Err(format!("找不到账户 {id}"));
    }
    for account in data.accounts.iter_mut() {
        account.is_active = account.id == id;
    }
    Ok(())
}

#[tauri::command]
pub fn delete_account(id: i32, state: State<'_, AppState>) -> Result<Vec<Account>, String> {
    let (accounts, removed_bodies) = {
        let mut data = state.lock()?;
    data.accounts.retain(|a| a.id != id);
    let feed_ids: Vec<String> = data
        .feeds
        .iter()
        .filter(|f| f.account_id == id)
        .map(|f| f.id.clone())
        .collect();
    data.feeds.retain(|f| f.account_id != id);
    let removed_bodies: Vec<String> = data
        .articles
        .iter()
        .filter(|a| a.account_id == id)
        .map(|a| a.id.clone())
        .collect();
    data.articles.retain(|a| a.account_id != id);
    data.groups.retain(|g| g.account_id != id);
    data.pending_subscriptions
        .retain(|p| p.account_id != id && !feed_ids.contains(&p.feed_id));
    data.pending_feed_edits
        .retain(|p| p.account_id != id && !feed_ids.contains(&p.feed_id));
    data.pending_unsubscribes.retain(|p| p.account_id != id);
    if data.accounts.is_empty() {
        data.accounts.push(Account {
            id: 1,
            kind: AccountKind::Local,
            name: "本地账户".to_string(),
            is_active: true,
            ..Account::default()
        });
    } else if !data.accounts.iter().any(|a| a.is_active) {
        data.accounts[0].is_active = true;
    }
    greader::invalidate_session(id);
    state.persist(&data)?;
    (data.accounts.clone(), removed_bodies)
    };
    state.delete_bodies_batch(&removed_bodies);
    Ok(accounts)
}

#[tauri::command]
pub fn open_external(url: String) -> Result<(), String> {
    tauri_plugin_opener::open_url(&url, None::<&str>).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_fix_cache_evicts_by_bytes_and_recency() {
        let mut cache = StringLru::new(IMAGE_FIX_CACHE_MAX_ENTRIES, IMAGE_FIX_CACHE_MAX_BYTES);
        let chunk = "x".repeat(IMAGE_FIX_CACHE_MAX_BYTES / 4 + 1);
        cache.insert("a".into(), chunk.clone());
        assert_eq!(cache.bytes, chunk.len());
        assert_eq!(cache.get("a").as_deref(), Some(chunk.as_str()));

        cache.insert("b".into(), chunk.clone());
        cache.insert("c".into(), chunk.clone());
        // Touch "a" so "b" is the oldest once the budget is exceeded.
        assert_eq!(cache.get("a").as_deref(), Some(chunk.as_str()));
        cache.insert("d".into(), chunk.clone());
        assert!(cache.bytes <= IMAGE_FIX_CACHE_MAX_BYTES);
        assert!(cache.get("b").is_none(), "oldest entry must be evicted");
        assert_eq!(cache.get("a").as_deref(), Some(chunk.as_str()));
        assert_eq!(cache.get("c").as_deref(), Some(chunk.as_str()));
        assert_eq!(cache.get("d").as_deref(), Some(chunk.as_str()));

        // A single oversized image is never cached.
        cache.insert("huge".into(), "y".repeat(IMAGE_FIX_CACHE_MAX_BYTES + 1));
        assert!(cache.get("huge").is_none());
    }

    #[test]
    fn keyword_rules_match_case_insensitively_and_apply_actions() {
        let rules = compile_filter_rules(&[
            FilterRule {
                pattern: "促销|优惠".to_string(),
                action: "hide".to_string(),
            },
            FilterRule {
                pattern: "release".to_string(),
                action: "read".to_string(),
            },
            FilterRule {
                pattern: "important".to_string(),
                action: "star".to_string(),
            },
        ]);
        let mut article = Article {
            title: "New RELEASE notes".to_string(),
            snippet: Some("含重要 IMPORTANT 信息".to_string()),
            ..Article::default()
        };
        let (read, star) = apply_rules_on_ingest(&mut article, &rules);
        assert!(read && star);
        assert!(article.is_read && article.is_starred);
        assert!(!article.is_archived);

        let mut promo = Article {
            title: "今日促销".to_string(),
            ..Article::default()
        };
        let (read, star) = apply_rules_on_ingest(&mut promo, &rules);
        assert!(!read && !star);
        assert!(promo.is_archived);
    }

    #[test]
    fn invalid_keyword_rules_are_ignored() {
        let rules = compile_filter_rules(&[
            FilterRule {
                pattern: "(".to_string(),
                action: "hide".to_string(),
            },
            FilterRule {
                pattern: "ok".to_string(),
                action: "bogus".to_string(),
            },
            FilterRule {
                pattern: "   ".to_string(),
                action: "hide".to_string(),
            },
        ]);
        assert!(rules.is_empty());
    }

    #[test]
    fn reorder_groups_only_touches_owned_account() {
        let mk = |id: &str, account_id: i32| FeedGroup {
            id: id.to_string(),
            account_id,
            name: id.to_string(),
        };
        let mut groups = vec![
            mk("local:1", 1),
            mk("gr2:A", 2),
            mk("local:2", 1),
            mk("gr2:B", 2),
        ];
        reorder_groups_for(&mut groups, 1, &["local:2".to_string(), "local:1".to_string()])
            .unwrap();
        let ids: Vec<String> = groups.iter().map(|g| g.id.clone()).collect();
        assert_eq!(ids, vec!["local:2", "gr2:A", "local:1", "gr2:B"]);

        // An incomplete id list must be rejected without touching the data.
        assert!(reorder_groups_for(&mut groups, 1, &["local:1".to_string()]).is_err());
        let after: Vec<String> = groups.iter().map(|g| g.id.clone()).collect();
        assert_eq!(after, ids);
    }

    #[test]
    fn group_management_rejects_remote_account() {
        let remote_active = AppData {
            accounts: vec![
                Account {
                    id: 1,
                    kind: AccountKind::Local,
                    is_active: false,
                    ..Account::default()
                },
                Account {
                    id: 2,
                    kind: AccountKind::FreshRSS,
                    is_active: true,
                    ..Account::default()
                },
            ],
            ..AppData::default()
        };
        assert!(active_local_account_id(&remote_active).is_err());

        let local_active = AppData {
            accounts: vec![Account {
                id: 1,
                kind: AccountKind::Local,
                is_active: true,
                ..Account::default()
            }],
            ..AppData::default()
        };
        assert_eq!(active_local_account_id(&local_active).unwrap(), 1);
    }

    #[test]
    fn external_link_script_is_injected_once() {
        let page = article_html::render(
            Some("<article><p>hello</p></article>"),
            None,
            false,
            15,
            None,
            article_html::ReadingStyle::default(),
        );
        let page = page.replacen("</body>", &format!("{EXTERNAL_LINK_SCRIPT}</body>"), 1);
        assert_eq!(page.matches("__readyou_open").count(), 1);
        assert!(page.contains("</body>"));
    }

    #[test]
    fn first_sync_is_always_full_and_later_syncs_are_incremental() {
        let now = chrono::Utc::now();
        let recent = now.to_rfc3339();
        let stale = (now - chrono::Duration::hours(FULL_RECONCILE_HOURS + 1)).to_rfc3339();

        // Fresh install: subscription discovery left both timestamps empty.
        assert!(needs_full_sync(None, None, now), "首次安装必须全量");
        // Upgrade from an older build: article pass happened but no full pass.
        assert!(needs_full_sync(Some(&recent), None, now), "旧版本升级必须补一次全量");
        // Full pass older than the reconcile interval.
        assert!(needs_full_sync(Some(&recent), Some(&stale), now), "过期全量需重做");
        // Normal case: recent full pass and last sync -> incremental is safe.
        assert!(
            !needs_full_sync(Some(&recent), Some(&recent), now),
            "近期已全量则走增量"
        );
    }

    #[test]
    fn sync_uses_server_read_and_starred_flags() {
        let item = GReaderItem {
            id: "item-1".to_string(),
            title: "同一篇文章".to_string(),
            link: None,
            published: 1,
            summary_html: None,
            author: None,
            feed_stream_id: "feed/1".to_string(),
            feed_title: None,
            is_read: false,
            is_starred: false,
            thumbnail_url: None,
        };
        let mut data = AppData::default();
        let mut local = article_from_greader(1, "gr1:feed/1", &item);
        local.is_read = true;
        local.is_starred = true;
        local.is_archived = true;
        data.articles.push(local);

        let mut remote = item;
        remote.is_read = false;
        remote.is_starred = false;
        assert!(!upsert_article_synced(
            &mut data,
            article_from_greader(1, "gr1:feed/1", &remote),
            None
        ));
        let stored = &data.articles[0];
        assert!(!stored.is_read, "已读状态以服务器为准");
        assert!(!stored.is_starred, "星标状态以服务器为准");
        assert!(stored.is_archived, "本地归档状态保留");
    }

    #[test]
    fn pending_mark_queue_merges_last_write_wins() {
        let mut data = AppData::default();
        queue_pending_mark(&mut data, "a1", Some(true), None);
        queue_pending_mark(&mut data, "a1", None, Some(true));
        assert_eq!(data.pending_marks.len(), 1);
        let pending = data.pending_marks[0].clone();
        assert_eq!(pending.read, Some(true));
        assert_eq!(pending.starred, Some(true));

        remove_processed_pending(&mut data, &[pending]);
        assert!(data.pending_marks.is_empty());
    }

    #[test]
    fn pending_local_flags_survive_server_refresh() {
        let item = GReaderItem {
            id: "item-1".to_string(),
            title: "同一篇文章".to_string(),
            link: None,
            published: 1,
            summary_html: None,
            author: None,
            feed_stream_id: "feed/1".to_string(),
            feed_title: None,
            is_read: false,
            is_starred: false,
            thumbnail_url: None,
        };
        let mut data = AppData::default();
        let mut local = article_from_greader(1, "gr1:feed/1", &item);
        local.is_read = true;
        local.is_starred = true;
        data.articles.push(local);

        let pending_ids = HashSet::from(["gr1:item-1".to_string()]);
        assert!(!upsert_article_synced(
            &mut data,
            article_from_greader(1, "gr1:feed/1", &item),
            Some(&pending_ids)
        ));
        let stored = &data.articles[0];
        assert!(stored.is_read, "待推送的已读状态不被服务器刷新覆盖");
        assert!(stored.is_starred, "待推送的星标状态不被服务器刷新覆盖");
    }

    #[test]
    fn category_label_uses_only_remote_group_names() {
        let data = AppData {
            groups: vec![
                FeedGroup {
                    id: "gr2:科技".to_string(),
                    account_id: 2,
                    name: "科技".to_string(),
                },
                FeedGroup {
                    id: "local:1".to_string(),
                    account_id: 1,
                    name: "本地分类".to_string(),
                },
            ],
            ..AppData::default()
        };
        let remote = Account {
            id: 2,
            kind: AccountKind::FreshRSS,
            ..Account::default()
        };
        let local = Account {
            id: 1,
            kind: AccountKind::Local,
            ..Account::default()
        };
        assert_eq!(
            category_label_for(&data, &remote, Some("gr2:科技")).as_deref(),
            Some("科技")
        );
        assert_eq!(category_label_for(&data, &remote, Some("local:1")), None);
        assert_eq!(category_label_for(&data, &local, Some("local:1")), None);
    }

    /// Minimal FreshRSS-compatible server: login + token + quickadd + folder edit.
    #[tokio::test]
    async fn pending_subscription_flush_writes_remote_and_category() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let port = 18803u16;
        let bodies: std::sync::Arc<Mutex<Vec<String>>> = std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = bodies.clone();
        let server = thread::spawn(move || {
            let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                stream.set_nonblocking(false).ok();
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = request.lines().next().unwrap_or("");
                let mut parts = first.split_whitespace();
                let method = parts.next().unwrap_or("");
                let target = parts.next().unwrap_or("");
                let path = target.split('?').next().unwrap_or(target);
                let body = request
                    .split_once("\r\n\r\n")
                    .map(|(_, b)| b.to_string())
                    .unwrap_or_default();
                seen.lock().unwrap().push(body.clone());
                let response = if path.ends_with("/accounts/ClientLogin") && method == "POST" {
                    "Auth=tester/A1B2C3\n".to_string()
                } else if path.ends_with("/token") {
                    "TOKEN123\n".to_string()
                } else if path.ends_with("/subscription/quickadd") {
                    r#"{"streamId":"feed/77","numResults":1}"#.to_string()
                } else if path.ends_with("/subscription/edit") {
                    "OK".to_string()
                } else {
                    "{}".to_string()
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                stream.write_all(http.as_bytes()).ok();
            }
        });

        let dir = std::env::temp_dir().join(format!("dews_queue_sub_{}", std::process::id()));
        let store = JsonAppStore::new(Some(dir.join("data.json")));
        let account = Account {
            id: 3,
            kind: AccountKind::FreshRSS,
            name: "测试远端".to_string(),
            endpoint: format!("http://127.0.0.1:{port}"),
            username: "tester".to_string(),
            password_protected: SecretProtector::protect(Some("api-pass")),
            is_active: true,
        };
        let data = AppData {
            accounts: vec![account.clone()],
            feeds: vec![Feed {
                id: "local-feed".to_string(),
                account_id: 3,
                title: "本地新增订阅".to_string(),
                url: "https://example.com/feed.xml".to_string(),
                ..Feed::default()
            }],
            pending_subscriptions: vec![PendingSubscription {
                feed_id: "local-feed".to_string(),
                account_id: 3,
                url: "https://example.com/feed.xml".to_string(),
                category_label: Some("科技".to_string()),
            }],
            ..AppData::default()
        };
        store.save(&data).unwrap();
        let state = AppState {
            store,
            data: Mutex::new(data),
            body_cache: Mutex::new(BodyCache::new()),
            remote_backoff: Mutex::new(HashMap::new()),
            pump_running: AtomicBool::new(false),
        };

        flush_pending_subscriptions_for_account(&state, &account)
            .await
            .expect("待推送订阅应成功写入远端");

        {
            let stored = state.lock().unwrap();
            assert!(stored.pending_subscriptions.is_empty());
            assert_eq!(stored.feeds[0].remote_id, "feed/77");
        }
        let bodies = bodies.lock().unwrap().clone();
        assert!(
            bodies
                .iter()
                .any(|b| b.contains("a=user%2F-%2Flabel%2F%E7%A7%91%E6%8A%80")),
            "分类必须以 user/-/label/科技 写入远端：{bodies:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        server.join().ok();
    }

    #[tokio::test]
    async fn flushing_feed_edit_replaces_url_by_resubscribe_then_unsubscribe() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let port = 18805u16;
        let requests: std::sync::Arc<Mutex<Vec<String>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let server = thread::spawn(move || {
            let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                stream.set_nonblocking(false).ok();
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = request.lines().next().unwrap_or("");
                let target = first.split_whitespace().nth(1).unwrap_or("");
                let path = target.split('?').next().unwrap_or(target);
                let body = request
                    .split_once("\r\n\r\n")
                    .map(|(_, b)| b.to_string())
                    .unwrap_or_default();
                seen.lock().unwrap().push(format!("{path}?{body}"));
                let response = if path.ends_with("/accounts/ClientLogin") {
                    "Auth=tester/A1B2C3\n".to_string()
                } else if path.ends_with("/token") {
                    "TOKEN123\n".to_string()
                } else if path.ends_with("/subscription/quickadd") {
                    r#"{"streamId":"feed/88","numResults":1}"#.to_string()
                } else {
                    "OK".to_string()
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                stream.write_all(http.as_bytes()).ok();
            }
        });

        let dir = std::env::temp_dir().join(format!("dews_edit_sub_{}", std::process::id()));
        let store = JsonAppStore::new(Some(dir.join("data.json")));
        let account = Account {
            id: 4,
            kind: AccountKind::FreshRSS,
            name: "测试远端".to_string(),
            endpoint: format!("http://127.0.0.1:{port}"),
            username: "tester".to_string(),
            password_protected: SecretProtector::protect(Some("api-pass")),
            is_active: true,
        };
        let data = AppData {
            accounts: vec![account.clone()],
            groups: vec![FeedGroup {
                id: "gr4:科技".to_string(),
                account_id: 4,
                name: "科技".to_string(),
            }],
            feeds: vec![Feed {
                id: "feed-1".to_string(),
                account_id: 4,
                remote_id: "feed/42".to_string(),
                title: "旧名称".to_string(),
                url: "https://example.com/old.xml".to_string(),
                ..Feed::default()
            }],
            pending_feed_edits: vec![PendingFeedEdit {
                feed_id: "feed-1".to_string(),
                account_id: 4,
                remote_id: "feed/42".to_string(),
                title: Some("新名称".to_string()),
                url: Some("https://example.com/new.xml".to_string()),
                category_label: Some("科技".to_string()),
            }],
            ..AppData::default()
        };
        store.save(&data).unwrap();
        let state = AppState {
            store,
            data: Mutex::new(data),
            body_cache: Mutex::new(BodyCache::new()),
            remote_backoff: Mutex::new(HashMap::new()),
            pump_running: AtomicBool::new(false),
        };

        flush_pending_feed_edits_for_account(&state, &account)
            .await
            .expect("待推送订阅修改应成功写入远端");

        {
            let stored = state.lock().unwrap();
            assert!(stored.pending_feed_edits.is_empty());
            assert_eq!(stored.feeds[0].remote_id, "feed/88");
            assert_eq!(stored.feeds[0].url, "https://example.com/new.xml");
        }
        let requests = requests.lock().unwrap().clone();
        let quickadd = requests
            .iter()
            .position(|r| r.contains("/subscription/quickadd"))
            .expect("应先按新地址订阅");
        let edit = requests
            .iter()
            .position(|r| r.contains("/subscription/edit") && r.contains("ac=edit"))
            .expect("应在新订阅上应用名称与分类");
        let unsubscribe = requests
            .iter()
            .position(|r| r.contains("/subscription/edit") && r.contains("ac=unsubscribe"))
            .expect("应退订旧订阅");
        assert!(quickadd < edit && edit < unsubscribe, "顺序必须是先订后退：{requests:?}");
        assert!(
            requests[unsubscribe].contains("s=feed%2F42"),
            "退订的必须是旧 stream id：{requests:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        server.join().ok();
    }

    #[tokio::test]
    async fn queued_unsubscribe_is_pushed_and_cleared() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let port = 18806u16;
        let requests: std::sync::Arc<Mutex<Vec<String>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = requests.clone();
        let server = thread::spawn(move || {
            let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                stream.set_nonblocking(false).ok();
                let mut buf = vec![0u8; 8192];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let first = request.lines().next().unwrap_or("");
                let path = first.split_whitespace().nth(1).unwrap_or("");
                let body = request
                    .split_once("\r\n\r\n")
                    .map(|(_, b)| b.to_string())
                    .unwrap_or_default();
                seen.lock().unwrap().push(format!("{path}?{body}"));
                let response = if path.ends_with("/accounts/ClientLogin") {
                    "Auth=tester/A1B2C3\n".to_string()
                } else if path.ends_with("/token") {
                    "TOKEN123\n".to_string()
                } else {
                    "OK".to_string()
                };
                let http = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    response.len(),
                    response
                );
                stream.write_all(http.as_bytes()).ok();
            }
        });

        let dir = std::env::temp_dir().join(format!("dews_unsub_{}", std::process::id()));
        let store = JsonAppStore::new(Some(dir.join("data.json")));
        let account = Account {
            id: 5,
            kind: AccountKind::FreshRSS,
            name: "测试远端".to_string(),
            endpoint: format!("http://127.0.0.1:{port}"),
            username: "tester".to_string(),
            password_protected: SecretProtector::protect(Some("api-pass")),
            is_active: true,
        };
        let data = AppData {
            accounts: vec![account.clone()],
            pending_unsubscribes: vec![PendingUnsubscribe {
                account_id: 5,
                stream_id: "feed/42".to_string(),
                feed_title: "待退订订阅".to_string(),
            }],
            ..AppData::default()
        };
        store.save(&data).unwrap();
        let state = AppState {
            store,
            data: Mutex::new(data),
            body_cache: Mutex::new(BodyCache::new()),
            remote_backoff: Mutex::new(HashMap::new()),
            pump_running: AtomicBool::new(false),
        };

        flush_pending_unsubscribes_for_account(&state, &account)
            .await
            .expect("待退订队列应成功推送");

        {
            let stored = state.lock().unwrap();
            assert!(stored.pending_unsubscribes.is_empty());
        }
        let requests = requests.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|r| r.contains("ac=unsubscribe") && r.contains("s=feed%2F42")),
            "必须以退订动作推送旧 stream id：{requests:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
        server.join().ok();
    }

    #[tokio::test]
    async fn conditional_rss_fetch_skips_unchanged_feed() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let port = 18804u16;
        let headers: std::sync::Arc<Mutex<Vec<String>>> =
            std::sync::Arc::new(Mutex::new(Vec::new()));
        let seen = headers.clone();
        let server = thread::spawn(move || {
            let listener = TcpListener::bind(format!("127.0.0.1:{port}")).unwrap();
            listener.set_nonblocking(true).unwrap();
            let deadline = std::time::Instant::now() + Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                let mut stream = match listener.accept() {
                    Ok((s, _)) => s,
                    Err(_) => {
                        thread::sleep(Duration::from_millis(10));
                        continue;
                    }
                };
                stream.set_nonblocking(false).ok();
                let mut buf = vec![0u8; 16384];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                let conditional = request
                    .lines()
                    .find(|l| l.to_ascii_lowercase().starts_with("if-none-match:"))
                    .unwrap_or("")
                    .to_string();
                seen.lock().unwrap().push(conditional.clone());
                let response = if !conditional.is_empty() {
                    "HTTP/1.1 304 Not Modified\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                } else {
                    let body = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>测试订阅</title><link>https://example.com</link><description>测试</description><item><title>第一篇</title><link>https://example.com/1</link><guid>1</guid></item></channel></rss>"#;
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/xml\r\nETag: \"dews-test\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        body.len(),
                        body
                    )
                };
                stream.write_all(response.as_bytes()).ok();
            }
        });

        let client = http_client().unwrap();
        let url = format!("http://127.0.0.1:{port}/feed.xml");
        let first = fetch_rss_conditional(&client, &url, None, None)
            .await
            .expect("首次抓取成功");
        let FeedFetch::Updated { parsed, etag, .. } = first else {
            panic!("首次抓取应返回完整订阅");
        };
        assert_eq!(parsed.title, "测试订阅");
        assert_eq!(etag.as_deref(), Some("\"dews-test\""));

        let second = fetch_rss_conditional(&client, &url, etag.as_deref(), None)
            .await
            .expect("条件请求成功");
        assert!(matches!(second, FeedFetch::NotModified));
        let seen = headers.lock().unwrap().clone();
        assert!(
            seen.iter().any(|h| h.contains("dews-test")),
            "第二次请求必须带上 If-None-Match：{seen:?}"
        );
        server.join().ok();
    }

    #[test]
    fn sync_reports_only_new_and_flag_changed_rows() {
        let mk = |id: &str, feed: &str, read: bool| Article {
            id: id.to_string(),
            feed_id: feed.to_string(),
            title: format!("t-{id}"),
            is_read: read,
            ..Article::default()
        };
        let mut data = AppData {
            articles: vec![mk("a1", "f1", true), mk("a2", "f1", false), mk("b1", "f2", false)],
            ..AppData::default()
        };

        let before = flag_snapshot(&data, "f1");
        assert_eq!(before.len(), 2, "快照只覆盖本订阅源");

        // One brand-new unread row, plus a read-flag flip on an existing row.
        data.articles.push(mk("a3", "f1", false));
        data.articles[1].is_read = true;

        let mut changed = Vec::new();
        collect_changes(&data, "f1", &before, &mut changed);

        let mut ids: Vec<&str> = changed.iter().map(|a| a.id.as_str()).collect();
        ids.sort();
        assert_eq!(
            ids,
            vec!["a2", "a3"],
            "只有新增行和标记变化的行需要回传给界面"
        );
        // The untouched row and the other feed's row must stay out of the diff.
        assert!(!ids.contains(&"a1"));
        assert!(!ids.contains(&"b1"));
        assert!(changed.iter().find(|a| a.id == "a2").unwrap().is_read);
        assert!(!changed.iter().find(|a| a.id == "a3").unwrap().is_read);
    }


    fn two_accounts() -> AppData {
        AppData {
            accounts: vec![
                Account {
                    id: 1,
                    kind: AccountKind::Local,
                    name: "news".to_string(),
                    is_active: true,
                    ..Account::default()
                },
                Account {
                    id: 2,
                    kind: AccountKind::FreshRSS,
                    name: "other".to_string(),
                    is_active: false,
                    ..Account::default()
                },
            ],
            groups: vec![
                FeedGroup { id: "g-news".into(), account_id: 1, name: "News".into() },
                FeedGroup { id: "g-other".into(), account_id: 2, name: "Other".into() },
            ],
            feeds: vec![
                Feed { id: "f-news".into(), account_id: 1, title: "News feed".into(), ..Feed::default() },
                Feed { id: "f-other".into(), account_id: 2, title: "Other feed".into(), ..Feed::default() },
            ],
            articles: vec![
                Article { id: "a-news".into(), account_id: 1, title: "共同关键词 Alpha".into(), ..Article::default() },
                Article { id: "a-other".into(), account_id: 2, title: "共同关键词 Alpha".into(), ..Article::default() },
            ],
            ..AppData::default()
        }
    }

    #[test]
    fn switching_accounts_leaves_exactly_one_active() {
        let mut data = two_accounts();
        assert_eq!(active_account_id(&data), Some(1));

        switch_account_in(&mut data, 2).unwrap();
        assert_eq!(active_account_id(&data), Some(2));
        assert!(!data.accounts[0].is_active);
        assert!(data.accounts[1].is_active);

        assert!(switch_account_in(&mut data, 999).is_err());
        assert_eq!(active_account_id(&data), Some(2), "a failed switch changes nothing");
    }

    #[test]
    fn account_scope_excludes_the_other_account() {
        let mut data = two_accounts();
        let (feeds, groups) = account_scope(&data);
        assert_eq!(feeds.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["f-news"]);
        assert_eq!(groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["g-news"]);

        switch_account_in(&mut data, 2).unwrap();
        let (feeds, groups) = account_scope(&data);
        assert_eq!(feeds.iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), vec!["f-other"]);
        assert_eq!(groups.iter().map(|g| g.id.as_str()).collect::<Vec<_>>(), vec!["g-other"]);
    }

    #[test]
    fn search_never_crosses_accounts() {
        let mut data = two_accounts();
        // Both articles match, but only the active one may be returned.
        assert_eq!(search_in_account(&data, "Alpha", &|_| None), vec!["a-news"]);

        switch_account_in(&mut data, 2).unwrap();
        assert_eq!(search_in_account(&data, "Alpha", &|_| None), vec!["a-other"]);
    }

    #[test]
    fn article_and_feed_gallery_overrides_take_precedence_over_auto_detection() {
        let body = concat!(
            "<p><img src=\"https://example.com/1.jpg\"></p><p>配文一</p>",
            "<p><img src=\"https://example.com/2.jpg\"></p><p>配文二</p>",
            "<p><img src=\"https://example.com/3.jpg\"></p><p>配文三</p>",
        );
        let article_body = ArticleContent {
            content_html: Some(body.to_string()),
            ..ArticleContent::default()
        };
        let mut data = AppData {
            feeds: vec![Feed {
                id: "f1".into(),
                gallery_disabled: false,
                ..Feed::default()
            }],
            articles: vec![Article {
                id: "a1".into(),
                feed_id: "f1".into(),
                ..Article::default()
            }],
            ..AppData::default()
        };
        // Auto-detected gallery: button shown and active.
        let layout = article_layout(&data, &data.articles[0], &article_body);
        assert!(layout.auto_gallery && layout.gallery);

        // Article-level manual off.
        data.articles[0].gallery_override = Some(false);
        let layout = article_layout(&data, &data.articles[0], &article_body);
        assert!(layout.auto_gallery && !layout.gallery);

        // Feed-level non-gallery wins when the article has no override.
        data.articles[0].gallery_override = None;
        data.feeds[0].gallery_disabled = true;
        let layout = article_layout(&data, &data.articles[0], &article_body);
        assert!(layout.auto_gallery && !layout.gallery);

        // Article-level manual on beats a non-gallery feed.
        data.articles[0].gallery_override = Some(true);
        let layout = article_layout(&data, &data.articles[0], &article_body);
        assert!(layout.auto_gallery && layout.gallery);
    }

}
