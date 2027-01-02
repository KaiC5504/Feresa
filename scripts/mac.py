#!/usr/bin/env python3
"""Build the iPhone app on the Mac over `ssh mac`.

    mac.py sim [screen ...]   pictures of the debug app's made-up screens, into ios/build/ (all of them by default)
    mac.py sim --pair CODE    the debug app against a PC by the text of its code: pairs, allows the first command that
                              waits and opens its chat
    mac.py sim --chats [N]    opens long chats that arrive late N times each, and checks that they stand at their end
    mac.py sim --chats --only TEST
                              one of ChatCheck's tests
    mac.py sim --home [TEST]  goes through Home, a session and what waits, writes in a chat and a new session, and
                              films it (home.mp4)
    mac.py sim --live [TEST]  types, taps, drags and swipes in a session's terminal and browser
    mac.py sim --files        a picture from the PC goes into Photos, is opened, picked again and shared from Photos;
                              favourite folders stay, and the list is searched and cleared
    mac.py sim --video        a video from Photos is picked for a message, and one loses where it was filmed
    mac.py sim --pc-files CODE FOLDER
                              the debug app against a PC: a picture comes from it and goes back into its folder
    mac.py phone              the development app, installed on the iPhone. Ends with 75 when the iPhone or the Mac is
                              not there; the next run then installs what this one built
    mac.py build              the same without installing it
    mac.py stop               shut the simulator down

The working tree goes as it is, uncommitted files included. The Mac's side is the global mac-mini skill's.
"""

from __future__ import annotations

import argparse
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from contextlib import contextmanager
from pathlib import Path
from typing import NoReturn

ROOT = Path(__file__).resolve().parent.parent
HOME = ".mac-dev/feresa"
REMOTE = f"mac:{HOME}/Feresa.git"
APP_ID = "com.kaichuan.feresa.dev"
# The largest iPhone, and the smallest with its home button.
SIMULATOR = ("Feresa iPhone", "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro-Max")
SMALL = ("Feresa small iPhone", "com.apple.CoreSimulator.SimDeviceType.iPhone-SE-3rd-generation")
# Its pictures are worth having all the same.
CHECK_FAILED = 9
NOT_BUILT = 10
# What `lockf` ends with when another has the lock.
LOCKED = 75
# What tells Feresa that the iPhone or the Mac is not there now, and that it may try again later.
NOT_NOW = 75
# What `ssh` ends with when it has no connection, or loses it.
NO_SSH = 255
SCREENS = ["home", "calm", "working", "quiet", "bins", "remove", "away", "laptopoff", "nonotify", "waits",
           "chat", "folded", "browser", "taken", "terminal", "fullscreen", "changes", "diff", "sheet",
           "held", "heldhome", "heldwaits",
           "heldfine", "heldfinehome", "heldfinewaits", "helddont", "helddonthome", "helddontwaits",
           "heldunsure", "heldunsurehome", "heldunsurewaits", "heldfailed", "heldfailedhome", "heldfailedwaits",
           "question", "plan", "unsent", "cards", "proposals", "turns", "thinking", "compacting", "rewound", "rewind", "videos", "select",
           "files", "send", "sendgone", "nofiles", "filesaway", "filesoff", "folders", "devices", "nonotifydevices",
           "new", "issues", "pair", "joined", "share", "sharecopying", "shareunpaired"]

