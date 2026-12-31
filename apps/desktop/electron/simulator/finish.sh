# Sent to the Mac's `mac-run plain`. Shuts down a simulator that Claude has finished with, whoever started it, and says
# "off"; or says "used" when a command or another device's Feresa still works with it. This Feresa's own connection to
# it, which has the token in its name, is no use.
{
__USERS__
if [[ $(users __TOKEN__) == *":__UDID__"* ]]; then
  echo used
  exit 0
fi
rm -f ~/.mac-dev/feresa/simulator/started/__UDID__
[[ $(xcrun simctl list devices) != *"(__UDID__) (Booted)"* ]] || xcrun simctl shutdown __UDID__ >&2 || exit 1
echo off
}
