//! Self-contained styled HTML for the reading pane, ported from ArticleHtmlRenderer.cs.
//! Scripts and event handlers are stripped; only presentation CSS is injected.

use super::html;
use html_escape::encode_text;
use regex::Regex;
use std::sync::OnceLock;

/// Rust regex has no backreferences, so build one pattern per tag.
fn strip_junk_blocks(html: &str) -> String {
    const TAGS: &[&str] = &[
        "script", "style", "noscript", "svg", "iframe", "nav", "header", "footer", "aside",
        "form", "button", "object", "embed",
    ];
    let mut s = html.to_string();
    for tag in TAGS {
        if let Ok(re) = Regex::new(&format!(r"(?is)<{tag}\b[^>]*>.*?</{tag}>")) {
            s = re.replace_all(&s, " ").to_string();
        }
    }
    s
}

fn event_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)\son[a-z]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#).unwrap()
    })
}

fn javascript_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?is)\b(href|src|action)\s*=\s*(?:"\s*javascript:[^"]*"|'\s*javascript:[^']*')"#).unwrap()
    })
}

fn article_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<article\b[^>]*>(.*?)</article>").unwrap())
}

fn main_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<main\b[^>]*>(.*?)</main>").unwrap())
}

fn anchor_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)<a\s").unwrap())
}

fn font_unsafe_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[;{}<>\r\n]").unwrap())
}

pub fn clean(html: Option<&str>) -> String {
    let html = match html {
        Some(h) if !h.trim().is_empty() => h,
        _ => return String::new(),
    };
    let mut s = strip_junk_blocks(html);
    s = event_re().replace_all(&s, "").to_string();
    s = javascript_re().replace_all(&s, "").to_string();

    let matched = article_re().captures(&s).or_else(|| main_re().captures(&s));
    if let Some(caps) = matched {
        let inner = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        if inner.len() > 200 {
            s = inner.to_string();
        }
    }
    s.trim().to_string()
}

/// Width of one leading whitespace character in Chinese-character (em) units.
/// Regular ASCII spaces are collapsed by the browser and ignored.
fn indent_width(c: char) -> f32 {
    match c {
        '\u{3000}' => 1.0, // ideographic space (　)
        '\u{2003}' => 1.0, // em space (&emsp;)
        '\u{205f}' => 1.0, // medium mathematical space
        '\u{2002}' => 0.5, // en space (&ensp;)
        '\u{2007}' => 0.5, // figure space
        '\u{00a0}' => 0.5, // no-break space (&nbsp;)
        '\u{2008}' => 0.25, // punctuation space
        '\u{2009}' => 0.25, // thin space (&thinsp;)
        '\u{200a}' => 0.125, // hair space
        '\t' => 1.0,
        _ => 0.0,
    }
}

/// Decode a leading HTML entity so `&nbsp;`, `&emsp;`, `&#12288;` etc. are
/// measured like their literal characters.
fn leading_entity(s: &str) -> Option<(char, usize)> {
    let rest = s.strip_prefix('&')?;
    let semi = rest.find(';')?;
    if semi == 0 || semi > 10 {
        return None;
    }
    let name = &rest[..semi];
    let ch = match name.to_ascii_lowercase().as_str() {
        "nbsp" => '\u{00a0}',
        "emsp" => '\u{2003}',
        "ensp" => '\u{2002}',
        "thinsp" => '\u{2009}',
        "numsp" => '\u{2007}',
        "puncsp" => '\u{2008}',
        "hairsp" => '\u{200a}',
        "mediumsp" => '\u{205f}',
        "ideographicspace" => '\u{3000}',
        _ => {
            let code = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok()?
            } else if let Some(dec) = name.strip_prefix('#') {
                dec.parse::<u32>().ok()?
            } else {
                return None;
            };
            char::from_u32(code)?
        }
    };
    Some((ch, 1 + semi + 1))
}

/// Measure the whitespace that opens the first text run of a paragraph, in
/// Chinese-character units. Inline tags and comments are skipped; ASCII
/// whitespace collapses in HTML so it does not count.
fn leading_indent_em(inner: &str) -> f32 {
    let mut rest = inner;
    let mut width = 0.0f32;
    loop {
        if rest.is_empty() {
            return width;
        }
        if rest.starts_with("<!--") {
            match rest.find("-->") {
                Some(i) => {
                    rest = &rest[i + 3..];
                    continue;
                }
                None => return width,
            }
        }
        if rest.starts_with('<') {
            match rest.find('>') {
                Some(i) => {
                    rest = &rest[i + 1..];
                    continue;
                }
                None => return width,
            }
        }
        let (ch, consumed) = if rest.starts_with('&') {
            match leading_entity(rest) {
                Some((c, n)) => (c, n),
                None => ('&', 1),
            }
        } else {
            let c = rest.chars().next().unwrap_or('\0');
            (c, c.len_utf8())
        };
        rest = &rest[consumed..];
        if matches!(ch, ' ' | '\n' | '\r' | '\u{000c}') {
            continue;
        }
        let w = indent_width(ch);
        if w == 0.0 {
            return width;
        }
        width += w;
        if width >= 1.0 {
            return width;
        }
    }
}

fn paragraph_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<p\b[^>]*>.*?</p>").unwrap())
}

/// Feeds such as Caixin already indent their paragraphs (typically two
/// full-width spaces or `&emsp;`/`&nbsp;` runs). Tag those paragraphs so the
/// injected CSS drops the reader's first-line indent for them only; plain
/// paragraphs keep the configured indent.
fn mark_native_indent_paragraphs(html: &str) -> String {
    paragraph_re()
        .replace_all(html, |caps: &regex::Captures| {
            let whole = caps.get(0).unwrap().as_str();
            let Some(open_end) = whole.find('>') else {
                return whole.to_string();
            };
            let open = &whole[..=open_end];
            if open.contains("data-dews-indent") {
                return whole.to_string();
            }
            // The regex guarantees a four-byte `</p>` (any case) at the end.
            if whole.len() < open_end + 5 {
                return whole.to_string();
            }
            let inner = &whole[open_end + 1..whole.len() - 4];
            if leading_indent_em(inner) >= 1.0 {
                format!(
                    "{} data-dews-indent=\"native\">{}",
                    &open[..open.len() - 1],
                    &whole[open_end + 1..]
                )
            } else {
                whole.to_string()
            }
        })
        .into_owned()
}

pub fn sanitize_font_family(family: Option<&str>) -> String {    let family = match family {
        Some(f) if !f.trim().is_empty() => f,
        _ => return "Microsoft YaHei".to_string(),
    };
    let s = font_unsafe_re()
        .replace_all(family, "")
        .replace('"', "")
        .replace('\'', "")
        .trim()
        .to_string();
    if s.is_empty() || s.chars().count() > 120 {
        "Microsoft YaHei".to_string()
    } else {
        s
    }
}

fn html_encode(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// How the reading pane builds its outline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TocMode {
    /// Expanded beside the text column when the pane is wide enough.
    Auto,
    /// Always starts as the small floating button.
    Button,
    /// No outline at all.
    Off,
}

impl TocMode {
    /// Unknown values fall back to `Auto`, so a settings file written by an
    /// older build keeps working.
    pub fn from_setting(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" => TocMode::Off,
            "button" => TocMode::Button,
            _ => TocMode::Auto,
        }
    }
}

/// Typography controls for the reading pane. Values are clamped in `render`.
#[derive(Debug, Clone, Copy)]
pub struct ReadingStyle {
    pub margin_px: i32,
    pub line_height: f64,
    pub indent_chars: i32,
    pub toc: TocMode,
    pub gallery_columns: i32,
    /// Manual override of the image-first waterfall layout. `None` uses the
    /// automatic content heuristic; `Some(false)`/`Some(true)` force a layout.
    pub force_gallery: Option<bool>,
}

impl Default for ReadingStyle {
    fn default() -> Self {
        Self { margin_px: 34, line_height: 1.85, indent_chars: 0, toc: TocMode::Auto, gallery_columns: 3, force_gallery: None }
    }
}

/// Scrollbar styling, always emitted. Kept out of the `format!` template so the
/// braces do not have to be escaped.
const SCROLL_CSS: &str = r#"
/* The thumb stays out of the way until the reader actually scrolls, then fades
   back out — the overlay behaviour macOS and Windows both use natively.
   `scrollbar-color` is set on the reveal state as well: current WebKit and
   Chromium ignore the ::-webkit-scrollbar rules as soon as it is specified,
   so styling only the pseudo-elements leaves the thumb invisible. */
