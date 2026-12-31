import type { Cdp } from "../cdp";
import { framesOf, runIn } from "../pages/watch";

/** A frame that hangs holds up no tap. */
const FRAMES_WITHIN = 300;

export type Place = { session: string | undefined; frame: string };

export function late<T>(ms: number, work: Promise<T>): Promise<T | undefined> {
  let timer: ReturnType<typeof setTimeout>;
  return Promise.race([work, new Promise<undefined>((resolve) => (timer = setTimeout(() => resolve(undefined), ms)))]).finally(() => clearTimeout(timer));
}

export const sessionsOf = (cdp: Cdp): (string | undefined)[] => [undefined, ...cdp.frames];

/** What the script gives in each frame of the page, those of other sites too, where it gives anything. */
export async function everywhere<T>(cdp: Cdp, script: string, within = FRAMES_WITHIN): Promise<(Place & { value: T })[]> {
  const found: (Place & { value: T })[] = [];
  const inFrame = async (session: string | undefined, frame: string) => {
    const value = await late(within, runIn<T>(cdp, session, frame, script).catch(() => undefined));
    if (value != null) found.push({ session, frame, value });
  };
  const inSession = async (session: string | undefined) => {
    const frames = await late(within, framesOf(cdp, session).catch(() => []));
    await Promise.all((frames ?? []).map((frame) => inFrame(session, frame)));
  };
  await Promise.all(sessionsOf(cdp).map(inSession));
  return found;
}
