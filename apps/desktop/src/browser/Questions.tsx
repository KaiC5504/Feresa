import { Match, Switch } from "solid-js";
import { ConfirmDialog } from "../flows/Dialog";
import type { Browsing } from "./browsing";
import { FromChrome } from "./FromChrome";
import { shownOrigin } from "./site";

/** What the browser asks before it clears anything, and how to bring Chrome's cookies over. */
export function BrowserQuestions(props: { browsing: Browsing | undefined }) {
  const question = () => props.browsing?.question();
  const cookies = () => {
    const asked = question();
    return asked?.kind === "cookies" ? asked : undefined;
  };
  const folder = () => {
    const asked = question();
    return asked?.kind === "chrome" ? asked.folder : undefined;
  };
  const end = () => props.browsing?.endQuestion();

  function onlySite(site: string) {
    end();
    void props.browsing!.attempt("The cookies were not cleared.", () => props.browsing!.clearCookies(site));
  }

  return (
    <Switch>
      <Match when={question()?.kind === "forget"}>
        <ConfirmDialog
          title="Clear history and downloads?"
          body="Every page in the history goes, and the list of downloads with it. The files you downloaded and your bookmarks stay."
          action="Clear"
          onConfirm={() => props.browsing!.forgetAll()}
          onClose={() => end()}
        />
      </Match>
      <Match when={folder()}>{(folder) => <FromChrome folder={folder()} onClose={() => end()} />}</Match>
      <Match when={cookies()} keyed>
        {({ site }) => (
          <ConfirmDialog
            title="Clear cookies?"
            body={
              site === undefined
                ? "Most sites will ask you to sign in again."
                : `The site will most likely ask you to sign in again. Clear them for ${shownOrigin(site)} only, or for all sites?`
            }
            action="All sites"
            onConfirm={() => props.browsing!.clearCookies(null)}
            onClose={() => end()}
            secondary={site === undefined ? undefined : { label: "Only this site", onClick: () => onlySite(site) }}
          />
        )}
      </Match>
    </Switch>
  );
}
