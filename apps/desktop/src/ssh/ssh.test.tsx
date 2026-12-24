import { cleanup, fireEvent, render, screen, waitFor, within } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ConnectionContext } from "../client/connection";
import { createFakeConnection } from "../client/fake";
import { fixtures } from "../dev/fixtures";
import type { FileDrag } from "../shell/host";
import { createHosts, type Hosts } from "./hosts";
import { HostTab } from "./HostTab";
import { between, isWithin, shellWord, shortPath } from "./paths";

const terminal = vi.hoisted(() => ({ says: undefined as undefined | ((said: string) => void), typed: [] as string[] }));
const files = vi.hoisted(() => ({ drag: undefined as undefined | ((drag: FileDrag) => void) }));

vi.mock("../terminal/TerminalView", () => ({
  TerminalView: (props: { onShell(said: string): void; ref(handle: object): void }) => {
    terminal.says = (said) => props.onShell(said);
    props.ref({ type: (keys: string) => terminal.typed.push(keys), focus: () => {} });
    return <div>command line</div>;
  },
}));
vi.mock("../chat/fileDrop", () => ({
  onFileDrag: (handler: (drag: FileDrag) => void) => {
    files.drag = handler;
    return () => {};
  },
  pickFiles: () => undefined,
}));

const attempt = async (_: string, act: () => Promise<void>) => act();

function open() {
  const conn = createFakeConnection(fixtures);
  let hosts!: Hosts;
  const [running, setRunning] = createSignal(true);
  const view = render(() => {
    hosts = createHosts(conn);
    return (
      <ConnectionContext.Provider value={conn}>
        <HostTab terminalId="m1" host="vps" running={running()} hosts={hosts} attempt={attempt} />
      </ConnectionContext.Provider>
    );
  });
  return { ...view, conn, hosts, setRunning };
}

const row = (name: string) => screen.findByRole("button", { name });
const asked = (conn: ReturnType<typeof createFakeConnection>, method: string) =>
  conn.calls.filter((call) => call.method === method).map((call) => call.params);

afterEach(cleanup);

beforeEach(() => {
  localStorage.clear();
  terminal.typed = [];
  Element.prototype.scrollIntoView = () => {};
});

describe("a path", () => {
  it("becomes_one_word_of_a_command_or_none", () => {
    expect(shellWord("/home/me/apps")).toBe("/home/me/apps");
    expect(shellWord("/home/me/it's $(here)")).toBe("'/home/me/it'\\''s $(here)'");
    expect(shellWord("/home/me/a\\'; b #")).toBe("'/home/me/a'\\\\''\\''; b #'");
    for (const key of ["\r", "\n", "\u001b", "\u0003", "\u0085"]) expect(shellWord(`/home/me/a${key}b`)).toBeUndefined();
  });

  it("is_within_a_folder_only_by_whole_names", () => {
    expect(isWithin("/home/me", "/home/me")).toBe(true);
    expect(isWithin("/home/me2", "/home/me")).toBe(false);
    expect(isWithin("/etc", "/")).toBe(true);
    expect(between("/", "/etc/nginx")).toEqual(["/", "/etc", "/etc/nginx"]);
    expect(between("/etc", "/etc")).toEqual(["/etc"]);
    expect(between("/home/me/", "/home/me/apps")).toEqual(["/", "/home", "/home/me", "/home/me/apps"]);
    expect(shortPath("/home/me/apps", "/home/me")).toBe("~/apps");
    expect(shortPath("/home/me2", "/home/me")).toBe("/home/me2");
  });
});

