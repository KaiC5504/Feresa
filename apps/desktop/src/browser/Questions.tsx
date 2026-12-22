import { Match, Switch } from "solid-js";
import { ConfirmDialog } from "../flows/Dialog";
import type { Browsing } from "./browsing";
import { shownOrigin } from "./site";

/** What the browser asks before it clears anything. */
export function BrowserQuestions(props: { browsing: Browsing | undefined }) {
  const question = () => props.browsing?.question();
  const cookies = () => {
    const asked = question();
    return asked?.kind === "cookies" ? asked : undefined;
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
      <Match when={cookies()} keyed>
        {({ site }) => (
          <ConfirmDialog
            title="Clear cookies?"
            body={
              site === undefined
                ? "This signs you out of every site."
                : `This signs you out there. Clear them for ${shownOrigin(site)} only, or for all sites?`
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
