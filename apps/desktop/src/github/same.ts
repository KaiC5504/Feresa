/**
 * `fresh`, with every part that equals the same part of `old` replaced by `old`'s own object, so a
 * fresh copy swapped in for an older one leaves unchanged rows, comments and pictures where they are.
 */
export function keepSame<T>(old: unknown, fresh: T): T {
  if (old === undefined || old === fresh || typeof fresh !== "object" || fresh === null) return fresh;
  if (typeof old !== "object" || old === null || Array.isArray(old) !== Array.isArray(fresh)) return fresh;
  if (Array.isArray(fresh)) {
    const before = old as unknown[];
    const byText = new Map(before.map((part) => [JSON.stringify(part), part]));
    const after = fresh.map((part, i) => byText.get(JSON.stringify(part)) ?? keepSame(before[i], part));
    return (after.length === before.length && after.every((part, i) => part === before[i]) ? old : after) as T;
  }
  const before = old as Record<string, unknown>;
  const after: Record<string, unknown> = {};
  let same = Object.keys(before).length === Object.keys(fresh).length;
  for (const [name, part] of Object.entries(fresh)) {
    after[name] = keepSame(before[name], part);
    if (after[name] !== before[name]) same = false;
  }
  return (same ? old : after) as T;
}
