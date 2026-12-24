# Sent to the Mac's `mac-run plain`, which keeps the program for the next time.
{
set -uo pipefail
dir=~/.mac-dev/feresa/simulator
program=$dir/copy-__VERSION__
if [ ! -x "$program" ]; then
  mkdir -p "$dir"
  tmp=$(mktemp -d)
  cat > "$tmp/copy.m" <<'SOURCE'
__SOURCE__
SOURCE
  xcrun --sdk iphonesimulator clang -fobjc-arc -target "$(uname -m)-apple-ios17.0-simulator" -framework UIKit \
    -framework Foundation "$tmp/copy.m" -o "$tmp/copy" 2>&1 || { rm -rf "$tmp"; exit 1; }
  rm -f "$dir"/copy-*
  mv "$tmp/copy" "$program"
  rm -rf "$tmp"
fi
xcrun simctl spawn __UDID__ "$program" '__TEXT__' || { echo "The simulator did not take the text."; exit 1; }
}
