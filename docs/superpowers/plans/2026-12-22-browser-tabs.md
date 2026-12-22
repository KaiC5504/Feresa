# Browser tabs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Web pages, dev servers and local HTML files open as tabs in a Feresa session, with sign-ins that last through restarts and updates.

**Architecture:** The shell (`apps/desktop/src-tauri`) makes each page with `wry` as a child of Feresa's window, outside Tauri, in its own data folder. The interface owns the tabs, the address row and where the page sits, and talks to the shell through one `BrowserShell` interface with a fake for tests. The core keeps history, bookmarks and downloads in its database.

**Tech Stack:** Rust, Tauri 2.13, wry 0.58, webview2-com 0.39, windows 0.62 (all already in `Cargo.lock`), SolidJS, rusqlite.

**Spec:** `docs/superpowers/specs/2026-12-22-browser-design.md`

## Global Constraints

- Our own code only: no ready-made browser tool, no debugging port in a release build.
- Pages get no script bridge and no host objects; cookie values are never logged, shown or sent to the interface.
- No browser process and no `browser` folder until the first page opens.
- Browser data is in `<data folder>\browser`; the interface's stays in `<data folder>\webview`.
- Dev runs use scratch `FERESA_DATA_DIR` and `FERESA_BACKUP_DIR` under `%TEMP%` and `FERESA_NO_FOCUS=1`; stop only processes you started; never touch the owner's Feresa.
- Comments follow the owner's style: sparse, the why only, no history, no "not built yet".
- Look: tokens in `styles/tokens.css`, §6 of `docs/decisions.md`; no `backdrop-filter`.
- Every WebView2 call is on the main thread. Never ask a hidden page for a picture: it hangs. Never block the main thread on a page.
- Checks per task: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, the crate's tests, `npm run typecheck`, `npm test`.

## Review Focus

1. **A network path (`\\server\x.html`, `file://server/x.html`) in a chat**: must not be a link or even be looked up, since looking makes Windows send the owner's sign-in to that server. Task 3.
2. **A page that hangs or whose process dies**: the tab says so and offers Reload, and Feresa keeps answering. Task 5, Task 8.
3. **A page that opens tab after tab by script**: only pop-ups that follow a click or key open; others are blocked with a word in the address row. Task 5.
4. **Dragging the window to a screen with another scale, or minimising it**: the page still sits exactly in its area. Task 5.
5. **A damaged cookie file or a full disk while saving**: Feresa starts, says so once, and never replaces a good file with a broken one. Task 4.

## Files

| File | Holds |
|---|---|
| `crates/protocol/src/browser.rs` | types for history, bookmarks, downloads |
| `crates/core/src/store/browser.rs`, `crates/core/src/handlers/browser.rs` | their tables and methods |
| `apps/desktop/src-tauri/src/browser/mod.rs` | the Tauri commands, and the shared types they send |
| `…/browser/address.rs` | typed text to address; which local files a chat may open |
| `…/browser/cookies.rs` | sealing, saving and restoring sign-ins |
| `…/browser/pages.rs` | the pages: making, placing, showing, navigating, closing |
| `…/browser/cdp.rs` | one call to the DevTools protocol, answered by a callback |
| `…/browser/asks.rs` | site permissions, other programs' links |
| `…/browser/downloads.rs` | downloads |
| `apps/desktop/src/browser/shell.ts`, `fake.ts` | the `BrowserShell` interface and its fake |
| `apps/desktop/src/browser/pages.ts` | page state for the interface, and which page is in front |
| `apps/desktop/src/browser/PageTab.tsx`, `.css` | the address row and the page's area |
| `apps/desktop/src/browser/cover.ts` | holes and still pictures when Feresa's interface covers the page |
| `apps/desktop/src/browser/NewPage.tsx`, `Lists.tsx` | the new page; history, bookmarks, downloads |

## Order

Task 1 (samples) and Task 2 (contract) first. Then three lanes side by side in their own worktrees: **core** (Task 6), **shell** (Tasks 3, 4, 5, 7), **interface** (Tasks 8, 9, 10). Tasks 11 to 13 join them.

---

### Task 1: Second round of samples

**Files:** Create `docs/ui/browser-round-2.html`

