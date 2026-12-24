import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { Terminal } from "@xterm/xterm";
import "@xterm/xterm/css/xterm.css";
import { createEffect, createSignal, on, onCleanup, onMount, Show } from "solid-js";
import { onFileDrag, pointIsOn } from "../chat/fileDrop";
import { useOpenUrl } from "../chat/linksContext";
import { useConnection } from "../client/connection";
import { FindBar } from "./FindBar";
import { keepSliderLength } from "./sliderLength";
import "./TerminalView.css";

const RESIZE_EVERY_MS = 50;
/** The minimum of the app's own scrollbars, clear border included. */
const SLIDER_MIN = 44;
const FONT_SIZE = 12.5;
const SHELL_SAYS = 6973;

/**
 * The app's own Ctrl shortcuts, which a focused terminal leaves to the window. Ctrl+W stays the
 * shell's (it deletes a word there), and so does every Ctrl+Shift key but these.
 */
const APP_KEYS = new Set(["Tab", "KeyB", "KeyT", "KeyN", "Backquote"]);
const APP_SHIFT_KEYS = new Set(["Tab", "KeyB"]);

/** As Windows Terminal pastes a dropped path: in quotes when it has a space. */
const shellPath = (path: string) => (/\s/.test(path) ? `"${path}"` : path);

const token = (name: string) => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

export type TerminalHandle = { type(keys: string): void; focus(): void };

