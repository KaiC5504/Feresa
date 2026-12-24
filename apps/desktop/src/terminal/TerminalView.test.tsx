import { render } from "@solidjs/testing-library";
import type { ILinkHandler, ITerminalOptions } from "@xterm/xterm";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LinksContext } from "../chat/linksContext";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection, type FakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { Terminal } from "../protocol/Terminal";
import type { FileDrag } from "../shell/host";
import { type TerminalHandle, TerminalView } from "./TerminalView";

/** The last xterm made, as the view drives it. */
const xterm = vi.hoisted(() => ({
  current: undefined as
    | undefined
    | {
        written: string[];
        data?: (data: string) => void;
        keys?: (event: KeyboardEvent) => boolean;
        selection: string;
        disposed: boolean;
        resets: number;
        pasted: string[];
        options: ITerminalOptions;
        osc: Map<number, (data: string) => boolean>;
      },
}));

vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    state = { written: [] as string[], selection: "", disposed: false, resets: 0, pasted: [] as string[], osc: new Map() } as NonNullable<
      typeof xterm.current
    >;
    constructor(options: ITerminalOptions) {
      this.state.options = options;
      xterm.current = this.state;
    }
    parser = {
      registerOscHandler: (code: number, handler: (data: string) => boolean) => void this.state.osc.set(code, handler),
    };
    loadAddon() {}
    open() {}
    focus() {}
    write(data: string) {
      this.state.written.push(data);
    }
    reset() {
      this.state.resets++;
      this.state.written = [];
    }
    paste(data: string) {
      this.state.pasted.push(data);
    }
    onData(handler: (data: string) => void) {
      this.state.data = handler;
    }
    attachCustomKeyEventHandler(handler: (event: KeyboardEvent) => boolean) {
      this.state.keys = handler;
    }
    hasSelection() {
      return this.state.selection !== "";
    }
    getSelection() {
      return this.state.selection;
    }
    clearSelection() {
      this.state.selection = "";
    }
    dispose() {
      this.state.disposed = true;
    }
  },
}));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
const host = vi.hoisted(() => ({ drag: undefined as undefined | ((drag: FileDrag) => void) }));
vi.mock("../shell/host", () => ({
  detectHost: () => ({
    onFileDrag(handler: (drag: FileDrag) => void) {
      host.drag = handler;
      return () => {};
    },
  }),
}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class { fit() {} } }));
vi.mock("@xterm/addon-search", () => ({ SearchAddon: class { findNext() {} findPrevious() {} } }));
const links = vi.hoisted(() => ({ press: undefined as undefined | ((event: MouseEvent, uri: string) => void) }));
vi.mock("@xterm/addon-web-links", () => ({
  WebLinksAddon: class {
    constructor(press: (event: MouseEvent, uri: string) => void) {
      links.press = press;
    }
  },
}));
vi.mock("@xterm/addon-webgl", () => ({ WebglAddon: class { onContextLoss() {} dispose() {} } }));

const TERMINAL: Terminal = {
  id: "term-1",
  session_id: fixtures.sessions[0]!.id,
  title: "Terminal",
  shell: "pwsh.exe",
  status: "running",
  created_ms: 1,
};

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const called = (conn: FakeConnection, method: string) => conn.calls.filter((c) => c.method === method);

function show(conn: FakeConnection) {
  return render(() => (
    <ConnectionContext.Provider value={conn}>
      <TerminalView terminalId={TERMINAL.id} />
    </ConnectionContext.Provider>
  ));
}

const ctrl = (code: string, shiftKey = false) =>
  new KeyboardEvent("keydown", { code, ctrlKey: true, shiftKey, cancelable: true });

beforeEach(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
});

afterEach(() => {
  xterm.current = undefined;
  vi.restoreAllMocks();
});

