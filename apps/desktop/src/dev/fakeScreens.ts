import type { ScreenAsk } from "../protocol/ScreenAsk";
import type { ScreenTold } from "../protocol/ScreenTold";
import type { ScreenShell } from "../screen/shell";

type Way = "shows" | "not_set_up" | "away" | "update";
const CLOSES: Record<Exclude<Way, "shows">, [number, string]> = {
  away: [4000, "It did not answer. It may be asleep or without a network."],
  update: [4001, "The Feresa on it is older than this one."],
  not_set_up: [4002, ""],
};
const SET_UP = 4003;
const SETS_UP_IN = 1_500;
const HEAD = 6;
const ARROW =
  "iVBORw0KGgoAAAANSUhEUgAAAAwAAAATCAYAAACk9eypAAAAVklEQVR42q3SQQrAIAxE0bn/pb90IUgakwn4wU2bV7AqSWgYU8TXBLFzEWcOItYhsirErRuiKkN0RYTTibqhuP7nYG96f8UC4WX9l5KHLXh7KUdXPw4vP3pDywfsU6kAAAAASUVORK5CYII=";

/** One connection to a computer that is not there: it answers as `crates/protocol/src/screen.rs` says. */
class FakeSocket extends EventTarget {
  readyState: number = WebSocket.CONNECTING;
  binaryType = "arraybuffer";

  constructor(private readonly heard: (ask: ScreenAsk) => void) {
    super();
    setTimeout(() => {
      if (this.readyState !== WebSocket.CONNECTING) return;
      this.readyState = WebSocket.OPEN;
      this.dispatchEvent(new Event("open"));
    }, 0);
  }

  send(text: string) {
    this.heard(JSON.parse(text) as ScreenAsk);
  }

  tell(told: ScreenTold | ArrayBuffer) {
    const data = told instanceof ArrayBuffer ? told : JSON.stringify(told);
    if (this.readyState === WebSocket.OPEN) this.dispatchEvent(new MessageEvent("message", { data }));
  }

  close(code = 1005, reason = "") {
    if (this.readyState === WebSocket.CLOSED) return;
    this.readyState = WebSocket.CLOSED;
    this.dispatchEvent(new CloseEvent("close", { code, reason }));
  }
}

/** A desktop with a window that moves, so that every picture differs. */
function drawDesktop(on: OffscreenCanvasRenderingContext2D, width: number, height: number, at: number) {
  const sky = on.createLinearGradient(0, 0, width, height);
  sky.addColorStop(0, "#16324a");
  sky.addColorStop(0.55, "#0d1b2a");
  sky.addColorStop(1, "#241a35");
  on.fillStyle = sky;
  on.fillRect(0, 0, width, height);
  const unit = height / 100;
  const x = width * (0.3 + 0.2 * Math.sin(at / 40));
  on.fillStyle = "#1e1e1e";
  on.fillRect(x, 18 * unit, 70 * unit, 50 * unit);
  on.fillStyle = "#3a3a3a";
  on.fillRect(x, 18 * unit, 70 * unit, 4 * unit);
  on.fillStyle = "#eeeeee";
  on.font = `${2.2 * unit}px sans-serif`;
  on.fillText(`Picture ${at}`, x + 3 * unit, 28 * unit);
  for (let line = 0; line < 12; line++) on.fillRect(x + 3 * unit, (32 + line * 2.6) * unit, (20 + ((line * 17) % 40)) * unit, 0.5 * unit);
  on.fillStyle = "#101418";
  on.fillRect(0, height - 5 * unit, width, 5 * unit);
  on.fillStyle = "#4cc2ff";
  for (let icon = 0; icon < 7; icon++) on.fillRect(width / 2 + (icon - 3.5) * 5 * unit, height - 4 * unit, 3 * unit, 3 * unit);
}

