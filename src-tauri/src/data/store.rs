//! Local JSON document store + platform-native password protection
//! (Windows DPAPI / macOS Keychain).
//!
//! Article bodies can be huge (a few hundred MB after "获取全文"). They live
//! in a sidecar `content.json`, and body changes are appended as one-line
//! deltas to `content.log`; the whole sidecar is only rewritten when that log
//! is folded back in. Marking one article read or syncing a feed therefore
//! no longer rewrites the whole library. Full writes stay atomic (temp file +
//! rename); log appends are replayed on load and a torn final line is skipped.

use crate::data::model::{
    Account, AccountKind, AppData, AppSettings, Article, Feed, FeedGroup, PendingMark,
    PendingFeedEdit, PendingSubscription, PendingUnsubscribe,
};
use serde::{Deserialize, Serialize};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{Hash, Hasher};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Above this size the append-only body log is folded back into content.json.
/// Compaction rewrites the whole sidecar, so it should happen rarely (roughly
/// once per thousand new articles) instead of once per synced feed.
const CONTENT_LOG_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// Metadata written to data.json. Deliberately omits article bodies.
#[derive(Serialize)]
struct ArticleMeta<'a> {
    id: &'a str,
    account_id: i32,
    feed_id: &'a str,
    remote_id: &'a str,
    title: &'a str,
    author: Option<&'a str>,
    link: Option<&'a str>,
    published: i64,
    is_read: bool,
    is_starred: bool,
    is_archived: bool,
    snippet: Option<&'a str>,
    thumbnail_url: Option<&'a str>,
}

#[derive(Serialize)]
struct DataMeta<'a> {
    accounts: &'a [Account],
    groups: &'a [FeedGroup],
    feeds: &'a [Feed],
    articles: Vec<ArticleMeta<'a>>,
    settings: &'a AppSettings,
    pending_marks: &'a [PendingMark],
    pending_subscriptions: &'a [PendingSubscription],
    pending_feed_edits: &'a [PendingFeedEdit],
    pending_unsubscribes: &'a [PendingUnsubscribe],
}

#[derive(Clone, Serialize, Deserialize)]
struct ArticleContent {
    #[serde(default)]
    summary_html: Option<String>,
    content_html: Option<String>,
    content_text: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct ContentFile {
    articles: HashMap<String, ArticleContent>,
}

#[derive(Serialize)]
struct ContentRef<'a> {
    summary_html: Option<&'a str>,
    content_html: Option<&'a str>,
    content_text: Option<&'a str>,
}

#[derive(Serialize)]
struct ContentFileRef<'a> {
    articles: HashMap<&'a str, ContentRef<'a>>,
}

/// One line of `content.log`: the latest bodies of a single article. Appended
/// when a body is added, changed or cleared; replayed over `content.json` on
/// load, so a sync only writes the new articles instead of the whole library.
#[derive(Serialize, Deserialize)]
struct ContentDelta {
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
    content_path: PathBuf,
    content_log_path: PathBuf,
    write_lock: Mutex<()>,
    /// Fingerprint of the bodies as last written to disk, keyed by article id.
    /// Diffing against this map tells `save` exactly which bodies changed.
    body_hashes: Mutex<HashMap<String, u64>>,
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
        let content_path = content_dir.join("content.json");
        let content_log_path = content_dir.join("content.log");
        Self {
            path,
            content_path,
            content_log_path,
            write_lock: Mutex::new(()),
            body_hashes: Mutex::new(HashMap::new()),
        }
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
        let mut data: AppData = match serde_json::from_str(&json) {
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

        // Older builds kept bodies inline in data.json. When neither sidecar
        // file exists the inline bodies are already on `data`, so the only
        // work left is the one-time migration save below.
        let legacy = !self.content_path.exists() && !self.content_log_path.exists();
        if !legacy {
            let mut content = match read_content_base(&self.content_path) {
                Some(c) => c,
                None => {
                    eprintln!("正文数据读取失败，文章将只显示订阅摘要");
                    ContentFile::default()
                }
            };
            self.replay_content_log(&mut content);
            // Move each body out of the map instead of cloning it: with a
            // multi-hundred-MB sidecar this halves the peak memory during load.
            for article in &mut data.articles {
                if let Some(body) = content.articles.remove(&article.id) {
                    article.summary_html = body.summary_html;
                    article.content_html = body.content_html;
                    article.content_text = body.content_text;
                }
            }
            drop(content);
        }
        if legacy {
            // One-time migration; subsequent saves touch only changed bodies.
            let _ = self.save(&data);
        }
        if data.accounts.is_empty() {
            data.accounts.push(local_account());
        }
        // Seed the fingerprints from what was just loaded. Without this the
        // first save (e.g. a settings change on launch) would see every body
        // as new and rewrite the whole sidecar.
        self.seed_body_hashes(&data);
        data
    }

