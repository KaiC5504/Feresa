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
  | "bin";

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
