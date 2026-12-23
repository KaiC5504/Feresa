import type { ConsoleCall, ExceptionDetails, Preview, RemoteObject } from "./protocol";

const quoted = (text: string) => JSON.stringify(text);

function previewed(preview: Preview): string {
  if (preview.entries === undefined && preview.properties.length === 0 && preview.subtype !== "array")
    return preview.description === undefined || preview.description === "Object" ? "{}" : preview.description;
  const isList = preview.subtype === "array" || preview.subtype === "typedarray";
  const one = ({ name, type, value, subtype }: Preview["properties"][number]) => {
    const text = type === "string" ? quoted(value ?? "") : type === "function" ? "ƒ" : value || subtype || type;
    return isList && /^\d+$/.test(name) ? text : `${name}: ${text}`;
  };
  const inside = [
    ...preview.properties.map(one),
    ...(preview.entries ?? []).map(({ key, value }) => {
      const of = (part: Preview) => (part.type === "string" ? quoted(part.description ?? "") : (part.description ?? ""));
      return key === undefined ? of(value) : `${of(key)} => ${of(value)}`;
    }),
    ...(preview.overflow ? ["…"] : []),
  ].join(", ");
  if (isList) return `[${inside}]`;
  const name = preview.description === undefined || preview.description === "Object" ? "" : `${preview.description} `;
  return `${name}{${inside}}`;
}

/** On one line. A string on its own is shown as it is, and in quotes inside something else. */
export function shownValue(object: RemoteObject, inside = false): string {
  if (object.type === "string") return inside ? quoted(String(object.value)) : String(object.value);
  if (object.unserializableValue !== undefined) return object.unserializableValue;
  if (object.type === "undefined" || object.subtype === "null") return object.subtype ?? "undefined";
  if (object.subtype === "error" || object.subtype === "node") return object.description ?? "";
  if (object.type === "function") return `ƒ ${(object.description ?? "").split("\n", 1)[0]!.replace(/^function\s*/, "").slice(0, 80)}`;
  if (object.preview !== undefined) return previewed(object.preview);
  return object.description ?? String(object.value);
}

/** What a console call says, its %s and %c places filled in. */
export function shownArgs(args: RemoteObject[]): { text: string; rest: RemoteObject[] } {
  const [first, ...rest] = args;
  if (first?.type !== "string" || !/%[sdifoOc]/.test(String(first.value))) return { text: "", rest: args };
  const text = String(first.value).replace(/%([sdifoOc%])/g, (place, kind: string) => {
    if (kind === "%") return "%";
    const next = rest.shift();
    if (next === undefined) return place;
    return kind === "c" ? "" : shownValue(next);
  });
  return { text, rest };
}

/** The file and line, `main.ts:42`, and the whole address. */
export type Place = { short: string; whole: string };

export function placeOf(at?: { url?: string; lineNumber?: number }): Place | undefined {
  if (!at?.url) return undefined;
  const line = at.lineNumber === undefined ? "" : `:${at.lineNumber + 1}`;
  const name = at.url.split(/[?#]/, 1)[0]!.split("/").filter(Boolean).pop() ?? at.url;
  return { short: name + line, whole: at.url + line };
}

export const placeOfCall = (call: ConsoleCall) => placeOf(call.stackTrace?.callFrames[0]);

export function shownException(thrown: ExceptionDetails): { text: string; place?: Place } {
  const says = thrown.exception;
  const what = says === undefined ? "" : (says.description ?? shownValue(says));
  const text = what === "" ? thrown.text : `${thrown.text === "Uncaught" || thrown.text.startsWith("Uncaught ") ? "Uncaught " : ""}${what}`;
  return { text, place: placeOf(thrown.stackTrace?.callFrames[0]) ?? placeOf(thrown) };
}
