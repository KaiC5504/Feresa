import { contextBridge, ipcRenderer, type IpcRendererEvent, webUtils } from "electron";
import type { FileDrag } from "../src/shell/host";

type Answer = { value: unknown } | { refused: string };

const onDrag = new Set<(drag: FileDrag) => void>();
const tellDrag = (drag: FileDrag) => {
  for (const handler of onDrag) handler(drag);
};

/** Takes a drag of files from outside for itself. One the page made up is not trusted, and its files have no path. */
function followDrag(type: "dragenter" | "dragover" | "dragleave" | "drop", then: (event: DragEvent, transfer: DataTransfer) => void) {
  window.addEventListener(
    type,
    (event) => {
      const { dataTransfer } = event;
      if (!event.isTrusted || !dataTransfer?.types.includes("Files")) return;
      event.preventDefault();
      event.stopPropagation();
      then(event, dataTransfer);
    },
    true,
  );
}

const over = ({ clientX: x, clientY: y }: DragEvent, transfer: DataTransfer) => {
  transfer.dropEffect = "copy";
  tellDrag({ type: "over", x, y });
};
followDrag("dragenter", over);
followDrag("dragover", over);
followDrag("dragleave", ({ relatedTarget }) => {
  if (relatedTarget === null) tellDrag({ type: "leave" });
});
followDrag("drop", ({ clientX: x, clientY: y }, { files }) => {
  const paths = [...files].map((file) => webUtils.getPathForFile(file)).filter((path) => path !== "");
  void ipcRenderer.invoke("dropped", paths).then(() => tellDrag({ type: "drop", x, y, paths }));
});

contextBridge.exposeInMainWorld("feresaShell", {
  async invoke(command: string, args?: Record<string, unknown>) {
    const answer = (await ipcRenderer.invoke("command", command, args)) as Answer;
    if ("refused" in answer) throw answer.refused;
    return answer.value;
  },
  listen(event: string, handler: (payload: unknown) => void) {
    const heard = (_: IpcRendererEvent, name: string, payload: unknown) => {
      if (name === event) handler(payload);
    };
    ipcRenderer.on("event", heard);
    return () => void ipcRenderer.off("event", heard);
  },
  onFileDrag(handler: (drag: FileDrag) => void) {
    onDrag.add(handler);
    return () => void onDrag.delete(handler);
  },
});