html { scroll-behavior: smooth; scrollbar-width: thin; scrollbar-color: transparent transparent; }
html.is-scrolling { scrollbar-color: var(--scroll-thumb) transparent; }
html::-webkit-scrollbar { width: 10px; height: 10px; }
html::-webkit-scrollbar-track { background: transparent; }
html::-webkit-scrollbar-thumb {
  background: transparent;
  border: 2px solid transparent;
  border-radius: 6px;
  background-clip: content-box;
}
html.is-scrolling::-webkit-scrollbar-thumb { background: var(--scroll-thumb); }
html.is-scrolling::-webkit-scrollbar-thumb:hover { background: var(--scroll-thumb-hover); }

"#;

/// Outline styling, emitted unless the outline is switched off.
const TOC_CSS: &str = r#"
/* Anchored headings keep clear of the top edge when jumped to. When the
   reading header is overlaid, the parent supplies its height so headings and
   the floating outline both sit below the glass instead of behind it. */
h1, h2, h3, h4, h5, h6 {
  scroll-margin-top: calc(var(--dews-header-height, 0px) + 18px);
}

/* Floating outline built by the script below. */
.dews-toc {
  position: fixed;
  top: calc(var(--dews-header-height, 0px) + 12px);
  right: 20px;
  z-index: 20;
  width: 208px;
  max-height: calc(100vh - var(--dews-header-height, 0px) - 24px);
  display: flex;
  flex-direction: column;
  border: 1px solid var(--border);
  border-radius: 10px;
  background: var(--toc-bg);
  box-shadow: var(--toc-shadow);
  -webkit-backdrop-filter: blur(10px);
  backdrop-filter: blur(10px);
  overflow: hidden;
  font-size: 12.5px;
  line-height: 1.5;
  /* The panel and the pill differ only in width, so the whole open/close
     motion is one interpolable value — no display toggling involved. */
  transition: width 360ms cubic-bezier(0.4, 0, 0.2, 1), box-shadow 360ms ease;
}
.dews-toc.collapsed { width: 40px; }
.dews-toc-toggle {
  display: flex;
  align-items: center;
  gap: 6px;
  width: 100%;
  padding: 7px 10px;
  border: 0;
  background: transparent;
  color: var(--muted);
  font: inherit;
  cursor: pointer;
  transition: padding 360ms cubic-bezier(0.4, 0, 0.2, 1);
}
.dews-toc-toggle:hover { color: var(--fg); }
.dews-toc.collapsed .dews-toc-toggle {
  /* Centre the glyph: the title is taken out of the flow while collapsed so it
     cannot push the icon off-centre, and the row has no gap to distribute. */
  justify-content: center;
  gap: 0;
  padding: 6px 0;
}
.dews-toc-icon { font-size: 14px; line-height: 1; }
.dews-toc-title {
  white-space: nowrap;
  transition: opacity 220ms ease;
}
.dews-toc.collapsed .dews-toc-title { position: absolute; opacity: 0; }
.dews-toc-list {
  margin: 0;
  padding: 0 8px 8px;
  list-style: none;
  overflow-y: auto;
  max-height: calc(100vh - var(--dews-header-height, 0px) - 76px);
  opacity: 1;
  scrollbar-width: thin;
  scrollbar-color: var(--scroll-thumb) transparent;
  transition: opacity 240ms ease, max-height 360ms cubic-bezier(0.4, 0, 0.2, 1),
    padding 360ms cubic-bezier(0.4, 0, 0.2, 1);
}
.dews-toc.collapsed .dews-toc-list {
  max-height: 0;
  padding-top: 0;
  padding-bottom: 0;
  opacity: 0;
  overflow: hidden;
}
.dews-toc-item { margin: 1px 0; }
.dews-toc-item a {
  display: block;
  padding: 3px 8px;
  border: 0;
  border-radius: 5px;
  color: var(--muted);
  text-decoration: none;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.dews-toc-item a:hover { color: var(--fg); background: var(--code-bg); }
.dews-toc-item a.on { color: var(--fg); background: var(--code-bg); font-weight: 600; }
.dews-toc-item.lvl1 a { font-weight: 600; }
.dews-toc-item.lvl3 a { padding-left: 18px; }
.dews-toc-item.lvl4 a { padding-left: 28px; }
"#;

/// Runs inside the article frame. It is appended by us, after `clean` has
/// stripped every script the article itself carried, so it is the only active
/// content in the document.
const SCROLL_JS: &str = r##"<script>
(function () {
  "use strict";
  var root = document.documentElement;
  var hideTimer = 0;

  // Reveal the scrollbar while the reader scrolls, then let it fade out.
  window.addEventListener("scroll", function () {
    root.classList.add("is-scrolling");
    clearTimeout(hideTimer);
    hideTimer = setTimeout(function () { root.classList.remove("is-scrolling"); }, 900);
  }, { passive: true });
})();
</script>"##;

/// Builds the outline. `__TOC_COLLAPSE__` is replaced with the initial state
/// that matches the configured mode.
const TOC_JS: &str = r##"<script>
(function () {
  "use strict";
  var heads = Array.prototype.slice
    .call(document.querySelectorAll("h1, h2, h3, h4"))
    .filter(function (h) { return (h.textContent || "").trim() !== ""; });
  // Short pieces do not need an outline.
  if (heads.length < 3) return;

  var seen = Object.create(null);
  heads.forEach(function (h, i) {
    var id = h.getAttribute("id");
    if (!id || seen[id]) {
      id = "dews-h" + (i + 1);
      h.setAttribute("id", id);
    }
    seen[id] = true;
  });

  var nav = document.createElement("nav");
  nav.className = "dews-toc";
  nav.setAttribute("aria-label", "目录");

  var toggle = document.createElement("button");
  toggle.type = "button";
  toggle.className = "dews-toc-toggle";
  var icon = document.createElement("span");
  icon.className = "dews-toc-icon";
  icon.textContent = "≡";
  var label = document.createElement("span");
  label.className = "dews-toc-title";
  label.textContent = "目录";
  toggle.appendChild(icon);
  toggle.appendChild(label);
  nav.appendChild(toggle);

  var list = document.createElement("ol");
  list.className = "dews-toc-list";
  var links = [];
  heads.forEach(function (h) {
    var li = document.createElement("li");
    li.className = "dews-toc-item lvl" + h.tagName.slice(1);
    var a = document.createElement("a");
    a.href = "#" + h.id;
    a.textContent = (h.textContent || "").trim().slice(0, 80);
    a.addEventListener("click", function (ev) {
      ev.preventDefault();
      h.scrollIntoView({ behavior: "smooth", block: "start" });
      setCollapsed(true);
    });
    li.appendChild(a);
    list.appendChild(li);
    links.push(a);
  });
  nav.appendChild(list);
  document.body.appendChild(nav);

  var openedByUser = false;
  var leaveTimer = 0;

  function setCollapsed(value) {
    nav.classList.toggle("collapsed", value);
    if (value) openedByUser = false;
  }
  toggle.addEventListener("click", function () {
    var collapse = !nav.classList.contains("collapsed");
    setCollapsed(collapse);
    openedByUser = !collapse;
  });
  // Moving the pointer away closes an outline the reader opened by hand. In
  // `auto` mode the panel is expanded on purpose, so it stays open; the short
  // delay keeps a graze across the edge from closing it.
  nav.addEventListener("mouseenter", function () { clearTimeout(leaveTimer); });
  nav.addEventListener("mouseleave", function () {
    if (!openedByUser) return;
    clearTimeout(leaveTimer);
    leaveTimer = setTimeout(function () { setCollapsed(true); }, 220);
  });
  // `auto` expands only when the outline fits beside the 800px text column
  // (208px panel + 20px inset + a 12px gap); `button` always starts collapsed.
  setCollapsed(__TOC_COLLAPSE__);

  var active = -1;
  function highlightCurrent() {
    var headerOffset = parseFloat(root.style.getPropertyValue("--dews-header-height")) || 0;
    var current = 0;
    for (var i = 0; i < heads.length; i++) {
      if (heads[i].getBoundingClientRect().top > headerOffset + 90) break;
      current = i;
    }
    if (current === active) return;
    active = current;
    links.forEach(function (a, i) { a.classList.toggle("on", i === current); });
  }
  window.addEventListener("scroll", highlightCurrent, { passive: true });
  highlightCurrent();
})();
</script>"##;

/// Normalize every `<img>` for the reading pane at render time — a pure
/// string transform with no network I/O, so opening an article is instant.
/// Borrowed from Reeder's `readerImages` + ReadYou's image handling:
///  1. Promote lazy-loading attributes (data-src / data-lazy-src / data-original)
///     to a real `src`, so images that never scrolled into view still load.
///  2. Upgrade `http://` and protocol-relative `//` to `https://` so WKWebView
///     App Transport Security does not silently block them.
///  3. Drop `srcset` so the WebView cannot pick an insecure/small candidate.
///  4. Remove 1x1 tracking placeholders that would otherwise show as broken.
fn img_tag_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?is)<img\b[^>]*>").unwrap())
}

