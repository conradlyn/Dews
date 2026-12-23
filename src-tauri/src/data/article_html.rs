//! Self-contained styled HTML for the reading pane, ported from ArticleHtmlRenderer.cs.
//! Scripts and event handlers are stripped; only presentation CSS is injected.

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
}

impl Default for ReadingStyle {
    fn default() -> Self {
        Self { margin_px: 34, line_height: 1.85, indent_chars: 0, toc: TocMode::Auto }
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
        Regex::new(r#"(?i)\b(data-src|data-lazy-src|data-original|data-srcset|data-file|data-url|srcset|src|file|zoomfile)\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))"#).unwrap()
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

fn whitespace_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\s+").unwrap())
}

fn upgrade_scheme(value: &str) -> String {
    let v = value.trim();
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
    // attributes must never replace it with a hotlinked remote copy.
    let src = match get(&["src"]) {
        Some(value)
            if value.trim().to_ascii_lowercase().starts_with("data:")
                && !is_tracking_pixel(&value) =>
        {
            Some(value)
        }
        _ => get(&[
            "data-src",
            "data-lazy-src",
            "data-original",
            "file",
            "zoomfile",
            "data-file",
            "data-url",
            "src",
        ])
        .filter(|value| !is_tracking_pixel(value) && !is_blank_placeholder(value)),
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
            out.insert_str(insert_at, &format!(" src=\"{}\"", upgraded.replace('"', "&quot;")));
            out
        }
        None if get(&["src"]).is_some_and(|v| is_tracking_pixel(&v)) => String::new(),
        None => out,
    }
}

fn normalize_image_urls(html: &str) -> String {
    img_tag_re()
        .replace_all(html, |caps: &regex::Captures| normalize_img_tag(caps.get(0).unwrap().as_str()))
        .into_owned()
}

pub fn render(html: Option<&str>, base_url: Option<&str>, dark: bool, font_size: i32, font_family: Option<&str>, style: ReadingStyle) -> String {
    let mut body = clean(html);
    if body.trim().is_empty() {
        body = "<p style=\"color:#888\">（该文章没有可显示的正文，请打开原文阅读。）</p>".to_string();
    }
    body = anchor_re()
        .replace_all(&body, "<a target=\"_blank\" rel=\"noopener noreferrer\" ")
        .to_string();
    body = normalize_image_urls(&body);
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
            ReadingStyle { margin_px: 64, line_height: 2.1, indent_chars: 2, toc: TocMode::Auto },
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
            ReadingStyle { margin_px: 34, line_height: 1.85, indent_chars: 2, toc: TocMode::Off },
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
            ReadingStyle { margin_px: 34, line_height: 1.85, indent_chars: 0, toc: TocMode::Off },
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
}
