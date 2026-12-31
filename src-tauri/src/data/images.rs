//! Download images found in an extracted article body and store them as
//! content-addressed files served through Tauri's `dews-img` protocol. Many
//! sites reject hotlinked images without a Referer, and the reading pane
//! renders via `srcDoc`, so remote URLs would otherwise break — while base64
//! data URLs would inflate storage, IPC and WebView memory by ~33%.

use regex::Regex;
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use url::Url;

const MAX_IMAGES: usize = 40;
const MAX_PER_IMAGE: usize = 8 * 1024 * 1024;
const MAX_TOTAL: usize = 32 * 1024 * 1024;
/// Bound concurrent image requests so a slow image host cannot saturate the
/// connection pool and hold up the rest of an article's full-text fetch.
const MAX_CONCURRENT_DOWNLOADS: usize = 6;
/// Fallback request (no Referer) gets a shorter ceiling than the main one.
const FALLBACK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

/// Process-wide permit shared by full-text image embedding and on-demand
/// image repair. Without this, a single article with 40 broken images can
/// launch 40 concurrent downloads on top of an active full-text fetch.
pub fn image_download_semaphore() -> &'static Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    SEM.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_DOWNLOADS)))
}

/// Bytes currently in flight for on-demand repairs. Returned to the pool as
/// soon as an image is encoded, so a long session never accumulates a global
/// download budget that eventually exhausts itself.
pub fn global_inflight_bytes() -> &'static AtomicUsize {
    static BYTES: OnceLock<AtomicUsize> = OnceLock::new();
    BYTES.get_or_init(|| AtomicUsize::new(0))
}

struct InflightGuard<'a> {
    bytes: &'a AtomicUsize,
    len: usize,
}

impl Drop for InflightGuard<'_> {
    fn drop(&mut self) {
        self.bytes.fetch_sub(self.len, Ordering::AcqRel);
    }
}

fn img_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap())
}

fn src_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\bsrc\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#).unwrap()
    })
}

fn srcset_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\ssrcset\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#).unwrap()
    })
}

/// Alternate URL attributes must not survive inlining: the renderer would
/// otherwise promote `file`/`zoomfile` over the embedded data URL.
fn alt_source_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)\s(?:data-src|data-original|data-lazy-src|data-echo|data-srcset|data-file|data-url|file|zoomfile)\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#,
        )
        .unwrap()
    })
}

fn unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let pattern = format!(
        r#"(?i)\b{name}\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#
    );
    let re = Regex::new(&pattern).ok()?;
    let caps = re.captures(tag)?;
    let value = caps
        .get(1)
        .or_else(|| caps.get(2))
        .or_else(|| caps.get(3))?
        .as_str();
    Some(unescape(value).trim().to_string())
}

fn is_placeholder(value: &str) -> bool {
    let v = value.to_ascii_lowercase();
    if v.starts_with("data:image/") && value.len() < 512 {
        return true;
    }
    // Discuz forums (Chiphell and friends) put `static/image/common/none.gif`
    // in `src` and keep the real attachment in `file`/`zoomfile`. Treat the
    // well-known blank assets as placeholders so the real URL wins.
    let path = v.split(['?', '#']).next().unwrap_or("");
    let name = path.rsplit('/').next().unwrap_or("");
    matches!(
        name,
        "blank.gif"
            | "blank.jpg"
            | "loading.gif"
            | "placeholder.gif"
            | "pixel.gif"
            | "space.gif"
            | "transparent.gif"
    ) || name.starts_with("none.")
}

/// Pick the best image URL from an <img> tag, including common lazy-loading
/// attributes. Returns the resolved absolute URL.
fn image_url(tag: &str, page_url: &str) -> Option<String> {
    let src = attr(tag, "src").filter(|s| !s.is_empty() && !is_placeholder(s));
    let lazy = [
        "data-src",
        "data-original",
        "data-lazy-src",
        "data-echo",
        "file",
        "zoomfile",
        "data-file",
        "data-url",
    ]
    .iter()
    .find_map(|name| attr(tag, name).filter(|s| !s.is_empty() && !is_placeholder(s)));

    let mut candidate = if let Some(s) = src {
        s
    } else if let Some(l) = lazy {
        l
    } else {
        // srcset: "small.jpg 320w, large.jpg 800w" -> first URL
        let srcset = attr(tag, "srcset")?;
        srcset
            .split(',')
            .next()?
            .split_whitespace()
            .next()?
            .to_string()
    };
    if candidate.starts_with("//") {
        candidate = format!("https:{candidate}");
    }
    let base = Url::parse(page_url).ok()?;
    let resolved = base.join(&candidate).ok()?;
    if !matches!(resolved.scheme(), "http" | "https") {
        return None;
    }
    Some(resolved.to_string())
}

