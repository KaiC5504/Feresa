import "../ui/Icon.css";

const paths = {
  file: "M14 3H6v18h12V7zM14 3v4h4",
  edit: "M4 20h4L19 9l-4-4L4 16z",
  terminal: "M5 7l5 5-5 5M13 17h6",
  search: "M11 18a7 7 0 1 0 0-14 7 7 0 0 0 0 14zM20 20l-4-4",
  globe: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM3 12h18M12 3c2.5 2.6 3.8 5.6 3.8 9s-1.3 6.4-3.8 9c-2.5-2.6-3.8-5.6-3.8-9S9.5 5.6 12 3z",
  plug: "M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4",
  tool: "M14.5 6.5a4 4 0 0 0-5.3 5.3L4 17v3h3l5.2-5.2a4 4 0 0 0 5.3-5.3l-2.6 2.6-2.4-.6-.6-2.4z",
  chevron: "M9 6l6 6-6 6",
  left: "M15 6l-6 6 6 6",
  enter: "M19 6v7H6M10 9l-4 4 4 4",
  send: "M4 12 20 4l-6 16-3-7z",
  check: "M5 12.5l4.5 4.5L19 7.5",
  close: "M6 6l12 12M18 6 6 18",
  back: "M9 14 4 9l5-5M4 9h10a6 6 0 0 1 0 12h-3",
  up: "M12 19V5M6 11l6-6 6 6",
  down: "M12 5v14M6 13l6 6 6-6",
  stop: "M7 7h10v10H7z",
  // The stop square filled with no stroke, its edges on whole units.
  square: "M7 6h10a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1z",
  copy: "M9 9h11v11H9zM5 15V4h11",
  bulb: "M9 18h6M10 21h4M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2.1h5c0-.9.4-1.6 1-2.1A6 6 0 0 0 12 3z",
  eye: "M2.5 12S6 5.5 12 5.5 21.5 12 21.5 12 18 18.5 12 18.5 2.5 12 2.5 12zM12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  flow: "M4 4h6v6H4zM14 14h6v6h-6zM7 10v4a3 3 0 0 0 3 3h4",
  agents: "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM3 20c0-3.3 2.7-6 6-6s6 2.7 6 6M16 4.5a3.5 3.5 0 0 1 0 6.5M18 14.3c1.8.9 3 2.9 3 5.7",
  info: "M12 21a9 9 0 1 0 0-18 9 9 0 0 0 0 18zM12 11v5M12 8h.01",
  circle: "M12 20a8 8 0 1 0 0-16 8 8 0 0 0 0 16z",
  dot: "M12 20a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM12 13a1 1 0 1 0 0-2 1 1 0 0 0 0 2z",
  box: "M12 3l8 4.5v9L12 21l-8-4.5v-9zM4 7.5l8 4.5 8-4.5M12 12v9",
  image: "M4 5h16v14H4zM4 16l5-5 4 4 2-2 5 5M15.5 9.5h.01",
  video: "M4 5h16v14H4zM10 9v6l5-3z",
  audio: "M9 18V6l11-2v12M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM17 19a3 3 0 1 0 0-6 3 3 0 0 0 0 6z",
  archive: "M3 4h18v4H3zM5 8v12h14V8M10 12h4",
  code: "M8 8l-4 4 4 4M16 8l4 4-4 4M13 6l-2 12",
  doc: "M14 3H6v18h12V7zM14 3v4h4M9 12h6M9 16h6",
  sheet: "M4 4h16v16H4zM4 10h16M4 15h16M10 4v16",
  clip: "M20 11.5 12.5 19a5 5 0 0 1-7-7L13 4.5a3.3 3.3 0 0 1 4.7 4.7l-7.5 7.5a1.7 1.7 0 0 1-2.4-2.4l7-7",
  // shield and branch sit in 30 px chips beside 12.5 px text, chev-d beside the panel's 12 px
  // figures: drawn smaller, on whole units.
  shield: "M12 4 6 7v5c0 3.9 2.6 6.6 6 7.9 3.4-1.3 6-4 6-7.9V7z",
  skill: "M12 3l2.2 5.4L20 9l-4.4 3.8L17 19l-5-3.2L7 19l1.4-6.2L4 9l5.8-.6z",
  warn: "M12 4l9 15.5H3zM12 10v4M12 17v.01",
  forbid: "M12 20.5a8.5 8.5 0 1 0 0-17 8.5 8.5 0 0 0 0 17zM8.5 8.5l7 7M15.5 8.5l-7 7",
  "chev-d": "m7 10 5 5 5-5",
  claude: "M12 3v18M3 12h18M5.6 5.6l12.8 12.8M18.4 5.6 5.6 18.4",
  folder: "M3 6h6l2 2h10v11H3z",
  fold: "M4 7h16M7 12h10M10 17h4",
  home: "M4 11l8-7 8 7v9H4zM10 20v-6h4v6",
  comment: "M5 6h14a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-8l-4 3v-3H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1z",
  desktop: "M3 5h18v12H3zM9 21h6M12 17v4",
  download: "M12 4v11M7 10l5 5 5-5M5 20h14",
  drive: "M4 6h16v12H4zM4 14h16M16 16h.01",
  branch: "M8 5v9M8 19a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM16 9a2 2 0 1 0 0-4 2 2 0 0 0 0 4zM16 9c0 4.5-8 2.5-8 6",
} as const;

export type ChatIconName = keyof typeof paths;

export function ChatIcon(props: { name: ChatIconName; class?: string }) {
  return (
    <svg class={`icon ${props.class ?? ""}`} viewBox="0 0 24 24" aria-hidden="true">
      <path d={paths[props.name]} />
    </svg>
  );
}