fn img_attr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r#"(?i)\b(data-src|data-lazy-src|data-original|data-srcset|data-file|data-url|srcset|src|file|zoomfile|referrerpolicy)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
    })
}

/// Discuz (Chiphell) blank image used in `src` while the real attachment is
/// in `file`/`zoomfile`. Never pick it over the real URL.
fn is_blank_placeholder(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or("");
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

fn is_tracking_pixel(value: &str) -> bool {
    value.starts_with("data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP")
}

/// Tiny inline `data:` placeholders that WeChat-style editors put in `src`
/// while the real picture sits in `data-src`. They must never outrank the
/// lazy URL, otherwise every picture resolves to a 1×1 stub.
fn is_data_placeholder(value: &str) -> bool {
    let v = value.trim().to_ascii_lowercase();
    if !v.starts_with("data:image/") {
        return false;
    }
    is_tracking_pixel(&v)
        // 1×1 transparent PNG / GIF used as lazy-load stubs.
        || v.starts_with("data:image/png;base64,ivborw0kggoaaaansuheugaaaaeaaaab")
        || v.starts_with("data:image/gif;base64,r0lgodlhaqab")
        // Inline SVG stubs carry no real picture.
        || v.starts_with("data:image/svg+xml")
        || v == "data:image/gif;base64,"
}

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn upgrade_scheme(value: &str) -> String {
    let v = value.trim();
    // Local content-addressed images are served by the `dews-img` custom
    // protocol. On Windows that maps to `http://dews-img.localhost/`, so it
    // must never be upgraded to https — Tauri's protocol handler expects the
    // plain-http localhost form.
    if crate::data::images::is_stored_image_url(v) {
        let key = v.rsplit('/').next().unwrap_or("").split('?').next().unwrap_or("");
        if crate::data::images::stored_image_path(std::path::Path::new(""), key).is_some() {
            return crate::data::images::stored_image_url(key);
        }
        return v.to_string();
    }
    if v.starts_with("//") {
        format!("https:{v}")
    } else if v.to_ascii_lowercase().starts_with("http://") {
        format!("https://{}", &v[7..])
    } else {
        v.to_string()
    }
}

fn normalize_img_tag(tag: &str) -> String {
    // Collect attribute values in priority order, like Reeder does.
    let mut attrs: Vec<(String, String)> = Vec::new();
    for caps in img_attr_re().captures_iter(tag) {
        let name = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_ascii_lowercase();
        let value = caps
            .get(2)
            .or_else(|| caps.get(3))
            .or_else(|| caps.get(4))
            .map(|m| m.as_str())
            .unwrap_or("");
        attrs.push((name, value.to_string()));
    }
    let get = |names: &[&str]| -> Option<String> {
        names
            .iter()
            .find_map(|n| attrs.iter().find(|(k, _)| k == n).map(|(_, v)| v.clone()))
            .filter(|v| !v.trim().is_empty())
    };
    // An already-inlined data URL is authoritative: forum `file`/`zoomfile`
    // attributes must never replace it with a hotlinked remote copy. Tiny
    // data placeholders are the exception — WeChat ships a 1×1 stub in `src`
    // and the real picture in `data-src`, so the lazy URL has to win there.
    let lazy_remote = get(&["data-src", "data-lazy-src", "data-original", "data-url"])
        .filter(|value| !is_tracking_pixel(value) && !is_blank_placeholder(value) && !is_data_placeholder(value));
    let src = match get(&["src"]) {
        Some(value)
            if value.trim().to_ascii_lowercase().starts_with("data:")
                && !is_data_placeholder(&value) =>
        {
            Some(value)
        }
        _ => lazy_remote.or_else(|| {
            get(&["file", "zoomfile", "data-file", "data-url", "src"])
                .filter(|value| !is_tracking_pixel(value) && !is_blank_placeholder(value) && !is_data_placeholder(value))
        }),
    };

    // Rebuild the tag without any src/srcset/lazy attributes, then add back a
    // single clean, upgraded `src`. Regex replacement is case-insensitive.
    let mut out = img_attr_re()
        .replace_all(tag, "")
        .into_owned();
    // Collapse whitespace introduced by removed attributes.
    out = whitespace_re().replace_all(&out, " ").into_owned();
    out = out.replace(" <img", "<img").replace("/ >", "/>");

    match src {
        Some(url) => {
            let upgraded = upgrade_scheme(&url);
            // Drop 1x1 tracking GIFs entirely (Reeder behaviour).
            if is_tracking_pixel(&upgraded) {
                return String::new();
            }
            let insert_at = out.rfind('/').filter(|i| out[*i..].starts_with("/>")).unwrap_or(out.len() - 1);
            // Never send a third-party Referer to image hosts: WeChat's
            // mmbiz.qpic.cn (and many mirror proxies) answer a foreign
            // Referer with a "hotlinking forbidden" placeholder while a
            // Referer-less request returns the real picture. Sites that truly
            // require one still go through the on-error Rust retry.
            out.insert_str(
                insert_at,
                &format!(" src=\"{}\" referrerpolicy=\"no-referrer\"", upgraded.replace('"', "&quot;")),
            );
            out
        }
        None if get(&["src"]).is_some_and(|v| is_tracking_pixel(&v) || is_data_placeholder(&v)) => String::new(),
        None => out,
    }
}

fn normalize_image_urls(html: &str) -> String {
    img_tag_re()
        .replace_all(html, |caps: &regex::Captures| normalize_img_tag(caps.get(0).unwrap().as_str()))
        .into_owned()
}

// ---------------------------------------------------------------------------
// Image-first ("photo gallery") reading layout
//
// No single industry-standard threshold exists for "image-heavy article", so
// this follows common RSS-reader engineering practice: count distinct real
// content images (after lazy-src promotion, tracking-pixel removal and URL
// de-duplication) and compare them with plain-text length. Two signals are
// combined so both pure photo sets and long caption-heavy digests (e.g.
// dapenti's daily 图卦, ~20-40 images with a short paragraph per image) match,
// while a normal article with one or two illustrations does not.
// ---------------------------------------------------------------------------

fn tiny_dim_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)\b(?:width|height)\s*=\s*"?(\d+)"?"#).unwrap())
}

fn img_src_attr(tag: &str) -> String {
    img_attr_re()
        .captures_iter(tag)
        .find(|c| c.get(1).is_some_and(|n| n.as_str().eq_ignore_ascii_case("src")))
        .and_then(|c| c.get(2).or_else(|| c.get(3)).or_else(|| c.get(4)))
        .map(|m| m.as_str().trim().to_string())
        .unwrap_or_default()
}

struct GalleryTile {
    img: String,
    /// Text that introduces the image (rendered above it).
    above: String,
    /// Text that explains the image (rendered below it).
    below: String,
}

fn join_caption(a: &str, b: &str) -> String {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() { b.to_string() }
    else if b.is_empty() { a.to_string() }
    else { format!("{a}\n{b}") }
}

fn non_empty_lines(text: &str) -> Vec<&str> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).collect()
}

/// Numbered headings like `【1】…` / `[2]…` / `3. …` that introduce a digest
/// item. In photo digests (e.g. 喷嚏图卦) the heading often sits right before
/// the image instead of after it, so it must be paired with the *next* image.
fn item_heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:【\s*\d+\s*】|\[\s*\d+\s*\]|\d{1,3}\s*[.、)）])").unwrap()
    })
}

/// Bracket-style headings (`【1】…`, `[2]…`) used to separate the boilerplate
/// lead block of a numbered digest from its first item. Ordinary numbered list
/// lines (`1、…`) are excluded so a list in the disclaimer is not mistaken for
/// an item heading.
fn bracketed_heading_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*(?:【\s*\d+\s*】|\[\s*\d+\s*\])").unwrap())
}

