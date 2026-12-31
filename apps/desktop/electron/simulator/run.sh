# Sent to the Mac's `mac-run sim` ahead of the orders for the program, which reads on where bash stopped: so all of it
# is one command, read whole before any of it runs.
{
set -uo pipefail
dir=~/.mac-dev/feresa/simulator
program=$dir/simulator-__VERSION__
mine=$dir/started/__UDID__
export DEVELOPER_DIR=${DEVELOPER_DIR:-$(xcode-select -p)}
mkdir -p "$dir/started"
is() { [[ $(xcrun simctl list devices) == *"(__UDID__) ($1)"* ]]; }
if [ ! -x "$program" ]; then
  echo "step: making"
  tmp=$(mktemp -d)
  cat > "$tmp/simulator.m" <<'SOURCE'
__SOURCE__
SOURCE
  clang -fobjc-arc -O2 -framework Foundation -framework IOKit -framework IOSurface -framework VideoToolbox \
    -framework CoreMedia -framework CoreVideo "$tmp/simulator.m" -o "$tmp/simulator" 2>&1 || { rm -rf "$tmp"; exit 1; }
  rm -f "$dir"/simulator-*
  mv "$tmp/simulator" "$program"
  rm -rf "$tmp"
fi
while is "Shutting Down" || is Booting; do sleep 0.3; done
# The file says which connection started it. A later one takes that over, so an old one that ends late shuts nothing down.
if ! is Booted; then
  echo "step: starting"
  # Nothing may sound on the Mac. The microphone cannot play and the speakers cannot listen, so an app is told there is
  # no device; a device that does not exist would fall back to the real ones.
  cat > "$dir/no-sound.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>sim_output_device_uid</key><string>BuiltInMicrophoneDevice</string>
<key>sim_input_device_uid</key><string>BuiltInSpeakerDevice</string>
<key>useHostDefaultOutputDevice</key><false/>
<key>useHostDefaultInputDevice</key><false/>
</dict></plist>
PLIST
  export SIMCTL_CHILD_SIMULATOR_AUDIO_DEVICES_PLIST_PATH=$dir/no-sound.plist
  xcrun simctl boot __UDID__ 2>&1 || exit 1
  echo __TOKEN__ > "$mine"
elif [ -e "$mine" ]; then
  echo __TOKEN__ > "$mine"
fi
xcrun simctl bootstatus __UDID__ > /dev/null
# The name tells finish.sh whose it is.
(exec -a "simulator-__TOKEN__" "$program" __UDID__ __LONGEST__)
code=$?
# A command still works with it, and nobody is left to shut it down after that.
[ $code = 4 ] && rm -f "$mine" && exit 0
if [ "$(cat "$mine" 2>/dev/null)" = __TOKEN__ ] || { [ $code = 3 ] && [ ! -e "$mine" ]; }; then
  rm -f "$mine"
  xcrun simctl shutdown __UDID__ > /dev/null 2>&1
fi
exit $code
}
