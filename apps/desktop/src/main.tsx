import { render } from "solid-js/web";
import { App } from "./App";
import { createFakeBrowser } from "./browser/fake";
import { type Connection, ConnectionContext } from "./client/connection";
import { createFakeConnection } from "./client/fake";
import { createWsConnection } from "./client/ws";
import { besideAfar, createFakeAfar } from "./dev/afar";
import { createFakeDisk } from "./dev/fakeDisk";
import { createFakeUpdates } from "./dev/fakeUpdates";
import { fixtures, startPicks } from "./dev/fixtures";
import type { Dial } from "./devices/hub";
import { pick } from "./picker/request";
import { detectHost } from "./shell/host";
import { hidePointerWhileTyping } from "./shell/typing";
import { WindowContext } from "./shell/window";
import { loadFonts } from "./styles/loadFonts";
import { applyStars } from "./styles/stars";
import { themeTooltips } from "./ui/tooltip";
import "./styles/fonts.css";
import "./styles/tokens.css";
import "./styles/base.css";

const host = detectHost();
const browser = host?.browser ?? createFakeBrowser();
themeTooltips();
applyStars(document.documentElement);
const updates = host ?? createFakeUpdates();
let connection: Connection;
let dial: Dial | undefined;
if (host === undefined) {
  const afar = new URLSearchParams(location.search).has("afar");
  const fake = createFakeConnection({ ...fixtures, ...startPicks, ...(afar ? besideAfar : {}) });
  // The measured checks change what the fakes hold from the page, without mouse or keyboard.
  Object.assign(window, { feresaFake: fake, feresaPick: pick, feresaBrowser: browser, feresaUpdates: updates });
  connection = fake;
  if (afar) {
    const laptop = createFakeAfar({ ownWork: { "laptop-feresa": { has_remote: true, commits: 1, files: 0 } } });
    Object.assign(window, { feresaLaptop: laptop });
    dial = () => laptop;
  }
} else {
  connection = createWsConnection(() => host.coreEndpoint(), "desktop");
  dial = (deviceId) =>
    createWsConnection(async () => ({ ...(await host.coreEndpoint()), path: `/device/${deviceId}` }), "desktop");
  hidePointerWhileTyping(() => host.hidesPointerWhileTyping());
}

const disk = host ?? createFakeDisk();
const pickFolder = async () => (await pick("folder"))[0];

const app = () => (
  <ConnectionContext.Provider value={connection}>
    <App
      dial={dial}
      pickFolder={pickFolder}
      disk={disk}
      shell={host}
      updates={updates}
      browser={browser}
      simulators={host?.simulators}
    />
  </ConnectionContext.Provider>
);

void loadFonts().then(() =>
  render(
    () => (host === undefined ? app() : <WindowContext.Provider value={host.window}>{app()}</WindowContext.Provider>),
    document.getElementById("root")!,
  ),
);
