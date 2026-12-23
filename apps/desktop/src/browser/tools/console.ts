import { createMemo, createSignal } from "solid-js";
import type { ConsoleCall, ExceptionDetails, LogEntry, RemoteObject } from "./protocol";
import { type Place, placeOf, placeOfCall, shownArgs, shownException, shownValue } from "./values";

const MOST = 1_000;

export type Kind = "error" | "warning" | "info" | "debug" | "input" | "result";

export type Entry = {
  id: number;
  kind: Kind;
  text: string;
  /** Things that can be looked into, after the text. */
  values: RemoteObject[];
  place?: Place;
};

const KINDS: Record<string, Kind> = { error: "error", assert: "error", warning: "warning", debug: "debug", verbose: "debug" };

export type Ask = <T>(method: string, params: Record<string, unknown>) => Promise<T>;

/** What one page said, and what the owner had it run. */
export function createConsole(ask: Ask) {
  const [entries, setEntries] = createSignal<Entry[]>([]);
  const errors = createMemo(() => entries().filter((entry) => entry.kind === "error"));
  let last = 0;

  function add(kind: Kind, text: string, values: RemoteObject[] = [], place?: Place) {
    const entry = { id: ++last, kind, text, values, place };
    setEntries((all) => [...(all.length >= MOST ? all.slice(all.length - MOST + 1) : all), entry]);
  }

  return {
    entries,
    errors,
    clear: () => setEntries([]),
    heard(event: string, told: unknown) {
      if (event === "Runtime.consoleAPICalled") {
        const call = told as ConsoleCall;
        if (call.type === "clear") return setEntries([]);
        if (call.type === "endGroup") return;
        const { text, rest } = shownArgs(call.args);
        const says = call.type === "assert" && call.args.length === 0 ? "Assertion failed" : text;
        add(KINDS[call.type] ?? "info", says, rest, placeOfCall(call));
      } else if (event === "Runtime.exceptionThrown") {
        const { text, place } = shownException((told as { exceptionDetails: ExceptionDetails }).exceptionDetails);
        add("error", text, [], place);
      } else if (event === "Log.entryAdded") {
        const { entry } = told as { entry: LogEntry };
        add(KINDS[entry.level] ?? "info", entry.text, [], placeOf(entry));
      }
    },
    async run(script: string) {
      add("input", script);
      try {
        const answer = await ask<{ result: RemoteObject; exceptionDetails?: ExceptionDetails }>("Runtime.evaluate", {
          expression: script,
          objectGroup: "console",
          includeCommandLineAPI: true,
          replMode: true,
          userGesture: true,
          generatePreview: true,
        });
        if (answer.exceptionDetails === undefined) add("result", "", [answer.result]);
        else add("error", shownException(answer.exceptionDetails).text);
      } catch (error) {
        add("error", error instanceof Error ? error.message : String(error));
      }
    },
    async inside(object: RemoteObject): Promise<{ name: string; value: RemoteObject }[]> {
      const { result } = await ask<{ result: { name: string; value?: RemoteObject; enumerable: boolean }[] }>(
        "Runtime.getProperties",
        { objectId: object.objectId, ownProperties: true, generatePreview: true },
      );
      return result.flatMap(({ name, value }) => (value === undefined ? [] : [{ name, value }]));
    },
  };
}

export type Console = ReturnType<typeof createConsole>;

/** One message as plain text, for the filter and for a chat. */
export const plainEntry = ({ text, values }: Entry) =>
  [text, ...values.map((value) => shownValue(value))].filter((part) => part !== "").join(" ");
