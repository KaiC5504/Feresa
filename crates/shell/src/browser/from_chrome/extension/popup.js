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

copy().then(tell, () => tell({ refused: "Chrome could not reach Feresa. In Feresa, open a browser page and pick Cookies from Chrome in its menu, then press again." }));
