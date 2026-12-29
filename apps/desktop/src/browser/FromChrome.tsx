import { For, type JSX } from "solid-js";
import { copyText } from "../chat/CodeBlock";
import { Dialog } from "../flows/Dialog";
import { Button } from "../ui/Button";
import "./FromChrome.css";

/** How to load Feresa's extension in Chrome, once, and where the copy starts. */
export function FromChrome(props: { folder: string; onClose(): void }) {
  const steps: (() => JSX.Element)[] = [
    () => (
      <>
        <p>
          Open Chrome's extensions page and turn on <b>Developer mode</b>.
        </p>
        <ToCopy text="chrome://extensions" what="the page's address" />
      </>
    ),
    () => (
      <>
        <p>
          Press <b>Load unpacked</b> and pick this folder.
        </p>
        <ToCopy text={props.folder} what="the folder" />
      </>
    ),
    () => <p>Press Feresa's logo in Chrome's toolbar, now and whenever you want them again. It can be under the puzzle icon.</p>,
  ];
  return (
    <Dialog title="Cookies from Chrome" busy={false} onClose={props.onClose} actions={<Button onClick={props.onClose}>Done</Button>}>
      <ol class="from-chrome">
        <For each={steps}>{(step) => <li>{step()}</li>}</For>
      </ol>
      <p class="from-chrome-note">Signing out of a site in one browser can sign you out in the other.</p>
    </Dialog>
  );
}

function ToCopy(props: { text: string; what: string }) {
  return (
    <div class="from-chrome-copy in-row">
      <code class="one-line" title={props.text}>{props.text}</code>
      <button type="button" class="btn btn-sm btn-tone" aria-label={`Copy ${props.what}`} onClick={(event) => void copyText(props.text, event.currentTarget)}>
        Copy
      </button>
    </div>
  );
}