/** Films the desktop in H.264, as the laptop does. */
function film(socket: FakeSocket, { width, height, hz }: { width: number; height: number; hz: number }) {
  const canvas = new OffscreenCanvas(width, height);
  const on = canvas.getContext("2d")!;
  let seq = 0;
  const encoder = new VideoEncoder({
    output(chunk) {
      const data = new ArrayBuffer(HEAD + chunk.byteLength);
      const head = new DataView(data);
      head.setUint8(0, 1);
      head.setUint8(1, chunk.type === "key" ? 1 : 0);
      head.setUint32(2, chunk.timestamp, true);
      chunk.copyTo(new Uint8Array(data, HEAD));
      socket.tell(data);
    },
    error: (error) => console.warn("the fake screen cannot be filmed", error),
  });
  encoder.configure({
    codec: "avc1.640034",
    width,
    height,
    framerate: hz,
    bitrate: 30_000_000,
    latencyMode: "realtime",
    avc: { format: "annexb" },
  });
  let every: ReturnType<typeof setInterval> | undefined;
  let wantsKey = true;
  const take = () => {
    if (encoder.state !== "configured" || encoder.encodeQueueSize > 2) return;
    drawDesktop(on, width, height, seq);
    const frame = new VideoFrame(canvas, { timestamp: seq++ });
    encoder.encode(frame, { keyFrame: wantsKey });
    wantsKey = false;
    frame.close();
  };
  return {
    key: () => (wantsKey = true),
    watch(on: boolean) {
      clearInterval(every);
      if (on) every = setInterval(take, 1000 / hz);
    },
    end() {
      clearInterval(every);
      if (encoder.state !== "closed") encoder.close();
    },
  };
}

/** The screens of computers that are not there. `way` is what the next connection meets, and `asks` what was asked of them. */
export function createFakeScreens() {
  const asks: ScreenAsk[] = [];
  let socket: FakeSocket | undefined;
  const fake = {
    way: "shows" as Way,
    asks,
    saved: [] as { name: string; bytes: number }[],
    tell: (told: ScreenTold) => socket?.tell(told),
    /** 20 ms of sound that nobody can hear. */
    hush() {
      const data = new Uint8Array(1 + 960 * 4);
      data[0] = 2;
      socket?.tell(data.buffer);
    },
    drop: (code?: number, reason?: string) => socket?.close(code, reason),
    async connect(path: string): Promise<WebSocket> {
      let filmed: ReturnType<typeof film> | undefined;
      const mine: FakeSocket = new FakeSocket((ask) => {
        asks.push(ask);
        if (fake.way !== "shows") return;
        if (ask.ask === "start") {
          mine.tell({ told: "ready", width: ask.width, height: ask.height, hz: ask.hz, own_screen: ask.own_screen });
          mine.tell({ told: "guarded", on: false });
          mine.tell({ told: "pointer", png: ARROW, x: 0, y: 0 });
          filmed = film(mine, ask);
        } else if (ask.ask === "watch") filmed?.watch(ask.on);
        else if (ask.ask === "key_frame") filmed?.key();
      });
      socket = mine;
      mine.addEventListener("close", () => filmed?.end());
      if (path.endsWith("/setup")) {
        setTimeout(() => {
          fake.way = "shows";
          mine.close(SET_UP);
        }, SETS_UP_IN);
      } else if (fake.way !== "shows") {
        const [code, reason] = CLOSES[fake.way];
        setTimeout(() => mine.close(code, reason), 50);
      }
      return mine as unknown as WebSocket;
    },
    async save(name: string, png: Uint8Array) {
      fake.saved.push({ name, bytes: png.length });
      return `${name}.png`;
    },
    copied: async () => undefined,
    onSeen(handler: (seen: boolean) => void) {
      handler(true);
      return () => {};
    },
  } satisfies ScreenShell & Record<string, unknown>;
  return fake;
}

export type FakeScreens = ReturnType<typeof createFakeScreens>;
