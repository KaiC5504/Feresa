/** The page opens a picker. Whoever cancels this shows it elsewhere. */
export const PICKER = "feresa-picker";
/** To the field of a picker for files: they are dropped on the page next. */
export const DROPS = "feresa-drops";

/**
 * Chromium draws what `showPicker` opens on the PC's screen, and gives up `showOpenFilePicker` where file dialogs are
 * caught, as it has no field to put the files in. So it gets one here, which asks as any other does. Only a drop on the
 * page gives the real handles it answers with. `showDirectoryPicker` stays Chromium's: a folder's handle lists no files
 * in Feresa's data folder, where what the phone gives is kept.
 */
export const PICKERS = `(() => {
  const isShownElsewhere = (at) => !at.dispatchEvent(new CustomEvent("${PICKER}", { bubbles: true, composed: true, cancelable: true }));
  const over = (of, name, become) => {
    const own = of && Object.getOwnPropertyDescriptor(of, name);
    if (typeof own?.value !== "function") return;
    const { [name]: value } = { [name](...given) { return become(this, () => own.value.apply(this, given), given[0]); } };
    Object.defineProperty(of, name, { ...own, value });
  };
  for (const kind of [HTMLInputElement, HTMLSelectElement])
    over(kind.prototype, "showPicker", (at, shows) => (at instanceof kind && at.type !== "file" && isShownElsewhere(at) ? undefined : shows()));

  const catchDrop = (drop) => {
    let top = globalThis;
    try {
      while (top !== top.parent && top.parent.document) top = top.parent;
    } catch {}
    const sheet = top.document.createElement("div");
    sheet.popover = "manual";
    sheet.style.cssText = "all: initial; display: block; position: fixed; inset: 0; width: 100vw; height: 100vh; opacity: 0; z-index: 2147483647";
    for (const type of ["dragenter", "dragover", "dragleave", "drop"])
      sheet.addEventListener(type, (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (type === "drop") drop(event.dataTransfer.items);
      });
    // All but the newest dialog is out of reach of the mouse.
    ([...top.document.querySelectorAll(":modal")].at(-1) ?? top.document.documentElement).append(sheet);
    sheet.showPopover();
    return sheet;
  };
  // Nobody else holds the field while the question is open.
  const open = new Set();
  over(globalThis, "showOpenFilePicker", (_, shows, { multiple, types } = {}) => {
    if (!navigator.userActivation.isActive || !isShownElsewhere(globalThis)) return shows();
    return new Promise((resolve, reject) => {
      const input = document.createElement("input");
      const accept = [...(types ?? [])].flatMap(({ accept }) => Object.entries(accept ?? {}).flat(2));
      Object.assign(input, { type: "file", multiple: !!multiple, accept: accept.join() });
      input.dataset.feresa = "handles";
      let sheet;
      const ends = () => {
        open.delete(input);
        sheet?.remove();
      };
      input.addEventListener("cancel", () => {
        ends();
        reject(new DOMException("The user aborted a request.", "AbortError"));
      });
      input.addEventListener("${DROPS}", () => {
        sheet = catchDrop((items) => {
          input.dataset.feresa = "taken";
          Promise.all([...items].map((item) => item.getAsFileSystemHandle())).then(resolve, reject);
          ends();
        });
      });
      open.add(input);
      input.click();
    });
  });
})()`;
