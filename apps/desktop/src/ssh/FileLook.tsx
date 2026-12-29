import { createResource, createSignal, Match, onMount, Show, Switch } from "solid-js";
import { highlight } from "../chat/CodeBlock";
import { useConnection } from "../client/connection";
import { shownSize } from "../picker/listing";
import type { SshFile } from "../protocol/SshFile";
import { messageOf } from "../state/app";
import { Button } from "../ui/Button";
import { Icon } from "../ui/Icon";
import { Skeleton } from "../ui/Skeleton";
import { lastName, parentOf, shortPath } from "./paths";
import "./FileLook.css";

/** Colouring more than this holds the window up. */
const MOST_COLOURED = 200_000;

/** A file of the host to read, over its command line. */
export function FileLook(props: { host: string; path: string; home?: string; onSave(): void; onClose(): void }) {
  const conn = useConnection();
  const name = () => lastName(props.path);
  let view!: HTMLElement;
  onMount(() => view.focus());

  const [file] = createResource(
    () => props.path,
    (path) =>
      conn.request("ssh.file", { host: props.host, path }).catch((error: unknown) => ({ kind: "failed" as const, message: messageOf(error) })),
  );
  const of = <K extends SshFile["kind"] | "failed">(kind: K) => {
    const got = file();
    return got?.kind === kind ? (got as Extract<typeof got, { kind: K }>) : undefined;
  };
  const size = () => {
    const got = file();
    return got === undefined || got.kind === "failed" ? "" : shownSize(got.size);
  };

  return (
    <section
      class="file-look ui-stack"
      aria-label={name()}
      tabIndex={-1}
      ref={view}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.stopPropagation();
        props.onClose();
      }}
    >
      <header class="host-head file-look-head ui-row">
        <Icon name="file" />
        <strong class="host-title file-look-name ui-cut" title={props.path}>
          {name()}
        </strong>
        <span class="host-root file-look-where ui-cut">{shortPath(parentOf(props.path), props.home)}</span>
        <span class="file-look-size">{size()}</span>
        <Button size="sm" onClick={props.onSave}>
          Save to Downloads
        </Button>
        <button type="button" class="icon-button host-button" aria-label="Close the file" title="Close" onClick={() => props.onClose()}>
          <Icon name="close" />
        </button>
      </header>
      <Switch
        fallback={
          <div class="file-look-loading" aria-busy="true" aria-label="Reading the file">
            <Skeleton width="46%" height="12px" />
            <Skeleton width="62%" height="12px" />
            <Skeleton width="38%" height="12px" />
          </div>
        }
      >
        <Match when={of("text")}>{(text) => <Text text={text().text} name={name()} />}</Match>
        <Match when={of("picture")}>
          {(picture) => (
            <div class="file-look-picture ui-center">
              <img src={`data:${picture().media_type};base64,${picture().data}`} alt={name()} />
            </div>
          )}
        </Match>
        <Match when={of("too_big")}>
          <p class="file-look-note">This file is too big to show here. Save it to look inside.</p>
        </Match>
        <Match when={of("other")}>
          <p class="file-look-note">This is neither text nor a picture, so there is nothing to show here.</p>
        </Match>
        <Match when={of("failed")}>{(failed) => <p class="file-look-note">{failed().message}</p>}</Match>
      </Switch>
    </section>
  );
}

function Text(props: { text: string; name: string }) {
  const [coloured, setColoured] = createSignal<string>();
  onMount(() => {
    const lang = props.name.slice(props.name.lastIndexOf(".") + 1);
    if (props.text.length <= MOST_COLOURED) void highlight(props.text, lang).then(setColoured, () => {});
  });
  return (
    <Show when={props.text !== ""} fallback={<p class="file-look-note">This file is empty.</p>}>
      <pre class="file-look-text" tabIndex={0}>
        <Show when={coloured()} fallback={<code>{props.text}</code>}>
          {(html) => <code class="hljs" innerHTML={html()} />}
        </Show>
      </pre>
    </Show>
  );
}