fn sniff_mime(bytes: &[u8], url: &str, header: Option<&str>) -> Option<String> {
    if let Some(raw) = header {
        let mime = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if mime.starts_with("image/")
            && mime
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '/' | '+' | '-' | '.'))
        {
            return Some(mime);
        }
    }
    let bytes_mime = if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"BM") {
        Some("image/bmp")
    } else {
        None
    };
    if let Some(mime) = bytes_mime {
        return Some(mime.to_string());
    }
    let lower = url.to_ascii_lowercase();
    let ext = lower.rsplit(['?', '#']).next().unwrap_or("");
    let guessed = if ext.ends_with(".png") {
        "image/png"
    } else if ext.ends_with(".jpg") || ext.ends_with(".jpeg") {
        "image/jpeg"
    } else if ext.ends_with(".gif") {
        "image/gif"
    } else if ext.ends_with(".webp") {
        "image/webp"
    } else {
        return None;
    };
    Some(guessed.to_string())
}

/// URL prefix used by the WebView to load content-addressed local images.
/// Tauri 2 maps custom schemes to `http://<scheme>.localhost/` on Windows and
/// `<scheme>://localhost/` on macOS/Linux.
pub const STORED_IMAGE_PREFIX: &str = if cfg!(target_os = "windows") {
    "http://dews-img.localhost/"
} else {
    "dews-img://localhost/"
};

pub fn stored_image_url(key: &str) -> String {
    format!("{STORED_IMAGE_PREFIX}{key}")
}

pub fn is_stored_image_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("dews-img://")
        || lower.starts_with("http://dews-img.localhost/")
        || lower.starts_with("https://dews-img.localhost/")
}

/// Deterministic content address, independent of Rust's hasher version.
fn content_key(bytes: &[u8]) -> String {
    fn fnv1a(bytes: &[u8], seed: u64) -> u64 {
        let mut h = seed;
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }
    format!(
        "{:016x}{:016x}",
        fnv1a(bytes, 0xcbf29ce484222325),
        fnv1a(bytes, 0x84222325cbf29ce4)
    )
}

fn ext_for_mime(mime: &str) -> Option<&'static str> {
    match mime {
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        "image/bmp" => Some("bmp"),
        _ => None,
    }
}

/// Store one image under `images_dir`, keyed by its content hash. Identical
/// images across articles share one file and one atomic write.
pub fn store_image_bytes(dir: &std::path::Path, mime: &str, bytes: &[u8]) -> Result<String, String> {
    let ext = ext_for_mime(mime).ok_or_else(|| "不支持的图片格式".to_string())?;
    let key = format!("{}.{}", content_key(bytes), ext);
    let path = dir.join(&key);
    if path.exists() {
        return Ok(key);
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::data::store::atomic_write(&path, |w| w.write_all(bytes).map_err(Into::into))?;
    Ok(key)
}

/// Delete content-addressed images that are no longer referenced by any
/// stored article body. Runs once at startup in the background so deleted
/// articles and failed on-demand repairs do not accumulate on disk forever.
pub fn gc_unreferenced_images(
    bodies_dir: &Path,
    images_dir: &Path,
    started: std::time::SystemTime,
) -> usize {
    fn referenced_keys(bodies_dir: &Path) -> std::collections::HashSet<String> {
        fn key_re() -> &'static Regex {
            static RE: OnceLock<Regex> = OnceLock::new();
            RE.get_or_init(|| {
                Regex::new(r"(?:dews-img://localhost/|dews-img\.localhost/)([0-9a-f]{32}\.[a-z]+)")
                    .unwrap()
            })
        }
        let mut keys = std::collections::HashSet::new();
        let Ok(entries) = std::fs::read_dir(bodies_dir) else {
            return keys;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for caps in key_re().captures_iter(&text) {
                if let Some(m) = caps.get(1) {
                    keys.insert(m.as_str().to_string());
                }
            }
        }
        keys
    }

    let alive = referenced_keys(bodies_dir);
    let Ok(entries) = std::fs::read_dir(images_dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if stored_image_path(images_dir, &name).is_none() || alive.contains(&name) {
            continue;
        }
        let fresh = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|mtime| mtime >= started);
        if !fresh && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// Validate and resolve a stored image key. Only the exact content-addressed
/// filename shape is accepted, so request paths cannot escape `images/`.
pub fn stored_image_path(dir: &std::path::Path, key: &str) -> Option<(std::path::PathBuf, &'static str)> {
    let (hash, ext) = key.split_once('.')?;
    if hash.len() != 32 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mime = match ext {
        "png" => "image/png",
        "jpg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => return None,
    };
    Some((dir.join(key), mime))
}

fn reserve_inflight(inflight: &AtomicUsize, len: usize) -> Option<InflightGuard<'_>> {
    loop {
        let current = inflight.load(Ordering::Acquire);
        if current.saturating_add(len) > MAX_TOTAL {
            return None;
        }
        if inflight
            .compare_exchange_weak(current, current + len, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            return Some(InflightGuard { bytes: inflight, len });
        }
    }
}

