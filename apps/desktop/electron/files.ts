import { shell as system } from "electron";
import { native } from "./native";
import type { Commands } from "./shell";

/** Links that leave Feresa, the file picker, and files dropped on the window. */
export const files: Commands = {
  open_external: ({ url }: { url: string }) => system.openExternal(native.outsideLink(url)),
  picker_open: ({ kind }: { kind: string }) => native.pickerOpen(kind),
  picker_list: ({ id, path }: { id: number; path: string }) => native.pickerList(id, path),
  picker_finish: ({ id, paths }: { id: number; paths: string[] }) => native.pickerFinish(id, paths),
  picker_close: ({ id }: { id: number }) => native.pickerClose(id),
  describe_dropped: ({ path }: { path: string }) => native.describeDropped(path),
  read_dropped_image: ({ path, maxBytes }: { path: string; maxBytes: number }) => native.readDroppedImage(path, maxBytes),
};
