import type { DeviceFolders } from "../protocol/DeviceFolders";
import type { PickerShell } from "../shell/host";

/** Lets the picker look through the folders of another device. */
export function foldersDisk(folders: (path?: string) => Promise<DeviceFolders>): PickerShell {
  return {
    async openPicker() {
      const { places, drives } = await folders();
      return { id: 1, places, drives };
    },
    async listFolder(_, path) {
      const found = await folders(path);
      const between = found.path.includes("\\") ? "\\" : "/";
      const inside = found.path.endsWith(between) ? found.path : found.path + between;
      return {
        path: found.path,
        entries: found.folders.map((name) => ({ name, path: inside + name, folder: true, repository: false })),
      };
    },
    finishPicker: () => Promise.resolve(),
    closePicker: () => Promise.resolve(),
  };
}
