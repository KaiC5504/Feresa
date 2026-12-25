const PROGRAM = "app.feresa.cookies";

const says = document.getElementById("says");
const shown = (count) => count.toLocaleString("en-US");

function tell({ copied, refused }) {
  document.getElementById("track").hidden = true;
  if (copied === undefined) {
    says.textContent = refused;
    return;
  }
  const { came, missed } = copied;
  const number = document.createElement("b");
  number.textContent = shown(came);
  const rest = missed === 0 ? "" : ` ${shown(missed)} did not come over.`;
  says.replaceChildren(number, `${came === 1 ? "cookie is" : "cookies are"} in Feresa now.${rest}`);
  document.getElementById("note").hidden = false;
}

async function copy() {
  // The empty key asks for the cookies of sites inside other sites as well.
  const cookies = await chrome.cookies.getAll({ partitionKey: {} });
  return chrome.runtime.sendNativeMessage(PROGRAM, { cookies });
}

// Any program can have Chrome show this page in a tab; only the owner's press opens it as the button's own window.
const isPressed = chrome.extension.getViews({ type: "popup" }).includes(window);

if (!isPressed) tell({ refused: "Press Feresa's logo in Chrome's toolbar to copy your cookies." });
else copy().then(tell, () => tell({ refused: "Chrome could not reach Feresa. In Feresa, open a browser page and pick Cookies from Chrome in its menu, then press again." }));