BUILD = r"""
set -euo pipefail
export CARGO_HOME="$TOOLS/cargo" RUSTUP_HOME="$TOOLS/rustup"
export PATH="$TOOLS/cargo/bin:$TOOLS/xcodegen-2.46.0/bin:$PATH"
HERE=~/.mac-dev/feresa
LOGS=$HERE/logs
mkdir -p "$LOGS"
cd "$HERE/Feresa"
git fetch -q origin build
git checkout -q -f --detach FETCH_HEAD
IPHONEOS_DEPLOYMENT_TARGET=26.0 nice -n 10 cargo build -q --release -p feresa-phone --lib --target "$RUST_TARGET"
lib=target/$RUST_TARGET/release/libferesa_phone.a
rm -rf ios/Generated
mkdir -p ios/Generated/Link ios/Generated/Module
nice -n 10 cargo run -q -p feresa-phone --features bindgen --bin uniffi-bindgen -- \
  --swift-sources --headers --modulemap --module-name FeresaPhoneFFI --modulemap-filename module.modulemap \
  "$lib" ios/Generated/Module > "$LOGS/bindgen.log" 2>&1 || { tail -5 "$LOGS/bindgen.log"; exit 1; }
mv ios/Generated/Module/*.swift ios/Generated/Link/
cd ios
xcodegen generate --quiet > "$LOGS/xcodegen.log" 2>&1 || { tail -5 "$LOGS/xcodegen.log"; exit 1; }

# The lines of a log that match, each once. A log can hold bytes that are no text, at which these programs stop.
said() {
  LC_ALL=C tr -d '\000' < "$2" | LC_ALL=C grep -aE "$1" | LC_ALL=C sort -u | LC_ALL=C sed "s|$PWD/||" | head -"$3" || true
}
# The same for a run that failed, or how its log ends when no line matches.
why() {
  local lines=$(said "$@")
  if [ -n "$lines" ]; then echo "$lines"; else tail -20 "$2"; fi
}

xbuild() {
  local config=$1 dest=$2; shift 2
  if ! nice -n 10 xcodebuild -project Feresa.xcodeproj -scheme Feresa -configuration "$config" \
      -destination "$dest" -derivedDataPath "$HERE/DerivedData" COMPILER_INDEX_STORE_ENABLE=NO "$@" build \
      > "$LOGS/xcodebuild.log" 2>&1; then
    why "error:|ld: |Undefined" "$LOGS/xcodebuild.log" 60
    echo "build failed"
    exit 1
  fi
  said "ios/(App|Live|Notify|Share|Shared)/.*warning:" "$LOGS/xcodebuild.log" 20
  echo "built"
}
"""

PHONE = r"""
for name in app live notify share; do
  [ -s "$HERE/profiles/$name.mobileprovision" ] \
    || { echo "no $name.mobileprovision in the project's profiles: make it first"; exit 1; }
done
# The decoded profiles list the team's devices; nothing of them outlives the run.
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The profile's own entitlements, with its wildcard keychain groups narrowed to the one group the app and the
# notification extension share the push key through.
entitlements() {
  security cms -D -i "$1" > "$tmp/profile.plist"
  plutil -extract Entitlements xml1 -o "$2" "$tmp/profile.plist"
  rm "$tmp/profile.plist"
  plutil -replace keychain-access-groups -json "[\"$TEAM_ID.__APP_ID__.shared\"]" "$2"
}
for name in app live notify share; do entitlements "$HERE/profiles/$name.mobileprovision" "$tmp/$name.plist"; done
# PlistBuddy, not plutil: plutil's key paths split dotted keys apart.
[ "$(/usr/libexec/PlistBuddy -c "Print :aps-environment" "$tmp/app.plist" 2>/dev/null || true)" = development ] \
  || { echo "the app's profile has no push: tick Push Notifications and make the profile again"; exit 1; }
build=$(date +%y%m%d%H%M)
rm -f "$HERE/signed"
xbuild Release generic/platform=iOS CODE_SIGNING_ALLOWED=NO DEVELOPMENT_TEAM= CURRENT_PROJECT_VERSION="$build"
app="$HERE/DerivedData/Build/Products/Release-iphoneos/Feresa.app"
: > "$LOGS/sign.log"
sign() { mac-sign "$@" >> "$LOGS/sign.log" 2>&1 || { tail -5 "$LOGS/sign.log"; exit 1; }; }
seal() { cp "$HERE/profiles/$1.mobileprovision" "$2/embedded.mobileprovision"; sign --entitlements "$tmp/$1.plist" "$2"; }
seal live "$app/PlugIns/FeresaLive.appex"
seal notify "$app/PlugIns/FeresaNotify.appex"
seal share "$app/PlugIns/FeresaShare.appex"
seal app "$app"
codesign --verify --deep --strict "$app" >> "$LOGS/sign.log" 2>&1 || { tail -5 "$LOGS/sign.log"; exit 1; }
echo "$tree $build" > "$HERE/signed"
echo "signed build $build"
"""

INSTALL = r"""
if ! xcrun devicectl device install app --device "$PHONE_UDID" "$app" > "$LOGS/install.log" 2>&1; then
  tail -5 "$LOGS/install.log" | LC_ALL=C sed "s/$PHONE_UDID/<iPhone>/g"
  # An app iOS turns down is as wrong the next time; anything else is an iPhone that did not answer.
  if grep -qaiE "ApplicationVerificationFailed|MIInstallerErrorDomain|provisioning profile|code signature" "$LOGS/install.log"; then
    rm -f "$HERE/signed"
    echo "the iPhone did not take build $build"
    exit 1
  fi
  echo "unlock the iPhone and keep it on the Mac's Wi-Fi"
  exit __NOT_NOW__
fi
echo "installed build $build"
"""

