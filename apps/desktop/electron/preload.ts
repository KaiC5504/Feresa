import { contextBridge, ipcRenderer, type IpcRendererEvent } from "electron";

type Answer = { value: unknown } | { refused: string };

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
});
