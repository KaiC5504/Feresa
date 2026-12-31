# Says "<pid>:<udid>" for each running simulator that a command which came over ssh works with; the pid is its sshd's.
# A simulator that runs has a launchd of its own. What a command started is found by going up to its sshd. A line with
# `not` in it is left out.
users() {
  ps -axww -o pid=,ppid=,command= | awk -v not="${1:-}" '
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
      if (not != "" && index(line[pid], not)) continue
      if (line[pid] ~ /simctl (shutdown|erase|delete) /) continue
      if (!index(line[pid], udid) && line[pid] !~ /simctl .* booted( |$)/ && !named(line[pid], udid)) continue
      for (at = pid; at > 1; at = up[at]) if (line[at] ~ /^ *sshd[^ ]*: [^ ]+@/) { print at ":" udid; break }
    }
  }' | sort -u
}
