/** The page opens a picker. Whoever cancels this shows it elsewhere. */
export const PICKER = "feresa-picker";
/** To the field of a picker for files: they are dropped on the page next. */
export const DROPS = "feresa-drops";

/**
 * Chromium draws what `showPicker` opens on the PC's screen, and gives up `showOpenFilePicker` where file dialogs are
 * caught, as it has no field to put the files in. So it gets one here, which asks as any other does. Only a drop on the
 * page gives the real handles it answers with.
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

  const wholePage = () => {
    try {
      return globalThis.top.document;
    } catch {}
  };
  const catchDrop = (page, drop) => {
    const sheet = page.createElement("div");
    sheet.popover = "manual";
    sheet.style.cssText = "all: initial; display: block; position: fixed; inset: 0; width: 100vw; height: 100vh; opacity: 0; z-index: 2147483647";
    for (const type of ["dragenter", "dragover", "dragleave", "drop"])
      sheet.addEventListener(type, (event) => {
        event.preventDefault();
        event.stopPropagation();
        if (type === "drop") drop(event.dataTransfer.items);
      });
    // All but the newest dialog is out of reach of the mouse.
    ([...page.querySelectorAll(":modal")].at(-1) ?? page.documentElement).append(sheet);
    sheet.showPopover();
    return sheet;
  };
  // Nobody else holds the field while the question is open.
  const open = new Set();
  over(globalThis, "showOpenFilePicker", (_, shows, options) => {
    const page = wholePage();
    if (page === undefined || !navigator.userActivation.isActive || !isShownElsewhere(globalThis)) return shows();
    const { multiple, types } = options ?? {};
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
      // It changes only by a file dialog on the PC, which came too late to be caught and gives no handles.
      for (const type of ["cancel", "change"])
        input.addEventListener(type, () => {
          ends();
          reject(new DOMException("The user aborted a request.", "AbortError"));
        });
      input.addEventListener("${DROPS}", () => {
        sheet = catchDrop(page, (items) => {
          input.dataset.feresa = "taken";
          Promise.all([...items].map((item) => item.getAsFileSystemHandle())).then(resolve, reject);
          ends();
        });
        if (page.elementFromPoint(5, 5) === sheet) input.dataset.feresa = "ready";
      });
      open.add(input);
      input.click();
    });
  });
})()`;
