import { open, stat } from "node:fs/promises";
import { basename, dirname, extname, join, sep } from "node:path";
import { dialog, type FileFilter, type Session } from "electron";
import type { AskedFile, GivenFiles } from "../kept";
import { dropFiles } from "../live/choosers";
import { type Place, sessionsOf } from "../live/everywhere";
import type { Pages } from "../pages";
import type { Shell } from "../shell";
import { rust } from "./native";
import type { OpenPage } from "./page";
import { type FilesAsk, tells, tellsDropped } from "./pickers";
import { framesOf, ourWorld, runIn } from "./watch";

/** In the data folder, where the core keeps what the phone gives to pages (`page_files.rs`). */
const GIVEN = "files-for-pages";
/** A page that is loaded anew is gone for a moment. */
const FORGETS_AFTER = 6_000;
/** Windows follows these to a program or a server as soon as their folder is opened. */
const NEVER_SAVED = new Set([".lnk", ".local", ".scf", ".url"]);

/** As many as a page asks about at a time. */
const MOST_REFUSED = 100;

/** What Chromium says of a file it asks about. */
export type FileDetails = { filePath?: string; isDirectory?: boolean; fileAccessType?: string };

/** The files and folders the owner picked for a site or dropped on it, which it may use while a page of it is open. */
export class Picked {
  private readonly bySite: GivenFiles;
  /** What each site was refused, the newest last. */
  private readonly refused = new Map<string, Omit<AskedFile, "writes">[]>();
  /** What Chromium gives to no page. */
  private readonly never = new Set<string>();
  private readonly picking = new Set<OpenPage>();
  private readonly phones: string;

  constructor(
    private readonly shell: Shell,
    private readonly pages: Pages,
    private readonly asks: (page: OpenPage, site: string, file: AskedFile) => Promise<boolean>,
    private readonly notice: (text: string) => void,
    kept?: GivenFiles,
  ) {
    this.bySite = kept ?? new Map();
    this.phones = join(dirname(pages.folder), GIVEN, sep).toLowerCase();
  }

  keep(): GivenFiles {
    return this.bySite;
  }

  /** A dialog that is open could not tell the next program what was picked. */
  get isSettled() {
    return this.picking.size === 0;
  }

  guard(pages: Session) {
    this.shell.life.to(pages).on("file-system-access-restricted", (_event, { path }, answer) => {
      answer("deny");
      const at = path.toLowerCase();
      this.never.add(at);
      for (const given of this.bySite.values()) given.delete(at);
      this.notice("Pages get no folder of Windows or of your programs, and none that holds all your files. Pick one inside it.");
    });
  }

  private isPhones = (path: string) => path.toLowerCase().startsWith(this.phones);

  /** What of that which the site was given has the file: itself, and the folders it is in. */
  private around(site: string, path: string): AskedFile[] {
    const given = this.bySite.get(site);
    if (given === undefined) return [];
    let at = path.toLowerCase();
    const all = [given.get(at)];
    for (let up = dirname(at); up !== at; up = dirname(at)) {
      at = up;
      const folder = given.get(at);
      if (folder?.folder) all.push(folder);
    }
    return all.filter((one) => one !== undefined);
  }

  /** Chromium asks this each time a page uses a file. */
  mayUse(site: string | null, { filePath = "", isDirectory = false, fileAccessType }: FileDetails): boolean {
    if (site === null || filePath === "") return false;
    const writes = fileAccessType !== "readable";
    if ((!writes && this.isPhones(filePath)) || this.around(site, filePath).some((one) => !writes || one.writes)) return true;
    const refused = (this.refused.get(site) ?? []).filter(({ path }) => path !== filePath);
    this.refused.set(site, [...refused, { path: filePath, folder: isDirectory }].slice(-MOST_REFUSED));
    return false;
  }

  /** What to ask for when a page wants the one it calls `name`: all of the folder that it was given with it. */
  private wanted(site: string, name: string, writes: boolean): AskedFile | undefined {
    const refused = this.refused.get(site) ?? [];
    const file = refused.findLast(({ path }) => basename(path) === name) ?? refused.at(-1);
    if (file === undefined || this.isPhones(file.path)) return undefined;
    return { ...(this.around(site, file.path).at(-1) ?? file), writes };
  }

  give(site: string, { path, folder, writes }: AskedFile) {
    const at = path.toLowerCase();
    if (this.never.has(at)) return;
    const given = this.bySite.get(site) ?? new Map<string, AskedFile>();
    this.bySite.set(site, given);
    given.set(at, { path, folder, writes: writes || given.get(at)?.writes === true });
  }

  /** A page went elsewhere or was closed. */
  left() {
    if (this.bySite.size > 0) this.shell.life.after(FORGETS_AFTER, () => this.forget());
  }

  private forget() {
    const shown = new Set<string | null>();
    for (const { alive, contents } of this.pages.all()) if (alive) for (const { origin } of contents.mainFrame?.framesInSubtree ?? []) shown.add(rust.siteOf(origin));
    for (const site of this.bySite.keys()) if (!shown.has(site)) this.bySite.delete(site);
  }