/// Detect image-first articles and pair every image with the text that belongs
/// to it. Two layouts are recognized automatically:
///
/// * **Text above image** (e.g. 喷嚏图卦): each numbered heading + description
///   precedes its picture. A segment starting with a numbered heading is
///   assigned to the next image; text before the first image is split into
///   intro boilerplate and the first item.
/// * **Text below image** (typical photo set): the caption follows its
///   picture, so a segment without a heading extends the previous image.
///
/// Trailing numbered heading lines are always peeled off for the next image,
/// and unnumbered galleries whose lead is substantial while the tail is empty
/// are treated as text-above as well.
fn gallery_tiles(body: &str) -> Option<(Vec<GalleryTile>, String)> {
    let mut matches: Vec<(usize, usize, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for m in img_tag_re().find_iter(body) {
        let tag = m.as_str();
        let src = img_src_attr(tag);
        if src.is_empty() || is_tracking_pixel(&src) || is_blank_placeholder(&src) { continue; }
        // Ignore explicitly tiny icons/avatars (all declared dimensions <= 60px).
        let dims: Vec<i32> = tiny_dim_re()
            .captures_iter(tag)
            .filter_map(|c| c.get(1).and_then(|v| v.as_str().parse::<i32>().ok()))
            .collect();
        if !dims.is_empty() && dims.iter().all(|v| *v > 0 && *v <= 60) { continue; }
        if !seen.insert(src) { continue; }
        matches.push((m.start(), m.end(), tag.to_string()));
    }
    let n = matches.len();
    if n < 3 { return None; }

    // Plain-text segments: parts[k] lies between image k-1 and image k.
    let mut parts: Vec<String> = Vec::with_capacity(n + 1);
    let mut cursor = 0;
    for (start, end, _) in &matches {
        parts.push(html::to_text(Some(&body[cursor..*start]), 20_000));
        cursor = *end;
    }
    parts.push(html::to_text(Some(&body[cursor..]), 20_000));
    let text_len: usize = parts.iter().map(|p| p.chars().count()).sum();
    // >=3 images at <=120 chars/image, or >=5 images at <=220 chars/image.
    let is_gallery = (n >= 3 && text_len <= 120 * n) || (n >= 5 && text_len <= 220 * n);
    if !is_gallery { return None; }

    let mut above: Vec<String> = vec![String::new(); n];
    let mut below: Vec<String> = vec![String::new(); n];

    // Text before the first image: split boilerplate from the first item when
    // the lead contains a numbered heading, otherwise keep a short lead as the
    // first picture's heading and collapse a long block into the intro.
    let lead = parts[0].trim();
    let mut intro = String::new();
    if !lead.is_empty() {
        let lines = non_empty_lines(lead);
        if let Some(pos) = lines.iter().position(|l| bracketed_heading_re().is_match(l)) {
            intro = lines[..pos].join("\n");
            above[0] = join_caption(&above[0], &lines[pos..].join("\n"));
        } else if lead.chars().count() <= 600 {
            above[0] = join_caption(&above[0], lead);
        } else {
            intro = lead.to_string();
        }
    }

    // Decide whether unmarked segments belong to the next image (text-above
    // layout). Numbered digests are already handled per segment below; this
    // fallback only applies when no segment carries a heading and the article
    // has a substantial lead but (almost) no trailing text.
    let nonempty_segments = (1..n).filter(|k| !parts[*k].trim().is_empty()).count();
    let heading_starts = (1..n)
        .filter(|k| {
            non_empty_lines(parts[*k].trim())
                .first()
                .is_some_and(|l| item_heading_re().is_match(l))
        })
        .count();
    let seg_chars: usize = (1..n).map(|k| parts[k].chars().count()).sum();
    let avg_seg = if nonempty_segments > 0 { seg_chars / nonempty_segments } else { 0 };
    let text_above_default = heading_starts == 0
        && lead.chars().count() >= 80
        && parts[n].trim().chars().count() <= 40
        && avg_seg >= 80;

    for k in 1..n {
        let seg = parts[k].trim();
        if seg.is_empty() { continue; }
        let lines = non_empty_lines(seg);
        if item_heading_re().is_match(lines[0]) {
            // Heading + description introduce the next image (text above).
            above[k] = join_caption(&above[k], seg);
            continue;
        }
        // Trailing numbered heading lines belong to the next image.
        let mut split_at = lines.len();
        while split_at > 0 && item_heading_re().is_match(lines[split_at - 1]) {
            split_at -= 1;
        }
        if split_at < lines.len() {
            let prev_part = lines[..split_at].join("\n");
            let next_part = lines[split_at..].join("\n");
            below[k - 1] = join_caption(&below[k - 1], &prev_part);
            above[k] = join_caption(&above[k], &next_part);
            continue;
        }
        if text_above_default {
            above[k] = join_caption(&above[k], seg);
            continue;
        }
        // Default text-below layout. A short segment after a long caption is
        // treated as the next picture's heading.
        let prev_len = above[k - 1].chars().count() + below[k - 1].chars().count();
        if prev_len >= 80 && seg.chars().count() <= 80 {
            above[k] = join_caption(&above[k], seg);
        } else {
            below[k - 1] = join_caption(&below[k - 1], seg);
        }
    }
    let tail = parts[n].trim();
    if !tail.is_empty() {
        below[n - 1] = join_caption(&below[n - 1], tail);
    }

    let tiles = matches
        .iter()
        .enumerate()
        .map(|(i, (_, _, tag))| GalleryTile {
            img: tag.clone(),
            above: above[i].clone(),
            below: below[i].clone(),
        })
        .collect();
    Some((tiles, intro))
}

const GALLERY_CSS: &str = r#"
/* Image-first waterfall: browser-balanced multi-column masonry. Each figure
   holds one image plus its paired caption and is never split across columns,
   so text always stays with the picture it describes. */
body.gallery-body { max-width: 1100px; padding: 22px var(--margin) 80px; }
.gallery-intro {
  margin: 0 0 18px; padding: 10px 14px; border: 1px solid var(--border);
  border-radius: 8px; background: var(--code-bg); color: var(--muted);
  font-size: 0.9em; line-height: 1.6;
}
.gallery-intro summary { cursor: pointer; user-select: none; color: var(--fg); }
.gallery-intro-text { margin-top: 10px; }
.gallery-intro-text p { margin: 0 0 0.7em; text-indent: 0; }
.gallery-grid { columns: __COLS__; column-gap: 14px; column-fill: balance; }
.gallery-grid .tile {
  display: inline-block; width: 100%; margin: 0 0 14px; padding: 0;
  break-inside: avoid; page-break-inside: avoid;
  border: 1px solid var(--border); border-radius: 8px; overflow: hidden;
  background: var(--code-bg);
}
.gallery-grid .tile img {
  display: block; width: 100%; max-width: 100%; height: auto; margin: 0;
  border-radius: 0; cursor: zoom-in;
}
.gallery-grid .tile figcaption {
  padding: 10px 12px 12px; font-size: 0.88em; line-height: 1.6;
  color: var(--fg); overflow-wrap: break-word;
}
.gallery-grid .tile figcaption.cap-above { padding: 12px 12px 10px; }
.gallery-grid .tile figcaption p { margin: 0 0 0.6em; text-indent: 0; }
.gallery-grid .tile figcaption p:last-child { margin-bottom: 0; }
.dews-lb {
  position: fixed; inset: 0; z-index: 99; display: grid; place-items: center;
  padding: 24px; background: rgba(0,0,0,0.86); cursor: zoom-out;
}
.dews-lb[hidden] { display: none; }
.dews-lb img { max-width: 100%; max-height: 100%; width: auto; height: auto; object-fit: contain; }
"#;

const GALLERY_JS: &str = r#"<script>
(function () {
  var box = document.getElementById('dews-lb');
  var zoom = box && box.querySelector('img');
  if (!box || !zoom) return;
  document.addEventListener('click', function (e) {
    var img = e.target && e.target.closest ? e.target.closest('.tile img') : null;
    if (!img) return;
    e.preventDefault();
    zoom.src = img.getAttribute('src') || '';
    box.hidden = false;
  });
  box.addEventListener('click', function () { box.hidden = true; zoom.removeAttribute('src'); });
  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && !box.hidden) { box.hidden = true; zoom.removeAttribute('src'); }
  });
})();
</script>"#;

fn append_escaped_lines(out: &mut String, text: &str) {
    for line in text.lines() {
        out.push_str("<p>");
        out.push_str(&encode_text(line).into_owned());
        out.push_str("</p>");
    }
}

fn render_gallery(
    tiles: &[GalleryTile],
    intro: &str,
    base_tag: &str,
    style: &ReadingStyle,
    font: &str,
    size: i32,
    margin: i32,
    bg: &str,
    fg: &str,
    muted: &str,
    border: &str,
    code_bg: &str,
    scroll_thumb: &str,
    scroll_thumb_hover: &str,
) -> String {
    let cols = style.gallery_columns.clamp(2, 4);
    let mut body = String::new();
    if !intro.is_empty() {
        body.push_str("<details class=\"gallery-intro\"><summary>导语 / 声明</summary><div class=\"gallery-intro-text\">");
        append_escaped_lines(&mut body, intro);
        body.push_str("</div></details>");
    }
    body.push_str("<div class=\"gallery-grid\">");
    for tile in tiles {
        body.push_str("<figure class=\"tile\">");
        if !tile.above.is_empty() {
            body.push_str("<figcaption class=\"cap-above\">");
            append_escaped_lines(&mut body, &tile.above);
            body.push_str("</figcaption>");
        }
        body.push_str(&tile.img);
        if !tile.below.is_empty() {
            body.push_str("<figcaption>");
            append_escaped_lines(&mut body, &tile.below);
            body.push_str("</figcaption>");
        }
        body.push_str("</figure>");
    }
    body.push_str("</div><div id=\"dews-lb\" class=\"dews-lb\" hidden><img alt=\"\"></div>");

    let css = GALLERY_CSS.replace("__COLS__", &cols.to_string());
    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{base_tag}
<style>
:root {{
  --bg: {bg};
  --fg: {fg};
  --muted: {muted};
  --border: {border};
  --code-bg: {code_bg};
  --font-size: {size}px;
  --reading-font: "{font}";
  --margin: {margin}px;
  --scroll-thumb: {scroll_thumb};
  --scroll-thumb-hover: {scroll_thumb_hover};
}}
* {{ box-sizing: border-box; }}
html {{ background: var(--bg); }}
body {{
  margin: 0 auto;
  font-family: var(--reading-font), -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei", "PingFang SC", "Hiragino Sans GB", sans-serif;
  font-size: var(--font-size);
  color: var(--fg);
  background: var(--bg);
  overflow-wrap: break-word;
}}
{css}
{SCROLL_CSS}
</style>
</head>
<body class="gallery-body">
{body}
{SCROLL_JS}
{GALLERY_JS}
</body>
</html>
"#
    )
}

