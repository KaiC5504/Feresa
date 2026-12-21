/**
 * When the core's events last touched each id. The core answers outside its store lock, so a reply
 * read before a change can land after that change's event; a reply never overrides an id an event
 * touched after the request went out.
 */
export function createJournal() {
  let tick = 0;
  const last = new Map<string, number>();
  return {
    touch(id: string) {
      last.set(id, ++tick);
    },
    /** A mark to take when a request goes out. */
    now: () => tick,
    /** Whether an event touched the id after the mark. */
    since:
      (mark: number) =>
      (id: string): boolean =>
        (last.get(id) ?? 0) > mark,
  };
}

/**
 * A list reply merged with what events said meanwhile: ids the events touched keep the local copy
 * (or stay out, if an event removed them); every other id is as the reply has it.
 */
export function mergeReply<T extends { id: string }>(local: T[], reply: T[], touched: (id: string) => boolean): T[] {
  const mine = new Map(local.map((item) => [item.id, item]));
  const answered = new Set(reply.map((item) => item.id));
  const merged: T[] = [];
  for (const item of reply) {
    if (!touched(item.id)) merged.push(item);
    else if (mine.has(item.id)) merged.push(mine.get(item.id)!);
  }
  for (const item of local) if (touched(item.id) && !answered.has(item.id)) merged.push(item);
  return merged;
}
