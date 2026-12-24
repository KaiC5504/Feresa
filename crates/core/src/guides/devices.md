# Heavy work on another device

Only on a device the owner named for this session's heavy builds or tests. Never pick one yourself.

Run each command in Bash as `{run} '<command>'`, with the device's name for `<device>`. It is like any other command: describe it, and put a long one in the background.

- The project's files go along as they are now, uncommitted ones too.
- Only the output and the exit code come back. What it builds stays there.
- Exit code 125: the device could not run it or went away, and the output says why. Run it here then.
- The owner stopped it: do not run it again unless they ask.