fn blank_block_res() -> &'static Vec<Regex> {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    RES.get_or_init(|| {
        // Elements whose entire content is whitespace, &nbsp;/&emsp; runs,
        // zero-width characters or bare <br> tags render as empty lines in
        // the reading pane. WeChat editors wrap every paragraph in several
        // <section> layers and pad them with `<p><br></p>` spacers, which is
        // what produces consecutive blank lines.
        // Block tags only: inline wrappers are matched inside the blank
        // content, never stripped on their own (they may carry an indent
        // that a paragraph relies on).
        const TAGS: &[&str] = &[
            "p", "section", "div", "blockquote", "li", "ul", "ol", "figure",
            "figcaption", "h1", "h2", "h3", "h4", "h5", "h6",
        ];
        const INLINE: &[&str] = &["span", "strong", "em", "b", "i", "font"];
        let inline: String = INLINE
            .iter()
            .map(|tag| {
                format!(
                    r"<{tag}\b[^>]*>(?:\s|&nbsp;|&#160;|&ensp;|&emsp;|&#8194;|&#8195;|&#12288;|&#8203;|&#8204;|&#8205;|<br\b[^>]*>)*</{tag}>"
                )
            })
            .collect::<Vec<_>>()
            .join("|");
        let blank = format!(
            r"(?:\s|&nbsp;|&#160;|&ensp;|&emsp;|&#8194;|&#8195;|&#12288;|&#8203;|&#8204;|&#8205;|<br\b[^>]*>|{inline})*"
        );
        TAGS.iter()
            .filter_map(|tag| Regex::new(&format!(r"(?is)<{tag}\b[^>]*>{blank}</{tag}>")).ok())
            .collect()
    })
}

/// Drop empty blocks and collapse runs of consecutive `<br>` so articles
/// from WeChat-style editors do not show stacks of blank lines.
fn collapse_blank_blocks(html: &str) -> String {
    let mut s = html.to_string();
    for _ in 0..12 {
        let before = s.len();
        for re in blank_block_res() {
            if re.is_match(&s) {
                s = re.replace_all(&s, "").into_owned();
            }
        }
        if s.len() == before {
            break;
        }
    }
    if let Ok(re) = Regex::new(r"(?is)(?:<br\b[^>]*>\s*){2,}") {
        s = re.replace_all(&s, "<br>").into_owned();
    }
    s.trim().to_string()
}

/// Clean and normalize article HTML once, so layout inspection and rendering
/// always see the same images and text.
pub fn prepare_body(html: Option<&str>) -> String {
    let mut body = collapse_blank_blocks(&clean(html));
    if body.trim().is_empty() {
        body = "<p style=\"color:#888\">（该文章没有可显示的正文，请打开原文阅读。）</p>".to_string();
    }
    body = anchor_re()
        .replace_all(&body, "<a target=\"_blank\" rel=\"noopener noreferrer\" ")
        .to_string();
    normalize_image_urls(&body)
}

/// Whether the automatic heuristic would treat this article body as an
/// image-first gallery. Used by the UI to decide whether to show the toggle.
pub fn is_gallery_article(body: &str) -> bool {
    gallery_tiles(body).is_some()
}

