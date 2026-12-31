import { EventEmitter } from "node:events";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { Life } from "../../electron/life";
import type { Shell } from "../../electron/shell";
import { listed, Simulators } from "../../electron/simulator/simulators";

const UDID = "E1A58D0D-BC1A-46B6-B3F7-189DCEE2E01E";
const { spawn } = vi.hoisted(() => ({ spawn: vi.fn() }));
vi.mock("node:child_process", () => ({ spawn, default: { spawn } }));
vi.mock("electron", () => ({ app: { getPath: () => "" } }));

function connection() {
  const written: string[] = [];
  const stdin = Object.assign(new EventEmitter(), {
    writable: true,
    write: (text: string) => written.push(text),
    end(text?: string) {
      if (text !== undefined) written.push(text);
      stdin.writable = false;
    },
  });
  const stderr = Object.assign(new EventEmitter(), { resume() {} });
  return Object.assign(new EventEmitter(), { stdin, stdout: new EventEmitter(), stderr, written, kill: vi.fn() });
}

let connections: ReturnType<typeof connection>[];
let said: unknown[];
let used: unknown[];
let quit: () => void;
let run: (command: string, more?: object) => unknown;

beforeEach(() => {
  vi.useFakeTimers();
  connections = [];
  said = [];
  used = [];
  spawn.mockImplementation(() => {
    connections.push(connection());
    return connections.at(-1);
  });
  const shell = {
    emit(event: string, what: unknown) {
      if (event.endsWith("/state")) said.push(what);
      if (event.endsWith("/used")) used.push(what);
    },
    beforeExit: (work: () => void) => (quit = work),
    window: undefined,
    life: new Life(),
  } as unknown as Shell;
  const { commands } = new Simulators(shell);
  run = (command, more) => commands[command]!({ udid: UDID, ...more } as never);
});
afterEach(() => vi.useRealTimers());

const begin = () => connections.at(-1)!.stdout.emit("data", Buffer.from("\0feresa\n"));
const orders = (i = 0) => connections[i]!.written.slice(1);

it("shutting_down_tells_the_mac_and_the_tab_even_before_the_picture", () => {
  run("simulator_show");
  run("simulator_shut");
  expect(orders()).toEqual(['{"do":"shut"}\n']);
  expect(connections[0]!.stdin.writable).toBe(false);
  expect(said.at(-1)).toEqual({ udid: UDID, state: "off", isShut: true });
});

it("one_left_and_picked_again_keeps_its_new_connection", async () => {
  run("simulator_show");
  begin();
  run("simulator_leave");
  run("simulator_show");
  begin();
  connections[0]!.emit("close", 0);
  await vi.advanceTimersByTimeAsync(0);
  expect(said.at(-1)).toEqual({ udid: UDID, state: "running" });
  expect(connections[1]!.stdin.writable).toBe(true);
});

it("out_of_view_it_ends_after_half_an_hour_unless_it_is_shown_again", async () => {
  run("simulator_show");
  begin();
  run("simulator_rest");
  await vi.advanceTimersByTimeAsync(29 * 60_000);
  run("simulator_show");
  await vi.advanceTimersByTimeAsync(29 * 60_000);
  expect(connections[0]!.stdin.writable).toBe(true);
  run("simulator_rest");
  await vi.advanceTimersByTimeAsync(30 * 60_000);
  expect(connections[0]!.stdin.writable).toBe(false);
  expect(said.at(-1)).toEqual({ udid: UDID, state: "off", why: "It was out of view for 30 minutes." });
});

it("a_sleeping_mac_is_asked_again_and_quitting_lets_go", async () => {
  run("simulator_show");
  connections[0]!.stderr.emit("data", Buffer.from("ssh: connect to host mac: Connection timed out"));
  connections[0]!.emit("close", 255);
  await vi.advanceTimersByTimeAsync(0);
  expect(connections).toHaveLength(2);
  begin();
  expect(said.at(-1)).toEqual({ udid: UDID, state: "running" });
  quit();
  expect(connections[1]!.stdin.writable).toBe(false);
});

it("a_command_that_uses_one_is_told_of_once_and_only_by_its_own_port", () => {
  run("simulator_watch", { ports: [4001] });
  expect(connections).toHaveLength(1);
  const hears = (text: string) => connections[0]!.stdout.emit("data", Buffer.from(text));
  hears(`\n\nused 4002 ${UDID}\nused 40`);
  expect(used).toEqual([]);
  hears(`01 ${UDID}\nused 4001 ${UDID}\n`);
  expect(used).toEqual([{ port: 4001, udid: UDID }]);
});

it("what_the_watch_said_once_counts_for_a_port_told_of_later_or_again", () => {
  run("simulator_watch", { ports: [4001] });
  connections[0]!.stdout.emit("data", Buffer.from(`used 4002 ${UDID}\n`));
  expect(used).toEqual([]);
  run("simulator_watch", { ports: [4001, 4002] });
  run("simulator_watch", { ports: [] });
  run("simulator_watch", { ports: [4002] });
  expect(used).toEqual([{ port: 4002, udid: UDID }, { port: 4002, udid: UDID }]);
});

it("the_mac_is_watched_only_around_commands_and_again_when_it_was_lost", async () => {
  run("simulator_watch", { ports: [4001] });
  connections[0]!.emit("close", 255);
  await vi.advanceTimersByTimeAsync(5_000);
  expect(connections).toHaveLength(2);
  run("simulator_watch", { ports: [] });
  await vi.advanceTimersByTimeAsync(29_000);
  expect(connections[1]!.kill).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1_000);
  expect(connections[1]!.kill).toHaveBeenCalled();
});

