import type { UntrackedEntry } from "../protocol/UntrackedEntry";
import type { PickerShell } from "../shell/host";
import { pick } from "./request";

/** Lists only what git does not track in a project, as the core tells it. */
function untrackedDisk(root: string, list: (folder: string) => Promise<UntrackedEntry[]>) {
  const folders = new Set<string>();
  const inProject = (path: string) => path.slice(root.length).replaceAll("\\", "/").replace(/^\/+/, "");
  const disk: PickerShell = {
    openPicker: async () => ({ id: 0, places: [], drives: [] }),
    async listFolder(_id, path) {
      const found = await list(inProject(path));
      const entries = found.map(({ name, folder, copyable, modified_ms, size }) => ({
        name,
        path: `${path.replace(/\\+$/, "")}\\${name}`,
        folder,
        repository: false,
        pickable: copyable,
        ...(modified_ms === undefined ? {} : { modified_ms }),
        ...(size === undefined ? {} : { size }),
      }));
      for (const entry of entries) if (entry.folder) folders.add(entry.path);
      return { path, entries };
    },
    finishPicker: async () => {},
    closePicker: async () => {},
  };
  const named = (path: string) => inProject(path) + (folders.has(path) ? "/" : "");
  return { disk, named };
}

/** What the owner picks is named from the project's folder, a folder with a slash after it. */
export async function pickUntracked(
  project: { name: string; path: string },
  list: (folder: string) => Promise<UntrackedEntry[]>,
): Promise<string[]> {
  const { disk, named } = untrackedDisk(project.path, list);
  const title = `Files in ${project.name} that git does not track`;
  const empty = "Git tracks everything in this folder";
  return (await pick("files", undefined, { title, root: project.path, disk, empty })).map(named);
}