pub fn render(html: Option<&str>, base_url: Option<&str>, dark: bool, font_size: i32, font_family: Option<&str>, style: ReadingStyle) -> String {
    let mut body = prepare_body(html);
    if style.indent_chars.clamp(0, 8) > 0 {
        body = mark_native_indent_paragraphs(&body);
    }

    let base_tag = match base_url {
        Some(b) if !b.trim().is_empty() => format!("<base href=\"{}\">", html_encode(b)),
        _ => String::new(),
    };

    let size = font_size.clamp(12, 26);
    let font = sanitize_font_family(font_family);
    let margin = style.margin_px.clamp(0, 200);
    let line_height = style.line_height.clamp(1.0, 3.0);
    let indent = style.indent_chars.clamp(0, 8);
    // Images are centered and inset by ~2 Chinese characters on BOTH sides
    // relative to the body text: 2em per side = 4em total width reduction.
    let image_inset_em = 4;
    let (bg, fg, muted, link, border, code_bg, quote_bg) = if dark {
        ("#15191f", "#e6edf3", "#9aa6b6", "#79c0ff", "#30363d", "#21262d", "#1b2129")
    } else {
        ("#ffffff", "#24292f", "#6e7781", "#0969da", "#d8dee4", "#f4f6f8", "#f6f8fa")
    };
    let (scroll_thumb, scroll_thumb_hover, toc_bg, toc_shadow) = if dark {
        (
            "rgba(230,237,243,0.26)",
            "rgba(230,237,243,0.48)",
            "rgba(21,25,31,0.94)",
            "0 8px 24px rgba(0,0,0,0.55)",
        )
    } else {
        (
            "rgba(36,41,47,0.24)",
            "rgba(36,41,47,0.46)",
            "rgba(255,255,255,0.94)",
            "0 8px 24px rgba(15,23,42,0.14)",
        )
    };

    // Image-first articles switch to the paired waterfall layout instead of the
    // prose column, unless the user turned it off for this article or feed.
    // `body` is already normalized (lazy src promoted, tracking pixels dropped),
    // so the same Referer image-repair pipeline still applies either way.
    if style.force_gallery != Some(false) {
        if let Some((tiles, intro)) = gallery_tiles(&body) {
            return render_gallery(
                &tiles, &intro, &base_tag, &style, &font, size, margin,
                bg, fg, muted, border, code_bg, scroll_thumb, scroll_thumb_hover,
            );
        }
    }

    // The scrollbar script is always needed; the outline only when enabled.
    let mut extra_css = String::from(SCROLL_CSS);
    let mut extra_js = String::from(SCROLL_JS);
    if style.toc != TocMode::Off {
        extra_css.push_str(TOC_CSS);
        let collapsed = match style.toc {
            TocMode::Button => "true",
            _ => "window.innerWidth - 800 < 480",
        };
        extra_js.push_str(&TOC_JS.replace("__TOC_COLLAPSE__", collapsed));
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
{base_tag}
<style>
:root {{
  --bg: {bg};
  --fg: {fg};
  --muted: {muted};
  --link: {link};
  --border: {border};
  --code-bg: {code_bg};
  --quote-bg: {quote_bg};
  --font-size: {size}px;
  --reading-font: "{font}";
  --margin: {margin}px;
  --line-height: {line_height};
  --indent: {indent}em;
  --scroll-thumb: {scroll_thumb};
  --scroll-thumb-hover: {scroll_thumb_hover};
  --toc-bg: {toc_bg};
  --toc-shadow: {toc_shadow};
}}
* {{ box-sizing: border-box; }}
html {{
  background: var(--bg);
}}
body {{
  margin: 0 auto;
  padding: 26px var(--margin) 80px;
  max-width: 800px;
  font-family: var(--reading-font), -apple-system, BlinkMacSystemFont, "Segoe UI", "Microsoft YaHei", "PingFang SC", "Hiragino Sans GB", sans-serif;
  font-size: var(--font-size);
  line-height: var(--line-height);
  color: var(--fg);
  background: var(--bg);
  overflow-wrap: break-word;
}}
h1, h2, h3, h4, h5, h6 {{ line-height: 1.4; font-weight: 650; margin: 1.7em 0 0.7em; }}
h1 {{ font-size: 1.75em; }}
h2 {{ font-size: 1.5em; }}
h3 {{ font-size: 1.28em; }}
h4 {{ font-size: 1.12em; }}
h5, h6 {{ font-size: 1em; }}
p {{ margin: 0 0 1.15em; text-indent: var(--indent); }}
/* Paragraphs whose text already starts with an indent keep their own. */
p[data-dews-indent] {{ text-indent: 0; }}
a {{ color: var(--link); text-decoration: none; border-bottom: 1px solid var(--border); }}
a:hover {{ border-bottom-color: var(--link); }}
/* Centered, and inset ~2 Chinese characters on each side so images stay
   narrower than the text column. */
img, video {{ max-width: calc(100% - {image_inset_em}em); height: auto; display: block; margin: 1.4em auto; border-radius: 4px; }}
figure {{ margin: 1.4em 0; }}
figcaption {{ color: var(--muted); font-size: 0.86em; text-align: center; margin-top: 0.5em; }}
pre {{ background: var(--code-bg); padding: 14px 18px; border-radius: 6px; overflow-x: auto; font-size: 0.88em; line-height: 1.6; }}
code, kbd, samp {{ font-family: Consolas, "Courier New", monospace; background: var(--code-bg); padding: 2px 5px; border-radius: 3px; font-size: 0.9em; }}
pre code {{ background: transparent; padding: 0; font-size: 1em; }}
blockquote {{ margin: 1.3em 0; padding: 6px 16px; border-left: 3px solid var(--link); background: var(--quote-bg); color: var(--muted); }}
blockquote p:last-child {{ margin-bottom: 0; }}
ul, ol {{ padding-left: 1.9em; margin: 0 0 1.15em; }}
li {{ margin: 0.35em 0; }}
table {{ border-collapse: collapse; width: 100%; margin: 1.4em 0; font-size: 0.94em; }}
th, td {{ border: 1px solid var(--border); padding: 8px 12px; text-align: left; }}
th {{ background: var(--code-bg); }}
hr {{ border: 0; border-top: 1px solid var(--border); margin: 2em 0; }}
sup, sub {{ line-height: 0; }}
{extra_css}
</style>
</head>
<body>
{body}
{extra_js}
</body>
</html>
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ARTICLE: &str = r#"
<!DOCTYPE html><html><head><script>alert('xss')</script><style>.x{color:red}</style></head>
<body><article><h1>测试标题</h1><p>正文内容</p>
<img src="pic.jpg" onerror="alert(1)">
<a href="javascript:alert(2)">恶意链接</a>
<a href="/relative">正常链接</a></article><footer>页脚</footer></body></html>
"#;

    #[test]
    fn upgrades_insecure_and_protocol_relative_images() {
        let html = r#"<article>
<img src="http://images.infzm.com/a.jpg">
<img src="//images.infzm.com/b.jpg">
<img src="https://images.infzm.com/c.jpg">
<img data-src='http://cdn.example.com/d.png' srcset="http://cdn.example.com/sm.png 1x, http://cdn.example.com/lg.png 2x">
</article>"#;
        let out = render(Some(html), Some("http://www.infzm.com/contents/1"), false, 18, None, ReadingStyle::default());
        assert!(out.contains("src=\"https://images.infzm.com/a.jpg\""));
        assert!(out.contains("src=\"https://images.infzm.com/b.jpg\""));
        assert!(out.contains("src=\"https://images.infzm.com/c.jpg\""));
        // data-src lazy-load attribute is promoted to a real src so it loads.
        assert!(out.contains("src=\"https://cdn.example.com/d.png\""));
        assert!(!out.contains("data-src"));
        // srcset must be gone so the WebView cannot pick an insecure candidate.
        assert!(!out.contains("srcset"));
        // no insecure image URL remains
        assert!(!out.contains("src=\"http://"));
        assert!(!out.contains("src=\"//"));
    }

    #[test]
    fn keeps_local_stored_image_urls_unmodified() {
        let key = "0123456789abcdef0123456789abcdef.png";
        let url = crate::data::images::stored_image_url(key);
        let html = format!("<article><img src=\"{url}\" alt=\"local\"></article>");
        let out = render(Some(&html), Some("https://example.com/post/1"), false, 18, None, ReadingStyle::default());
        assert!(out.contains(&format!("src=\"{url}\"")), "got: {out}");
        // Cross-platform body compatibility: a body written on Windows must
        // render with the current platform's prefix after scheme upgrade.
        let cross = format!("<article><img src=\"http://dews-img.localhost/{key}\"></article>");
        let out = render(Some(&cross), None, false, 18, None, ReadingStyle::default());
        assert!(out.contains(&format!("src=\"{}\"", crate::data::images::stored_image_url(key))), "got: {out}");
    }

    #[test]
    fn promotes_lazy_images_and_drops_tracking_pixel() {
        let html = r#"<article>
<img class="lazy" src="data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7" data-src="http://cdn.example.com/real.jpg" alt="x">
<img data-lazy-src="//cdn.example.com/lazy.png" alt="y">
<img src="https://cdn.example.com/plain.jpg" alt="z">
</article>"#;
        let out = render(Some(html), None, false, 18, None, ReadingStyle::default());
        assert!(out.contains("src=\"https://cdn.example.com/real.jpg\""));
        assert!(out.contains("src=\"https://cdn.example.com/lazy.png\""));
        assert!(out.contains("src=\"https://cdn.example.com/plain.jpg\""));
        assert!(!out.contains("data-src"));
        assert!(!out.contains("data-lazy-src"));
        // the 1x1 placeholder GIF is removed entirely
        assert!(!out.contains("R0lGODlhAQABAIAAAAAAAP"));
    }

    #[test]
    fn promotes_discuz_file_and_keeps_inlined_data_url() {
        let forum = r#"<article><img src="static/image/common/none.gif" file="https://static.chiphell.com/forum/a.jpg" zoomfile="https://static.chiphell.com/forum/a.jpg" alt="a"></article>"#;
        let out = render(Some(forum), None, false, 18, None, ReadingStyle::default());
        assert!(out.contains("src=\"https://static.chiphell.com/forum/a.jpg\""), "got: {out}");
        assert!(!out.contains("none.gif"));
        assert!(!out.contains("file="));
        assert!(!out.contains("zoomfile="));

        // Already-inlined content (possibly written by an earlier build) must
        // not be replaced by the hotlinkable forum URL.
        let inlined = r#"<article><img src="data:image/jpeg;base64,QUJD" file="https://static.chiphell.com/forum/a.jpg" alt="a"></article>"#;
        let out = render(Some(inlined), None, false, 18, None, ReadingStyle::default());
        assert!(out.contains("src=\"data:image/jpeg;base64,QUJD\""));
        assert!(!out.contains("static.chiphell.com"));
    }

    #[test]
    fn promotes_wechat_lazy_image_over_data_placeholder() {
        // Real WeChat markup: a 1×1 stub in `src`, the picture in `data-src`,
        // and a foreign Referer would trigger the anti-hotlink placeholder.
        let html = r#"<article>
<img class="rich_pages wxw-img" src="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==" data-src="https://mmbiz.qpic.cn/mmbiz_jpg/abc/640?wx_fmt=jpeg&amp;from=appmsg" />
<img src="data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A//www.w3.org/2000/svg%22/%3E" data-src="http://mmbiz.qpic.cn/sz_mmbiz_png/def/640?wx_fmt=png">
</article>"#;
        let out = render(Some(html), Some("https://weixin.sogou.com/weixin?type=2&amp;query=x"), false, 18, None, ReadingStyle::default());
        assert!(out.contains("src=\"https://mmbiz.qpic.cn/mmbiz_jpg/abc/640?wx_fmt=jpeg&amp;from=appmsg\""), "got: {out}");
        assert!(out.contains("src=\"https://mmbiz.qpic.cn/sz_mmbiz_png/def/640?wx_fmt=png\""), "got: {out}");
        assert!(!out.contains("data:image/png;base64,iVBORw0KGgo"), "placeholder src leaked: {out}");
        assert!(!out.contains("data:image/svg+xml"), "svg placeholder leaked: {out}");
        assert!(!out.contains("data-src"));
        // No third-party Referer may leak to the image CDN.
        assert!(out.contains("referrerpolicy=\"no-referrer\""));
    }

    #[test]
    fn drops_blank_blocks_from_wechat_style_layout() {
        let html = r#"<article>
<section><section><p><br></p></section></section>
<p>第一段正文。</p>
<p>&nbsp;</p>
<p><span><br /></span></p>
<section style="margin:0 8px 16px;"><section><span>　</span></section></section>
<p>第二段正文。</p>
<br>
<br>
<p><img data-src="https://mmbiz.qpic.cn/mmbiz_jpg/abc/640?wx_fmt=jpeg"></p>
<p>&emsp;</p>
<section><section><p><br/></p></section></section>
<p>第三段正文。</p>
</article>"#;
        let body = prepare_body(Some(html));
        assert!(!body.contains("<p><br"), "empty br paragraph left: {body}");
        assert!(!body.contains("&nbsp;</p>"), "nbsp paragraph left: {body}");
        assert!(!body.contains("&emsp;</p>"), "emsp paragraph left: {body}");
        assert!(!body.contains("<br><br>"), "consecutive br left: {body}");
        assert!(!body.contains("<br>\n<br>"));
        // Real paragraphs and the image container survive.
        assert!(body.contains("<p>第一段正文。</p>"), "got: {body}");
        assert!(body.contains("<p>第二段正文。</p>"), "got: {body}");
        assert!(body.contains("<p>第三段正文。</p>"), "got: {body}");
        assert!(body.contains("mmbiz.qpic.cn/mmbiz_jpg/abc/640"), "got: {body}");
    }

    #[test]
    fn injects_css_and_strips_active_content() {
        let out = render(Some(ARTICLE), Some("https://example.com/post/1"), false, 18, None, ReadingStyle::default());
        assert!(out.contains("<style>"));
        assert!(out.contains("line-height: 1.85"));
        assert!(out.contains("--font-size: 18px;"));
        assert!(out.contains("--bg: #ffffff"));
        assert!(out.contains("<base href=\"https://example.com/post/1\">"));
        assert!(out.contains("target=\"_blank\""));
        assert!(!out.contains("alert('xss')"));
        assert!(!out.contains("onerror="));
        assert!(!out.contains("javascript:"));
        assert!(out.contains("测试标题"));
        assert!(out.contains("正文内容"));
        assert!(!out.contains("页脚"));
    }

    #[test]
    fn reading_style_controls_margin_lineheight_indent_and_image_inset() {
        let out = render(
            Some(ARTICLE),
            None,
            false,
            16,
            None,
            ReadingStyle { margin_px: 64, line_height: 2.1, indent_chars: 2, toc: TocMode::Auto, gallery_columns: 3, force_gallery: None },
        );
        assert!(out.contains("--margin: 64px;"));
        assert!(out.contains("--line-height: 2.1"));
        assert!(out.contains("--indent: 2em;"));
        assert!(out.contains("max-width: calc(100% - 4em)"));
        assert!(out.contains("margin: 1.4em auto"));
        assert!(out.contains("p[data-dews-indent] { text-indent: 0; }"));
    }

    #[test]
    fn paragraphs_with_native_indent_are_not_indented_again() {
        let html = r#"
<p>　　【财新网】正文第一段。</p>
<p>普通段落没有缩进。</p>
<p>&emsp;&emsp;实体空格缩进</p>
<p>&nbsp;&nbsp;两个不换行空格</p>
<p><span>　　</span>嵌套标签里的缩进</p>
<p> &#12288;&#12288;数字实体缩进</p>
<p>&nbsp;单个半角空格不算缩进</p>
<p> 普通空格由 HTML 折叠</p>
<p><img src="pic.jpg"></p>
"#;
        let out = render(
            Some(html),
            None,
            false,
            16,
            None,
            ReadingStyle { margin_px: 34, line_height: 1.85, indent_chars: 2, toc: TocMode::Off, gallery_columns: 3, force_gallery: None },
        );
        assert!(out.contains("<p data-dews-indent=\"native\">　　【财新网】正文第一段。</p>"));
        assert!(out.contains("<p data-dews-indent=\"native\">&emsp;&emsp;实体空格缩进</p>"));
        assert!(out.contains("<p data-dews-indent=\"native\">&nbsp;&nbsp;两个不换行空格</p>"));
        assert!(out.contains("<p data-dews-indent=\"native\"><span>　　</span>嵌套标签里的缩进</p>"));
        assert!(out.contains("<p data-dews-indent=\"native\"> &#12288;&#12288;数字实体缩进</p>"));
        // Plain paragraphs and a single half-width space keep the setting.
        assert!(out.contains("<p>普通段落没有缩进。</p>"));
        assert!(out.contains("<p>&nbsp;单个半角空格不算缩进</p>"));
        assert!(out.contains("<p> 普通空格由 HTML 折叠</p>"));
        assert_eq!(out.matches("data-dews-indent=\"native\"").count(), 5);
    }

    #[test]
    fn native_indent_detection_is_off_when_setting_is_zero() {
        let html = "<p>　　【财新网】正文第一段。</p>";
        let out = render(
            Some(html),
            None,
            false,
            16,
            None,
            ReadingStyle { margin_px: 34, line_height: 1.85, indent_chars: 0, toc: TocMode::Off, gallery_columns: 3, force_gallery: None },
        );
        assert!(out.contains("<p>　　【财新网】正文第一段。</p>"));
        assert!(!out.contains("data-dews-indent=\"native\""));
    }

    #[test]
    fn dark_theme_and_no_base() {
        let out = render(Some(ARTICLE), None, true, 15, None, ReadingStyle::default());
        assert!(out.contains("--bg: #15191f"));
        assert!(out.contains("--fg: #e6edf3"));
        assert!(!out.contains("<base"));
    }

    #[test]
    fn scrollbar_thumb_is_transparent_until_the_reader_scrolls() {
        let out = render(Some(ARTICLE), None, false, 16, None, ReadingStyle::default());
        // Hidden by default, revealed through the class the script toggles.
        assert!(out.contains("scrollbar-color: transparent transparent"));
        assert!(out.contains("html.is-scrolling { scrollbar-color: var(--scroll-thumb) transparent; }"));
        assert!(out.contains("html.is-scrolling::-webkit-scrollbar-thumb { background: var(--scroll-thumb); }"));
        assert!(out.contains("--scroll-thumb: rgba(36,41,47,0.24);"));
        // The old rule revealed the thumb on hover only, which current WebKit
        // ignores once `scrollbar-color` is set.
        assert!(!out.contains("html:hover::-webkit-scrollbar-thumb"));
    }

    #[test]
    fn dark_theme_scrollbar_and_outline_colours() {
        let out = render(Some(ARTICLE), None, true, 16, None, ReadingStyle::default());
        assert!(out.contains("--scroll-thumb: rgba(230,237,243,0.26);"));
        assert!(out.contains("--toc-bg: rgba(21,25,31,0.94);"));
    }

    #[test]
    fn outline_script_is_appended_after_the_article_body() {
        let out = render(Some(ARTICLE), None, false, 16, None, ReadingStyle::default());
        let script = out.find("<script>").expect("outline script missing");
        let body = out.find("正文内容").expect("article body missing");
        assert!(script > body, "the script must come after the article body");
        assert!(out[script..].contains("dews-toc"));
        // The article's own script is still stripped; only ours remain.
        assert_eq!(out.matches("<script>").count(), 2);
        assert!(out.contains("h1, h2, h3, h4"));
    }

    #[test]
    fn outline_needs_at_least_three_headings() {
        let out = render(Some(ARTICLE), None, false, 16, None, ReadingStyle::default());
        // The threshold lives in the script so short pieces stay clean.
        assert!(out.contains("heads.length < 3"));
    }

    fn with_toc(mode: TocMode) -> String {
        render(
            Some(ARTICLE),
            None,
            false,
            16,
            None,
            ReadingStyle { toc: mode, ..ReadingStyle::default() },
        )
    }

    #[test]
    fn toc_mode_auto_expands_only_when_the_pane_is_wide() {
        let out = with_toc(TocMode::Auto);
        assert!(out.contains("setCollapsed(window.innerWidth - 800 < 480);"));
        assert!(!out.contains("__TOC_COLLAPSE__"));
    }

    #[test]
    fn toc_mode_button_always_starts_collapsed() {
        let out = with_toc(TocMode::Button);
        assert!(out.contains("setCollapsed(true);"));
        assert!(out.contains(".dews-toc"));
    }

    #[test]
    fn outline_respects_overlaid_header_height() {
        let out = with_toc(TocMode::Button);
        assert!(out.contains("top: calc(var(--dews-header-height, 0px) + 12px)"));
        assert!(out.contains("scroll-margin-top: calc(var(--dews-header-height, 0px) + 18px)"));
        assert!(out.contains("headerOffset + 90"));
    }

    #[test]
    fn toc_mode_off_emits_neither_outline_css_nor_script() {
        let out = with_toc(TocMode::Off);
        assert!(!out.contains("dews-toc"));
        assert!(!out.contains("scroll-margin-top"));
        // The scrollbar script must survive: it is independent of the outline.
        assert!(out.contains("is-scrolling"));
        assert_eq!(out.matches("<script>").count(), 1);
    }

    #[test]
    fn toc_mode_parsing_falls_back_to_auto() {
        assert_eq!(TocMode::from_setting("off"), TocMode::Off);
        assert_eq!(TocMode::from_setting(" BUTTON "), TocMode::Button);
        assert_eq!(TocMode::from_setting("auto"), TocMode::Auto);
        assert_eq!(TocMode::from_setting(""), TocMode::Auto);
        assert_eq!(TocMode::from_setting("nonsense"), TocMode::Auto);
    }

    #[test]
    fn font_sanitization() {
        let out = render(Some(ARTICLE), None, false, 15, Some("Source Han Serif SC"), ReadingStyle::default());
        assert!(out.contains("--reading-font: \"Source Han Serif SC\""));
        assert!(out.contains("font-family: var(--reading-font)"));
        assert_eq!(sanitize_font_family(Some("Arial\"; color:red")), "Arial color:red");
        assert_eq!(sanitize_font_family(Some("  ")), "Microsoft YaHei");
    }

    #[test]
    fn photo_digest_pairs_numbered_headings_with_following_image() {
        // Mirror dapenti 图卦: each item's heading + description sits *above*
        // its image; a continuation paragraph may follow an image, and one
        // story can hold several images.
        let body = concat!(
            "<p>免责申明：以下内容仅供参考。</p>",
            "<p>【1】第一条标题</p>",
            "<p>第一条的详细说明文字，位于图片上方。</p>",
            "<p><img src=\"https://example.com/1.jpg\"></p>",
            "<p>第一张图片下方的补充文字。</p>",
            "<p><img src=\"https://example.com/2.jpg\"></p>",
            "<p><img src=\"https://example.com/3.jpg\"></p>",
            "<p>【2】第二条标题</p>",
            "<p>第二条的详细说明文字，也位于图片上方。</p>",
            "<p><img src=\"https://example.com/4.jpg\"></p>",
            "<p>【3】第三条标题</p>",
            "<p><img src=\"https://example.com/5.jpg\"></p>",
        );
        let (tiles, intro) = gallery_tiles(body).expect("image-heavy digest should match");
        assert_eq!(tiles.len(), 5);
        // Boilerplate before the first numbered item becomes the intro.
        assert!(intro.contains("免责申明"));
        assert!(!intro.contains("【1】"));
        // Item 1 text sits above image 1 and never leaks into image 3.
        assert!(tiles[0].img.contains("1.jpg"));
        assert!(tiles[0].above.contains("【1】第一条标题"));
        assert!(tiles[0].above.contains("第一条的详细说明文字"));
        assert!(!tiles[0].above.contains("【2】"));
        assert!(tiles[0].below.contains("第一张图片下方的补充文字"));
        // Text after image 1 stays with image 1, not the next story.
        assert!(tiles[1].above.is_empty());
        assert!(tiles[1].below.is_empty());
        assert!(tiles[2].above.is_empty());
        assert!(tiles[2].below.is_empty());
        // Item 2 text sits above image 4 and must not stay on image 3.
        assert!(tiles[3].img.contains("4.jpg"));
        assert!(tiles[3].above.contains("【2】第二条标题"));
        assert!(tiles[3].above.contains("第二条的详细说明文字"));
        assert!(!tiles[3].above.contains("【1】"));
        assert!(!tiles[3].above.contains("【3】"));
        assert!(tiles[3].below.is_empty());
        assert!(tiles[4].img.contains("5.jpg"));
        assert!(tiles[4].above.contains("【3】第三条标题"));
        assert!(tiles[4].below.is_empty());

        // Rendering keeps the above-caption before its image.
        let out = render(Some(body), None, false, 15, None, ReadingStyle::default());
        assert!(out.contains("figcaption class=\"cap-above\""));
        assert!(out.find("【2】第二条标题").unwrap() < out.find("4.jpg").unwrap());
        assert!(out.find("4.jpg").unwrap() < out.find("【3】第三条标题").unwrap());
    }

    #[test]
    fn photo_set_keeps_captions_below_their_image() {
        let body = concat!(
            "<p><img src=\"https://example.com/1.jpg\"></p><p>第一张配文。</p>",
            "<p><img src=\"https://example.com/2.jpg\"></p><p>第二张配文。</p>",
            "<p><img src=\"https://example.com/3.jpg\"></p><p>第三张配文。</p>",
        );
        let (tiles, intro) = gallery_tiles(body).expect("photo set should match");
        assert_eq!(tiles.len(), 3);
        assert!(intro.is_empty());
        for (i, tile) in tiles.iter().enumerate() {
            assert!(tile.above.is_empty(), "tile {i} should have no above-caption");
            assert!(tile.below.contains(&format!("第{}张配文", ["一", "二", "三"][i])));
        }
        let out = render(Some(body), None, false, 15, None, ReadingStyle::default());
        assert!(!out.contains("figcaption class=\"cap-above\""));
    }

    #[test]
    fn caption_below_with_trailing_heading_moves_heading_to_next_image() {
        let body = concat!(
            "<p><img src=\"https://example.com/1.jpg\"></p><p>第一张配文。</p><p>【2】第二条标题</p>",
            "<p><img src=\"https://example.com/2.jpg\"></p><p>第二张配文。</p><p>【3】第三条标题</p>",
            "<p><img src=\"https://example.com/3.jpg\"></p><p>第三张配文。</p>",
        );
        let (tiles, _) = gallery_tiles(body).expect("digest should match");
        assert_eq!(tiles.len(), 3);
        assert!(tiles[0].above.is_empty());
        assert_eq!(tiles[0].below, "第一张配文。");
        assert_eq!(tiles[1].above, "【2】第二条标题");
        assert_eq!(tiles[1].below, "第二张配文。");
        assert_eq!(tiles[2].above, "【3】第三条标题");
        assert_eq!(tiles[2].below, "第三张配文。");
    }

    #[test]
    fn unnumbered_paragraphs_above_images_are_detected() {
        let para = |i: usize| format!("这是第{i}段说明文字，长度足够长，用来模拟那种没有编号标题、每张图片上方都配有一段介绍文字的图文文章；正常情况下，这一段文字会明显超过八十个字符，读者需要先读完它，再往下看对应的那张图片。");
        let body = format!(
            "<p>{}</p><p><img src=\"https://example.com/1.jpg\"></p>\
             <p>{}</p><p><img src=\"https://example.com/2.jpg\"></p>\
             <p>{}</p><p><img src=\"https://example.com/3.jpg\"></p>",
            para(0), para(1), para(2)
        );
        let (tiles, intro) = gallery_tiles(&body).expect("image-heavy article should match");
        assert_eq!(tiles.len(), 3);
        assert!(intro.is_empty());
        assert!(tiles[0].above.contains("第0段说明文字"));
        assert!(tiles[1].above.contains("第1段说明文字"));
        assert!(tiles[2].above.contains("第2段说明文字"));
        for tile in &tiles {
            assert!(tile.below.is_empty());
        }
    }

    #[test]
    fn prose_with_two_images_keeps_regular_reading_layout() {
        let mut body = String::new();
        for i in 0..20 {
            body.push_str(&format!("<p>这是正文的第{i}段，用来模拟一篇以文字为主、只配了少量插图的普通文章。</p>"));
            if i == 5 || i == 14 {
                body.push_str(&format!("<p><img src=\"https://example.com/p{i}.jpg\"></p>"));
            }
        }
        assert!(gallery_tiles(&body).is_none());
        let out = render(Some(&body), None, false, 15, None, ReadingStyle::default());
        assert!(!out.contains("gallery-grid"));
    }

    #[test]
    fn gallery_render_honors_configured_column_count() {
        let mut body = String::new();
        for i in 1..=5 {
            body.push_str(&format!(
                "<p><img src=\"https://example.com/g{i}.jpg\"></p><p>第{i}张图的配文。</p>"
            ));
        }
        let out = render(
            Some(&body), None, false, 15, None,
            ReadingStyle { gallery_columns: 4, ..ReadingStyle::default() },
        );
        assert!(out.contains("gallery-grid"));
        assert!(out.contains("columns: 4;"));
        assert_eq!(out.matches("class=\"tile\"").count(), 5);
        assert!(out.contains("is-scrolling"));
    }

    #[test]
    fn force_gallery_false_restores_prose_layout_for_image_heavy_articles() {
        let body = concat!(
            "<p><img src=\"https://example.com/1.jpg\"></p><p>第一张配文。</p>",
            "<p><img src=\"https://example.com/2.jpg\"></p><p>第二张配文。</p>",
            "<p><img src=\"https://example.com/3.jpg\"></p><p>第三张配文。</p>",
        );
        assert!(is_gallery_article(&prepare_body(Some(body))));
        let auto = render(Some(body), None, false, 15, None, ReadingStyle::default());
        assert!(auto.contains("gallery-grid"));
        let prose = render(
            Some(body), None, false, 15, None,
            ReadingStyle { force_gallery: Some(false), ..ReadingStyle::default() },
        );
        assert!(!prose.contains("gallery-grid"));
        assert!(prose.contains("第一张配文"));
        assert!(prose.contains("src=\"https://example.com/1.jpg\""));
        let forced = render(
            Some(body), None, false, 15, None,
            ReadingStyle { force_gallery: Some(true), ..ReadingStyle::default() },
        );
        assert!(forced.contains("gallery-grid"));
    }
}
