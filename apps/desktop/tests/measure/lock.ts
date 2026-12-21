import { createServer, type Server } from "node:net";

// Two runs of the measured checks at once (from two checkouts, or two agents) take the CPU from each
// other and miss timings neither would miss alone. A run holds this port while it lasts; the
// operating system lets it go if the run is killed.
const PORT = 47_391;
const MOST_MS = 20 * 60_000;

function take(): Promise<Server | undefined> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.once("error", (error: NodeJS.ErrnoException) => (error.code === "EADDRINUSE" ? resolve(undefined) : reject(error)));
    server.listen({ port: PORT, host: "127.0.0.1", exclusive: true }, () => resolve(server));
  });
}

export default async function setup() {
  const since = Date.now();
  let held = await take();
  if (held === undefined) console.log(`Another run of the measured checks holds port ${PORT}; waiting for it to finish.`);
  while (held === undefined) {
    if (Date.now() - since > MOST_MS)
      throw new Error(`Port ${PORT} was still taken after ${MOST_MS / 60_000} minutes: another run of the measured checks, or another program.`);
    await new Promise((resolve) => setTimeout(resolve, 1000));
    held = await take();
  }
  const server = held;
  return () => new Promise<void>((resolve) => server.close(() => resolve()));
}
