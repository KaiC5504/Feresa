import { connect, createServer, type Socket } from "node:net";
import { afterEach, expect, test, vi } from "vitest";
import { Life } from "../life";
import { Line } from "./line";

let ends: (() => void)[] = [];
afterEach(() => {
  for (const end of ends.splice(0)) end();
});

async function pair(hears: (name: string, args: never) => unknown, answers: (name: string, args: never) => unknown = () => {}) {
  const server = createServer();
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as { port: number };
  const other = new Promise<Socket>((resolve) => server.once("connection", resolve));
  const own = connect(port, "127.0.0.1");
  ends.push(() => (own.destroy(), server.close()));
  return { one: new Line(own, new Life(), answers), socket: await other, other: new Line(await other, new Life(), hears) };
}

test("each hears the other, and an answer or a refusal comes back to who asked", async () => {
  const heard: unknown[] = [];
  const { one, other } = await pair(
    (name, args) => {
      if (name === "sum") return (args as number[]).reduce((sum, value) => sum + value);
      if (name === "fails") throw new Error("Not now.");
      heard.push([name, args]);
    },
    () => "back",
  );
  const asked = [one.ask("sum", [1, 2]), one.ask("sum", [3, 4]), other.ask("anything")];
  expect(one.isSettled).toBe(false);
  expect(await Promise.all(asked)).toEqual([3, 7, "back"]);
  await expect(one.ask("fails")).rejects.toThrow("Not now.");
  one.tell("told", { text: "two\nlines, é 界" });
  await vi.waitFor(() => expect(heard).toEqual([["told", { text: "two\nlines, é 界" }]]));
  expect(one.isSettled).toBe(true);
});

test("a message in pieces is read once it is whole, and is not settled before", async () => {
  const heard = vi.fn();
  const { socket, one } = await pair(() => {}, heard);
  const [half, rest] = ['{"name":"mo', 've","args":1}\n{"name":"next"}\n'];
  socket.write(half);
  await vi.waitFor(() => expect(one.isSettled).toBe(false));
  expect(heard).not.toHaveBeenCalled();
  socket.write(rest);
  await vi.waitFor(() => expect(heard.mock.calls).toEqual([["move", 1], ["next", undefined]]));
  expect(one.isSettled).toBe(true);
});

test("what waits for an answer fails when the other one goes", async () => {
  const { one, socket } = await pair(() => new Promise(() => {}));
  const asked = one.ask("never");
  socket.destroy();
  await expect(asked).rejects.toThrow("has closed");
  await one.closed;
  await expect(one.ask("again")).rejects.toThrow("has closed");
});