# What an earlier run built from the same files and could not install.
SIGNED = r"""
set -euo pipefail
HERE=~/.mac-dev/feresa
LOGS=$HERE/logs
app="$HERE/DerivedData/Build/Products/Release-iphoneos/Feresa.app"
read -r was build 2>/dev/null < "$HERE/signed" || exit __NOT_BUILT__
[ "$was" = "$tree" ] && codesign --verify --deep --strict "$app" 2>/dev/null || exit __NOT_BUILT__
[ -z "$(find "$HERE/profiles" -name '*.mobileprovision' -newer "$HERE/signed")" ] || exit __NOT_BUILT__
echo "build $build is ready"
"""

SIM = r"""
# simctl boots the device without Simulator.app, so nothing shows on the Mac's screen.
udid=$(xcrun simctl list devices available | sed -nE "s/^ *__SIMULATOR__ \(([0-9A-F-]+)\).*/\1/p" | head -1)
if [ -z "$udid" ]; then
  runtime=$(xcrun simctl list runtimes | sed -nE 's/^iOS .* - (com\.apple\.CoreSimulator\.SimRuntime\.iOS-[0-9-]+)$/\1/p' | tail -1)
  udid=$(xcrun simctl create "__SIMULATOR__" "__DEVICE__" "$runtime")
fi
xcrun simctl bootstatus "$udid" -b > /dev/null
xcrun simctl ui "$udid" content_size __TEXT_SIZE__
# It would stay hidden, as the Mac's own keyboard counts as one that is connected.
xcrun simctl spawn "$udid" defaults write com.apple.keyboard.preferences AutomaticMinimizationEnabled -bool false
xcrun simctl status_bar "$udid" override --time 9:41 --batteryLevel 100 --batteryState charged \
  --cellularBars 4 --wifiBars 3 > /dev/null 2>&1 || true
xbuild Debug "id=$udid" CODE_SIGNING_ALLOWED=NO
# What an earlier run paired with would show up among the made-up screens.
xcrun simctl uninstall "$udid" __APP_ID__ > /dev/null 2>&1 || true
xcrun simctl install "$udid" "$HERE/DerivedData/Build/Products/Debug-iphonesimulator/Feresa.app"
rm -rf "$HERE/shots"
mkdir -p "$HERE/shots"
shot() { xcrun simctl io "$udid" screenshot "$HERE/shots/$1.png" > /dev/null 2>&1; }
open_app() { xcrun simctl launch --terminate-running-process "$udid" __APP_ID__ "$@" > /dev/null; }
"""

PICTURES = r"""
small=$(mktemp -d)
trap 'rm -rf "$small"' EXIT
# A picture as the numbers of its 33 by 72 pixels, without the rows of the status bar.
shrink() {
  sips -s format bmp -z 72 33 "$1" --out "$small/one.bmp" > /dev/null 2>&1
  od -An -v -tu1 "$small/one.bmp" | tr -s ' ' '\n' | awk 'NF && ++n > 138 + 33 * 4 * 5 && n % 4 != 2' > "$2"
}
blank() { sort -n "$1" | awk 'NR == 1 { low = $1 } END { exit !($1 - low < 12) }'; }
# All but one number in a hundred: some marks never stop twinkling.
same() { [ -s "$2" ] && paste "$1" "$2" | awk '($1 - $2) ^ 2 > 144 { n++ } END { exit !(n * 100 <= NR) }'; }

xcrun simctl io "$udid" screenshot "$small/springboard.png" > /dev/null 2>&1
shrink "$small/springboard.png" "$small/springboard"
never=0
# How long the app takes to draw depends on what else the Mac does, so the picture is the first that shows the app and
# is like the one before it.
picture() {
  local name=$1 drawn=0
  : > "$small/last"
  open_app -Screen "$name"
  for _ in $(seq 60); do
    sleep 0.5
    shot "$name"
    shrink "$HERE/shots/$name.png" "$small/now"
    if blank "$small/now" || same "$small/now" "$small/springboard"; then continue; fi
    drawn=1
    if same "$small/now" "$small/last"; then return; fi
    mv "$small/now" "$small/last"
  done
  if [ $drawn = 1 ]; then echo "$name never came to rest"; else echo "$name stayed blank"; never=1; fi
}
"""

CHECK = r"""
check() {
  local name=$1 passed=$2
  if nice -n 10 xcodebuild -project Feresa.xcodeproj -scheme Feresa -destination "id=$udid" \
      -derivedDataPath "$HERE/DerivedData" -only-testing:"FeresaCheck/$name" CODE_SIGNING_ALLOWED=NO \
      COMPILER_INDEX_STORE_ENABLE=NO test > "$LOGS/check.log" 2>&1; then
    grep -aE "^(CHATS|HOME|FILES) " "$LOGS/check.log" || true
    echo "$passed"
  else
    grep -aE "^(CHATS|HOME|FILES) " "$LOGS/check.log" || true
    why "error:" "$LOGS/check.log" 20
    echo "the check failed"
    exit __CHECK_FAILED__
  fi
}
export TEST_RUNNER_SHOTS="$HERE/shots"
"""

