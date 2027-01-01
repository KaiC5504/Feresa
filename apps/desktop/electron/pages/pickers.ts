import { MARK } from "./mark";

/** The page opens a picker. Whoever cancels this shows it elsewhere. */
export const PICKER = "feresa-picker";
/** To the field of a picker for files: they are dropped on the page next. */
export const DROPS = "feresa-drops";

const FILES = `feresa-files-${MARK}`;
/** From the page's own world to ours, and back. */
const ASKS = "feresa-files-ask";
const TOLD = "feresa-files-told";
const READY = "feresa-files-ready";
/** What the files of a drop are answered with, as the page does not ask for it. */
const DROPPED = "dropped";
/** A drop is known long before. */
const KNOWN_WITHIN = 2_000;

export type FilesAsk = { id: string } & (
  | { what: "dropped" }
  | { what: "picks"; kind: "open" | "save" | "folder"; several: boolean; name: string; types: { name: string; endings: string[] }[]; onlyThese: boolean }
  | { what: "wants"; name: string; writes: boolean }
);

/** Whether a question is a page's word of its files. */
export const isOfFiles = (question: string) => question === FILES;

/**
 * Files get out of here only by a real drop, and a dialog opens only after a real press, whatever the page sends itself.
 * A question is the way out that no site can notice.
 */
export const HEARS_FILES = `(() => {
  if (globalThis.feresaFiles) return;
  const files = globalThis.feresaFiles = new Map();
  const say = (told, of) => {
    files.set(told.id, of);
    if (prompt("${FILES}", JSON.stringify(told)) !== null) return;
    // A frame that may ask nothing.
    const id = told.what === "dropped" ? "${DROPPED}" : told.id;
    setTimeout(() => dispatchEvent(new CustomEvent("${TOLD}", { detail: JSON.stringify([id, false]) })));
  };
  addEventListener("drop", ({ isTrusted, dataTransfer }) => {
    const dropped = isTrusted ? [...dataTransfer.files] : [];
    if (dropped.length > 0) setTimeout(() => say({ what: "dropped", id: String(Math.random()) }, dropped));
  }, true);
  addEventListener("${ASKS}", ({ detail }) => {
    const told = JSON.parse(detail);
    if (told.what === "wants" || (told.what === "picks" && navigator.userActivation.isActive)) say(told, []);
  });
})()`;

/** In our world of the frame that asked. Gives whether the page is ready for a drop. */
export const tells = (id: string, answer: boolean) => `(() => {
  let isReady = false;
  const hear = () => (isReady = true);
  addEventListener("${READY}", hear);
  dispatchEvent(new CustomEvent("${TOLD}", { detail: ${JSON.stringify(JSON.stringify([id, answer]))} }));
  removeEventListener("${READY}", hear);
  return isReady;
})()`;
export const tellsDropped = tells(DROPPED, true);

/**
 * Chromium draws what `showPicker` opens on the PC's screen, and gives up `showOpenFilePicker` where file dialogs are
 * caught, as it has no field to put the files in. So it gets one here, which asks as any other does. Only a drop on the
 * page gives the real handles it answers with.
 *
 * On the PC Feresa opens the dialog itself, as Electron does not say which file was picked. Electron also calls every
 * right to a file that Feresa has not given "denied", which no page asks about again, so the page asks Feresa here.
 */
