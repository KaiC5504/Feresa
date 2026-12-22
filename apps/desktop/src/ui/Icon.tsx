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
  | "back"
  | "forward"
  | "reload"
  | "globe";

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
  panel: "M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM15 4v16",
  back: "M15 6l-6 6 6 6",
  forward: "M9 6l6 6-6 6",
  reload: "M20 12a8 8 0 1 1-2.5-5.8M20 4v4h-4",
  globe: "M12 4a8 8 0 1 0 0 16 8 8 0 0 0 0-16zM4 12h16M12 4c5 5 5 11 0 16M12 4c-5 5-5 11 0 16",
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
