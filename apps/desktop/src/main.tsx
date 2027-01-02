import { clearDelegatedEvents, delegateEvents, render } from "solid-js/web";
import { App } from "./App";
import { createFakeBrowser } from "./browser/fake";
import { type Connection, ConnectionContext } from "./client/connection";
import { createFakeConnection } from "./client/fake";
import { createWsConnection, type WsConnection } from "./client/ws";
import { besideAfar, createFakeAfar } from "./dev/afar";
import { withChats } from "./dev/chats";
import { createFakeDisk } from "./dev/fakeDisk";
import { createFakeScreens } from "./dev/fakeScreens";
import { createFakeUpdates } from "./dev/fakeUpdates";
import { checkUps, fixtures, startPicks } from "./dev/fixtures";
import { withLanding } from "./dev/landing";
import { withSkill } from "./dev/skill";
import { withWaits } from "./dev/waits";
import type { Dial } from "./devices/hub";
import { pick } from "./picker/request";
import { restCaret } from "./shell/caret";
import { closeHost, detectHost } from "./shell/host";
import { askForPages, hostPages } from "./shell/electronHost";
import { begin } from "./shell/inPlace";
import { hidePointerWhileTyping } from "./shell/typing";
import { WindowContext } from "./shell/window";
import { createAppearance } from "./state/appearance";
import { applyStars } from "./styles/stars";
import { themeTooltips } from "./ui/tooltip";
import "./styles/fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./shell/iconButton.css";

/** What the interface has had clicks and keys heard for so far, for when it starts again. */
let delegated: string[] = [];

async function start(): Promise<() => void> {
  delegateEvents(delegated);
  const ends: (() => void)[] = [];
  const end = () => {
    delegated = [...((document as { _$DX_DELEGATE?: Set<string> })._$DX_DELEGATE ?? [])];
    clearDelegatedEvents();
    for (const one of ends.splice(0).reverse()) one();
  };
  try {
    await askForPages();
    await show(ends);
  } catch (error) {
    end();
    throw error;
  }
  return end;
}

/** Puts in `ends` what takes it away again. */
async function show(ends: (() => void)[]) {
  const host = detectHost();
  if (host !== undefined) ends.push(closeHost);
  const browser = host?.browser ?? createFakeBrowser();
  ends.push(themeTooltips());
  applyStars(document.documentElement);
  const updates = host ?? createFakeUpdates();
  const screens = host?.screens ?? createFakeScreens();
  let connection: Connection;
  let dial: Dial | undefined;
  if (host === undefined) {
    const asked = new URLSearchParams(location.search);
    const afar = asked.has("afar");
    const seed = { ...fixtures, ...startPicks, checkUps, ...(afar ? besideAfar : {}) };
    const landing = asked.has("landing") ? withLanding(seed) : seed;
    const told = asked.has("skill") ? withSkill(landing, asked.get("skill")!) : landing;
    const chats = asked.has("chats") ? withChats(told) : told;
    const fake = createFakeConnection(asked.has("waits") ? withWaits(chats) : chats);
    // The measured checks change what the fakes hold from the page, without mouse or keyboard.
    Object.assign(window, { feresaFake: fake, feresaPick: pick, feresaBrowser: browser, feresaUpdates: updates, feresaScreens: screens });
    connection = fake;
    if (afar) {
      const laptop = createFakeAfar({ ownWork: { "laptop-feresa": { has_remote: true, commits: 1, files: 0 } } });
      Object.assign(window, { feresaLaptop: laptop });
      dial = () => laptop;
    }
  } else {
    const core: WsConnection = createWsConnection(() => host.coreEndpoint(), "desktop");
    ends.push(core.close);
    connection = core;
    dial = (deviceId) =>
      createWsConnection(async () => ({ ...(await host.coreEndpoint()), path: `/device/${deviceId}` }), "desktop");
    ends.push(hidePointerWhileTyping(() => host.hidesPointerWhileTyping()));
    ends.push(restCaret());
  }

  const isBrought = await host?.broughtByUpdate();
  const disk = host ?? createFakeDisk();
  const pickFolder = async () => (await pick("folder"))[0];

  const appearance = createAppearance(host?.zoom);

  const app = () => (
    <ConnectionContext.Provider value={connection}>
      <App
        dial={dial}
        pickFolder={pickFolder}
        disk={disk}
        shell={host}
        updates={updates}
        broughtByUpdate={isBrought}
        browser={browser}
        simulators={host?.simulators}
        screens={screens}
        apps={host?.apps}
        appearance={appearance}
      />
    </ConnectionContext.Provider>
  );

  await appearance.begin();
  ends.push(
    render(
      () => (host === undefined ? app() : <WindowContext.Provider value={host.window}>{app()}</WindowContext.Provider>),
      document.getElementById("root")!,
    ),
  );
}

begin(start, hostPages);