    fn seed_body_hashes(&self, data: &AppData) {
        let Ok(mut hashes) = self.body_hashes.lock() else {
            return;
        };
        hashes.clear();
        hashes.reserve(data.articles.len());
        for article in &data.articles {
            hashes.insert(article.id.clone(), body_fingerprint(article));
        }
    }

    /// Save metadata every time. Article bodies are appended to a small log
    /// when they change; the whole `content.json` is rewritten only on the
    /// first write and when that log is folded back in (compaction).
    pub fn save(&self, data: &AppData) -> Result<(), String> {
        let _guard = self.write_lock.lock().map_err(|e| e.to_string())?;
        let changed = {
            let mut hashes = self.body_hashes.lock().map_err(|e| e.to_string())?;
            let mut changed = Vec::new();
            let mut seen = HashSet::with_capacity(data.articles.len());
            for article in &data.articles {
                seen.insert(article.id.as_str());
                let fingerprint = body_fingerprint(article);
                if hashes.get(&article.id).copied() != Some(fingerprint) {
                    changed.push(article);
                    hashes.insert(article.id.clone(), fingerprint);
                }
            }
            // Forget articles that are gone so a reused id is written afresh.
            hashes.retain(|id, _| seen.contains(id.as_str()));
            changed
        };
        let has_base = self.content_path.exists();
        // Bodies first: if the process dies mid-save, the previous data.json
        // still has its inline copy (legacy) or the sidecar is complete.
        if !has_base {
            self.write_content(data)?;
            let _ = fs::remove_file(&self.content_log_path);
        } else if !changed.is_empty() {
            self.append_content_deltas(&changed)?;
            let log_size = fs::metadata(&self.content_log_path)
                .map(|m| m.len())
                .unwrap_or(0);
            if log_size > CONTENT_LOG_MAX_BYTES {
                self.write_content(data)?;
                let _ = fs::remove_file(&self.content_log_path);
            }
        }
        self.write_meta(data)?;
        Ok(())
    }