describe("TerminalView", () => {
  /** The two ways xterm finds a link: an address in the text, and one a program wrote as a hyperlink. */
  it.each([
    ["an_address", (event: MouseEvent, uri: string) => links.press!(event, uri)],
    [
      "a_hyperlink",
      (event: MouseEvent, uri: string) =>
        xterm.current!.options.linkHandler!.activate(event, uri, {} as Parameters<ILinkHandler["activate"]>[2]),
    ],
  ])("%s_is_followed_as_in_a_chat_and_only_with_the_left_button", (_, press) => {
    const openUrl = vi.fn();
    render(() => (
      <LinksContext.Provider value={openUrl}>
        <ConnectionContext.Provider value={createFakeConnection(structuredClone(fixtures))}>
          <TerminalView terminalId={TERMINAL.id} />
        </ConnectionContext.Provider>
      </LinksContext.Provider>
    ));
    press(new MouseEvent("mouseup"), "http://localhost:5173");
    press(new MouseEvent("mouseup", { ctrlKey: true }), "https://example.com/");
    for (const button of [1, 2]) press(new MouseEvent("mouseup", { button }), "https://example.com/other");
    expect(openUrl.mock.calls).toEqual([
      ["http://localhost:5173", { outside: false }],
      ["https://example.com/", { outside: true }],
    ]);
    // Left off, xterm hands over web addresses alone.
    expect(xterm.current!.options.linkHandler?.allowNonHttpProtocols).toBeFalsy();
  });

  it("a_host_s_shell_is_heard_and_so_is_every_command_it_is_given", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    const said: string[] = [];
    let handle!: TerminalHandle;
    render(() => (
      <ConnectionContext.Provider value={conn}>
        <TerminalView terminalId={TERMINAL.id} onShell={(what) => said.push(what)} ref={(it) => (handle = it)} />
      </ConnectionContext.Provider>
    ));
    await settle();
    expect(xterm.current!.osc.get(6973)!("cwd=/home/me")).toBe(true);
    xterm.current!.data!("l");
    expect(said).toEqual(["cwd=/home/me"]);
    xterm.current!.data!("\r");
    handle.type("cd /etc\r");
    expect(said).toEqual(["cwd=/home/me", "run", "run"]);
    expect(called(conn, "terminal.input").map((call) => (call.params as { data: string }).data)).toEqual([
      "l",
      "\r",
      "cd /etc\r",
    ]);
  });

  it("attach_writes_the_scrollback_then_live_output", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "before\r\n" });
    // Held back until the attach reply: output that overtakes it still comes after the scrollback.
    const request = conn.request.bind(conn);
    conn.request = async (method, params) => {
      const reply = await request(method, params);
      if (method === "terminal.attach") {
        conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "early" });
        await settle();
      }
      return reply;
    };
    show(conn);
    await settle();
    await settle();
    conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "late" });
    conn.emit("terminal.output", { terminal_id: "someone-else", data: "not mine" });
    await settle();
    expect(xterm.current?.written).toEqual(["before\r\n", "early", "late"]);
  });

  it("typing_sends_terminal_input", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    show(conn);
    await settle();
    xterm.current?.data?.("ls\r");
    await settle();
    expect(called(conn, "terminal.input")).toEqual([
      { method: "terminal.input", params: { terminal_id: TERMINAL.id, data: "ls\r" } },
    ]);
  });

  it("ctrl_c_with_a_selection_copies_instead_of_interrupting", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    show(conn);
    await settle();
    const term = xterm.current!;

    term.selection = "copied text";
    expect(term.keys?.(ctrl("KeyC"))).toBe(false);
    expect(writeText).toHaveBeenCalledWith("copied text");

    // With nothing selected, Ctrl+C is the shell's interrupt.
    expect(term.keys?.(ctrl("KeyC"))).toBe(true);
    expect(writeText).toHaveBeenCalledTimes(1);
    // The app's own shortcuts are left to the window.
    expect(term.keys?.(ctrl("KeyT"))).toBe(false);
  });

  it("a_reconnect_attaches_again_and_redraws_from_the_scrollback", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "one\r\n" });
    show(conn);
    await settle();
    expect(xterm.current?.written).toEqual(["one\r\n"]);

    conn.setState("closed");
    await settle();
    // Output the view missed while the connection was down is in the scrollback it attaches to.
    conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "two\r\n" });
    await settle();
    conn.setState("open");
    await settle();
    await settle();
    expect(called(conn, "terminal.attach")).toHaveLength(2);
    expect(xterm.current?.resets).toBe(1);
    expect(xterm.current?.written).toEqual(["one\r\ntwo\r\n"]);
    conn.emit("terminal.output", { terminal_id: TERMINAL.id, data: "three" });
    await settle();
    expect(xterm.current?.written).toEqual(["one\r\ntwo\r\n", "three"]);
  });

  it("ctrl_w_and_ctrl_shift_keys_reach_the_shell", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    show(conn);
    await settle();
    const term = xterm.current!;
    expect(term.keys?.(ctrl("KeyW"))).toBe(true);
    expect(term.keys?.(ctrl("KeyT", true))).toBe(true);
    expect(term.keys?.(ctrl("KeyW", true))).toBe(true);
    expect(term.keys?.(ctrl("KeyN", true))).toBe(true);
    expect(term.keys?.(ctrl("Tab"))).toBe(false);
    expect(term.keys?.(ctrl("Tab", true))).toBe(false);
    expect(term.keys?.(ctrl("KeyB", true))).toBe(false);
    expect(term.keys?.(ctrl("KeyN"))).toBe(false);
  });

  it("ctrl_v_pastes_through_the_terminal", async () => {
    const readText = vi.fn(() => Promise.resolve("echo hi"));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { readText } });
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    show(conn);
    await settle();
    expect(xterm.current!.keys?.(ctrl("KeyV"))).toBe(false);
    await settle();
    expect(xterm.current!.pasted).toEqual(["echo hi"]);
  });

  it("a_file_dropped_on_the_terminal_pastes_its_path", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    const view = show(conn);
    await settle();
    const outside = document.body.appendChild(document.createElement("nav"));
    let under: Element = outside;
    document.elementFromPoint = () => under;
    host.drag!({ type: "drop", x: 5, y: 5, paths: [String.raw`C:\tmp\log.txt`] });
    expect(xterm.current!.pasted).toEqual([]);
    under = view.container.querySelector(".terminal-screen")!;
    host.drag!({ type: "drop", x: 5, y: 5, paths: [String.raw`C:\tmp\log.txt`, String.raw`C:\My Files\a b.txt`] });
    expect(xterm.current!.pasted).toEqual([String.raw`C:\tmp\log.txt "C:\My Files\a b.txt"`]);
    outside.remove();
  });

  it("unmount_detaches_without_closing", async () => {
    const conn = createFakeConnection({ ...fixtures, terminals: [TERMINAL] });
    const view = show(conn);
    await settle();
    view.unmount();
    await settle();
    expect(called(conn, "terminal.detach")).toEqual([
      { method: "terminal.detach", params: { terminal_id: TERMINAL.id } },
    ]);
    expect(called(conn, "terminal.close")).toEqual([]);
    expect(xterm.current?.disposed).toBe(true);
  });
});
