// Pages with a quiet tone, and how loud Windows plays what a window under test sends it.

import { createServer } from "node:http";
import { freePort, ps } from "../e2e-lib.mjs";
import { fail, tree } from "./app.mjs";

/** At -60 dB nobody hears it, and Windows still measures it. */
export const LOUD = 0.001;
const COM = `using System; using System.Collections.Generic; using System.Runtime.InteropServices;
[ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")] class Devices {}
[ComImport, InterfaceType(1), Guid("A95664D2-9614-4F35-A746-DE8DB63617E6")] interface IDevices { int a(); [PreserveSig] int Default(int flow, int role, out IDevice device); }
[ComImport, InterfaceType(1), Guid("D666063F-1587-4E43-81F1-B948E807363F")] interface IDevice { [PreserveSig] int Activate(ref Guid of, int context, IntPtr with, [MarshalAs(UnmanagedType.IUnknown)] out object made); }
[ComImport, InterfaceType(1), Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F")] interface IManager { int a(); int b(); [PreserveSig] int All(out ISessions all); }
[ComImport, InterfaceType(1), Guid("E2F5BB11-0570-40CA-ACDD-3AA01277DEE8")] interface ISessions { [PreserveSig] int Count(out int count); [PreserveSig] int At(int i, out ISession one); }
[ComImport, InterfaceType(1), Guid("BFB7FF88-7239-4FC9-8FA2-07C950BE9C6D")] interface ISession { int a(); int b(); int c(); int d(); int e(); int f(); int g(); int h(); int i(); int j(); int k(); [PreserveSig] int Process(out int pid); }
[ComImport, InterfaceType(1), Guid("C02216F6-8C67-4B5B-9D00-D008E73E0064")] interface IMeter { [PreserveSig] int Peak(out float peak); }
public static class Meter { public static float Of(int[] pids) {
  IDevice device; ((IDevices)(object)new Devices()).Default(0, 1, out device); if (device == null) return -1;
  var id = new Guid("77AA99A0-1BD6-484F-8BC7-2C654C9A9B6F"); object manager; device.Activate(ref id, 23, IntPtr.Zero, out manager);
  ISessions all; ((IManager)manager).All(out all); int count; all.Count(out count); float loudest = 0;
  for (int i = 0; i < count; i++) { ISession one; all.At(i, out one); int pid; one.Process(out pid); if (Array.IndexOf(pids, pid) < 0) continue; float peak; ((IMeter)one).Peak(out peak); loudest = Math.Max(loudest, peak); }
  return loudest; } }`;

/** The loudest of what this window sends to the speakers, over half a second. */
export function loudness(app) {
  const pids = tree(app.window.pid).map(({ pid }) => pid).join(",");
  const told = ps(`Add-Type -TypeDefinition @'\n${COM}\n'@\n$most = 0.0; 1..12 | ForEach-Object { $most = [Math]::Max($most, [Meter]::Of(@(${pids}))); Start-Sleep -Milliseconds 40 }; $most.ToString([Globalization.CultureInfo]::InvariantCulture)`);
  if (Number(told) < 0) fail("this computer has nothing to play sound on");
  return Number(told);
}

