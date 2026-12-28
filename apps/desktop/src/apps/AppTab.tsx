import { createEffect, createResource, createSignal, For, on, onCleanup, onMount, Show } from "solid-js";
import type { Browsing } from "../browser/browsing";
import { createHolds, SendCard, WorkCard } from "../browser/Cards";
import { createCover } from "../browser/cover";
import type { Hole, Rect } from "../browser/shell";
import { EmptyState } from "../flows/EmptyState";
import type { Attempt } from "../flows/Notice";
import type { AppKind } from "../protocol/AppKind";
import { Button } from "../ui/Button";
import { createPixelRatio } from "../ui/pixelRatio";
import { StatusMark } from "../ui/StatusMark";
import type { Apps } from "./apps";
import type { ClaudeApps } from "./claude";
import { APPS } from "./kinds";
import type { AppWindow } from "./shell";
import "./AppTab.css";

const STILL_W = 4096;
const TOLD_LINES = 12;

type Props = {
  sessionId: string;
  app: AppKind;
  /** The session's folder. */
  folder?: string;
  apps: Apps;
  browsing: Browsing;
  claude?: ClaudeApps;
  /** A side panel is easing open or shut. */
  moving: boolean;
  pickFile?(): Promise<string | undefined>;
  attempt: Attempt;
};

/** Another app's window in a tab: this only keeps the room it is laid over. */
export function AppTab(props: Props) {
  let room!: HTMLDivElement;
  let notes!: HTMLDivElement;
  const ratio = createPixelRatio();
  const [area, setArea] = createSignal<Rect & { radius: number }>();
  const measure = () => {
    const { x, y, width, height } = room.getBoundingClientRect();
    const radius = Number.parseFloat(getComputedStyle(room).borderBottomLeftRadius) || 0;
    setArea({ x, y, width, height, radius });
    props.apps.setRoom({ width: Math.round(width * ratio()), height: Math.round(height * ratio()) });
  };
  onMount(() => {
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(room);
    onCleanup(() => observer.disconnect());
  });
  createEffect(on(ratio, measure, { defer: true }));
  createEffect(() => {
    if (!props.moving) return;
    let frame = requestAnimationFrame(function follow() {
      measure();
      frame = requestAnimationFrame(follow);
    });
    onCleanup(() => cancelAnimationFrame(frame));
  });
  const one = () => props.apps.inFront(props.sessionId);
  const id = () => one()?.id;
  const key = `app:${props.sessionId}`;
  return (
    <div class="app-tab">
      <div ref={room} class="app-room">
        <Show when={id()} keyed fallback={<Start {...props} />}>
          {(id) => (
            <Show when={one()?.hangs} fallback={<Laid {...props} id={id} area={area()} ratio={ratio()} />}>
              <Hangs {...props} one={one()!} />
            </Show>
          )}
        </Show>
      </div>
      <div class="page-notes" ref={notes}>
        <Notes {...props} column={() => notes} tab={key} />
      </div>
    </div>
  );
}

/** Lays the window over the room for as long as this is there. */
function Laid(props: Props & { id: string; area?: Rect & { radius: number }; ratio: number }) {
  const { shell } = props.apps;
  const [holes, setHoles] = createSignal<Hole[]>([]);
  const cover = createCover(
    {
      holes: async (next) => void setHoles(next),
      still: async (id) => (await shell.look(id, STILL_W)).src,
      onPressed(handler) {
        // A press on another app's window is only seen here as the keyboard leaving.
        const left = () => document.activeElement?.tagName !== "WEBVIEW" && handler();
        window.addEventListener("blur", left);
        return () => window.removeEventListener("blur", left);
      },
    },
    () => props.area,
  );
  cover.turnTo(props.id);
  let owesKeyboard = false;
  const giveBack = () => {
    if (!owesKeyboard || cover.hides() || cover.keyboard()) return;
    owesKeyboard = false;
    // The owner can have gone to another program meanwhile.
    if (document.hasFocus()) void shell.focus(props.id).catch(() => {});
  };
  createEffect(() => {
    const { area, ratio: scale } = props;
    if (area === undefined) return;
    if (cover.hides()) return void shell.show(null).then((had) => (owesKeyboard ||= had)).catch(() => {});
    const real = <T extends Hole>(box: T) => ({
      x: Math.round(box.x * scale),
      y: Math.round(box.y * scale),
      width: Math.round(box.width * scale),
      height: Math.round(box.height * scale),
      radius: Math.round(box.radius * scale),
    });
    const placed = cover.placing();
    void shell.show(props.id, real(area), holes().map(real)).then(giveBack).catch(() => {}).finally(placed);
  });
  onCleanup(() => void shell.show(null).catch(() => {}));
  return (
    <Show when={cover.still()}>
      {(src) => <img class="app-still" src={src()} alt="" decoding="sync" elementtiming="page-still" />}
    </Show>
  );
}