PAIR = CHECK + r"""
xcrun simctl uninstall "$udid" __APP_ID__
export TEST_RUNNER_PAIR_CODE=__CODE__
check PairCheck "paired, allowed and followed"
"""

CHATS = CHECK + r"""
export TEST_RUNNER_ROUNDS=__ROUNDS__
: > "$HERE/shots/times.txt"
check ChatCheck__TEST__ "every chat held"
"""

HOME_PAGE = CHECK + r"""
xcrun simctl io "$udid" recordVideo --codec h264 --force "$HERE/shots/home.mp4" > /dev/null 2>&1 &
film=$!
trap 'kill -INT $film 2>/dev/null; wait $film || true' EXIT
check HomeCheck__TEST__ "Home, the chat and the new session held"
"""

LIVE = CHECK + r"""
check RulesCheck "the rules held"
check LiveCheck__TEST__ "the terminal and the browser held"
"""

FILES = CHECK + r"""
check FilesCheck "the picture went and came, and the favourites and the list held"
"""

VIDEO = CHECK + r"""
xcrun simctl io "$udid" recordVideo --codec h264 --force "$HERE/shots/picked.mov" > /dev/null 2>&1 &
film=$!
sleep 1
# The film holds only what changes on the screen.
open_app -Screen home
sleep 3
open_app -Screen files
sleep 2
kill -INT $film
wait $film || true
xcrun simctl addmedia "$udid" "$HERE/shots/picked.mov"
check PlaceCheck "a video loses where it was filmed"
check VideoCheck "a video was picked for a message"
"""

PC_FILES = CHECK + r"""
export TEST_RUNNER_PAIR_CODE=__CODE__
export TEST_RUNNER_PC_FOLDER=__FOLDER__
check PcFilesCheck "a picture came from the PC and went back"
"""

STOP = r"""
running=$(xcrun simctl list devices | sed -nE "s/^ *Feresa (small )?iPhone \(([0-9A-F-]+)\) \(Booted\).*/\2/p")
[ -n "$running" ] || echo "not running"
for udid in $running; do xcrun simctl shutdown "$udid" && echo "simulator shut down"; done
"""


def git(*args: str, env: dict[str, str] | None = None) -> str:
    return subprocess.run(["git", *args], cwd=ROOT, env=env, capture_output=True, text=True, check=True).stdout.strip()


