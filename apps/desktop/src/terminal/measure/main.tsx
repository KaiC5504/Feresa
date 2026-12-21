import { render } from "solid-js/web";
import { ChatView } from "../../chat/ChatView";
import { ConnectionContext } from "../../client/connection";
import { createFakeConnection } from "../../client/fake";
import { CHAT_THREAD_ID, chatFixtures } from "../../dev/chatFixtures";
import "../../styles/fonts.css";
import "../../styles/tokens.css";
import "../../styles/base.css";
import { loadFonts } from "../../styles/loadFonts";
import baseCss from "../../styles/base.css?inline";
import { TerminalView } from "../TerminalView";
import "./measure.css";

import.meta.glob(["../../**/*.css", "!./**"], { eager: true });
document.head.append(Object.assign(document.createElement("style"), { textContent: baseCss }));

// A chat and a terminal mounted in one window, for tests/measure/terminal.spec.ts: typing in the
// chat's composer while the terminal takes a flood of output.
const TERMINAL_ID = "measure-terminal";
const seed = chatFixtures({ tall: false });
const conn = createFakeConnection({
  ...seed,
  terminals: [
    {
      id: TERMINAL_ID,
      session_id: seed.sessions[0]!.id,
      title: "Terminal",
      shell: "pwsh.exe",
      status: "running",
      created_ms: 0,
    },
  ],
});

declare global {
  interface Window {
    terminal: { emit(data: string): void };
  }
}

window.terminal = { emit: (data) => conn.emit("terminal.output", { terminal_id: TERMINAL_ID, data }) };

// The Latin Geist faces load before the first render, as in the app's src/main.tsx.
void loadFonts().then(() =>
  render(
    () => (
      <ConnectionContext.Provider value={conn}>
        <div class="measure-split">
          <div class="measure-pane">
            <ChatView threadId={CHAT_THREAD_ID} />
          </div>
          <div class="measure-pane">
            <TerminalView terminalId={TERMINAL_ID} />
          </div>
        </div>
      </ConnectionContext.Provider>
    ),
    document.getElementById("root")!,
  ),
);
