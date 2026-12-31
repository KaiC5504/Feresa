import { execFileSync } from "node:child_process";
import { join } from "node:path";
import { expect, it } from "vitest";
import finishing from "../../electron/simulator/finish.sh?raw";
import users from "../../electron/simulator/users.sh?raw";

const UDID = "E1A58D0D-BC1A-46B6-B3F7-189DCEE2E01E";
// A bare `bash` can be the one of Windows' own Linux.
const bash = process.platform === "win32" ? join(execFileSync("git", ["--exec-path"]).toString().trim(), "../../../bin/bash.exe") : "bash";

/** What the Mac answers, and does, with these processes running beside the simulator and its apps. */
function finish(...processes: string[]) {
  const all = [
    "1 0 /sbin/launchd",
    `50 1 launchd_sim /Users/me/Library/Developer/CoreSimulator/Devices/${UDID}/data/var/run/launchd_bootstrap.plist`,
    `51 50 /Users/me/Library/Developer/CoreSimulator/Devices/${UDID}/data/Containers/App`,
    "60 1 sshd-session: me@notty",
    "61 60 bash -s",
    `62 61 simulator-mine ${UDID} 1600`,
    "70 1 sshd-session: me@notty",
    ...processes,
  ];
  const mac = `ps() { cat <<'ALL'\n${all.join("\n")}\nALL\n}\nxcrun() { [ "$2" = list ] && echo "    iPhone (${UDID}) (Booted) " || echo "did $*"; }\n`;
  const script = finishing.replace("__USERS__", () => users).replaceAll("__UDID__", UDID).replaceAll("__TOKEN__", "mine");
  const input = (mac + script).replaceAll("\r", "").replace(">&2", "");
  return execFileSync(bash, ["-s"], { input, env: { ...process.env, HOME: "/nowhere" } }).toString().trim().split("\n");
}

it("is_shut_down_when_only_this_feresa_is_on_it", () => {
  expect(finish()).toEqual([`did simctl shutdown ${UDID}`, "off"]);
  expect(finish("71 70 xcrun simctl io 4391FFF4-E1FA-41EE-821F-DB0AFF90DD29 screenshot a.png")).toEqual([`did simctl shutdown ${UDID}`, "off"]);
});

it("stays_on_while_another_feresa_or_a_command_is_on_it", () => {
  expect(finish(`71 70 simulator-other ${UDID} 1600`)).toEqual(["used"]);
  expect(finish(`71 70 xcrun simctl launch ${UDID} com.example`)).toEqual(["used"]);
  expect(finish("71 70 xcrun simctl io booted screenshot a.png")).toEqual(["used"]);
});
