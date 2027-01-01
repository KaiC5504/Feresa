# Heavy work on another device

Heavy commands run on this PC while it has room, except whole test runs of a Cargo project, which go to the laptop first. Feresa holds a command that is to run elsewhere and names the device: run it there, no need to ask the owner. What the tests need from the same line goes along, such as a build before them. Never pick a device yourself. The owner can also name one for this session.

Run each command in Bash as `{run} '<command>'`, with the device's name for `<device>`. It is like any other command: describe it, and put a long one in the background.

- It runs on the project's files as they are now, uncommitted ones too, in the folder you start it in: change folders before it, as in `cd <folder> && {run} '<command>'`, and have no full paths in the quotes.
- Only the output and the exit code come back. What it builds stays there.
- What git ignores, such as installed packages, is not there: install them in the same command.
- Exit code 125: the device could not run it or went away, and the output says why. Run it here then.
- A command that has to run on this PC, because it changes or makes something needed here: end it with `# stays here`, and Feresa does not hold it.
- The owner stopped it: do not run it again unless they ask.
