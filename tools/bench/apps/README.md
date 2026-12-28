# What an app's file says

`tools/bench/apps/<name>.mjs` exports default an object the runner drives. Selectors are plain CSS and match only what
the user would use; `page` is `Page` in `../lib.mjs` and `home` what `home()` there gives.

| Key | What it is |
|---|---|
| `name`, `version` | For the tables |
| `exe`, `env(home)` | The program, from `target/bench`, and variables on top of `home.env` |
| `isInTray` | Closing its window does not end it |
| `isPage(target)` | Picks the main window from `/json/list` |
| `prepare(page, home)` | Once per scratch home, after the first start: through the welcome, adds `home.project`, picks Claude Code, and ends with an empty message box of a new chat in that project |
| `box` | The message box one types in, the one in front only |
| `says` | The elements that hold what Claude answered, in the chat in front only |
| `busy` | Something seen only while the chat in front works |
| `newChat(page)` | The quickest way a user has to a new chat in the same project; returns as soon as it is asked for |
| `send(page, text)` | Types `text` into `box` and sends it, by the keyboard |
| `openChat(page, n)` | Puts the chat made as number `n` (from 0) in front; returns as soon as it is asked for |
| `clear(page)` | Empties `box`, where select all and Delete do not |
| `startsIn` | `box`, or what is seen first after a start when the app opens without a message box |
