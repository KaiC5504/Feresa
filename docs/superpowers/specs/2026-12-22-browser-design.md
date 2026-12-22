# Feresa's browser: design

Issue #37. This covers what holds for the whole browser, and piece 1 (browser tabs) in full. Pieces 2 to 4 get their own design when they start; what is already settled for them is at the end.

## Intent

The owner checks dev servers, local pages and some everyday sites without leaving Feresa, and Claude uses the same browser while the owner can see it. The owner: "Dev browser, but sometimes because I do uses it for some stuff so need to make sure cookies are saved and imported."

**Goals.** Local dev servers, local HTML files ("importantly need to be able to display local HTML file") and ordinary sites open in tabs. Sign-ins last through restarts and updates. The owner sees when Claude works in a page and can open it full size.

**Not goals.** Replacing Chrome: no extensions, no password manager, no sync.

**Would make it a failure.** Lost sign-ins; a page reaching Feresa's commands; a page that hides Feresa's menus; Feresa starting or typing slower for someone who opened no page.

## Decided by the owner

- A development browser on WebView2, which Feresa's window already runs on.
- "dont use outsiders stuff. We make ours and only ours": our own tabs, tools for Claude and Chrome extension. No ready-made browser tool or debugging port.
- The layout is sample D, "Small live preview, best, so I know claude is working and I can view in full screen": a page is a tab in the session's strip and fills the island; while the owner is in the chat, the page Claude uses shows small and live at the top of the right panel, and a click opens its tab.
- Claude's real logo (`ClaudeMark`) stands wherever the browser shows Claude at work. The status marks of §6 stay as they are.
- Links in a chat open in Feresa's browser; Ctrl+click opens them in the system's browser.
- One set of sign-ins for the owner and Claude: "Claude may use freely, but only limited to what it needs."

## Approaches

- **A. Pages inside Feresa's window, driven by Feresa's own tools** (picked). Both see the same tab. Costs: a window update has to mind open pages, and pages draw over Feresa's own interface.
- **B. A separate browser program docked in the window.** Pages outlive window updates and crashes; costs a fourth program and trouble with focus and resizing.
- **C. A's tabs with a ready-made browser tool for Claude.** Least to write; costs many more tools in every chat and an open debugging port other programs could read cookies through.

## Proven by a throwaway test (WebView2 159, wry 0.58.2)

| Question | Answer |
|---|---|
| Cookies from Chrome through our own extension | 373 of the owner's 373, 22 of them partitioned |
| Sign-ins after a restart | Cookies with an end date stay by themselves. Those without one are lost unless Feresa saves and restores them; with that, all stay |
| The owner's sites, restart and Google sign-in | "tested, good" |
| Local HTML with its CSS and scripts | Works. `type="module"` scripts do not run from `file:` |
| Pop-ups as a tab in the same window | Work, and keep their link to the page that opened them |
| DevTools protocol without a port | Works, through WebView2's own call |
| Feresa's menu over a page | Works by cutting a hole in the page's window (`SetWindowRgn`), with the page still live |
| Live pictures of a page out of view | Up to about 100 a second when the page sits under Feresa's page or outside the window; none when it is hidden, and asking a hidden page for a picture hangs |

## Holds for every piece

- **Pages are made with `wry` directly, not Tauri.** Tauri's own child pages sit behind an unstable feature, and with one open `get_webview_window("main")` answers nothing, which the tray, single instance and updates rely on. Made outside Tauri, a page also has no path to Feresa's commands.
- **One browser data folder**, `browser` in Feresa's data folder, apart from the interface's `webview`. Every session and project shares it. It is made, and the browser's processes start, only when the first page opens.
- **The interface still never leaves its own page** (§5). Only a page tab shows other sites.
- **Pages get no privileges**: no script bridge, no host objects.
- **Cookie values are never logged, shown or sent to the interface.**

## Piece 1: browser tabs

### What the owner sees

