import { createStore, produce } from "solid-js/store";
import type { Ask } from "./console";
import type { Headers, RequestSent, Response } from "./protocol";

const MOST = 1_000;

export type Request = {
  /** A request sent on to another address keeps its id in the browser, and is a row of its own here. */
  key: string;
  id: string;
  loader: string;
  url: string;
  method: string;
  type: string;
  sent: Headers;
  hasBody: boolean;
  started: number;
  ended?: number;
  status?: number;
  statusText?: string;
  got?: Headers;
  mime?: string;
  size?: number;
  failed?: string;
};

/** The requests one page made since it opened. */
export function createNetwork(ask: Ask) {
  const [state, setState] = createStore<{ requests: Request[] }>({ requests: [] });
  let last = 0;

  const change = (id: string, to: (request: Request) => void) =>
    setState(
      produce(({ requests }) => {
        const found = requests.findLast((request) => request.id === id);
        if (found !== undefined) to(found);
      }),
    );
  const answered = (request: Request, { status, statusText, headers, mimeType }: Response) =>
    Object.assign(request, { status, statusText, got: headers, mime: mimeType });

  function sent(told: RequestSent) {
    const { requestId: id, redirectResponse } = told;
    if (redirectResponse !== undefined)
      change(id, (request) => Object.assign(answered(request, redirectResponse), { ended: told.timestamp }));
    const request: Request = {
      key: `${id} ${++last}`,
      id,
      loader: told.loaderId,
      url: told.request.url,
      method: told.request.method,
      type: (told.type ?? "Other").toLowerCase(),
      sent: told.request.headers,
      hasBody: told.request.hasPostData === true,
      started: told.timestamp,
    };
    setState(
      produce(({ requests }) => {
        if (requests.length >= MOST) requests.shift();
        requests.push(request);
      }),
    );
  }

  return {
    requests: () => state.requests,
    clear: () => setState("requests", []),
    /** A new document: only what was asked for on its way stays. */
    keepOnly: (loader: string) => setState("requests", (all) => all.filter((request) => request.loader === loader)),
    heard(event: string, told: unknown) {
      if (event === "Network.requestWillBeSent") return sent(told as RequestSent);
      const { requestId: id, timestamp } = told as { requestId: string; timestamp: number };
      if (event === "Network.responseReceived") {
        const { response } = told as { response: Response };
        change(id, (request) => void answered(request, response));
      } else if (event === "Network.loadingFinished") {
        const { encodedDataLength } = told as { encodedDataLength: number };
        change(id, (request) => void Object.assign(request, { ended: timestamp, size: encodedDataLength }));
      } else if (event === "Network.loadingFailed") {
        const { errorText, canceled } = told as { errorText: string; canceled?: boolean };
        change(id, (request) => void Object.assign(request, { ended: timestamp, failed: canceled ? "Cancelled" : errorText }));
      }
    },
    /** What the server sent, or undefined when the browser no longer has it. */
    async answer(request: Request): Promise<{ text: string } | { image: string } | undefined> {
      const got = await ask<{ body: string; base64Encoded: boolean }>("Network.getResponseBody", { requestId: request.id }).catch(
        () => undefined,
      );
      if (got === undefined) return undefined;
      if (!got.base64Encoded) return { text: got.body };
      return request.mime?.startsWith("image/") ? { image: `data:${request.mime};base64,${got.body}` } : undefined;
    },
    async body(request: Request): Promise<string | undefined> {
      const got = await ask<{ postData: string }>("Network.getRequestPostData", { requestId: request.id }).catch(() => undefined);
      return got?.postData;
    },
  };
}

export type Network = ReturnType<typeof createNetwork>;
