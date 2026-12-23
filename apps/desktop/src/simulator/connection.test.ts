import { EventEmitter } from "node:events";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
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
  return Object.assign(new EventEmitter(), { stdin, stdout: new EventEmitter(), stderr: new EventEmitter(), written });
}

let connections: ReturnType<typeof connection>[];
let said: unknown[];
let quit: () => void;
let run: (command: string) => unknown;

beforeEach(() => {
  vi.useFakeTimers();
  connections = [];
  said = [];
  spawn.mockImplementation(() => {
    connections.push(connection());
    return connections.at(-1);
  });
  const shell = {
    emit: (event: string, what: unknown) => event.endsWith("/state") && said.push(what),
    beforeExit: (work: () => void) => (quit = work),
    window: undefined,
  } as unknown as Shell;
  const { commands } = new Simulators(shell);
  run = (command) => commands[command]!({ udid: UDID } as never);
});
afterEach(() => vi.useRealTimers());

const begin = () => connections.at(-1)!.stdout.emit("data", Buffer.from("\0feresa\n"));
const orders = (i = 0) => connections[i]!.written.slice(1);

it("shutting_down_tells_the_mac_and_the_tab_even_before_the_picture", () => {
  run("simulator_show");
  run("simulator_shut");
  expect(orders()).toEqual(['{"do":"shut"}\n']);
  expect(connections[0]!.stdin.writable).toBe(false);
  expect(said.at(-1)).toEqual({ udid: UDID, state: "off" });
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

it("lists_only_the_simulators_of_ios", () => {
  const device = { udid: UDID, name: "iPad", state: "Booted", deviceTypeIdentifier: "com.apple.CoreSimulator.SimDeviceType.iPad-mini" };
  const devices = { "com.apple.CoreSimulator.SimRuntime.iOS-27-2": [device], "com.apple.CoreSimulator.SimRuntime.watchOS-13-0": [device] };
  expect(listed(JSON.stringify({ devices }))).toEqual([{ udid: UDID, name: "iPad", system: "iOS 27.2", pad: true, on: true }]);
});
