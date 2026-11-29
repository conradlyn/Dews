import type { Feed } from "./types";

function parseHttpUrl(raw: string | null | undefined): URL | null {
  if (!raw) return null;
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    return url;
  } catch {
    // FreshRSS internal ids such as "feed/2" are not absolute URLs.
    return null;
  }
}

/** Best site origin for a feed: declared website, then feed URL, then a real
 *  article link. FreshRSS often omits website, so the last one matters. */
export function feedOrigin(feed: Feed, articleLink?: string | null): string | null {
  return (
    parseHttpUrl(feed.website) ??
    parseHttpUrl(feed.url) ??
    parseHttpUrl(articleLink ?? null)
  )?.origin ?? null;
}

/** WKWebView's App Transport Security blocks plain HTTP subresources. */
export function secureOrigin(origin: string): string {
  return origin.replace(/^http:/i, "https:");
}

/** Fast first attempt: the conventional root favicon over HTTPS. Sites that
 *  declare their icon elsewhere fall back to the native fetch helper. */
export function faviconUrl(feed: Feed, articleLink?: string | null): string | null {
  const origin = feedOrigin(feed, articleLink);
  return origin ? `${secureOrigin(origin)}/favicon.ico` : null;
}
