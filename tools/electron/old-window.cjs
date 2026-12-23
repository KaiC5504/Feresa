// Writes what the window before Electron left in its browser's folder, for the check that it is brought over:
// electron old-window.cjs, with LEFT = { profile, address, script } (Electron ends at once when an address is an argument).
const { app, BrowserWindow, protocol, session } = require("electron");

const { profile, address, script } = JSON.parse(process.env.LEFT);
app.setPath("userData", profile);
void app.whenReady().then(async () => {
  const { hostname } = new URL(address);
  // The interface came from the program itself, under a name no server has.
  if (hostname === "tauri.localhost") protocol.handle("http", () => new Response("<!doctype html>", { headers: { "content-type": "text/html" } }));
  const window = new BrowserWindow({ show: false });
  await window.loadURL(address);
  await window.webContents.executeJavaScript(script);
  session.defaultSession.flushStorageData();
  window.destroy();
  app.quit();
});