- [ ] Show, in the layout already picked, 3 or more named options each for: the new page (address, bookmarks, recent pages); where History, Bookmarks and Downloads open (menu, page in the tab, side sheet); the permission, download and Find rows. Use `ClaudeMark`'s path wherever Claude is shown.
- [ ] Check it at 1600 and 1100 px wide, commit, send it to the owner, and take the pick. Only Task 10 waits for it.

### Task 2: The contract between interface and shell

**Files:** Create `apps/desktop/src/browser/shell.ts`, `apps/desktop/src/browser/fake.ts`, `apps/desktop/src/browser/fake.test.ts`; modify `apps/desktop/src/shell/host.ts` (`Host extends … { browser: BrowserShell }`), `apps/desktop/src/shell/tauriHost.ts`

**Produces:** (ids are made by the interface; rectangles are CSS pixels from the window's top left)

```ts
export type Rect = { x: number; y: number; width: number; height: number };
export type Hole = Rect & { radius: number };
export type PageState = {
  id: string; url: string; title: string; icon?: string; // data: URL
  loading: boolean; can_go_back: boolean; can_go_forward: boolean;
  zoom: number; full_screen: boolean; gone: boolean; // its process died or hangs
  /** Why an update must wait for it. */
  holds?: "typed" | "playing" | "downloading" | "popup";
};
export type PageAction = "back" | "forward" | "reload" | "hard_reload" | "stop" | "devtools" | "zoom_in" | "zoom_out" | "zoom_reset";
export type SitePermission = "camera" | "microphone" | "location" | "notifications" | "clipboard";
export type PageAsk =
  | { id: number; page: string; kind: "permission"; site: string; permission: SitePermission }
  | { id: number; page: string; kind: "program"; site: string; scheme: string };
export type Download = { id: string; page: string; url: string; path: string; received: number; total?: number; state: "running" | "done" | "cancelled" | "failed" };
export type PageKey = { page: string; code: string; ctrl: boolean; shift: boolean; alt: boolean };
export interface BrowserShell {
  open(id: string, address: string, scroll?: number): Promise<void>;
  /** The page in front and its area; null hides every page. */
  place(id: string | null, area?: Rect): Promise<void>;
  holes(holes: Hole[]): Promise<void>;
  /** A JPEG data: URL of the page in front, for a dialog to dim. */
  still(id: string): Promise<string | undefined>;
  go(id: string, typed: string): Promise<void>;
  act(id: string, action: PageAction): Promise<void>;
  find(id: string, text: string, back: boolean): Promise<{ at: number; of: number }>;
  endFind(id: string): Promise<void>;
  close(id: string): Promise<void>;
  /** The address each path opens as, or null when a chat may not open it or it is not there. */
  localPages(workdir: string, paths: string[]): Promise<(string | null)[]>;
  answer(ask: number, allow: boolean): Promise<void>;
  permissions(site: string): Promise<{ permission: SitePermission; allowed: boolean }[]>;
  setPermission(site: string, permission: SitePermission, allowed: boolean | null): Promise<void>;
  downloadAct(id: string, action: "cancel" | "open" | "show"): Promise<void>;
  /** `site` null clears every site, and the second copy. */
  clearCookies(site: string | null): Promise<void>;
  /** Scroll positions, for the window an update starts; also saves the sign-ins. */
  settle(): Promise<Record<string, number>>;
  onState(handler: (state: PageState) => void): () => void;
  onOpened(handler: (page: { id: string; opener: string; url: string; behind: boolean }) => void): () => void;
  onClosed(handler: (id: string) => void): () => void;
  onKey(handler: (key: PageKey) => void): () => void;
  onPressed(handler: () => void): () => void; // a click in a page
  onAsk(handler: (ask: PageAsk) => void): () => void;
  onDownload(handler: (download: Download) => void): () => void;
  onNotice(handler: (text: string) => void): () => void;
}
```

Tauri commands are `browser_<snake_case method>` with the same argument names; events are `feresa://browser/<state|opened|closed|key|pressed|ask|download|notice>`. `createFakeBrowser(): BrowserShell & { calls: [string, ...unknown[]][]; emit: {…one per event} }` answers `go` and `open` with a finished `PageState`.

- [ ] Test `opening_a_page_answers_with_its_state` and `each_event_reaches_its_handler_until_it_is_dropped` on the fake; extend `tauriHost.test.ts` with `browser_calls_carry_their_arguments`. Run, see them fail, implement, run `npm test`, commit.

### Task 3: Addresses and local files

**Files:** Create `apps/desktop/src-tauri/src/browser/{mod,address}.rs`; tests in the module

**Produces:** `pub fn read(typed: &str) -> Url`; `pub fn local_page(workdir: &Path, path: &str) -> Option<Url>`

- [ ] Write table tests:

| `read` | gives |
|---|---|
| `localhost:5173/a`, `127.0.0.1:80`, `[::1]:3000` | `http://…` |
| `github.com`, `example.co.uk/x?y=1` | `https://…` |
| `https://a.b/`, `about:blank` | unchanged |
| `D:\a b\r #1.html`, `"D:\a.html"` | `file:///D:/a%20b/r%20%231.html`, `file:///D:/a.html` |
| `how to fly a kite`, `kite`, `what is c++?` | `https://www.google.com/search?q=…`, encoded |
| `javascript:alert(1)`, `data:text/html,x`, `vscode:x` | a Google search of the text |

`local_page`: `docs/a.html`, `D:\repo\docs\a.HTM` and `docs/a.html#top` that exist give a `file:` address; a missing file, a folder, `a.txt`, `a.html.exe`, `\\server\a.html`, `//server/a.html`, `\\?\UNC\server\a.html`, `file://server/a.html` give `None`. Network paths are refused from the text alone, before any call that touches the disk; a mapped network drive counts as local.
- [ ] Run `cargo test -p feresa-desktop browser::address`, see it fail, implement, see it pass, commit.

### Task 4: Keeping sign-ins

**Files:** Create `apps/desktop/src-tauri/src/browser/cookies.rs`; modify `src-tauri/Cargo.toml` (`windows` with `Win32_Security_Cryptography`)

**Produces:**
- `pub struct Cookie(serde_json::Value)`: a DevTools protocol cookie, whose `Debug` prints only `Cookie`
- `pub fn ends_with_browser(&Cookie) -> bool`; `pub fn set_params(&Cookie) -> Value` for `Network.setCookie`
- `pub fn save(path: &Path, cookies: &[Cookie]) -> io::Result<()>`; `pub fn load(path: &Path) -> Result<Vec<Cookie>, Unreadable>`; a missing file loads as empty
- `pub struct Kept { pub sessions: PathBuf, pub copy: PathBuf }`, from `Kept::new(data_dir, backup_dir)`: `<data>\browser\sign-ins.bin` and `<backup folder>\sign-ins.bin`

- [ ] Tests: `a_saved_file_loads_the_same_and_holds_no_readable_value`; `a_damaged_file_is_unreadable_not_empty`; `a_save_that_fails_leaves_the_old_file` (target's temp name taken by a folder); `a_cookie_printed_for_debugging_shows_no_value`; and `set_params` cases: a host-only cookie carries `url` and no `domain`; `.a.com` carries `domain`; a session cookie carries no `expires`; `partitionKey` is kept with `hasCrossSiteAncestor`; `__Host-` keeps `secure` and `path: "/"`.
- [ ] Fail, implement (DPAPI with `CRYPTPROTECT_UI_FORBIDDEN`; write a temp file beside, then rename), pass, commit.

### Task 5: Pages in the window

**Files:** Create `browser/pages.rs`, `browser/cdp.rs`; modify `browser/mod.rs`, `main.rs` (manage state, commands, `Resized`, `ScaleFactorChanged`, hide and show), `Cargo.toml` (`wry`, `webview2-com`, `windows` graphics and window features)

**Consumes:** Task 2's command and event names; `address::read`; `cookies::{Kept, load, save, set_params, ends_with_browser}`.

**Produces:** commands `browser_open, _place, _holes, _still, _go, _act, _find, _end_find, _close, _local_pages, _clear_cookies, _settle`; `pub fn cdp::call(view: &ICoreWebView2, method: &str, params: Value, then: impl FnOnce(Result<Value, String>) + 'static)`; `pub fn pages::with(app: &AppHandle, f: impl FnOnce(&mut Pages) + Send + 'static)`, which runs on the main thread.

Decided:
- Pages live in a main-thread `thread_local`. The first `open` makes the `browser` folder and environment, restores cookies, and only then loads the address.
- If the `browser` folder is missing and the second copy exists, restore from the copy and send a notice: "Your sign-ins were put back from their backup."
- `place` positions from CSS pixels times the window's current scale, raises the page above the interface, and hides the page before it. Hidden means `IsVisible(false)`; after 10 minutes hidden and silent, `TrySuspend`.
- `holes` sets a window region on the page's own window (`SetWindowRgn`), or none for an empty list.
- `still` answers within 300 ms or `undefined`, and refuses a page that is not in front.
- Pop-ups use `NewWindowResponse::Create` with the opener's environment. A new window with no user gesture is denied with the notice "<site> tried to open a page." Ctrl or middle click sends `behind: true`.
- `AcceleratorKeyPressed` forwards and swallows: Ctrl+T, W, L, F, N, B, Shift+B, Tab, Shift+Tab, Backquote. WebView2 keeps Alt+Left, Alt+Right, F5, Ctrl+R, F12 and zoom keys.
- `holds`, in this order: `downloading`; `playing` (`IsDocumentPlayingAudio`, or a script that finds a video that is not paused); `typed` (a text field, textarea or editable element changed by the owner since the page loaded and not submitted); `popup` (its opener is still open).
- Cookies are saved within 5 seconds of a change, checked by comparing what is kept while any page is loaded, on `settle` and on exit; the second copy at most every 30 minutes, and only from a list read without error.
- Password saving and autofill are off; SmartScreen is on.

- [ ] Rust tests on the parts with no window: `an_area_in_css_pixels_lands_on_whole_pixels_at_100_125_150_175`, `holes_outside_the_area_are_dropped_and_partial_ones_cut`, `keys_that_are_feresas_and_keys_that_are_the_pages`, `a_page_with_two_reasons_reports_the_first`.
- [ ] An ignored test `pages_in_a_real_window` (run by hand, `FERESA_NO_FOCUS=1`, scratch folders): opens a local file; a pop-up keeps `window.opener`; `window.open` with no gesture is denied; a killed renderer gives `gone: true` and `reload` brings it back; every cookie kind survives a restart; a page under `{x:0,y:100}` shows a hole.
- [ ] Fail, implement, pass, run the ignored test once and put its output in the report, commit.

### Task 6: History, bookmarks and downloads in the core

**Files:** Create `crates/protocol/src/browser.rs`, `crates/core/src/store/browser.rs`, `crates/core/src/handlers/browser.rs`, `crates/core/tests/browser.rs`, golden files; modify `rpc.rs`, `lib.rs`, `migrations.rs` (schema 10), `handlers/mod.rs`; regenerate `apps/desktop/src/protocol`; modify `client/fake.ts`

**Produces** (`PROTOCOL_VERSION` stays 4, since methods are only added; the interface treats a failure of these as "nothing kept"):

```rust
struct PageVisit { url: String, title: String, visited_ms: i64 }
struct Bookmark { url: String, title: String, created_ms: i64 }
struct PageSuggestion { url: String, title: String, bookmarked: bool }
struct DownloadRecord { id: String, url: String, path: String, started_ms: i64, state: DownloadState } // done | cancelled | failed
"browser.visit": { url, title } => Empty
"browser.history": { query: Option<String>, before_ms: Option<i64>, limit: u32 } => Vec<PageVisit>
"browser.suggest": { query, limit: u32 } => Vec<PageSuggestion>
"browser.forget": { url: Option<String> } => Empty        // None clears history and downloads
"browser.bookmarks": Empty => Vec<Bookmark>
"browser.set_bookmark": { url, title, on: bool } => Vec<Bookmark>
"browser.downloads": Empty => Vec<DownloadRecord>
"browser.add_download": DownloadRecord => Empty
```

- [ ] Tests: `a_page_visited_twice_is_one_entry_at_its_newest_time`; `visits_older_than_90_days_go`; `suggestions_put_bookmarks_first_then_the_most_visited`, matching title or address, ignoring case, with `%` and `_` in the query taken literally; `forgetting_everything_keeps_bookmarks`; `a_schema_9_database_moves_to_10_and_keeps_its_sessions`; `about_blank_is_never_kept`; one golden file per method.
- [ ] Fail, implement, pass (`cargo test -p feresa-protocol -p feresa-core`), commit.

### Task 14: The fast downloader

Built beside the shell lane, before Task 7 uses it. No window and no WebView2 in it.

**Files:** Create `apps/desktop/src-tauri/src/browser/fetch.rs` (split into `fetch/` by responsibility if it passes about 600 lines), tests with their own small server; modify `src-tauri/Cargo.toml` (`ureq`)

**Produces:**
- `pub struct Request { pub url: Url, pub referer: Option<String>, pub user_agent: String, pub size: u64 }`
- `pub trait Cookies: Send + Sync { fn header(&self, url: &Url) -> Option<String>; }`, asked again for every address, redirects included; the value never reaches a log, an error, `Debug` or the disk
- `pub fn probe(request: &Request, cookies: &dyn Cookies) -> Option<Ready>`: `None` whenever WebView2 should keep the download
- `pub fn start(ready: Ready, target: PathBuf, cookies: Arc<dyn Cookies>, report: impl Fn(Progress) + Send + 'static) -> Fetch`; `Fetch::pause(&self)`, `Fetch::cancel(&self)` (removes the files)
- `pub fn unfinished(folder: &Path) -> Vec<Unfinished>`; `pub fn resume(unfinished: Unfinished, cookies, report) -> Fetch`
- `Progress { received: u64, total: u64, bytes_per_second: u64, state: Running | Paused | Done | Failed(reason) }`, at most 4 a second

Decided:
- HTTP/1.1, one connection per part, so parts do not share one. Each part asks from its place to the end of the file and stops reading at its own end, so an end can move without a new request.
- Limits from the design: 8 to start, halving down to 512 KiB, 4 more while the gain in speed is at least 0.8 of the gain in connections, over 5 steady one-second samples, 32 at most. 429, 503 and refused connections lower the count and wait as `Retry-After` says.
- The data goes to `<name>.part` at full size from the start (free space checked first), the parts' places to `<name>.part.json` after the data they describe is written. The final name is taken at the end, never over a file.
- `If-Range` with a strong `ETag`, else `Last-Modified`; every 206's range and total are checked. A changed file starts over. With neither header it is not resumed after a restart.
- A part that stops for 30 s is asked again; a lost connection is retried for 2 minutes and then the download pauses by itself.
- Before the final name: `IAttachmentExecute` with the source address, which scans and marks the file. A refused file is deleted and the download fails with "Windows blocked this file."
- Redirects are followed by hand, at most 10, never from https to http.

- [ ] Tests against a server in the test, seen failing first: `parts_make_the_same_file` (hash of 40 MB at 1, 8 and 32 connections); `a_finished_connection_takes_half_of_the_largest_part`; `connections_are_added_only_while_speed_rises`; `a_server_that_refuses_more_than_two_still_finishes`; `a_server_without_parts_is_left_to_the_browser`; `another_size_is_left_to_the_browser`; `a_pause_and_a_restart_go_on_where_they_were`; `a_file_changed_on_the_server_starts_over`; `a_cut_connection_is_asked_again_from_its_place`; `cookies_go_only_to_their_own_site_through_a_redirect`; `a_failed_or_refused_file_never_has_the_final_name`; `a_full_disk_says_so`; `a_finished_file_is_marked_as_downloaded`.
- [ ] A measured check, `faster_where_each_connection_is_limited`: a server that gives each connection 2 MB/s sends 64 MB at least 5 times faster than one connection does. Put the figures in the report.
- [ ] Pass, commit.

### Task 7: Permissions, other programs and downloads

**Files:** Create `browser/asks.rs`, `browser/downloads.rs`; modify `pages.rs`, `mod.rs`

**Consumes:** `pages::with`, `pages::Pages`. **Produces:** commands `browser_answer, _permissions, _set_permission, _download_act`; `pub fn downloads::free_name(folder: &Path, name: &str) -> PathBuf`

- [ ] Tests: `a_taken_name_gets_a_number` (`a.zip`, then `a (1).zip`, also against a download still running); `a_name_cannot_leave_the_folder` (`..\x.exe`, `C:x`, `con.txt`, a trailing dot); `an_unanswered_ask_is_a_no_when_its_page_goes_elsewhere`; `web_schemes_never_ask_for_a_program`.
- [ ] Downloads: WebView2's own goes on while `fetch::probe` runs off the main thread; on `Some` it is cancelled and `fetch::start` takes over under the same download id, with cookies from the profile. Contract additions: `Download` gains `speed?: number` and the state `"paused"`; `downloadAct` gains `"pause"` and `"resume"` (WebView2's own downloads pause and resume through it); `downloads(): Promise<Download[]>` gives the running and unfinished ones without starting the browser. Tests: `a_download_the_probe_refuses_stays_with_webview2`, `taking_over_shows_one_download_not_two`.
- [ ] Implement: answers kept per site by WebView2's profile (`SavesInProfile`); the ask names the origin that asked, not the page's title; "open" is refused for a download that did not finish and otherwise goes through the shell with Windows' own warning for downloaded programs. Pass, commit.

### Task 8: The page tab

**Files:** Create `browser/pages.ts`, `browser/PageTab.tsx`, `PageTab.css`, `pageTab.test.tsx`; modify `state/tabs.ts`, `state/app.ts`, `App.tsx`, `flows/NewChat.tsx`, `shell/TabStrip.tsx`

**Consumes:** `BrowserShell`, its fake. **Produces:**
- `TabRef` gains `{ kind: "page"; id: string }`; `TabEntry` gains `pages: { id: string; url: string; title: string; after?: string }[]`, where `after` is the tab key it stands behind
- `AppState.openPage(sessionId: string, address?: string, opts?: { behind?: boolean; after?: string }): string` (the page id); `AppState.setPage(id: string, change: { url?: string; title?: string }): void`
- `createPages(shell: BrowserShell | undefined, state: AppState): { of(id: string): PageState | undefined; front(): string | undefined; holding(): { title: string; why: PageState["holds"] }[] }`

- [ ] `tabs.test.ts`: `a_page_tab_is_remembered_in_its_place`; `memory_from_before_pages_still_reads`; `a_damaged_page_entry_is_dropped_alone`.
- [ ] `pageTab.test.tsx`: `no_page_means_no_call_to_the_shell`; `only_the_page_in_front_loads_after_a_restart`; `a_popup_opens_after_its_opener_and_closing_it_returns_there`; `ctrl_t_makes_a_page_beside_a_page_and_a_chat_beside_a_chat`; `ctrl_l_selects_the_address`; `typing_an_address_is_not_overwritten_while_the_page_loads`; `the_right_panel_is_not_shown_with_a_page_in_front`; `a_page_that_died_offers_reload`; `deleting_a_session_closes_its_pages`; `going_to_the_start_page_or_github_hides_the_page`; `a_full_screen_page_takes_the_whole_window_until_it_ends`.
- [ ] Implement. The + menu's entry is "Browser page". The area follows the layout with a `ResizeObserver` plus each frame while a panel moves. Keys from `onKey` go through `App`'s own `onKeyDown` rules. A page in front has no right panel, as on the GitHub page. Pass, commit.

### Task 9: Feresa's interface over a page

**Files:** Create `browser/cover.ts`, `cover.test.ts`; modify `ui/tooltip.ts`, `flows/Modal.tsx`, `picker/FilePicker.tsx`, `chat/ImageViewer.tsx`

**Produces:** `createCover(shell: BrowserShell, front: () => string | undefined, area: () => Rect | undefined): { still: () => string | undefined }`

- [ ] Tests: `a_menu_over_the_page_cuts_a_hole_its_own_shape_and_closing_it_fills_it`; `a_menu_beside_the_page_cuts_nothing`; `a_dialog_swaps_the_page_for_its_picture_and_brings_it_back`; `a_dialog_opens_at_once_when_no_picture_comes`; `a_click_in_the_page_closes_an_open_menu`.
- [ ] Implement with one observer for `[role="menu"], [role="listbox"], [role="tooltip"], .popover, .banner`; dialogs (`[role="dialog"]`) take the still picture. Pass, commit.

### Task 10: New page, lists and rows

**Waits for:** Task 1's pick. **Files:** Create `browser/NewPage.tsx`, `browser/Lists.tsx`, `lists.test.tsx`; modify `PageTab.tsx`

**Consumes:** Task 6's methods; `BrowserShell` asks, downloads, find, permissions.

- [ ] Tests: `suggestions_follow_what_is_typed_and_enter_goes_to_the_typed_text`; `the_star_adds_and_removes_the_page`; `allow_and_block_answer_the_ask_for_its_site`; `a_blocked_permission_is_changed_from_the_site_icon`; `a_running_download_can_be_cancelled_and_a_finished_one_opened`; `find_shows_which_match_of_how_many`; `clearing_all_cookies_asks_first`; `a_core_without_these_methods_shows_empty_lists`; `a_page_is_kept_in_history_once_it_has_loaded_with_its_title`; `a_download_is_kept_once_it_ends`; `open_file_takes_an_html_file_from_the_picker`.
- [ ] Implement to the owner's pick. The menu holds Find, Zoom, Downloads, History, Bookmarks, Open file, Clear cookies and Developer tools. Pass, commit.

### Task 11: Links open in Feresa

**Files:** Modify `chat/links.ts`, `chat/linksContext.ts`, `chat/Markdown.tsx`, `chat/items/ToolStep.tsx`, `terminal/TerminalView.tsx`, `App.tsx`; tests beside them

**Consumes:** `AppState.openPage`, `BrowserShell.localPages`. **Produces:** `type OpenUrl = (href: string | null, how?: { outside: boolean }) => void`; `useLocalPages(): (paths: string[]) => Promise<(string | null)[]>`

- [ ] Tests: `a_web_link_opens_a_page_in_the_chats_session`; `ctrl_click_opens_the_systems_browser`; `mail_links_go_to_the_mail_app`; `the_projects_own_issue_still_opens_on_the_github_page`; `links_on_the_github_page_stay_outside`; `an_html_path_that_exists_becomes_a_link_once_the_message_is_done`; `a_path_that_does_not_exist_stays_code`; `a_step_that_wrote_an_html_file_links_its_path_and_the_rest_of_the_line_still_folds`; `a_file_link_in_a_message_never_reaches_the_system`; `no_path_is_looked_up_while_the_message_streams`.
- [ ] Implement, pass, run `npm run measure` (the typing and 2,000-message limits), commit.

### Task 12: Updates and Quit

**Files:** Modify `state/update.ts`, `state/idle.ts`, `App.tsx`; tests beside them

**Consumes:** `createPages().holding()`, `front()`, `BrowserShell.settle`. **Produces:** `createUpdater` option `pages?: { front(): boolean; holding(): { title: string; why: string }[]; settle(): Promise<void> }`; `Updater.heldByPages: Accessor<boolean>`

- [ ] Tests: `an_update_waits_while_a_page_is_in_front`; `an_update_waits_for_a_page_with_typed_text_behind_a_chat`; `after_10_minutes_of_waiting_update_ready_shows`; `pressing_update_lists_the_pages_that_lose_something`; `with_no_page_nothing_changes`; `pages_come_back_at_their_scroll`; `sign_ins_are_saved_before_the_new_window_starts`; `quit_names_a_running_download`.
- [ ] Implement: `settle()` before `relaunch`, given 3 s at most; scroll positions travel in `Handover.scroll`. Dialog: "Update Feresa?" with "These pages will load again and lose what is in them:" and the titles; buttons "Update" and "Not now". Pass, commit.

### Task 13: End to end, records and shipping

**Files:** Create `tools/browser-e2e.mjs`; modify `docs/decisions.md` (§2, 5, 9, 11, 13, 14, new §19), `docs/brief.md`, `docs/progress.md`; delete `docs/ui/browser-round-*.html` and this plan. Keep the spec's "Settled for the later pieces" by moving it into three GitHub issues linked from #37, then delete the spec.

- [ ] The script, on `tools/e2e-lib.mjs` with its own web server: a local file with its CSS; a pop-up; a download; a restart and a window-only update that each keep all cookie kinds; an update held while a field has text; a menu over a page (picture of the window); no `browser` folder and no extra process before the first page. It finishes in about 2 minutes.
- [ ] Run every check, `npm run measure`, the script, and `node tools/update-e2e.mjs`. Put real numbers in `docs/progress.md`.
- [ ] Draft the three later issues for the owner to post. Follow the `ship` skill: pull request, fresh Opus reviewers for the shell, the interface and security, merge, stage. The pull request says `Part of #37`, which stays open.
