import { createSignal, type Signal } from "solid-js";
import { messageOf } from "./app";

/**
 * A button's own request: whether it is under way, or why it failed. With `done`, which closes a
 * dialog, it stays busy once it went well.
 */
export function createAsk(
  options: { done?(): void; failed?(): void; busy?: Signal<boolean>; problem?: Signal<string | undefined> } = {},
) {
  const [busy, setBusy] = options.busy ?? createSignal(false);
  const [problem, setProblem] = options.problem ?? createSignal<string>();
  return {
    busy,
    problem,
    async run(work: () => Promise<unknown>) {
      setBusy(true);
      setProblem(undefined);
      try {
        await work();
        if (options.done === undefined) setBusy(false);
        else options.done();
      } catch (error) {
        setProblem(messageOf(error));
        setBusy(false);
        options.failed?.();
      }
    },
  };
}