- A page tab in the session's strip: the site's icon, its title, the close button. The tab row's + menu has "Browser page", and Ctrl+T opens one while a page is in front.
- Under the strip, one row: Back, Forward, Reload (Stop while loading), the address, Bookmark, and a menu with Find, Zoom, Downloads, History, Bookmarks, Open file, Clear cookies, Developer tools.
- The page fills the rest of the island. As on the GitHub page, the right panel is not shown.
- **Picked by the owner from the second round of samples** ("1. D 2. A 3. B"):
  - **New page, "Your work first"**: on top "On this PC", up to three cards of the owner's own pages (localhost and HTML files) with a picture of each; under them Bookmarks on the left and Recent sites on the right. The address is typed in the address row, which has the focus; there is no second box.
  - **History, Bookmarks and Downloads, "Small pop-up"**: a card from the menu button, over the page, with a search, Clear, and the newest entries first; it scrolls for more.
  - **Questions, downloads and Find, "Card in the corner"**: a small card over the page at its top right. The page does not move. Several stand under each other.
- A page that fails to load shows WebView2's own error page.

### Behaviour

- **Address.** Takes a web address, `localhost:5173`, a Windows path or a `file:` address; anything else is a Google search. Typing suggests from history and bookmarks. `localhost`, `127.0.0.1` and `[::1]` get `http`, the rest `https`.
- **Local files.** From the address, from Open file (Feresa's own picker, §18), and from a chat: an `.html` or `.htm` path is a link when it is a Markdown link or inline code in a finished message, or the file of a read, write or edit step (the path itself, not the rest of the line). Relative paths start at the session's folder. Only a path that exists looks like a link, asked through the check the chat already has for files. They open as `file:`, so a page cannot read other files with a script, as in Chrome.
- **New windows.** Links that ask for one, and pop-ups, open as a tab right after theirs and keep the link to the page that opened them. Ctrl+click and middle click open behind. A page that closes itself closes its tab and returns to its opener.
- **Chat and terminal links** open in a new page tab in front, in that session; Ctrl+click goes to the system's browser. Mail links go to the mail app. The project's own issues and pull requests keep opening on Feresa's GitHub page. Links on that page belong to no session and stay with the system's browser.
- **Other programs' links** (`vscode:`, `mailto:` and the like) ask first, naming the program's address type and the site.
- **Site permissions** (camera, microphone, location, notifications, clipboard reading) ask in the corner card, with Allow and Block, remembered per site. The site's icon at the start of the address shows what is allowed or blocked and changes it.
- **Downloads** go to the Downloads folder without a question, never over an existing file. The corner card shows progress, speed, Pause, Cancel, Open and Show in folder. The list of downloads is kept with the history and cleared with it.
- **Fast downloads**, asked for by the owner: "make sure to use the good speed meaning like those ghost downloaded where they speed up downloads ... it's important". Feresa's own downloader, on the method Ghost Downloader uses:
  - **Several connections to one file**: 8 to start. When a part finishes, the part with the most left is halved, down to 512 KB. While the speed keeps rising with them, 4 more are added at a time, to 32 at most; a server that refuses some gets fewer. All parts write into one file, with nothing to merge.
  - **It can only help.** WebView2's own download starts as usual and is dropped only once the server has proved, for the same address and size, that it sends parts. Anything else stays with WebView2: files under 4 MB or of unknown size, servers without parts, forms (POST), `blob:` and `data:`, a sign-in box, a system proxy.
  - **Pause and resume**, also after a lost connection or a restart. If the file changed on the server meanwhile, it starts over and never mixes the two.
  - **As the page would ask**: its cookies, browser name and referring page. Cookies go only to the sites they belong to, also through redirects, and are never written down. Certificates are always checked.
  - **Safe to open**: a finished file is handed to Windows to be scanned and marked as downloaded, so SmartScreen still checks a program when it is opened. The file has a `.part` name until then.
- **Find** (Ctrl+F) counts matches, with next and previous. **Zoom** (Ctrl and +, -, 0) is remembered per site.
- **Full screen** asked by a page (a video) fills the whole window; Esc leaves it.
- **Keys.** While a page has the keyboard, these still reach Feresa: Ctrl+T, Ctrl+W, Ctrl+L, Ctrl+F, Ctrl+Tab, Ctrl+Shift+Tab, Alt+Left, Alt+Right, F5, Ctrl+R, F12, and every shortcut Feresa already has. Everything else is the page's.
- **F12** opens WebView2's own developer tools window. Docking them is piece 4.
- **History and bookmarks** are kept in the core's database, so the backups of §13 cover them. History keeps 90 days and can be cleared. Local files are in history too.
- **Clear cookies** offers this site or all sites and asks first, since it signs the owner out.

### Tabs and sessions

- Page tabs belong to the session like its other tabs. The session's remembered tabs gain its pages, each with its address and title, and they come back in place after a restart.
- A page loads when its tab is first shown, so a restart loads only the one in front.
- A page out of view is hidden, so it stops painting; its scripts and sound go on. After 10 minutes out of view and silent it is suspended where WebView2 allows, and carries on when shown.
- Archiving or deleting a session closes its pages.

### Pages and Feresa's own interface

- The interface tells the window where the page area is; the page follows it through window resizes and the sidebar's motion with no gap or lag the eye can catch.
- **Menus, hints and notices** that reach over the page get a hole of their own shape in the page.
- **Dialogs** that dim the window: the page is swapped for a still picture of itself under the dim, and comes back when the dialog closes.
- A click in a page closes an open Feresa menu.

### Sign-ins

- Cookies without an end date are saved to one file in the browser folder, encrypted for the owner's Windows account (DPAPI), within 5 seconds of a change and when Feresa closes. They are put back before the first page loads.
- **A second copy of all cookies**, encrypted the same way, is kept beside the database backups (§13), since the whole data folder vanished once. Only the newest is kept, renewed at most every 30 minutes. It is used only when the browser folder is gone, and Feresa says so. Clear cookies clears it too.
- If the file of cookies without an end date cannot be read, Feresa starts without those cookies, says once that some sites may ask to sign in again, and keeps going.

### Updates

An update of the window replaces the program the pages live in. Pages come back at their address and scroll position, signed in, but a half-done form, a single-page app's state and Back and Forward are lost. So, as "it doesnt affect my current work" asks (§2):

- **An update never goes in by itself** while a page tab is in front, or while any page has something typed and not sent, plays sound or video, is downloading, or was opened by another page that is still open (a sign-in half done). In later pieces, also while Claude uses a page.
- Otherwise it goes in at the next quiet moment (§14), and each page loads again when next shown.
- **An update that has waited 10 minutes** for a page shows the usual "Update ready" with its Update button. Pressing it lists the pages that would lose something and then goes ahead if the owner says so. A core update that asks for a click lists them the same way.
- Quit names unfinished downloads and nothing else about pages.
- The old and new window use the browser folder side by side for a moment; the old one saves its cookies before the new one reads them.

### Speed

- No browser process and no browser code run until the first page opens; the targets of §5 are measured unchanged.
- The address row shows on the frame after the click, before the page loads.
- Typing in a chat stays under 45 ms with a page open and moving.

### Checks

- The interface's tests run against a fake browser in the fake host, as the picker's do.
- The shell's own rules (address reading, which links may leave, cookie saving and its second copy, when an update must wait, download names, hole shapes) have Rust tests that need no window.
- One end-to-end script, run by hand like `tools/update-e2e.mjs`, opens the dev app on a scratch folder with its own small web server: a local file, a pop-up, a download, a restart that keeps every kind of cookie, a window update, and a menu over a page.
- The dev app and every test keep to scratch folders and never take the focus (`FERESA_NO_FOCUS=1`).

### Left to the builder

The commands and events between interface and shell, the tables' shape, module layout, exact spacing within the look of §6, and how the page is kept in step with the layout.

### Docs that change with it

§5 (the window never leaves its own page), §9 (tabs), §11 (links), §13 (what the database holds), §14 (updates), a new section for the browser with the decisions above, the brief's look, and the standing rule "We make ours and only ours" in §2.

## Settled for the later pieces

**Piece 2, cookies from Chrome.** Our own small extension, loaded once by the owner, copies the Chrome profile's cookies when they press its button. Chrome hands them to a Feresa program it starts itself (native messaging), so nothing listens on a port and Chrome's own encryption is not worked around. Only that extension may start it. The result says how many came over and how many did not. Signing out in one browser can sign out the other, and the import says so.

**Piece 3, Claude's tools and the small live view.** Claude's downloads use the same fast downloader. A few tools on Feresa's own MCP server, their size recorded in §3, under the chat's permission mode. The live view needs the page kept live outside the window, and its pictures held to a few a second. The page Claude uses shows Claude's logo, what it is doing, Take over and Stop. Claude cannot start a cookie import. Its instructions limit signed-in sites to what the task needs; that is guidance plus the permission mode, not a wall, and script access to a page's own cookies has to be settled there. The owner's global `CLAUDE.md` sends browser work to other browsers first, so it has to change for Feresa's browser to be the default.

**Piece 4, development tools.** Docked developer tools, phone and tablet sizes, sending a picture, a picked element or console errors to the chat, and reloading a local file when it changes.