    fn append_content_deltas(&self, articles: &[&Article]) -> Result<(), String> {
        let mut buf = String::new();
        for article in articles {
            let delta = ContentDelta {
                id: article.id.clone(),
                summary_html: article.summary_html.clone(),
                content_html: article.content_html.clone(),
                content_text: article.content_text.clone(),
            };
            let line = serde_json::to_string(&delta).map_err(|e| e.to_string())?;
            buf.push_str(&line);
            buf.push('\n');
        }
        let file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.content_log_path)
            .map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        writer.write_all(buf.as_bytes()).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())
    }

    /// Apply appended deltas on top of the base file. A torn final line from
    /// a crash mid-append fails to parse and is skipped; earlier lines stay.
    fn replay_content_log(&self, content: &mut ContentFile) {
        let Ok(text) = fs::read_to_string(&self.content_log_path) else {
            return;
        };
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(delta) = serde_json::from_str::<ContentDelta>(line) {
                content.articles.insert(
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

    fn write_meta(&self, data: &AppData) -> Result<(), String> {
        let view = DataMeta {
            accounts: &data.accounts,
            groups: &data.groups,
            feeds: &data.feeds,
            articles: data
                .articles
                .iter()
                .map(|a| ArticleMeta {
                    id: &a.id,
                    account_id: a.account_id,
                    feed_id: &a.feed_id,
                    remote_id: &a.remote_id,
                    title: &a.title,
                    author: a.author.as_deref(),
                    link: a.link.as_deref(),
                    published: a.published,
                    is_read: a.is_read,
                    is_starred: a.is_starred,
                    is_archived: a.is_archived,
                    snippet: a.snippet.as_deref(),
                    thumbnail_url: a.thumbnail_url.as_deref(),
                })
                .collect(),
            settings: &data.settings,
            pending_marks: &data.pending_marks,
            pending_subscriptions: &data.pending_subscriptions,
            pending_feed_edits: &data.pending_feed_edits,
            pending_unsubscribes: &data.pending_unsubscribes,
        };
        atomic_write(&self.path, |w| serde_json::to_writer(w, &view).map_err(Into::into))
    }

    fn write_content(&self, data: &AppData) -> Result<(), String> {
        let mut articles = HashMap::new();
        for a in &data.articles {
            if a.summary_html.is_some() || a.content_html.is_some() || a.content_text.is_some() {
                articles.insert(
                    a.id.as_str(),
                    ContentRef {
                        summary_html: a.summary_html.as_deref(),
                        content_html: a.content_html.as_deref(),
                        content_text: a.content_text.as_deref(),
                    },
                );
            }
        }
        let view = ContentFileRef { articles };
        atomic_write(&self.content_path, |w| {
            serde_json::to_writer(w, &view).map_err(Into::into)
        })
    }
}

/// Cheap per-article fingerprint: presence, length and first/last 64 bytes of
/// each body. Lets `save` spot the handful of articles whose bodies changed
/// without hashing hundreds of MB on every save.
fn body_fingerprint(article: &Article) -> u64 {
    let mut hasher = DefaultHasher::new();
    for body in [
        &article.summary_html,
        &article.content_html,
        &article.content_text,
    ] {
        match body {
            Some(s) => {
                1u8.hash(&mut hasher);
                s.len().hash(&mut hasher);
                let bytes = s.as_bytes();
                let head = &bytes[..bytes.len().min(64)];
                let tail = &bytes[bytes.len().saturating_sub(64)..];
                head.hash(&mut hasher);
                tail.hash(&mut hasher);
            }
            None => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

/// Stream the base sidecar from disk instead of reading a ~100 MB string into
/// memory first; parsing directly from a buffered file keeps the peak lower.
fn read_content_base(path: &Path) -> Option<ContentFile> {
    let file = File::open(path).ok()?;
    serde_json::from_reader(BufReader::new(file)).ok()
}

fn atomic_write<F>(path: &Path, write: F) -> Result<(), String>
where
    F: FnOnce(&mut BufWriter<File>) -> Result<(), std::io::Error>,
{
    let tmp = path.with_extension("tmp");
    {
        let file = File::create(&tmp).map_err(|e| e.to_string())?;
        let mut writer = BufWriter::new(file);
        write(&mut writer).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
    }
    if path.exists() {
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    fs::rename(&tmp, path).map_err(|e| e.to_string())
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
        assert_eq!(loaded.articles[0].content_html.as_deref(), Some("<p>旧正文</p>"));
        assert!(store.content_path.exists(), "content sidecar must be created");
        let meta = fs::read_to_string(&path).unwrap();
        assert!(!meta.contains("旧正文"), "legacy body must leave data.json");
        let bodies = fs::read_to_string(store.content_path.as_path()).unwrap();
        assert!(bodies.contains("旧正文"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bodies_live_in_sidecar_and_survive_reload() {
        let dir = std::env::temp_dir().join(format!("ry_store_body_test_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        let mut article = Article::default();
        article.id = "a1".to_string();
        article.title = "测试".to_string();
        article.content_html = Some("<p>正文内容</p>".repeat(100));
        article.content_text = Some("正文内容".repeat(100));
        data.articles.push(article);
        store.save(&data).unwrap();

        let meta = fs::read_to_string(&path).unwrap();
        let base = fs::read_to_string(store.content_path.as_path()).unwrap_or_default();
        let log = fs::read_to_string(store.content_log_path.as_path()).unwrap_or_default();
        assert!(!meta.contains("正文内容"), "data.json must not hold bodies");
        assert!(
            base.contains("正文内容") || log.contains("正文内容"),
            "bodies must live in the content sidecar, not in data.json"
        );

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles.len(), 1);
        assert_eq!(
            reloaded.articles[0].content_html,
            data.articles[0].content_html
        );
        let _ = fs::remove_dir_all(&dir);
    }

    fn body_article(id: &str, html: &str) -> Article {
        let mut article = Article::default();
        article.id = id.to_string();
        article.title = id.to_string();
        article.content_html = Some(html.to_string());
        article.content_text = Some(html.to_string());
        article
    }

    #[test]
    fn body_changes_are_appended_as_deltas_and_replayed_on_load() {
        let dir = std::env::temp_dir().join(format!("ry_store_delta_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        data.articles.push(body_article("a1", "<p>第一版</p>"));
        store.save(&data).unwrap();
        let base_before = fs::read_to_string(store.content_path.as_path()).unwrap();

        data.articles[0].content_html = Some("<p>第二版</p>".to_string());
        data.articles.push(body_article("a2", "<p>新文章</p>"));
        store.save(&data).unwrap();

        // The big base file is untouched; only the small delta log grew.
        let base_after = fs::read_to_string(store.content_path.as_path()).unwrap();
        assert_eq!(base_before, base_after);
        let log = fs::read_to_string(store.content_log_path.as_path()).unwrap();
        assert!(log.contains("第二版") && log.contains("新文章"));

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        let by_id: HashMap<_, _> = reloaded
            .articles
            .iter()
            .map(|a| (a.id.as_str(), a.content_html.as_deref()))
            .collect();
        assert_eq!(by_id.get("a1"), Some(&Some("<p>第二版</p>")));
        assert_eq!(by_id.get("a2"), Some(&Some("<p>新文章</p>")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cleared_body_stays_cleared_and_torn_log_line_is_ignored() {
        let dir = std::env::temp_dir().join(format!("ry_store_clear_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        data.articles.push(body_article("a1", "<p>正文</p>"));
        store.save(&data).unwrap();

        data.articles[0].content_html = None;
        data.articles[0].content_text = None;
        store.save(&data).unwrap();
        // Simulate a crash halfway through the next append.
        {
            use std::io::Write as _;
            let mut f = fs::OpenOptions::new()
                .append(true)
                .open(&store.content_log_path)
                .unwrap();
            f.write_all("{\"id\":\"a2\",\"content_html\":\"<p>半截".as_bytes()).unwrap();
        }

        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles[0].content_html, None);
        assert_eq!(reloaded.articles[0].content_text, None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn large_log_is_compacted_into_base_file() {
        let dir = std::env::temp_dir().join(format!("ry_store_compact_{}", std::process::id()));
        let path = dir.join("data.json");
        let _ = fs::remove_dir_all(&dir);
        let store = JsonAppStore::new(Some(path.clone()));
        let mut data = store.load();
        let chunk = "x".repeat(600 * 1024);
        let count = (CONTENT_LOG_MAX_BYTES / (600 * 1024)) as usize + 2;
        for i in 0..count {
            data.articles.push(body_article(&format!("a{i}"), &chunk));
            store.save(&data).unwrap();
        }
        // Compaction ran at least once, so the log holds only the tail written
        // after the last fold instead of the whole 16 MB+ of appended bodies.
        let log_size = fs::metadata(&store.content_log_path)
            .map(|m| m.len())
            .unwrap_or(0);
        assert!(
            log_size < CONTENT_LOG_MAX_BYTES,
            "log must be folded into content.json once it grows past the limit"
        );
        let base = fs::read_to_string(store.content_path.as_path()).unwrap();
        assert!(base.contains(chunk.as_str()));
        let reloaded = JsonAppStore::new(Some(path.clone())).load();
        assert_eq!(reloaded.articles.len(), count);
        assert_eq!(reloaded.articles[count - 1].content_html.as_deref(), Some(chunk.as_str()));
        let _ = fs::remove_dir_all(&dir);
    }
}