async fn fetch_image_bytes(
    client: &reqwest::Client,
    url: &str,
    referer: Option<&str>,
    inflight: &AtomicUsize,
) -> Option<(Vec<u8>, String)> {
    let mut request = client.get(url).header(
        reqwest::header::ACCEPT,
        "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
    );
    if let Some(referer) = referer {
        request = request.header(reqwest::header::REFERER, referer);
    }
    let response = request.send().await.ok()?.error_for_status().ok()?;
    let reserve = response
        .content_length()
        .unwrap_or(0)
        .min(MAX_PER_IMAGE as u64) as usize;
    let _guard = reserve_inflight(inflight, reserve.max(1))?;
    let mime_header = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = crate::data::http_limit::read_limited_bytes(response, MAX_PER_IMAGE)
        .await
        .ok()?;
    if bytes.is_empty() {
        return None;
    }
    let mime = sniff_mime(&bytes, url, mime_header.as_deref())?;
    Some((bytes, mime))
}

/// Download and store one image under `images_dir`, returning its local URL.
/// Shares the global concurrency semaphore and in-flight byte budget with
/// full-text embedding, so broken images cannot create an unbounded burst.
pub async fn download_image_ref(
    client: &reqwest::Client,
    url: &str,
    referer: &str,
    images_dir: &std::path::Path,
) -> Option<String> {
    let _permit = image_download_semaphore().clone().acquire_owned().await.ok()?;
    download_image_ref_unpermitted(client, url, referer, images_dir).await
}

/// Ordered Referer candidates for one image host.
///
/// WeChat's image CDN answers a foreign Referer (for example a Sogou search
/// redirect, which is what WeChat-mirror RSS feeds link to) with HTTP 200 and
/// a "hotlinking forbidden" placeholder picture. It serves the real image to
/// `mp.weixin.qq.com` or to no Referer at all, so never send the article URL
/// there.
fn referer_candidates(url: &str, referer: &str) -> [Option<String>; 2] {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
        .unwrap_or_default();
    let wechat = host == "mmbiz.qpic.cn"
        || host == "mmbiz.qlogo.cn"
        || host.ends_with(".mmbiz.qpic.cn");
    if wechat {
        [Some("https://mp.weixin.qq.com/".to_string()), None]
    } else {
        [
            (!referer.trim().is_empty()).then(|| referer.to_string()),
            None,
        ]
    }
}

/// Same as `download_image_ref` for callers that already hold a permit.
async fn download_image_ref_unpermitted(
    client: &reqwest::Client,
    url: &str,
    referer: &str,
    images_dir: &std::path::Path,
) -> Option<String> {
    let inflight = global_inflight_bytes();
    let mut candidates = referer_candidates(url, referer);
    for (index, candidate) in candidates.iter_mut().enumerate() {
        let attempt = fetch_image_bytes(client, url, candidate.as_deref(), inflight);
        let result = if index == 0 {
            attempt.await
        } else {
            // Some image hosts reject a third-party Referer (or require no
            // Referer at all) even though they allow direct hotlinking.
            tokio::time::timeout(FALLBACK_TIMEOUT, attempt).await.ok().flatten()
        };
        if let Some(found) = result.and_then(|pair| save_image(images_dir, pair)) {
            return Some(found);
        }
    }
    None
}

fn save_image(dir: &Path, (bytes, mime): (Vec<u8>, String)) -> Option<String> {
    let key = store_image_bytes(dir, &mime, &bytes).ok()?;
    Some(stored_image_url(&key))
}