  /** `origin`: of the frame that says it, by the browser's word. */
  async hear(page: OpenPage, origin: string | undefined, text: string) {
    const told = JSON.parse(text) as FilesAsk;
    const site = rust.siteOf(origin ?? "");
    // Before the page goes on, which may ask about others.
    const wanted = site !== null && told.what === "wants" ? this.wanted(site, told.name, told.writes) : undefined;
    const place = await this.placeOf(page, told.id);
    if (place === undefined) return;
    const tell = (answer: boolean) => runIn<boolean>(page.cdp, place.session, place.frame, tells(told.id, answer));
    switch (told.what) {
      case "dropped": {
        const paths = await this.dropped(page, place, told.id);
        const areFolders = await Promise.all(paths.map((path) => stat(path).then((about) => about.isDirectory(), () => false)));
        if (site !== null) paths.forEach((path, i) => this.give(site, { path, folder: areFolders[i]!, writes: false }));
        return void (await runIn(page.cdp, place.session, place.frame, tellsDropped));
      }
      case "wants": {
        const may = site !== null && wanted !== undefined && (await this.asks(page, site, wanted).catch(() => false));
        return void (await tell(may));
      }
      case "picks": {
        // The dialog would stand on this screen, where nobody waits for it.
        if (site === null || page.wasPressedFromElsewhere() || this.picking.has(page)) return void (await tell(false));
        this.picking.add(page);
        try {
          const paths = await this.pick(told);
          for (const path of paths) this.give(site, { path, folder: told.kind === "folder", writes: told.kind === "save" });
          if (paths.length > 0 && (await tell(true))) await dropFiles(page.cdp, place.session, paths, 5);
        } finally {
          this.picking.delete(page);
          // One that took the drop hears no more.
          await tell(false).catch(() => {});
        }
      }
    }
  }

  /** The frame that says it. Only our own world has the id. A page that is busy answers once it is done. */
  private async placeOf({ cdp }: OpenPage, id: string): Promise<Place | undefined> {
    const script = `globalThis.feresaFiles?.has(${JSON.stringify(id)})`;
    const inFrame = async (session: string | undefined, frame: string) => {
      if ((await runIn<boolean>(cdp, session, frame, script)) !== true) throw new Error("another frame");
      return { session, frame };
    };
    const inSession = async (session: string | undefined) => Promise.any((await framesOf(cdp, session)).map((frame) => inFrame(session, frame)));
    return Promise.any(sessionsOf(cdp).map(inSession)).catch(() => undefined);
  }

  private async dropped({ cdp }: OpenPage, { session, frame }: Place, id: string): Promise<string[]> {
    const contextId = await ourWorld(cdp, session, frame);
    const expression = `(() => { const files = feresaFiles.get(${JSON.stringify(id)}); feresaFiles.delete(${JSON.stringify(id)}); return files; })()`;
    const { result } = await cdp.send<{ result: { objectId?: string } }>("Runtime.evaluate", { expression, contextId }, session);
    const { objectId } = result;
    if (objectId === undefined) return [];
    type Property = { name: string; value?: { objectId?: string } };
    const all = await cdp.send<{ result: Property[] }>("Runtime.getProperties", { objectId, ownProperties: true }, session);
    const files = all.result.flatMap(({ name, value }) => (/^\d+$/.test(name) && value?.objectId !== undefined ? [value.objectId] : []));
    const pathOf = async (objectId: string) => {
      const path = await cdp.send<{ path: string }>("DOM.getFileInfo", { objectId }, session).then(({ path }) => path, () => "");
      cdp.tell("Runtime.releaseObject", { objectId }, session);
      return path;
    };
    const paths = await Promise.all(files.map(pathOf));
    cdp.tell("Runtime.releaseObject", { objectId }, session);
    return paths.filter((path) => path !== "");
  }

  private async pick({ kind, several, name, types, onlyThese }: Extract<FilesAsk, { what: "picks" }>): Promise<string[]> {
    const { window } = this.shell;
    if (window === undefined) return [];
    if (kind === "folder") return (await dialog.showOpenDialog(window, { properties: ["openDirectory"] })).filePaths;
    const filters: FileFilter[] = types.flatMap(({ name, endings }) => {
      const extensions = endings.filter((one) => /^\.[\w.+-]+$/.test(one)).map((one) => one.slice(1));
      return extensions.length === 0 ? [] : [{ name: name.slice(0, 100) || extensions.map((one) => `.${one}`).join(", "), extensions }];
    });
    if (!onlyThese || filters.length < types.length || filters.length === 0) filters.push({ name: "All files", extensions: ["*"] });
    if (kind === "open") return (await dialog.showOpenDialog(window, { filters, properties: several ? ["openFile", "multiSelections"] : ["openFile"] })).filePaths;
    // Windows puts what a variable such as %PATH% holds in its place, and the page would read it in the file's name.
    const defaultPath = name.replace(/[\\/:*?"<>|%\p{Cc}]+/gu, " ").trim().slice(0, 100);
    const { filePath } = await dialog.showSaveDialog(window, { filters, ...(defaultPath === "" ? {} : { defaultPath }) });
    if (!filePath) return [];
    if (NEVER_SAVED.has(extname(filePath.replace(/[. ]+$/, "")).toLowerCase())) {
      this.notice("Pages may not save this kind of file.");
      return [];
    }
    try {
      await (await open(filePath, "a")).close();
      return [filePath];
    } catch {
      this.notice("The file could not be saved there.");
      return [];
    }
  }
}