export const PICKERS = `(() => {
  const { CustomEvent, DOMException, JSON, Map, Math, Object, Promise, String, setTimeout } = globalThis;
  const [listen, forget, send] = [addEventListener, removeEventListener, dispatchEvent].map((own) => own.bind(globalThis));
  const isShownElsewhere = (at) => !at.dispatchEvent(new CustomEvent("${PICKER}", { bubbles: true, composed: true, cancelable: true }));
  const over = (of, name, become) => {
    const own = of && Object.getOwnPropertyDescriptor(of, name);
    if (typeof own?.value !== "function") return;
    const { [name]: value } = { [name](...given) { return become(this, () => own.value.apply(this, given), ...given); } };
    Object.defineProperty(of, name, { ...own, value });
  };
  for (const kind of [HTMLInputElement, HTMLSelectElement])
    over(kind.prototype, "showPicker", (at, shows) => (at instanceof kind && at.type !== "file" && isShownElsewhere(at) ? undefined : shows()));

  const isPressed = () => navigator.userActivation.isActive;
  // \`hear\` is called at each answer, until what this gives back is.
  const answers = (id, hear) => {
    const told = ({ detail }) => {
      const [of, answer] = JSON.parse(detail);
      if (of === id) hear(answer);
    };
    listen("${TOLD}", told);
    return () => forget("${TOLD}", told);
  };
  const ask = (what, hear) => {
    const id = String(Math.random());
    const ends = answers(id, hear);
    send(new CustomEvent("${ASKS}", { detail: JSON.stringify({ ...what, id }) }));
    return ends;
  };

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
  const isOnTop = (page, sheet) => page.elementFromPoint(5, 5) === sheet;
  const handlesOf = (items) => Promise.all([...items].map((item) => item.getAsFileSystemHandle()));
  const nothing = () => new DOMException("The user aborted a request.", "AbortError");

  // Nobody else holds the field while the question is open.
  const open = new Set();
  const pickAfar = (page, { multiple, types }) =>
    new Promise((resolve, reject) => {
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
          reject(nothing());
        });
      input.addEventListener("${DROPS}", () => {
        sheet = catchDrop(page, (items) => {
          input.dataset.feresa = "taken";
          handlesOf(items).then(resolve, reject);
          ends();
        });
        if (isOnTop(page, sheet)) input.dataset.feresa = "ready";
      });
      open.add(input);
      input.click();
    });
  const pickHere = (page, { multiple, types, suggestedName, excludeAcceptAllOption }, kind) =>
    new Promise((resolve, reject) => {
      const shown = [...(types ?? [])].map(({ description, accept }) => ({ name: String(description ?? ""), endings: Object.values(accept ?? {}).flat().map(String) }));
      const what = { what: "picks", kind, several: !!multiple, name: String(suggestedName ?? ""), types: shown, onlyThese: !!excludeAcceptAllOption };
      let sheet;
      const ends = ask(what, (isPicked) => {
        if (!isPicked) {
          ends();
          sheet?.remove();
          return reject(nothing());
        }
        sheet = catchDrop(page, (items) => {
          handlesOf(items).then(resolve, reject);
          ends();
          sheet.remove();
        });
        if (isOnTop(page, sheet)) send(new CustomEvent("${READY}"));
      });
    });
  // What Chromium refuses it refuses in its own words.
  over(globalThis, "showOpenFilePicker", (_, shows, options) => {
    const page = wholePage();
    if (page === undefined || !isPressed()) return shows();
    return (isShownElsewhere(globalThis) ? pickAfar : pickHere)(page, options ?? {}, "open");
  });

  // Feresa learns what was dropped a moment after the page does.
  over(globalThis.DataTransferItem?.prototype, "getAsFileSystemHandle", (item, gives) => {
    if (item.kind !== "file") return gives();
    const known = new Promise((resolve) => {
      const ends = answers("${DROPPED}", () => (ends(), resolve()));
      setTimeout(() => (ends(), resolve()), ${KNOWN_WITHIN});
    });
    return gives().then((handle) => known.then(() => handle));
  });

  const query = globalThis.FileSystemHandle?.prototype.queryPermission;
  let turn = Promise.resolve();
  const has = async (handle, mode) => (await query.call(handle, { mode })) === "granted";
  // One question at a time: the answer to one can be for the next as well. Feresa knows which file it is by what
  // Chromium was asked just before.
  const wins = async (handle, mode) => {
    if (await has(handle, mode)) return true;
    return (turn = turn.catch(() => {}).then(async () => {
      if (await has(handle, mode)) return true;
      return new Promise((resolve) => {
        const ends = ask({ what: "wants", name: handle.name, writes: mode === "readwrite" }, (allow) => (ends(), resolve(allow)));
      });
    }));
  };
  over(globalThis.FileSystemHandle?.prototype, "queryPermission", (_, asks) => asks().then((state) => (state === "denied" ? "prompt" : state)));
  over(globalThis.FileSystemHandle?.prototype, "requestPermission", (handle, asks, options) => {
    const pressed = isPressed();
    return asks().then(async (state) => {
      if (state !== "denied") return state;
      if (!pressed) throw new DOMException("User activation is required to request permissions.", "SecurityError");
      return (await wins(handle, options?.mode === "readwrite" ? "readwrite" : "read")) ? "granted" : "denied";
    });
  });
  const writes = (of, name, isWriting = () => true) =>
    over(globalThis[of]?.prototype, name, (handle, does, ...given) => {
      if (!(handle instanceof FileSystemHandle) || !isWriting(...given) || !isPressed()) return does();
      return wins(handle, "readwrite").then(does);
    });
  for (const [name, kind] of [["showSaveFilePicker", "save"], ["showDirectoryPicker", "folder"]])
    over(globalThis, name, (_, shows, options) => {
      const page = wholePage();
      // A phone has neither to give: caught there, Chromium's own gives up.
      if (page === undefined || !isPressed() || isShownElsewhere(globalThis)) return shows();
      return pickHere(page, options ?? {}, kind).then(async ([one]) => {
        if (kind === "folder" && options?.mode === "readwrite" && !(await wins(one, "readwrite"))) throw nothing();
        return one;
      });
    });
  for (const name of ["remove", "move"]) writes("FileSystemHandle", name);
  writes("FileSystemFileHandle", "createWritable");
  writes("FileSystemDirectoryHandle", "removeEntry");
  for (const name of ["getFileHandle", "getDirectoryHandle"]) writes("FileSystemDirectoryHandle", name, (_, options) => !!options?.create);
})()`;
