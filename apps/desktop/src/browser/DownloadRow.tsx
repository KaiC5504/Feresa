import { Match, Show, Switch } from "solid-js";
import { shownSize } from "../picker/listing";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import type { Browsing } from "./browsing";
import { goesOn, type ListedDownload } from "./downloads";
import { Middle } from "./Entry";
import { fileName, shownProgress, shownSpeed } from "./site";
import "./DownloadRow.css";

/** One download, in the list or on its card: how far it is and what can be done with it. */
export function DownloadRow(props: { download: ListedDownload; browsing: Browsing; when?: string }) {
  const name = () => fileName(props.download.path);
  const received = () => props.download.received ?? 0;
  const share = () => (props.download.total ? Math.min(1, received() / props.download.total) : undefined);
  const act = (action: "pause" | "resume" | "cancel" | "open" | "show") =>
    void props.browsing.attempt(`That did not work for ${name()}.`, () =>
      props.browsing.downloads.act(props.download.id, action),
    );

  function progress(): string {
    const { speed, total, state } = props.download;
    const done = shownProgress({ received: received(), total });
    if (state === "paused") return `Paused · ${done}`;
    return speed === undefined ? done : `${done} · ${shownSpeed(speed)}`;
  }
  function outcome(): string {
    const { state, received } = props.download;
    if (state === "failed") return "Failed";
    if (state === "cancelled") return "Cancelled";
    return [received === undefined ? undefined : shownSize(received), props.when].filter((part) => part !== undefined).join(" · ");
  }

  return (
    <div class="download in-row" role="group" aria-label={name()}>
      <Icon name={goesOn(props.download) ? "download" : "file"} />
      <div class="download-what in-row">
        <span class="download-name" title={name()}>
          <Middle text={name()} />
        </span>
        <Show when={goesOn(props.download)} fallback={<span class="download-says">{outcome()}</span>}>
          <span class="download-says">{progress()}</span>
        </Show>
      </div>
      <Switch>
        <Match when={goesOn(props.download)}>
          <Button size="sm" onClick={() => act(props.download.state === "running" ? "pause" : "resume")}>
            {props.download.state === "running" ? "Pause" : "Resume"}
          </Button>
          <Button size="sm" onClick={() => act("cancel")}>
            Cancel
          </Button>
        </Match>
        <Match when={props.download.state === "done"}>
          <Button size="sm" onClick={() => act("open")}>
            Open
          </Button>
          <Button size="sm" onClick={() => act("show")}>
            Show in folder
          </Button>
        </Match>
      </Switch>
      <Show when={goesOn(props.download) && share() !== undefined}>
        <div
          class="download-bar"
          classList={{ "download-bar-still": props.download.state === "paused" }}
          role="progressbar"
          aria-label={name()}
          aria-valuenow={Math.round(share()! * 100)}
        >
          <i class="calm" style={{ transform: `scaleX(${share()})` }} />
        </div>
      </Show>
    </div>
  );
}
