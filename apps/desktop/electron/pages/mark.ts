import { randomUUID } from "node:crypto";

/** In Feresa's own words to its scripts in the pages, which go on with it over an update of this program. */
export const MARK = ((globalThis as { feresaMark?: string }).feresaMark ??= randomUUID());