describe("a host's tab", () => {
  it("opens_folders_in_place_and_closes_them", async () => {
    open();
    const apps = await row("apps");
    expect(screen.queryByRole("button", { name: "shop" })).toBeNull();
    fireEvent.click(apps);
    expect(await row("shop")).toBeTruthy();
    expect(apps.getAttribute("aria-expanded")).toBe("true");
    fireEvent.click(apps);
    expect(screen.queryByRole("button", { name: "shop" })).toBeNull();
  });

  it("follows_the_command_line_and_keeps_the_rows_that_stay", async () => {
    open();
    const apps = await row("apps");
    terminal.says!("cwd=/home/me/apps/shop");
    const shop = await row("shop");
    await waitFor(() => expect(shop.getAttribute("aria-current")).toBe("location"));
    expect(await row("server.js")).toBeTruthy();
    expect(await row("apps")).toBe(apps);
  });

  it("starts_at_the_root_when_the_command_line_leaves_the_home_folder", async () => {
    open();
    await row("apps");
    terminal.says!("cwd=/etc/nginx");
    expect(await row("nginx.conf")).toBeTruthy();
    expect(await row("home")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Home folder" }));
    expect(await row("apps")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "nginx.conf" })).toBeNull();
  });

  it("types_the_way_to_a_folder_only_at_a_prompt", async () => {
    open();
    await row("logs");
    const go = () => screen.queryByRole("button", { name: "Go to logs in the command line" });
    expect(go()).toBeNull();
    terminal.says!("cwd=/home/me");
    await waitFor(() => expect(go()).toBeTruthy());
    terminal.says!("run");
    await waitFor(() => expect(go()).toBeNull());
    terminal.says!("cwd=/home/me");
    await waitFor(() => expect(go()).toBeTruthy());
    fireEvent.click(go()!);
    expect(terminal.typed).toEqual(["\u0005\u0015cd /home/me/logs\r"]);
  });

  it("offers_no_way_there_once_the_shell_has_ended", async () => {
    const { setRunning } = open();
    await row("logs");
    const go = () => screen.queryByRole("button", { name: "Go to logs in the command line" });
    terminal.says!("cwd=/home/me");
    await waitFor(() => expect(go()).toBeTruthy());
    setRunning(false);
    await waitFor(() => expect(go()).toBeNull());
  });

  it("forgets_a_transfer_that_ended_with_the_core", async () => {
    const { conn, hosts } = open();
    const base = { host: "vps", way: "save", folder: "/home/me", done: 1, total: 2 } as const;
    conn.emit("ssh.transfer", { ...base, id: "x1", name: "gone.bin", state: "running" });
    conn.emit("ssh.transfer", { ...base, id: "x2", name: "failed.bin", state: "failed", message: "No room." });
    await waitFor(() => expect(hosts.transfersOf("vps")).toHaveLength(2));
    conn.setState("closed");
    conn.setState("open");
    await waitFor(() => expect(hosts.transfersOf("vps").map(({ id }) => id)).toEqual(["x2"]));
  });

  it("shows_a_file_over_the_command_line_until_escape", async () => {
    open();
    fireEvent.click(await row("notes.md"));
    const look = await screen.findByRole("region", { name: "notes.md" });
    await waitFor(() => expect(look.textContent).toContain("The backup runs at three."));
    fireEvent.keyDown(look, { key: "Escape" });
    expect(screen.queryByRole("region", { name: "notes.md" })).toBeNull();
  });

  it("asks_before_a_dropped_file_replaces_one", async () => {
    const { conn } = open();
    const apps = await row("apps");
    fireEvent.click(apps);
    await row("shop");
    fireEvent.click(await row("shop"));
    const file = await row("package.json");
    document.elementFromPoint = () => file;
    files.drag!({ type: "drop", x: 5, y: 5, paths: ["C:\\work\\package.json"] });
    const dialog = await screen.findByRole("dialog");
    expect(dialog.textContent).toContain("Replace package.json?");
    expect(asked(conn, "ssh.send")).toMatchObject([{ folder: "/home/me/apps/shop", replace: false }]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Replace" }));
    await waitFor(() => expect(asked(conn, "ssh.send")).toMatchObject([{ replace: false }, { replace: true }]));
    expect(await screen.findByText("Sent to ~/apps/shop")).toBeTruthy();
  });

  it("shows_a_new_file_where_it_was_sent", async () => {
    open();
    const apps = await row("apps");
    document.elementFromPoint = () => apps;
    fireEvent.click(apps);
    await row("shop");
    files.drag!({ type: "drop", x: 5, y: 5, paths: ["C:\\work\\new.txt"] });
    expect(await row("new.txt")).toBeTruthy();
  });

  it("says_why_a_transfer_failed_until_that_is_dismissed", async () => {
    const { conn } = open();
    await row("apps");
    const base = { id: "x9", host: "vps", name: "big.iso", way: "send" as const, folder: "/home/me", done: 5, total: 10 };
    conn.emit("ssh.transfer", { ...base, state: "running" });
    expect(await screen.findByText("50%")).toBeTruthy();
    conn.emit("ssh.transfer", { ...base, host: "other", id: "x8", state: "running" });
    conn.emit("ssh.transfer", { ...base, state: "failed", message: "vps does not answer." });
    expect(await screen.findByText("vps does not answer.")).toBeTruthy();
    expect(screen.queryByText("50%")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByText("vps does not answer.")).toBeNull();
  });
});

describe("the hosts to pick from", () => {
  it("stand_with_the_last_used_first_and_are_read_again_when_the_window_is_back_in_front", async () => {
    localStorage.setItem("feresa.hosts", JSON.stringify({ "media-box": Date.now() - 7_200_000 }));
    const conn = createFakeConnection(fixtures);
    let hosts!: Hosts;
    render(() => {
      hosts = createHosts(conn);
      return <p>{hosts.names().join(" ")}</p>;
    });
    await screen.findByText("media-box vps backup-box");
    hosts.opened("backup-box");
    await screen.findByText("backup-box media-box vps");

    const request = conn.request.bind(conn);
    conn.request = (method, params) => (method === "ssh.hosts" ? Promise.resolve(["new-box"] as never) : request(method, params));
    window.dispatchEvent(new Event("focus"));
    await screen.findByText("new-box");
  });
});
