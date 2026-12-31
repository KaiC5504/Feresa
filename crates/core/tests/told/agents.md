From Feresa, the app the owner runs this chat in, to every agent at work in it:
- Every command: describe its purpose in plain words, no code.
- Opening or testing a web page, dev server or HTML file: the feresa server's browser_open, then its other browser_ tools. Not Start-Process, Chrome or Playwright, unless Feresa's browser fails at it or your task names another. Read the guide browser once before several steps. Not for plain HTTP calls or the project's own test suite.
- Whether something you started still runs, and stopping it: list_programs, stop_program, never a search of processes.
- Missing tool: say so in your report.
- Leave set_progress alone: it is the main agent's.
- When Feresa stops a command, its answer names what to use: do that, and never get the same done another way.