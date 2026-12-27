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
  | "moon"
  | "fit"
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
  | "right"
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
  | "key"
  | "tablet"
  | "turn"
  | "send"
  | "picture"
  | "pick"
  | "alert"
  | "clear"
  | "dock-right"
  | "dock-bottom"
  | "home"
  | "switcher"
  | "lock"
  | "photo"
  | "tree"
  | "power"
  | "agents"
  | "chat"
  | "prompt"
  | "server"
  | "go"
  | "upload"
  | "sound"
  | "muted"
  | "eye"
  | "pencil"
  | "gamepad"
  | "play";

const paths: Record<IconName, string> = {
  agents: "M9 11a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7zM3 20c0-3.3 2.7-6 6-6s6 2.7 6 6M16 4.5a3.5 3.5 0 0 1 0 6.5M18 14.3c1.8.9 3 2.9 3 5.7",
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
  moon: "M19 14a8 8 0 1 1-9-10 6 6 0 0 0 9 10z",
  fit: "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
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
  right: "M9 6l6 6-6 6",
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
  tablet: "M6 3h12a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM11 18h2",
  turn: "M4 9a8 8 0 0 1 14-3l2 2M20 4v4h-4M20 15a8 8 0 0 1-14 3l-2-2M4 20v-4h4",
  send: "M5 5h14v10H11l-4 4v-4H5z",
  picture: "M4 6h16v12H4zM4 15l4-4 4 4 3-3 5 5",
  pick: "M5 5l5 14 2.5-6.5L19 10z",
  alert: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM12 8v5M12 16v.1",
  clear: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM6.5 6.5l11 11",
  "dock-right": "M4 5h16v14H4zM14 5v14",
  "dock-bottom": "M4 5h16v14H4zM4 14h16",
  home: "M4 11l8-7 8 7M6 9.5V20h12V9.5",
  switcher: "M5 5h8a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM18 7v10M21 9v6",
  lock: "M6 11h12v9H6zM8.5 11V8a3.5 3.5 0 0 1 7 0v3",
  photo: "M4 8h4l1.5-3h5L16 8h4v11H4zM12 10a3 3 0 1 0 0 6 3 3 0 0 0 0-6z",
  tree: "M4 4v12a2 2 0 0 0 2 2h5M4 8h7M14 5.5h6v5h-6zM14 15.5h6v5h-6z",
  chat: "M5 5h14v10H11l-4 4v-4H5z",
  prompt: "M8 8l-4 4 4 4M12 18h7",
  server: "M4 5h16v6H4zM4 13h16v6H4zM7.5 8v.1M7.5 16v.1",
  go: "M5 12h13M13 7l5 5-5 5",
  upload: "M12 16V5M7 9l5-5 5 5M5 20h14",
  sound: "M4 9.5h3.5L12 6v12l-4.5-3.5H4zM15.5 9.5a3.5 3.5 0 0 1 0 5M18 7a7 7 0 0 1 0 10",
  muted: "M4 9.5h3.5L12 6v12l-4.5-3.5H4zM16 9.8l4.4 4.4M20.4 9.8 16 14.2",
  eye: "M3 12c2-4 5.2-6 9-6s7 2 9 6c-2 4-5.2 6-9 6s-7-2-9-6zM12 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z",
  pencil: "M4 20l1-4.5L16 4.5l3.5 3.5L8.5 19zM13.5 7l3.5 3.5",
  gamepad: "M7 8h10a4 4 0 0 1 4 4v2a3 3 0 0 1-5.5 1.7L15 15H9l-.5.7A3 3 0 0 1 3 14v-2a4 4 0 0 1 4-4zM8 10.5v2.5M6.8 11.7h2.4M16 11.7v.1",
  play: "M8 5.5v13l10.5-6.5z",
  power: "M12 4v8M7.5 6.8a7 7 0 1 0 9 0",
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