@contextmanager
def turn() -> Iterator[None]:
    """Runs share one checkout and one simulator, so each waits for the one before it."""
    # `cat` ends with the connection, so a run that is killed lets go too.
    lock = f"mkdir -p {HOME} && exec lockf -s -k -t %s {HOME}/turn.lock sh -c 'echo mine; exec cat'"
    for wait in (0, 7200):
        ssh = ["ssh", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=15", "mac", lock % wait]
        held = subprocess.Popen(ssh, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        try:
            if held.stdout.readline().strip() == b"mine":
                yield
                return
        finally:
            held.stdin.close()
            code = held.wait()
        if code == NO_SSH:
            unreachable()
        if code != LOCKED:
            sys.exit(code or 1)
        print("another run has the Mac" + (", waiting for it" if wait == 0 else " for two hours now"), flush=True)
    sys.exit(LOCKED)


def push() -> str:
    """Sends the working tree as one commit with no history, and answers the tree's name."""
    with tempfile.TemporaryDirectory() as tmp:
        index = Path(tmp) / "index"
        shutil.copyfile(ROOT / git("rev-parse", "--git-path", "index"), index)
        env = {**os.environ, "GIT_INDEX_FILE": str(index)}
        git("add", "-A", env=env)
        tree = git("write-tree", env=env)
    commit = git("commit-tree", tree, "-m", "working tree")
    sent = subprocess.run(["git", "push", "-q", "--force", REMOTE, f"{commit}:refs/heads/build"], cwd=ROOT)
    if sent.returncode:
        must_on_mac("plain", "true")
        sys.exit(1)
    return tree


def on_mac(kind: str, script: str, simulator: tuple[str, str] = SIMULATOR) -> int:
    for name, value in {"__APP_ID__": APP_ID, "__SIMULATOR__": simulator[0], "__DEVICE__": simulator[1]}.items():
        script = script.replace(name, value)
    # Bytes, not text: on Windows a text pipe sends \r\n, and bash then reads `set -e\r`.
    # A Mac that falls asleep would otherwise hold the run up for hours.
    ssh = ["ssh", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=15", "mac", "~/.mac-dev/bin/mac-run", kind]
    return subprocess.run(ssh, input=script.encode()).returncode


def unreachable() -> NoReturn:
    print("the Mac cannot be reached: is it on and awake?")
    sys.exit(NOT_NOW)


def must_on_mac(kind: str, script: str) -> None:
    code = on_mac(kind, script)
    if code == NO_SSH:
        unreachable()
    if code:
        sys.exit(code)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    sim = commands.add_parser("sim")
    sim.add_argument("screens", nargs="*", metavar="screen", help=", ".join(SCREENS))
    sim.add_argument("--text-size", default="large", help="a simctl content size, such as accessibility-large")
    sim.add_argument("--small", action="store_true", help="on the smallest iPhone in place of the largest")
    sim.add_argument("--pair", metavar="CODE")
    sim.add_argument("--chats", metavar="N", type=int, nargs="?", const=5)
    sim.add_argument("--only", metavar="TEST", help="with --chats, only this one of ChatCheck's tests")
    sim.add_argument("--home", metavar="TEST", nargs="?", const="", help="only this one of HomeCheck's tests")
    sim.add_argument("--live", metavar="TEST", nargs="?", const="", help="only this one of LiveCheck's tests")
    sim.add_argument("--files", action="store_true")
    sim.add_argument("--video", action="store_true")
    sim.add_argument("--pc-files", metavar=("CODE", "FOLDER"), nargs=2)
    commands.add_parser("phone")
    commands.add_parser("build")
    commands.add_parser("stop")
    args = parser.parse_args()
    if args.command == "sim" and (unknown := set(args.screens) - set(SCREENS)):
        parser.error(f"no such screen: {', '.join(sorted(unknown))}")
    with turn():
        run(args)


def run(args: argparse.Namespace) -> None:
    if args.command == "stop":
        # Not "sim": the Mac refuses that on a low battery, when a simulator should go most of all.
        must_on_mac("plain", STOP)
        return
    if args.command in ("phone", "build"):
        # Refused on a low battery.
        if on_mac("build", "true"):
            print("the Mac builds nothing now: is it awake and plugged in?")
            sys.exit(NOT_NOW)
        tree = f"tree={push()}\n"
        install = INSTALL.replace("__NOT_NOW__", str(NOT_NOW)) if args.command == "phone" else ""
        if install:
            code = on_mac("build", tree + SIGNED.replace("__NOT_BUILT__", str(NOT_BUILT)) + install)
            if code == NO_SSH:
                unreachable()
            if code != NOT_BUILT:
                sys.exit(code)
        must_on_mac("build", tree + "RUST_TARGET=aarch64-apple-ios\n" + BUILD + PHONE + install)
        return
    # Asked before anything is sent, since a Mac may have the simulator switched off.
    must_on_mac("sim", "true")
    push()
    if args.pair:
        steps = PAIR.replace("__CODE__", shlex.quote(args.pair))
    elif args.chats:
        steps = CHATS.replace("__ROUNDS__", str(args.chats)).replace("__TEST__", f"/{args.only}" if args.only else "")
    elif args.home is not None:
        steps = HOME_PAGE.replace("__TEST__", f"/{args.home}" if args.home else "")
    elif args.live is not None:
        steps = LIVE.replace("__TEST__", f"/{args.live}" if args.live else "")
    elif args.pc_files:
        code, folder = map(shlex.quote, args.pc_files)
        steps = PC_FILES.replace("__CODE__", code).replace("__FOLDER__", folder)
    elif args.files:
        steps = FILES
    elif args.video:
        steps = VIDEO
    else:
        steps = PICTURES + "".join(f"picture {name}\n" for name in args.screens or SCREENS)
        steps += "[ $never = 0 ] || exit __CHECK_FAILED__\n"
    script = BUILD + SIM.replace("__TEXT_SIZE__", args.text_size) + steps
    script = script.replace("__CHECK_FAILED__", str(CHECK_FAILED))
    code = on_mac("sim", "RUST_TARGET=aarch64-apple-ios-sim\n" + script, SMALL if args.small else SIMULATOR)
    if code not in (0, CHECK_FAILED):
        sys.exit(code)
    shots = ROOT / "ios" / "build"
    shots.mkdir(exist_ok=True)
    subprocess.run(["scp", "-q", "-r", "-o", "BatchMode=yes", f"mac:{HOME}/shots/.", str(shots)], check=True)
    print(f"pictures in {shots}")
    sys.exit(code)


main()
