# Sent to the Mac's `mac-run plain`. Says "used <port> <udid>" the first time a command that came over ssh works with a
# running simulator; the port is the other side's, by which that side knows its connection. A line each second also
# ends it once nobody hears it: sshd does not end a command whose connection is gone.
{
said=" "
while echo; do
  # A simulator that runs has a launchd of its own. What a command started is found by going up to its sshd.
  found=$(ps -axww -o pid=,ppid=,command= | awk '
    { pid = $1; up[pid] = $2; $1 = $2 = ""; line[pid] = $0 }
    /launchd_sim/ && match($0, /Devices\/[0-9A-F-]+\//) { on[substr($0, RSTART + 8, RLENGTH - 9)] = 1 }
    # xcodebuild may be given only the name.
    function named(line, udid,    at, file) {
      if (line !~ /iOS Simulator.*name=/) return 0
      file = ENVIRON["HOME"] "/Library/Developer/CoreSimulator/Devices/" udid "/device.plist"
      if (!(udid in name)) ("plutil -extract name raw -o - \"" file "\"") | getline name[udid]
      at = index(line, "name=" name[udid])
      return name[udid] != "" && at && substr(line, at + 5 + length(name[udid])) ~ /^(,| +-| *$)/
    }
    END {
      for (pid in line) for (udid in on) {
        if (line[pid] ~ /simctl (shutdown|erase|delete) /) continue
        if (!index(line[pid], udid) && line[pid] !~ /simctl .* booted( |$)/ && !named(line[pid], udid)) continue
        for (at = pid; at > 1; at = up[at]) if (line[at] ~ /^ *sshd[^ ]*: [^ ]+@/) { print at ":" udid; break }
      }
    }' | sort -u)
  for one in $found; do
    case $said in *" $one "*) continue ;; esac
    port=$(lsof -a -nP -p "${one%%:*}" -iTCP -Fn 2>/dev/null | sed -nE 's/^n.*:([0-9]+)$/\1/p' | head -1)
    [ -n "$port" ] || continue
    said="$said$one "
    echo "used $port ${one#*:}"
  done
  sleep 1
done
}
