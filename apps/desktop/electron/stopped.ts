/** What the window shows in place of an interface that ends each time it starts. Its link is the way back. */
export const STOPPED = "/stopped";

export const stoppedPage = `<!doctype html>
<html lang="en">
<title>Feresa</title>
<style>
  body { margin: 0; height: 100vh; display: grid; place-content: center; justify-items: center; gap: 8px; background: #131313; color: #ededed; font: 14px/1.5 Geist, "Segoe UI", system-ui, sans-serif; text-align: center; cursor: default; user-select: none; -webkit-app-region: drag }
  h1 { margin: 0; font-size: 16px; font-weight: 600 }
  p { margin: 0 0 12px; color: #a0a0a0 }
  a { padding: 6px 14px; border: 1px solid #4a4a4a; border-radius: 8px; background: #333; color: inherit; text-decoration: none; -webkit-app-region: no-drag }
  a:hover { background: #3d3d3d }
  a:focus-visible { outline: 2px solid #c2e4ff; outline-offset: 2px }
</style>
<main style="display: contents">
  <h1>Feresa’s window stopped working twice in a row</h1>
  <p>Your agents and terminals go on without it.</p>
  <a href="/" draggable="false">Open it again</a>
</main>
</html>`;