/** So many seeks leave no room in Chromium's log for what the player did at first. */
const near = `<!doctype html><title>Near</title><div></div><script>
  const one = globalThis.one = new Audio("/file.wav");
  one.loop = true;
  let seeks = 0;
  one.onseeked = () => ++seeks < 300 && (one.currentTime = seeks % 5);
  if (window === top) document.querySelector("div").attachShadow({ mode: "open" }).append(one);
  one.play().then(() => one.onseeked());
  globalThis.isReady = () => seeks >= 300;
</script>`;
/** Players that their document knows nothing of, each beside a paused one, and with `more` one of its own and Web Audio too. */
const players = (more) => `<!doctype html><title>Loose</title><div></div><div></div><iframe allow=autoplay src="/near"></iframe><script>
  const all = {};
  const player = (name) => {
    const one = all[name] = new Audio("/file.wav");
    one.loop = true;
    one.play();
    return one;
  };
  const [open, closed] = document.querySelectorAll("div");
  player("loose"), player("looseIdle");
  open.attachShadow({ mode: "open" }).append(player("open"), player("openIdle"));
  closed.attachShadow({ mode: "closed" }).append(player("closed"), player("closedIdle"));
  if (${more}) {
    document.body.append(player("own"), player("ownIdle"));
    for (const name of ["web", "webIdle"]) {
      const c = all[name] = new AudioContext(), o = c.createOscillator();
      c.volume = c.createGain();
      o.connect(c.volume).connect(c.destination);
      o.start();
    }
  }
  const pause = (one) => (one.pause ? one.pause() : one.suspend());
  const isPaused = (one) => one.paused ?? one.state === "suspended";
  // What Chromium is to stop has to play first.
  setTimeout(() => { all.near = document.querySelector("iframe").contentWindow.one; for (const name in all) if (name.endsWith("Idle")) pause(all[name]); solo("loose"); globalThis.isReady = true; }, 1_000);
  globalThis.all = all;
  globalThis.playing = () => Object.keys(all).filter((name) => !isPaused(all[name])).join();
  globalThis.solo = (only) => { for (const name in all) all[name].volume.gain ? (all[name].volume.gain.value = name === only ? ${LOUD} : 0) : (all[name].muted = name !== only); };
  solo("loose");
  setInterval(() => fetch("/tick"), 200);
</script>`;

/** What the page of that title plays, in a frame of another site, which no volume of the page itself would reach. Any other plays Web Audio. `Late` comes only once `sendLate` is called. */
const FRAMES = { First: "file", Asleep: "asleep" };

export async function site() {
  const port = await freePort();
  const tone = `<!doctype html><script>const c = globalThis.c = new AudioContext(), o = c.createOscillator(), g = c.createGain(); g.gain.value = ${LOUD}; o.connect(g).connect(c.destination); o.start()</script>`;
  const length = 8000 * 10;
  const file = Buffer.alloc(44 + length * 2);
  file.write("RIFF"), file.writeUInt32LE(36 + length * 2, 4), file.write("WAVEfmt ", 8), file.writeUInt32LE(16, 16), file.writeUInt16LE(1, 20), file.writeUInt16LE(1, 22);
  file.writeUInt32LE(8000, 24), file.writeUInt32LE(16000, 28), file.writeUInt16LE(2, 32), file.writeUInt16LE(16, 34), file.write("data", 36), file.writeUInt32LE(length * 2, 40);
  for (let i = 0; i < length; i++) file.writeInt16LE(Math.round(LOUD * 32767 * Math.sin(i / 3)), 44 + i * 2);
  let ticks = 0;
  let sendLate;
  const late = new Promise((resolve) => (sendLate = resolve));
  const server = createServer(async ({ url, headers }, answer) => {
    const name = url.slice(1);
    if (name === "file.wav") {
      // Without ranges Chromium can only play it from its start.
      const from = Number(/^bytes=(\d+)-/.exec(headers.range ?? "")?.[1] ?? 0);
      const ranges = { "accept-ranges": "bytes", "content-range": `bytes ${from}-${file.length - 1}/${file.length}` };
      return answer.writeHead(206, { ...ranges, "content-type": "audio/wav", "content-length": file.length - from }).end(file.subarray(from));
    }
    if (name === "tick") return ticks++, answer.end();
    if (name === "file") return answer.writeHead(200, { "content-type": "text/html" }).end(`<!doctype html><audio autoplay loop src="/file.wav"></audio><script>setInterval(() => fetch("/tick"), 200)</script>`);
    if (name === "near") return answer.writeHead(200, { "content-type": "text/html" }).end(near);
    if (name === "loose" || name === "asleep") return answer.writeHead(200, { "content-type": "text/html" }).end(players(name === "asleep"));
    if (name === "Late") await late;
    answer.writeHead(200, { "content-type": "text/html" }).end(name === "tone" ? tone : `<!doctype html><title>${name}</title><iframe allow=autoplay src="http://localhost:${port}/${FRAMES[name] ?? "tone"}"></iframe>`);
  });
  await new Promise((done) => server.listen(port, "127.0.0.1", done));
  return { port, sendLate, ticks: () => ticks, close: () => (server.closeAllConnections(), server.close()) };
}
