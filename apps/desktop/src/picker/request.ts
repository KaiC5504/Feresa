import { type Accessor, createSignal } from "solid-js";
import type { PickerShell, PickKind } from "../shell/host";

/** Asks for a single file or folder, for something other than the usual, under a title and a button of its own. */
export interface OneFile {
  title: string;
  action: string;
}

/** Shows one folder and what is in it, and nothing else of the PC. */
export interface Within {
  title: string;
  root: string;
  disk: PickerShell;
  /** Said of a folder with nothing to pick. */
  empty: string;
}

/** A folder of another device that files land in, which can be changed from the picker. */
export interface Into {
  /** The device's folders. */
  disk: PickerShell;
  folder: Accessor<string>;
  setFolder(path: string): void;
}

/** The files are for another device. */
export interface Sending {
  /** The device. */
  to: string;
  /** Left out when the device has one place of its own for them. */
  into?: Into;
}

/** A folder of another device, opened from the picker of the files that go there. */
export interface Landing {
  on: string;
  start: string;
}

export interface PickRequest {
  kind: PickKind;
  one?: OneFile;
  within?: Within;
  sending?: Sending;
  landing?: Landing;
  /** The paths picked, none when the owner cancels. Only the first answer counts. */
  answer(paths: string[]): void;
}

const [request, setRequest] = createSignal<PickRequest>();

/** What the picker on screen was asked for; App shows it. */
export const pickRequest = request;

/** Opens Feresa's picker. While one is open, asking again picks nothing. */
export function pick(kind: PickKind, one?: OneFile, within?: Within, sending?: Sending): Promise<string[]> {
  if (request() !== undefined) return Promise.resolve([]);
  return new Promise((resolve) => {
    const asked: PickRequest = {
      kind,
      one,
      within,
      sending,
      answer(paths) {
        if (request() !== asked) return;
        setRequest();
        resolve(paths);
      },
    };
    setRequest(asked);
  });
}
