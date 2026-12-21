import { type Accessor, createSignal } from "solid-js";
import type { Connection } from "../client/connection";
import type { ContextCategory } from "../protocol/ContextCategory";
import type { ContextReport } from "../protocol/ContextReport";
import type { ThreadMeta } from "../protocol/ThreadMeta";
import { messageOf } from "../state/app";

/** Token counts the way the Context card writes them: 950, 12k, 1.2M. */
export function shortTokens(tokens: number): string {
  if (tokens < 1000) return String(tokens);
  if (tokens < 1_000_000) return `${Math.round(tokens / 1000)}k`;
  const millions = tokens / 1_000_000;
  return `${Number.isInteger(millions) ? millions : millions.toFixed(1)}M`;
}

/**
 * "100k / 400k": tokens in the context over its window, as `/context` shows it while auto-compact is
 * on, else as the usage reports it.
 */
export function headline(meta: Pick<ThreadMeta, "context" | "compact_at">): string | undefined {
  const used = meta.context?.used_tokens;
  if (used === undefined) return undefined;
  const limit = meta.compact_at ?? meta.context?.max_tokens;
  return limit === undefined ? shortTokens(used) : `${shortTokens(used)} / ${shortTokens(limit)}`;
}

export type CategoryRow = ContextCategory & { share: number };

/** Largest first, each with its share of the largest for a bar's width. */
export function rows(categories: ContextCategory[]): CategoryRow[] {
  const sorted = [...categories].sort((a, b) => b.tokens - a.tokens);
  const top = sorted[0]?.tokens ?? 0;
  return sorted.map((c) => ({ ...c, share: top === 0 ? 0 : c.tokens / top }));
}

export type ContextStore = {
  report: Accessor<ContextReport | undefined>;
  loading: Accessor<boolean>;
  problem: Accessor<string | undefined>;
  /** Asks the core again, as when the card is opened. */
  refresh(): Promise<void>;
};

export function createContextStore(conn: Connection, threadId: string): ContextStore {
  const [report, setReport] = createSignal<ContextReport>();
  const [loading, setLoading] = createSignal(false);
  const [problem, setProblem] = createSignal<string>();
  return {
    report,
    loading,
    problem,
    async refresh() {
      setLoading(true);
      setProblem(undefined);
      try {
        setReport(await conn.request("thread.context", { thread_id: threadId }));
      } catch (error) {
        setProblem(messageOf(error));
      } finally {
        setLoading(false);
      }
    },
  };
}
