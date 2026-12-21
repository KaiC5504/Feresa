import { createEffect, createSignal, on, Show } from "solid-js";
import { type Connection, useConnection } from "../client/connection";
import "./Avatar.css";

type Picture = { src?: string; asked: Promise<string> };

// Per window, for its whole life: one fetch per person however many comments they wrote.
const pictures = new WeakMap<Connection, Map<string, Picture>>();

function picture(conn: Connection, url: string): Picture {
  let known = pictures.get(conn);
  if (known === undefined) {
    known = new Map();
    pictures.set(conn, known);
  }
  const had = known.get(url);
  if (had !== undefined) return had;
  const made: Picture = {
    asked: conn.request("github.image", { url }).then((image) => {
      made.src = `data:${image.media_type};base64,${image.data_base64}`;
      return made.src;
    }),
  };
  // A picture that did not come is asked for again the next time it shows.
  made.asked.catch(() => known.delete(url));
  known.set(url, made);
  return made;
}

/** A person's GitHub picture in the round frame, over their initial, which shows until it loads or if it cannot. */
export function Avatar(props: { name: string; url?: string; small?: boolean }) {
  const conn = useConnection();
  const [src, setSrc] = createSignal<string>();
  createEffect(
    on(
      () => props.url,
      (url) => {
        if (url === undefined) return setSrc(undefined);
        const pic = picture(conn, url);
        setSrc(pic.src);
        if (pic.src === undefined)
          pic.asked.then(
            (loaded) => {
              if (props.url === url) setSrc(loaded);
            },
            () => {},
          );
      },
    ),
  );
  return (
    <span class={props.small ? "gh-avatar gh-avatar-small" : "gh-avatar"} aria-hidden="true">
      {props.name.slice(0, 1).toUpperCase()}
      <Show when={src()}>{(loaded) => <img src={loaded()} alt="" draggable={false} onError={() => setSrc(undefined)} />}</Show>
    </span>
  );
}
