import { render } from "solid-js/web";
import { App } from "./App";
import { type Connection, ConnectionContext } from "./client/connection";
import { createFakeConnection } from "./client/fake";
import { createWsConnection } from "./client/ws";
import { fixtures } from "./dev/fixtures";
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
themeTooltips();
applyStars(document.documentElement);
let connection: Connection;
if (host === undefined) {
  const fake = createFakeConnection(fixtures);
  // The measured checks change what the fake core holds from the page, without mouse or keyboard.
  Object.assign(window, { feresaFake: fake });
  connection = fake;
} else {
  connection = createWsConnection(() => host.coreEndpoint(), "desktop");
  hidePointerWhileTyping(() => host.hidesPointerWhileTyping());
}

/** In a plain browser there is no folder picker, so the path is typed. */
async function typeFolder(): Promise<string | undefined> {
  const path = window.prompt("Full path of the project folder")?.trim();
  return path === undefined || path === "" ? undefined : path;
}

const app = () => (
  <ConnectionContext.Provider value={connection}>
    <App pickFolder={host === undefined ? typeFolder : () => host.pickFolder()} shell={host} updates={host} />
  </ConnectionContext.Provider>
);

void loadFonts().then(() =>
  render(
    () => (host === undefined ? app() : <WindowContext.Provider value={host.window}>{app()}</WindowContext.Provider>),
    document.getElementById("root")!,
  ),
);
