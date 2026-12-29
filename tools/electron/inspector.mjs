// A line to the inspector of a page or a program under test.

/** Opens one to what a port lists. `heard` is told of what comes unasked, and with `failsAtEnd` what still waits fails when the line ends. */
export async function inspect({ webSocketDebuggerUrl }, { heard, failsAtEnd = false } = {}) {
  const line = new WebSocket(webSocketDebuggerUrl);
  await new Promise((onopen, onerror) => Object.assign(line, { onopen, onerror }));
  const waiting = new Map();
  line.onmessage = ({ data }) => {
    const told = JSON.parse(data);
    if (told.id === undefined) heard?.(told.method);
    waiting.get(told.id)?.(told);
  };
  if (failsAtEnd) line.onclose = () => waiting.forEach((answer) => answer({ error: { message: "the main program has ended" } }));
  let last = 0;
  const send = async (method, params = {}) => {
    const id = ++last;
    const answered = new Promise((done) => waiting.set(id, done));
    line.send(JSON.stringify({ id, method, params }));
    const { result, error } = await answered;
    waiting.delete(id);
    const why = error?.message ?? result.exceptionDetails?.exception?.description ?? result.exceptionDetails?.text;
    if (why !== undefined) throw new Error(why);
    return result;
  };
  const run = async (expression, more) =>
    (await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true, ...more })).result.value;
  return { send, run, close: () => line.close() };
}
