import type { AppKind } from "../protocol/AppKind";

/** What Feresa knows of an app whose window can be a tab. */
type App = {
  name: string;
  /** The class of its own windows; what else its program opens is no tab. */
  windowClass: string;
  /** The file that makes a folder one of its projects, and the project's name in it. */
  projectFile: string;
  projectName(file: string): string | undefined;
  isProgram(path: string): boolean;
  /** Its program without what only opens a console beside it. */
  quiet(path: string): string;
  /** `size` is the tab's, for a start that is right from the first picture. */
  run(folder: string, editor: boolean, size: { width: number; height: number }): string[];
  isEditor(title: string): boolean;
  /** Whether closing it would lose work. */
  isUnsaved(title: string): boolean;
  /** Whether it has more to load before it can be used. */
  isLoading(title: string, editor: boolean): boolean;
  label(title: string): string;
};

const EDITOR = / - Godot Engine$/;

export const APPS: Record<AppKind, App> = {
  godot: {
    name: "Godot",
    windowClass: "Engine",
    projectFile: "project.godot",
    projectName: (file) => /^config\/name="(.*)"$/m.exec(file)?.[1],
    isProgram: (path) => /(^|[\\/])godot[^\\/]*\.exe$/i.test(path),
    quiet: (path) => path.replace(/_console(?=\.exe$)/i, ""),
    run: (folder, editor, { width, height }) => [
      "--path",
      folder,
      // What the editor opens in windows of its own would be neither in the tab nor in Claude's pictures.
      ...(editor ? ["--editor", "--single-window"] : ["--windowed", "--resolution", `${width}x${height}`]),
      // Out of sight until it is in the tab.
      "--position",
      "-20000,-20000",
    ],
    isEditor: (title) => EDITOR.test(title),
    isUnsaved: (title) => title.startsWith("(*)") && EDITOR.test(title),
    isLoading: (title, editor) => editor && !EDITOR.test(title),
    label: (title) => (EDITOR.test(title) ? "Godot editor" : title.replace(/ \(DEBUG\)$/, "") || "Godot"),
  },
};
