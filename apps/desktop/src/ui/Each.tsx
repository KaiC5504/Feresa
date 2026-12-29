import { type Accessor, createMemo, For, type JSX } from "solid-js";

export const idOf = ({ id }: { id: string }) => id;

/** A list whose rows stay the same elements, by `key`, when what they show changes: the focus in one survives a fresh answer. */
export function Each<T>(props: { of: readonly T[]; key(item: NoInfer<T>): string; children(item: Accessor<T>): JSX.Element }) {
  const byKey = createMemo(() => {
    const all = new Map<string, T>();
    for (const item of props.of) {
      let key = props.key(item);
      while (all.has(key)) key += "+";
      all.set(key, item);
    }
    return all;
  });
  return <For each={[...byKey().keys()]}>{(key) => props.children(createMemo<T>((last) => byKey().get(key) ?? last!))}</For>;
}
