import { createSignal } from "solid-js";
import type { PickKind } from "../shell/host";

export interface PickRequest {
  kind: PickKind;
  /** The paths picked, none when the owner cancels. Only the first answer counts. */
  answer(paths: string[]): void;
}

const [request, setRequest] = createSignal<PickRequest>();

/** What the picker on screen was asked for; App shows it. */
export const pickRequest = request;

/** Opens Feresa's picker. While one is open, asking again picks nothing. */
export function pick(kind: PickKind): Promise<string[]> {
  if (request() !== undefined) return Promise.resolve([]);
  return new Promise((resolve) => {
    const asked: PickRequest = {
      kind,
      answer(paths) {
        if (request() !== asked) return;
        setRequest();
        resolve(paths);
      },
    };
    setRequest(asked);
  });
}
