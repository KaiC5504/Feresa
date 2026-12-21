import { type Context, createContext, useContext } from "solid-js";
import { openLink } from "./links";

type OpenUrl = (href: string | null) => void;

/** Follows a link in a chat; the app opens the project's own issues and pull requests on the GitHub page. */
export const LinksContext: Context<OpenUrl> = createContext<OpenUrl>(openLink);

export function useOpenUrl(): OpenUrl {
  return useContext(LinksContext);
}
