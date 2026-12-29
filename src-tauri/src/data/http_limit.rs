//! Bounded streaming reads for every HTTP response in the app.
//!
//! `reqwest::Response::bytes()` / `text()` allocate as much as the server
//! sends, so a misbehaving or hostile endpoint can push the process into a
//! multi-gigabyte spike before any length check runs. Every read goes through
//! `read_limited_bytes` / `read_limited_text`, which check `Content-Length`
//! first and then cap the streamed chunks at `limit`.

use reqwest::Response;

/// HTML pages (RSS/Atom feeds and full-text article pages).
pub const MAX_HTML_RESPONSE: usize = 16 * 1024 * 1024;
/// GReader JSON payloads (subscription lists and stream pages).
pub const MAX_JSON_RESPONSE: usize = 32 * 1024 * 1024;
/// Login / error / token bodies, which are normally a few hundred bytes.
pub const MAX_SMALL_RESPONSE: usize = 64 * 1024;
/// HTML page scanned for `<link rel="icon">` candidates.
pub const MAX_FAVICON_PAGE: usize = 400_000;

fn too_large(limit: usize, content_length: Option<u64>) -> String {
    format!(
        "响应体超过大小上限（{} 字节，上限 {} 字节）",
        content_length.unwrap_or(0),
        limit
    )
}

/// Read at most `limit` bytes, streaming chunk by chunk.
pub async fn read_limited_bytes(mut response: Response, limit: usize) -> Result<Vec<u8>, String> {
    if let Some(len) = response.content_length() {
        if len > limit as u64 {
            return Err(too_large(limit, Some(len)));
        }
    }
    let capacity = response
        .content_length()
        .unwrap_or(0)
        .min(limit as u64) as usize;
    let mut out = Vec::with_capacity(capacity);
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if out.len().saturating_add(chunk.len()) > limit {
            return Err(too_large(limit, None));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Read at most `limit` bytes as UTF-8 (lossy for mislabeled charsets).
pub async fn read_limited_text(response: Response, limit: usize) -> Result<String, String> {
    let bytes = read_limited_bytes(response, limit).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