/** Stands in for a window that does not answer, which comes back by itself once it does. */
function Hangs(props: Props & { one: AppWindow }) {
  const kind = () => APPS[props.one.app];
  const [isStopping, setStopping] = createSignal(false);
  const stop = async () => {
    setStopping(true);
    await props.attempt(`${kind().name} was not stopped.`, () => props.apps.shell.stop(props.one.id));
    setStopping(false);
  };
  return (
    <div class="app-start">
      <EmptyState
        title={`${kind().label(props.one.title)} does not answer`}
        text={`It may only be busy, and comes back by itself.${kind().isEditor(props.one.title) ? " Stopping it loses what is not saved." : ""}`}
      >
        <Button disabled={isStopping()} onClick={() => void stop()}>
          Stop it
        </Button>
      </EmptyState>
    </div>
  );
}

function Start(props: Props) {
  const { apps } = props;
  const kind = () => APPS[props.app];
  const [projects] = createResource(
    () => props.folder,
    (folder) => apps.shell.projects(props.app, folder).catch(() => []),
  );
  const [isAsked, setAsked] = createSignal(false);
  const starting = () => isAsked() || apps.startingIn(props.sessionId) !== undefined;
  const end = () => apps.endOf(props.sessionId);
  let isOwners = false;
  const start = (folder: string, editor: boolean) =>
    props.attempt(`${kind().name} did not start.`, async () => {
      if ((await apps.findProgram(props.app)) === undefined) {
        const picked = await props.pickFile?.();
        if (picked === undefined) return;
        if (!kind().isProgram(picked)) throw new Error(`That is not ${kind().name}’s program.`);
        apps.remember(props.app, picked);
      }
      setAsked(true);
      isOwners = true;
      try {
        await apps.start(props.sessionId, props.app, folder, { editor });
      } finally {
        setAsked(false);
      }
    });
  // The keyboard goes along to what the owner started, if they still wait for it here.
  onCleanup(() => {
    const id = apps.inFront(props.sessionId)?.id;
    if (isOwners && id !== undefined && document.hasFocus()) void apps.shell.focus(id).catch(() => {});
  });
  const told = () => {
    const now = end();
    if (now === undefined || now.code === 0) return undefined;
    return now.said.trim().split("\n").slice(-TOLD_LINES).join("\n") || undefined;
  };
  return (
    <Show
      when={!starting()}
      fallback={
        <div class="app-starting" role="status">
          <StatusMark status="running" />
          <span>Starting {kind().name}</span>
        </div>
      }
    >
      <Show when={!projects.loading}>
        <div class="app-start">
          <EmptyState
            title={(projects() ?? []).length === 0 ? `No ${kind().name} project here` : end() === undefined ? kind().name : `${kind().name} closed`}
            text={
              (projects() ?? []).length === 0
                ? `This session’s folder has no ${kind().projectFile}.`
                : apps.programOf(props.app) === undefined
                  ? `Feresa asks once where ${kind().name} is.`
                  : undefined
            }
          >
            <For each={projects()}>
              {(project) => (
                <div class="app-project">
                  <Show when={projects()!.length > 1}>
                    <span class="app-project-name" title={project.folder}>
                      {project.name}
                    </span>
                  </Show>
                  <Button kind="primary" onClick={() => void start(project.folder, false)}>
                    Run the game
                  </Button>
                  <Button onClick={() => void start(project.folder, true)}>Open the editor</Button>
                </div>
              )}
            </For>
          </EmptyState>
          <Show when={told()}>{(text) => <pre class="app-told">{text()}</pre>}</Show>
        </div>
      </Show>
    </Show>
  );
}

function Notes(props: Props & { column(): HTMLElement; tab: string }) {
  const hold = createHolds(() => props.column());
  return (
    <>
      <Show when={props.claude?.atWork(props.sessionId)}>
        {(at) => <WorkCard label="Claude in this app" work={at().work} command={at().command} hold={hold} claude={props.claude!} browsing={props.browsing} />}
      </Show>
      <Show when={props.browsing.sending.thing(props.tab)} keyed>
        {(thing) => <SendCard thing={thing} page={props.tab} hold={hold} browsing={props.browsing} />}
      </Show>
    </>
  );
}

/** Offers a picture of the window to the chat, in a card over it. */
export async function sendAppPicture(apps: Apps, browsing: Browsing, one: AppWindow) {
  const picture = (await apps.shell.look(one.id, STILL_W)).src.split(",")[1]!;
  const name = APPS[one.app].label(one.title);
  const text = `The picture shows the window of “${name}”.`;
  browsing.sending.offer(`app:${one.session}`, { icon: "picture", title: "Picture of the app", detail: name, picture, text });
}
