/**
 * Small line icons drawn inline so they inherit `currentColor` and stay crisp
 * at 13px. Keeping them local avoids an icon-font dependency.
 */
export type IconName =
  | "all"
  | "unread"
  | "read"
  | "check-all"
  | "add-feed"
  | "sync"
  | "account"
  | "settings"
  | "menu"
  | "fetch"
  | "star"
  | "external"
  | "image"
  | "search";

interface Props {
  name: IconName;
  size?: number;
  className?: string;
}

export default function Icon({ name, size = 13, className }: Props) {
  const base = {
    width: size,
    height: size,
    viewBox: "0 0 24 24",
    fill: "none",
    stroke: "currentColor",
    strokeWidth: 1.8,
    strokeLinecap: "round" as const,
    strokeLinejoin: "round" as const,
    "aria-hidden": true,
    focusable: false,
    className,
  };

  switch (name) {
    case "all":
      return (
        <svg {...base}>
          <path d="M8 6h12M8 12h12M8 18h12" />
          <circle cx="4" cy="6" r="1.1" fill="currentColor" stroke="none" />
          <circle cx="4" cy="12" r="1.1" fill="currentColor" stroke="none" />
          <circle cx="4" cy="18" r="1.1" fill="currentColor" stroke="none" />
        </svg>
      );
    case "unread":
      return (
        <svg {...base}>
          <circle cx="12" cy="12" r="8" />
          <circle cx="12" cy="12" r="3" fill="currentColor" stroke="none" />
        </svg>
      );
    case "read":
      return (
        <svg {...base}>
          <circle cx="12" cy="12" r="8" />
          <path d="M8.4 12.4l2.6 2.4 4.7-5" />
        </svg>
      );
    case "check-all":
      return (
        <svg {...base}>
          <path d="M2.5 12.6l3.4 3.4 7-7.6" />
          <path d="M9.6 15.6l1.5 1.5 8.4-9" />
        </svg>
      );
    case "add-feed":
      return (
        <svg {...base}>
          <path d="M4 5h11M4 11h11M4 17h6" />
          <circle cx="18" cy="17" r="3.2" />
          <path d="M18 15.2v3.6M16.2 17h3.6" />
        </svg>
      );
    case "sync":
      // Clockwise refresh: the arrow heads follow the same direction as the
      // `icon-spin` rotation applied while syncing.
      return (
        <svg {...base}>
          <path d="M4 11a8 8 0 0 1 14.3-4.5L21 9" />
          <path d="M21 4v5h-5" />
          <path d="M20 13a8 8 0 0 1-14.3 4.5L3 15" />
          <path d="M3 20v-5h5" />
        </svg>
      );
    case "account":
      return (
        <svg {...base}>
          <circle cx="12" cy="8" r="3.6" />
          <path d="M4.9 20c0-3.5 3.2-6.1 7.1-6.1s7.1 2.6 7.1 6.1" />
        </svg>
      );
    case "settings":
      return (
        <svg {...base}>
          <path d="M5 21v-6M5 11V3M12 21v-8M12 9V3M19 21v-4M19 13V3" />
          <path d="M2 15h6M9 9h6M16 17h6" />
        </svg>
      );
    case "menu":
      // Three equal horizontal bars, the SVG equivalent of the old ☰ glyph.
      return (
        <svg {...base}>
          <path d="M4 6h16M4 12h16M4 18h16" />
        </svg>
      );
    case "fetch":
      // Tray with a downward arrow: pull the full article text into the reader.
      return (
        <svg {...base}>
          <path d="M12 3v12M7.5 10.5L12 15l4.5-4.5" />
          <path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2" />
        </svg>
      );
    case "star":
      // Outline star; the filled state is applied by CSS on the starred button.
      return (
        <svg {...base}>
          <path d="M12 3.4l2.6 5.3 5.8.8-4.2 4.1 1 5.8-5.2-2.8-5.2 2.8 1-5.8-4.2-4.1 5.8-.8z" />
        </svg>
      );
    case "external":
      // Arrow leaving a box: open the original article in a browser.
      return (
        <svg {...base}>
          <path d="M13 4h7v7M20 4l-9 9" />
          <path d="M18 13v5a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h5" />
        </svg>
      );
    case "image":
      // Lucide-style landscape image: rounded frame, sun and mountain ridge.
      return (
        <svg {...base}>
          <rect x="3" y="4" width="18" height="16" rx="2.5" />
          <circle cx="8.5" cy="9.5" r="1.5" />
          <path d="M21 16l-5.2-5.2L5 20.5" />
        </svg>
      );
    case "search":
      return (
        <svg {...base}>
          <circle cx="10.5" cy="10.5" r="6.5" />
          <path d="M15.5 15.5L21 21" />
        </svg>
      );
    default:
      return null;
  }
}
