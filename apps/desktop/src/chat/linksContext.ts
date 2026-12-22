import { type Accessor, type Context, createContext, useContext } from "solid-js";
import { openLink } from "./links";

/** `outside` asks for the system's browser. */
export type OpenUrl = (href: string | null, how?: { outside: boolean }) => void;

/**
 * Follows a link in a chat or terminal; the app opens the project's own issues and pull requests on
 * the GitHub page, and any other site or local page as a tab of the session.
 */
export const LinksContext: Context<OpenUrl> = createContext<OpenUrl>(openLink);

export function useOpenUrl(): OpenUrl {
  return useContext(LinksContext);
}

type LocalPages = (workdir: string, paths: string[]) => Promise<(string | null)[]>;

const nowhere = (paths: string[]) => paths.map(() => null);

/** Finds the local pages a chat names; without a browser there are none. */
export const LocalPagesContext: Context<LocalPages> = createContext<LocalPages>(async (_, paths) => nowhere(paths));

/** The folder of the chat's session, where its relative paths start. */
export const ChatFolderContext: Context<Accessor<string | undefined>> = createContext<Accessor<string | undefined>>(
  () => undefined,
);

/** Asks which of a chat's paths may open, and at which address; null for the others. */
export function useLocalPages(): (paths: string[]) => Promise<(string | null)[]> {
  const find = useContext(LocalPagesContext);
  const workdir = useContext(ChatFolderContext);
  return async (paths) => {
    const folder = workdir();
    // A path that could not be checked stays plain text, as one that is not there does.
    return folder === undefined ? nowhere(paths) : find(folder, paths).catch(() => nowhere(paths));
  };
}