/** One terminal of the core. It keeps running when this view goes; only this window stops following it. */
export function TerminalView(props: {
  terminalId: string;
  /** Hears what a host's shell says of itself (`crates/core/src/ssh/shell.rs`), the kept output's part included. */
  onShell?(said: string): void;
  ref?(terminal: TerminalHandle): void;
}) {
  const conn = useConnection();
  const openUrl = useOpenUrl();
  const [finding, setFinding] = createSignal(false);
  let screen!: HTMLDivElement;
  let term: Terminal | undefined;
  let search: SearchAddon | undefined;

  const send = (data: string) =>
    // Input to a terminal that is gone has nowhere to go; its tab goes with the next event.
    conn.request("terminal.input", { terminal_id: props.terminalId, data }).catch(() => {});

  onMount(() => {
    const id = props.terminalId;
    const font = token("--font-code") || "monospace";
    const follow = (event: MouseEvent, uri: string) => {
      // xterm reports every button's click on a link.
      if (event.button === 0) openUrl(uri, { outside: event.ctrlKey });
    };
    term = new Terminal({
      fontFamily: font,
      fontSize: FONT_SIZE,
      // For links a program marks itself (OSC 8); xterm's own way opens a window, which Feresa refuses.
      linkHandler: { activate: follow },
      // xterm sizes its scrollbar, and the fit addon its columns, by the overview ruler's width.
      overviewRuler: { width: parseFloat(token("--scroll-w")) || 10 },
      theme: {
        background: token("--page"),
        foreground: token("--text"),
        selectionBackground: token("--tone"),
        scrollbarSliderBackground: token("--scroll-thumb"),
        scrollbarSliderHoverBackground: token("--scroll-thumb-hover"),
        scrollbarSliderActiveBackground: token("--scroll-thumb-active"),
        // The ruler draws only this edge line; no decoration here asks for a mark on it.
        overviewRulerBorder: "#00000000",
      },
    });
    const fit = new FitAddon();
    search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    term.loadAddon(new WebLinksAddon(follow));

    // Output can arrive before the attach reply; it follows the scrollback, so it waits for it.
    let held: string[] | undefined = [];
    let attaches = 0;
    const off = conn.on("terminal.output", (output) => {
      if (output.terminal_id !== id) return;
      if (held === undefined) term?.write(output.data);
      else held.push(output.data);
    });
    // `redraw` clears the screen once the reply is in, so a failed attach keeps what was shown.
    const attach = (redraw = false) => {
      const mine = ++attaches;
      conn
        .request("terminal.attach", { terminal_id: id })
        .then((reply) => {
          if (mine !== attaches) return;
          if (redraw) term?.reset();
          term?.write(reply.scrollback);
          for (const data of held ?? []) term?.write(data);
          held = undefined;
        })
        .catch(() => {
          if (mine === attaches) held = undefined;
        });
    };
    attach();
    // A new connection follows no terminal, so the view attaches again and redraws from the scrollback.
    createEffect(
      on(
        conn.state,
        (state, before) => {
          if (state !== "open" || before === "open") return;
          held = [];
          attach(true);
        },
        { defer: true },
      ),
    );

    if (props.onShell !== undefined) {
      term.parser.registerOscHandler(SHELL_SAYS, (said) => {
        props.onShell?.(said);
        return true;
      });
    }
    term.onData((data) => {
      // An older bash does not say that a command starts, and none that Ctrl+D ends it.
      if (/[\r\u0004]/.test(data)) props.onShell?.("run");
      send(data);
    });
    props.ref?.({
      type(keys) {
        props.onShell?.("run");
        send(keys);
      },
      focus: () => term?.focus(),
    });
    term.attachCustomKeyEventHandler((event) => {
      if (event.type !== "keydown" || !event.ctrlKey || event.altKey || event.metaKey) return true;
      if ((event.shiftKey ? APP_SHIFT_KEYS : APP_KEYS).has(event.code)) return false;
      if (event.code === "KeyC" && !event.shiftKey && term?.hasSelection()) {
        void navigator.clipboard?.writeText(term.getSelection()).catch(() => {});
        term.clearSelection();
        event.preventDefault();
        return false;
      }
      if (event.code === "KeyV" && !event.shiftKey) {
        event.preventDefault();
        navigator.clipboard
          ?.readText()
          .then((text) => {
            // xterm's paste path: wrapped in bracketed-paste marks when the shell asks for them.
            if (text !== "") term?.paste(text);
          })
          .catch(() => {});
        return false;
      }
      if (event.code === "KeyF" && event.shiftKey) {
        event.preventDefault();
        setFinding(true);
        return false;
      }
      return true;
    });

    let lastSent = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let sentSize = "";
    const sendSize = () => {
      timer = undefined;
      lastSent = Date.now();
      if (term === undefined) return;
      const size = `${term.cols}x${term.rows}`;
      if (size === sentSize) return;
      sentSize = size;
      conn.request("terminal.resize", { terminal_id: id, cols: term.cols, rows: term.rows }).catch(() => {});
    };
    const observer = new ResizeObserver(() => {
      try {
        fit.fit();
      } catch {
        return;
      }
      if (timer !== undefined) return;
      timer = setTimeout(sendSize, Math.max(0, lastSent + RESIZE_EVERY_MS - Date.now()));
    });
    let stopSlider = () => {};
    const open = () => {
      if (term === undefined) return;
      term.open(screen);
      const slider = screen.querySelector<HTMLElement>(".scrollbar.vertical > .slider");
      if (slider) stopSlider = keepSliderLength(slider, SLIDER_MIN);
      try {
        const webgl = new WebglAddon();
        // The DOM renderer takes over once the WebGL context is gone.
        webgl.onContextLoss(() => webgl.dispose());
        term.loadAddon(webgl);
      } catch {
        // Without WebGL the DOM renderer draws it.
      }
      observer.observe(screen);
      term.focus();
    };
    // xterm measures its cell on open and on a resize, not when a font finishes loading: opened
    // before the font is in, it fits the columns of a fallback font and keeps them.
    const fontLoaded = document.fonts?.load(`${FONT_SIZE}px ${font}`);
    if (fontLoaded === undefined) open();
    else void fontLoaded.catch(() => {}).then(open);

    const stopDrops = onFileDrag((drag) => {
      if (drag.type !== "drop" || !pointIsOn(screen, drag.x, drag.y)) return;
      term?.paste(drag.paths.map(shellPath).join(" "));
      term?.focus();
    });

    onCleanup(() => {
      off();
      stopDrops();
      stopSlider();
      observer.disconnect();
      if (timer !== undefined) clearTimeout(timer);
      conn.request("terminal.detach", { terminal_id: id }).catch(() => {});
      term?.dispose();
      term = undefined;
    });
  });

  return (
    <div class="terminal-view">
      <div class="terminal-screen" ref={screen} />
      <Show when={finding()}>
        <FindBar
          onFind={(text, back) => {
            if (text === "") return;
            if (back) search?.findPrevious(text);
            else search?.findNext(text);
          }}
          onClose={() => {
            setFinding(false);
            term?.focus();
          }}
        />
      </Show>
    </div>
  );
}
