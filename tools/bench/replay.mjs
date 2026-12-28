// Answers Claude Code in the model's place, so that every app waits for the same words and no tokens are spent.
//
// What the last thing the owner said asks for:
//   mark <word>        the word at once
//   stream <seconds>   lines of text at 80 tokens a second
// Anything else, a side question of Claude Code's own included, is answered "ok".

import { randomUUID } from "node:crypto";
import { createServer } from "node:http";

const WORDS = "the core keeps what each chat said and the window draws only the lines that are on the screen right now ".split(" ").filter(Boolean);
const EVERY_MS = 50;
const PER_STEP = 4;

function lastSaid(body) {
  const said = (body.messages ?? []).findLast(({ role }) => role === "user")?.content ?? "";
  const text = typeof said === "string" ? said : said.filter(({ type }) => type === "text").map(({ text }) => text).join("\n");
  // What Claude Code would suggest to say next is asked with the whole chat, tools and all.
  if (text.includes("Reply with ONLY the suggestion")) return "suggest";
  return text.match(/\b(mark \S+|stream \d+)/g)?.at(-1) ?? "";
}

/** The least that fits a schema: an app that asks for a title in a set form asks again until it gets one. */
function fits({ type, properties = {}, required = [], enum: one }) {
  if (one) return one[0];
  if (type === "object") return Object.fromEntries(required.map((name) => [name, fits(properties[name] ?? {})]));
  return { array: [], boolean: false, number: 0, integer: 0 }[type] ?? "ok";
}

export class Replay {
  /** Each request with when it came, when its answer ended and whether it was cut. */
  requests = [];
  #open = new Set();

  static async open(port = 0) {
    const replay = new Replay();
    await replay.listen(port);
    return replay;
  }

  async listen(port) {
    this.server = createServer((request, response) => this.#answer(request, response).catch(() => response.destroy()));
    this.server.on("connection", (socket) => {
      this.#open.add(socket);
      socket.on("close", () => this.#open.delete(socket));
    });
    await new Promise((done, fail) => this.server.once("error", fail).listen(port, "127.0.0.1", done));
    this.port = this.server.address().port;
    this.address = `http://127.0.0.1:${this.port}`;
  }

  /** As a network that is gone: what runs breaks off and nothing new connects. */
  async cut() {
    const closed = new Promise((done) => this.server.close(done));
    for (const socket of this.#open) socket.destroy();
    await closed;
  }

  restore() {
    return this.listen(this.port);
  }

  async #answer(request, response) {
    const at = performance.timeOrigin + performance.now();
    let text = "";
    for await (const chunk of request) text += chunk;
    if (request.method !== "POST" || !request.url.startsWith("/v1/messages")) {
      response.writeHead(request.method === "HEAD" || request.method === "GET" ? 200 : 404, { "content-type": "application/json" }).end("{}");
      return;
    }
    const body = JSON.parse(text);
    if (request.url.includes("count_tokens")) {
      response.writeHead(200, { "content-type": "application/json" }).end('{"input_tokens":1000}');
      return;
    }
    // A side question (a title, a summary) has no tools; it must not run for as long as the chat it is about.
    const form = body.tools?.find(({ name }) => name === "StructuredOutput");
    const asked = lastSaid(body);
    const isChat = (body.tools?.length ?? 0) > 0 && !form && asked !== "suggest";
    const said = isChat ? asked : "";
    const seen = { at, said, isChat, model: body.model, marks: text.match(/mark [A-Z]+\d+/g) ?? [] };
    this.requests.push(seen);
    const [what, amount] = said.split(" ");
    const words = what === "mark" ? [amount] : what === "stream" ? undefined : [asked === "suggest" ? "" : "ok"];
    const usage = { input_tokens: 1000, output_tokens: 1, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 };
    // Orca tells answers apart by this, also those of an earlier run.
    const id = `msg_${randomUUID().replaceAll("-", "")}`;
    if (!body.stream) {
      response.writeHead(200, { "content-type": "application/json" });
      response.end(JSON.stringify({ id, type: "message", role: "assistant", model: body.model, content: [{ type: "text", text: words?.[0] ?? "ok" }], stop_reason: "end_turn", stop_sequence: null, usage }));
      return;
    }
    const send = (type, more) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...more })}\n\n`);
    const say = (text) => send("content_block_delta", { index: 0, delta: { type: "text_delta", text } });
    response.writeHead(200, { "content-type": "text/event-stream", "cache-control": "no-cache" });
    response.on("close", () => (seen.ended = performance.timeOrigin + performance.now()));
    send("message_start", { message: { id, type: "message", role: "assistant", model: body.model, content: [], stop_reason: null, stop_sequence: null, usage } });
    if (form) {
      send("content_block_start", { index: 0, content_block: { type: "tool_use", id: `toolu_${id}`, name: form.name, input: {} } });
      send("content_block_delta", { index: 0, delta: { type: "input_json_delta", partial_json: JSON.stringify(fits(form.input_schema)) } });
      send("content_block_stop", { index: 0 });
      send("message_delta", { delta: { stop_reason: "tool_use", stop_sequence: null }, usage: { output_tokens: 10 } });
      send("message_stop", {});
      response.end();
      return;
    }
    send("content_block_start", { index: 0, content_block: { type: "text", text: "" } });
    if (words) say(words[0]);
    else {
      const began = performance.now();
      const until = began + Number(amount) * 1000;
      let steps = 0;
      for (let said = 0; performance.now() < until && !response.destroyed; ) {
        let step = "";
        for (let i = 0; i < PER_STEP; i++, said++) step += `${WORDS[said % WORDS.length]}${said % 14 === 13 ? ".\n\n" : " "}`;
        say(step);
        // By the clock, as Windows wakes a timer some 10 ms late.
        const next = began + ++steps * EVERY_MS;
        await new Promise((done) => setTimeout(done, Math.max(0, next - performance.now() - 8)));
      }
      say("\n\nSTREAMEND");
    }
    seen.isWhole = !response.destroyed;
    send("content_block_stop", { index: 0 });
    send("message_delta", { delta: { stop_reason: "end_turn", stop_sequence: null }, usage: { output_tokens: 100 } });
    send("message_stop", {});
    response.end();
  }
}
