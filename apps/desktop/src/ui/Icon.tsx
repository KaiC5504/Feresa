import "./Icon.css";

export type IconName =
  | "plus"
  | "close"
  | "minimize"
  | "maximize"
  | "restore"
  | "sidebar"
  | "folder"
  | "folder-open"
  | "folder-plus"
  | "panel"
  | "laptop"
  | "desktop"
  | "devices"
  | "bin"
  | "back"
  | "forward"
  | "reload"
  | "globe"
  | "more"
  | "star"
  | "find"
  | "zoom"
  | "download"
  | "up"
  | "down"
  | "history"
  | "file"
  | "cookie"
  | "code"
  | "camera"
  | "microphone"
  | "location"
  | "bell"
  | "clipboard"
  | "program"
  | "phone"
  | "key";

const paths: Record<IconName, string> = {
  plus: "M12 5v14M5 12h14",
  close: "M6 6l12 12M18 6 6 18",
  minimize: "M5 12h14",
  maximize: "M5 5h14v14H5z",
  restore: "M5 9h10v10H5zM9 9V5h10v10h-4",
  sidebar: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM9 4v16",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  "folder-open": "M3 17V7a2 2 0 0 1 2-2h4l2 2.5h6a2 2 0 0 1 2 2V11M3 17l2.6-4.9A2 2 0 0 1 7.4 11H21l-2.5 6.7a2 2 0 0 1-1.9 1.3H5a2 2 0 0 1-2-2z",
  "folder-plus": "M3 7a2 2 0 0 1 2-2h4l2 2.5h8a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2zM12 10.5v5M9.5 13h5",
  bin: "M4.5 7h15M9.5 7V4.5h5V7M6.5 7l.8 12.5h9.4L17.5 7M10.2 10.8v5M13.8 10.8v5",
  panel: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM15 4v16",
  laptop: "M5 5h14v11H5zM2 20h20",
  desktop: "M3 5h18v12H3zM9 21h6M12 17v4",
  devices: "M10 16H3V5h16v4M6 20h4M14 13h7v7h-7z",
  back: "M15 6l-6 6 6 6",
  forward: "M9 6l6 6-6 6",
  reload: "M20 12a8 8 0 1 1-2.5-5.8M20 4v4h-4",
  more: "M5.5 12h1M11.5 12h1M17.5 12h1",
  star: "M12 4l2.4 5 5.6.7-4.1 3.8 1.1 5.5-5-2.8-5 2.8 1.1-5.5L4 9.7 9.6 9z",
  find: "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4",
  zoom: "M11 4a7 7 0 1 0 0 14 7 7 0 0 0 0-14zM20 20l-4-4M8.5 11h5M11 8.5v5",
  download: "M12 4v11M7 11l5 5 5-5M5 20h14",
  up: "M6 15l6-6 6 6",
  down: "M6 9l6 6 6-6",
  history: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 8v4l3 2",
  file: "M7 3h7l4 4v14H7zM14 3v4h4",
  cookie: "M12 4a8 8 0 1 0 8 8 4 4 0 0 1-4-4 4 4 0 0 1-4-4z",
  code: "M8 8l-4 4 4 4M16 8l4 4-4 4",
  camera: "M4 7h11v10H4zM15 11l5-3v8l-5-3",
  microphone: "M12 4a3 3 0 0 0-3 3v4a3 3 0 0 0 6 0V7a3 3 0 0 0-3-3zM6 11a6 6 0 0 0 12 0M12 17v3",
  location: "M12 21c4-4.5 6-7.7 6-11a6 6 0 0 0-12 0c0 3.3 2 6.5 6 11zM12 9v2",
  bell: "M6 17V11a6 6 0 0 1 12 0v6zM4 17h16M10.5 20.5h3",
  clipboard: "M6 6h12v15H6zM9.5 3.5h5V7h-5z",
  program: "M11 5H5v14h14v-6M14 4h6v6M20 4l-9 9",
  globe: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM4 12h16M12 4c5 5 5 11 0 16M12 4c-5 5-5 11 0 16",
  phone: "M8 3h8a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM11 18h2",
  key: "M13 8.5a4.5 4.5 0 1 0-9 0 4.5 4.5 0 0 0 9 0zM11.7 11.7 20 20M16.5 16.5 14 19",
};

/** The same marks drawn smaller on whole units, for small buttons such as a tab's close. */
const smallPaths: Partial<Record<IconName, string>> = {
  plus: "M12 6v12M6 12h12",
  close: "M7 7l10 10M17 7 7 17",
};

export function Icon(props: { name: IconName; small?: boolean }) {
  return (
    <svg class="icon" viewBox="0 0 24 24" aria-hidden="true">
      <path d={(props.small && smallPaths[props.name]) || paths[props.name]} />
    </svg>
  );
}