fn rewrite_tag(tag: &str, src: &str) -> String {
    let replacement = format!("src=\"{src}\"");
    let mut out = if src_re().is_match(tag) {
        src_re().replace(tag, replacement.as_str()).into_owned()
    } else {
        let head = tag.trim_end_matches('>').trim_end();
        format!("{head} {replacement}>")
    };
    // srcset and forum-specific URL attributes would make the browser fetch
    // the remote copy again (and could override the local image URL).
    out = srcset_re().replace_all(&out, "").into_owned();
    out = alt_source_re().replace_all(&out, "").into_owned();
    out
}

/// Download every supported image in `html` to `images_dir` and rewrite its
/// `src` to a local `dews-img` URL. Images that fail to download keep their
/// original URL for the on-demand repair path.
pub async fn embed_images(
    client: &reqwest::Client,
    page_url: &str,
    html: &str,
    images_dir: &std::path::Path,
) -> String {
    let re = img_re();
    let tags: Vec<(usize, String)> = re
        .find_iter(html)
        .map(|m| (m.start(), m.as_str().to_string()))
        .collect();
    if tags.is_empty() {
        return html.to_string();
    }

    let permits = image_download_semaphore();
    let mut jobs = JoinSet::new();
    for (idx, tag) in tags.iter().take(MAX_IMAGES).enumerate() {
        let Some(url) = image_url(&tag.1, page_url) else {
            continue;
        };
        let client = client.clone();
        let referer = page_url.to_string();
        let dir = images_dir.to_path_buf();
        let permits = permits.clone();
        jobs.spawn(async move {
            let _permit = permits.acquire_owned().await.ok();
            let src = download_image_ref_unpermitted(&client, &url, &referer, &dir).await;
            (idx, src)
        });
    }
    let mut replacements: HashMap<usize, String> = HashMap::new();
    // Drain every job: a failed/panicked download must not abort the loop and
    // leave the remaining successfully downloaded images un-rewritten.
    while let Some(result) = jobs.join_next().await {
        if let Ok((idx, Some(src))) = result {
            if let Some(tag) = tags.get(idx) {
                replacements.insert(idx, rewrite_tag(&tag.1, &src));
            }
        }
    }
    let mut out = html.to_string();
    for (idx, (start, tag)) in tags.iter().enumerate().rev() {
        if let Some(new_tag) = replacements.get(&idx) {
            out.replace_range(*start..*start + tag.len(), new_tag);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wechat_images_use_mp_referer_or_none() {
        let mm = "https://mmbiz.qpic.cn/mmbiz_jpg/abc/640?wx_fmt=jpeg";
        assert_eq!(
            referer_candidates(mm, "https://weixin.sogou.com/weixin?type=2"),
            [Some("https://mp.weixin.qq.com/".to_string()), None]
        );
        assert_eq!(
            referer_candidates("https://example.com/a.jpg", "https://example.com/post/1"),
            [Some("https://example.com/post/1".to_string()), None]
        );
        // Missing article Referer must never become a bogus localhost header.
        assert_eq!(
            referer_candidates("https://example.com/a.jpg", ""),
            [None, None]
        );
    }

    #[test]
    fn picks_lazy_src_and_resolves_relative_url() {
        let tag = r#"<img class="lazy" src="data:image/gif;base64,R0lGODlhAQABAAAAACw=" data-src="/uploads/pic.jpg" alt="x">"#;
        let url = image_url(tag, "https://example.com/thread/123.html").unwrap();
        assert_eq!(url, "https://example.com/uploads/pic.jpg");
    }

    #[test]
    fn picks_discuz_file_over_none_gif_placeholder() {
        let tag = r#"<img id="aimg_1" src="static/image/common/none.gif" zoomfile="https://static.chiphell.com/forum/a.jpg" file="https://static.chiphell.com/forum/a.jpg" class="zoom">"#;
        let url = image_url(tag, "https://www.chiphell.com/thread-1-1.html").unwrap();
        assert_eq!(url, "https://static.chiphell.com/forum/a.jpg");
    }

    #[test]
    fn strips_forum_url_attributes_when_inlining() {
        let tag = r#"<img src="none.gif" file="https://static.chiphell.com/a.jpg" zoomfile="https://static.chiphell.com/a.jpg" alt="x">"#;
        let out = rewrite_tag(tag, "data:image/jpeg;base64,QUJD");
        assert!(out.contains("src=\"data:image/jpeg;base64,QUJD\""));
        assert!(!out.contains("file="));
        assert!(!out.contains("zoomfile="));
        assert!(out.contains("alt=\"x\""));
    }

    #[test]
    fn skips_non_http_sources() {
        assert_eq!(image_url(r#"<img src="javascript:alert(1)">"#, "https://example.com/a"), None);
        assert_eq!(image_url(r#"<img src="data:image/png;base64,AAAA">"#, "https://example.com/a"), None);
    }

    #[test]
    fn rewrites_src_and_drops_srcset() {
        let tag = r#"<img src="old.jpg" srcset="old.jpg 1x, big.jpg 2x" alt="a">"#;
        let out = rewrite_tag(tag, "data:image/png;base64,QUJD");
        assert!(out.contains("src=\"data:image/png;base64,QUJD\""));
        assert!(!out.contains("srcset"));
        assert!(out.contains("alt=\"a\""));
    }

    #[test]
    fn sniffs_magic_bytes() {
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0];
        assert_eq!(sniff_mime(&png, "no-ext", None).as_deref(), Some("image/png"));
    }

    #[tokio::test]
    async fn downloads_with_referer_and_inlines_png() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let page = format!("http://127.0.0.1:{port}/post/1");
        let expected_referer = page.clone();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(
                request.contains(&format!("referer: {expected_referer}")),
                "missing referer: {request}"
            );
            let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&png).await.unwrap();
        });
        let html = format!("<p>正文内容</p><img src=\"http://127.0.0.1:{port}/pic.png\" alt=\"p\">");
        let dir = std::env::temp_dir().join(format!("dews_img_referer_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = embed_images(&reqwest::Client::new(), &page, &html, &dir).await;
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
        let key = store_image_bytes(&dir, "image/png", &png).unwrap();
        assert!(out.contains(&stored_image_url(&key)), "got: {out}");
        assert!(dir.join(&key).exists());
        assert!(out.contains("alt=\"p\""));
        let _ = std::fs::remove_dir_all(&dir);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn falls_back_to_no_referer_when_host_rejects_referer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let page = format!("http://127.0.0.1:{port}/post/1");
        let server = tokio::spawn(async move {
            let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
            let mut buf = vec![0u8; 8192];
            // First attempt carries the article Referer and is rejected.
            let (mut socket, _) = listener.accept().await.unwrap();
            let n = socket.read(&mut buf).await.unwrap();
            assert!(String::from_utf8_lossy(&buf[..n])
                .to_ascii_lowercase()
                .contains("referer: "));
            socket
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .unwrap();
            // Fallback must omit the Referer header entirely.
            let (mut socket, _) = listener.accept().await.unwrap();
            let n = socket.read(&mut buf).await.unwrap();
            let request = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(!request.contains("referer:"), "unexpected referer: {request}");
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&png).await.unwrap();
        });
        let html = format!("<img src=\"http://127.0.0.1:{port}/pic.png\" alt=\"p\">");
        let dir = std::env::temp_dir().join(format!("dews_img_fallback_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let out = embed_images(&reqwest::Client::new(), &page, &html, &dir).await;
        assert!(out.contains(STORED_IMAGE_PREFIX), "got: {out}");
        let _ = std::fs::remove_dir_all(&dir);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn discuz_attachment_survives_extract_inline_and_render() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            socket.read(&mut buf).await.unwrap();
            let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4];
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                png.len()
            );
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(&png).await.unwrap();
        });
        let page = format!("http://127.0.0.1:{port}/thread/1.html");
        let prose = "这是一段足够长的正文内容，用来让文本密度评分选中这个帖子正文块，验证图片地址在提取后被正确保留。".repeat(3);
        let html = format!(
            r#"<html><body><div class="post"><td class="t_f" id="postmessage_1"><img src="static/image/common/none.gif" file="http://127.0.0.1:{port}/a.png" zoomfile="http://127.0.0.1:{port}/a.png" alt="a"><p>{prose}</p></td></div></body></html>"#
        );

        let extracted = crate::data::fulltext::extract(&html);
        let dir = std::env::temp_dir().join(format!("dews_img_discuz_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let body = embed_images(&reqwest::Client::new(), &page, &extracted, &dir).await;
        let rendered = crate::data::article_html::render(
            Some(&body),
            Some(&page),
            false,
            16,
            None,
            crate::data::article_html::ReadingStyle::default(),
        );
        assert!(rendered.contains(STORED_IMAGE_PREFIX), "got: {rendered}");
        assert!(!rendered.contains("none.gif"));
        assert!(!rendered.contains("zoomfile="));
        let _ = std::fs::remove_dir_all(&dir);
        server.await.unwrap();
    }
}
