import { session } from "electron";
import { PARTITION } from "./pages";
import type { Commands } from "./shell";

/** The cookies that keep the owner signed in on the pages. */
export const signIns: Commands = {
  browser_clear_cookies: async ({ site }: { site: string | null }) => {
    await session.fromPartition(PARTITION).clearStorageData({ storages: ["cookies"], ...(site === null ? {} : { origin: site }) });
  },
};