it("a_tab_that_closes_leaves_the_simulator_to_the_command_that_uses_it", () => {
  run("simulator_show");
  begin();
  run("simulator_watch", { ports: [4001] });
  connections[1]!.stdout.emit("data", Buffer.from(`used 4001 ${UDID}\n`));
  run("simulator_leave");
  expect(connections[0]!.stdin.writable).toBe(true);
  run("simulator_watch", { ports: [] });
  expect(connections[0]!.stdin.writable).toBe(false);
  expect(orders()).toEqual(['{"do":"rest"}\n']);
});

it("quitting_leaves_one_running_that_a_command_uses", () => {
  run("simulator_show");
  begin();
  run("simulator_watch", { ports: [4001] });
  connections[1]!.stdout.emit("data", Buffer.from(`used 4001 ${UDID}\n`));
  quit();
  expect(orders()).toEqual(['{"do":"keep"}\n']);
  expect(connections[1]!.kill).toHaveBeenCalled();
});

it("its_picture_goes_on_out_of_view_while_claude_uses_it", () => {
  run("simulator_show");
  begin();
  run("simulator_show", { claude: true });
  run("simulator_rest");
  expect(orders().join()).not.toContain("rest");
  run("simulator_rest", { claude: true });
  expect(orders().at(-1)).toBe('{"do":"rest"}\n');
});

describe("one that Claude has finished with", () => {
  const FIVE = 5 * 60_000;
  const FINISHED = "Claude finished with it five minutes ago.";
  const wait = (ms: number) => vi.advanceTimersByTimeAsync(ms);
  /** What the Mac says to the last question. */
  async function says(text: string, code = 0) {
    connections.at(-1)!.stdout.emit("data", Buffer.from(text));
    connections.at(-1)!.emit("close", code);
    await wait(0);
  }

  it("is_shut_down_five_minutes_later_in_view_or_not_whoever_started_it", async () => {
    run("simulator_show");
    begin();
    run("simulator_finish", { isFinished: true });
    await wait(FIVE - 1);
    expect(connections).toHaveLength(1);
    await wait(1);
    expect(connections).toHaveLength(2);
    const token = /echo ([0-9a-f-]{36}) > "\$mine"/.exec(connections[0]!.written[0]!)![1]!;
    expect(connections[1]!.written[0]).toContain(`users ${token}`);
    expect(connections[1]!.written[0]).not.toMatch(/__[A-Z]+__/);
    await says("off\n");
    expect(connections[0]!.stdin.writable).toBe(false);
    expect(said.at(-1)).toEqual({ udid: UDID, state: "off", isShut: true, why: FINISHED });
    await wait(2 * FIVE);
    expect(connections).toHaveLength(2);
  });

  it("starts_the_count_again_when_claude_or_the_owners_hand_is_back", async () => {
    run("simulator_show");
    begin();
    run("simulator_finish", { isFinished: true });
    await wait(FIVE - 1);
    run("simulator_finish", { isFinished: false });
    await wait(FIVE);
    run("simulator_finish", { isFinished: true });
    await wait(FIVE - 1);
    run("simulator_order", { order: { do: "button", button: 1, down: true } });
    await wait(FIVE - 1);
    expect(connections).toHaveLength(1);
    await wait(1);
    expect(connections).toHaveLength(2);
  });

  it("stays_on_while_somebody_else_uses_it_and_is_asked_about_again", async () => {
    run("simulator_show");
    begin();
    run("simulator_finish", { isFinished: true });
    await wait(FIVE);
    await says("used\n");
    expect(connections[0]!.stdin.writable).toBe(true);
    await wait(FIVE);
    expect(connections).toHaveLength(3);
    await says("off\n");
    expect(connections[0]!.stdin.writable).toBe(false);
  });

  it("says_so_too_when_its_connection_ends_before_the_mac_has_answered", async () => {
    run("simulator_show");
    begin();
    run("simulator_finish", { isFinished: true });
    await wait(FIVE);
    connections[0]!.emit("close", 0);
    expect(said.at(-1)).toEqual({ udid: UDID, state: "off", why: FINISHED });
    await says("off\n");
    expect(said.at(-1)).toEqual({ udid: UDID, state: "off", isShut: true, why: FINISHED });
    await wait(2 * FIVE);
    expect(connections).toHaveLength(2);
  });

  it("outlives_its_tab_until_then_but_goes_with_the_tab_before_claude_is_done", async () => {
    run("simulator_show");
    begin();
    run("simulator_finish", { isFinished: true });
    run("simulator_leave");
    expect(connections[0]!.stdin.writable).toBe(true);
    run("simulator_finish", { isFinished: false });
    run("simulator_leave");
    expect(connections[0]!.stdin.writable).toBe(false);
  });

  it("without_a_tab_is_asked_about_once_when_the_mac_is_gone", async () => {
    run("simulator_finish", { isFinished: true });
    await wait(FIVE);
    expect(connections).toHaveLength(1);
    await says("", 255);
    await wait(2 * FIVE);
    expect(connections).toHaveLength(1);
    expect(said).toEqual([]);
  });
});

it("lists_only_the_simulators_of_ios", () => {
  const device = { udid: UDID, name: "iPad", state: "Booted", deviceTypeIdentifier: "com.apple.CoreSimulator.SimDeviceType.iPad-mini" };
  const devices = { "com.apple.CoreSimulator.SimRuntime.iOS-27-2": [device], "com.apple.CoreSimulator.SimRuntime.watchOS-13-0": [device] };
  expect(listed(JSON.stringify({ devices }))).toEqual([{ udid: UDID, name: "iPad", system: "iOS 27.2", pad: true, on: true }]);
});
