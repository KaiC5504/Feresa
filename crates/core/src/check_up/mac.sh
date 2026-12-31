# Says what the Mac has, one name=value a line. It only looks.
# Where the builds find Xcode when the system has another one or none.
[ -d ~/.mac-dev/Xcode.app ] && export DEVELOPER_DIR="$HOME/.mac-dev/Xcode.app/Contents/Developer"
[ -x ~/.mac-dev/bin/mac-run ] && echo runner=yes || echo runner=no
# Without these, git and xcodebuild are stand-ins that ask on the Mac's screen to install them.
if xcode-select -p >/dev/null 2>&1 || [ -n "$DEVELOPER_DIR" ]; then
  echo "git=$(git --version 2>/dev/null | awk '{print $3}')"
  echo "xcode=$(xcodebuild -version 2>/dev/null | awk 'NR==1{print $2}')"
  xcodebuild -checkFirstLaunchStatus >/dev/null 2>&1 && echo set_up=yes || echo set_up=no
fi
echo "free=$(df -k "$HOME" | awk 'NR==2{print $4}')"
echo "sleep=$(pmset -g | awk '$1=="sleep"{print $2}')"
pmset -g batt | grep -q "Battery Power" && echo power=battery || echo power=ac
exit 0
