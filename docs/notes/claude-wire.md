# Driving Claude Code over stream-json

Recordings: `crates/agents/tests/fixtures/*.jsonl`, made by a throwaway proof program before the driver was built.
CLI under test: `claude` 2.1.332 (WinGet). Reference kit: `@anthropic-ai/claude-agent-sdk` 0.3.332, the
kit version pinned to this CLI (`claudeCodeVersion: "2.1.332"` in its package.json).

Source tags:

- **[obs]** seen in the recordings (fixture named where it matters)
- **[kit]** read from the kit's source (`sdk.mjs`, `sdk.d.ts`, `sdk-tools.d.ts` in 0.3.332)
- **[docs]** from code.claude.com (headless, cli-reference, agent-sdk/typescript, sessions, env-vars)
- **from source, not observed**: in the kit or docs only; nothing in the recordings shows it

Every model turn ran on `--model haiku` except the default-model thinking turn and the timing runs.
Sessions on the default model ran `claude-fable-5-2` [obs].

## Which account a session runs on

Feresa must show "Subscription" only for a claude.ai subscription login and warn on anything else.
What each message says [obs unless marked]:

| where | field | subscription login (this PC) | signed out / expired login |
|---|---|---|---|
| `initialize` reply | `response.response.account` | `{"email":…,"organization":…,"subscriptionType":"Claude Ultra","apiProvider":"firstParty"}` (`account.jsonl`) | `{"tokenSource":"none","apiProvider":"firstParty"}`, no `subscriptionType` (`probe.jsonl`) |
| `system/init` (every turn) | `apiKeySource` | `"none"` | `"none"` |
| `result` | `credential_expires_at` | ISO time of the stored login's end, e.g. `"2027-01-18T05:55:47.328Z"` | absent |
| `get_usage` control reply | `subscription_type`, `rate_limits_available` | `"max"`, `true` | not run |
| `rate_limit_event` (once per turn, after `message_stop`) | `rate_limit_info` | present (shape below) | not sent |
| `claude auth status` (separate command, JSON on stdout) | `loggedIn authMethod apiProvider subscriptionType planTier` | `true "claude.ai" "firstParty" "max" "max_20x"` | `loggedIn: false` |

- `apiKeySource` alone cannot tell a subscription from a signed-out session: both report `"none"`.
  Its values are `ANTHROPIC_API_KEY`, `apiKeyHelper`, `/login managed key` (a Console key) or `none`
  (claude.ai login, bearer token, or a cloud provider) [kit, docs]. Anything but `none` means an API
  key pays for the session.
- `account.subscriptionType` is a display name (`"Claude Ultra"`) while `get_usage.subscription_type`
  and `claude auth status` give the plan code (`"max"`). Key on presence, show the name.
- `apiProvider` other than `firstParty` (`bedrock vertex foundry anthropicAws anthropicGoogleCloud
  mantle gateway`) means a third-party backend [kit].
- `ANTHROPIC_API_KEY` in the child's environment overrides the subscription even when signed in; in
  non-interactive mode it is always used [docs]. `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN` and
  an `apiKeyHelper` in settings change the source too [docs]. The driver strips every `ANTHROPIC_*`
  and `CLAUDE*` variable (see Environment); a settings `apiKeyHelper` still shows in `apiKeySource`.

Proposed rule: "Subscription" when `account.subscriptionType` is present, `account.apiProvider` is
`firstParty` and `system/init.apiKeySource` is `none`; warn otherwise. Re-check on each `system/init`.

`rate_limit_event` [obs, every model turn]:

```json
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1797843600,"rateLimitType":"seven_day","overageStatus":"rejected","overageDisabledReason":"out_of_credits","isUsingOverage":false,"unifiedWindows":{"seven_day":{"utilization":0.11,"resetsAt":1797843600,"status":"allowed"}}},"uuid":"…","session_id":"…"}
```

`status` is `allowed | allowed_warning | rejected`; `rateLimitType` one of `five_hour seven_day
seven_day_opus seven_day_sonnet seven_day_overage_included overage`; optional `utilization`,
`overageResetsAt`, `overageInUse`, `overageEnabled`, `surpassedThreshold` [kit]. A rejection with
`errorCode: "credits_required"` means the plan's included usage is used up [docs]. Only `allowed` was
observed. `resetsAt` is Unix seconds.

`get_usage` (`{"subtype":"get_usage","skip_behaviors":true}`) [obs, `account.jsonl`]: reply payload
`{session:{total_cost_usd,total_api_duration_ms,total_duration_ms,total_lines_added,total_lines_removed,model_usage},
subscription_type, rate_limits_available, rate_limits:{five_hour, seven_day:{utilization,utilization_precise,resets_at,…},
seven_day_opus, seven_day_sonnet, …about 30 more windows (mostly null), extra_usage:{is_enabled,monthly_limit,used_credits,currency,disabled_reason,…},
limits:[{kind:"weekly_all"|"weekly_scoped",group,percent,percent_precise,severity,resets_at,scope,is_active}],
meter:{show_from:70,warning:75,critical:90}, spend:{…}, seven_day_breakdown:{rows:[{key,display_name,percent,percent_of_limit}]},
model_scoped:[{display_name,utilization,resets_at}]}, behaviors:null}`. `resets_at` is ISO 8601 here.
The kit marks the shape experimental [kit]. `skip_behaviors` skips a scan of every transcript from
the last seven days [kit].

## Command line

What the spike runs [obs, the first `meta` line of every fixture]:

```
claude.exe --output-format stream-json --verbose --input-format stream-json
           --include-partial-messages --permission-prompt-tool stdio
           --setting-sources user,project,local --permission-mode default [--model haiku]
           [--resume <session-id>] [--thinking-display summarized] [--replay-user-messages]
```

- No `-p`. The kit never passes `-p`; `--input-format stream-json` with piped stdio is enough [kit,
  obs]. Claude Desktop starts its own bundled CLI the same way [obs, its process command line:
  `--output-format stream-json --verbose --input-format stream-json --permission-prompt-tool=stdio
  --setting-sources=user,project,local --permission-mode=default --include-partial-messages
  --await-initialize --thinking-display omitted --replay-user-messages --await-claim --settings {...}`].
- `--verbose` is required with `stream-json` output [docs; the kit always passes it].
- `--permission-prompt-tool stdio` sends permission prompts to the host as `can_use_tool` control
  requests. It is not listed in `claude --help` [obs]. The kit passes it when `canUseTool` is set [kit].
- `--permission-mode default` must be explicit: the owner's user settings set `defaultMode: "auto"`
  [obs: settings file; docs: the flag overrides `defaultMode`].
- `--thinking-display summarized` streams thinking text; without it the CLI sends `"updates"`, which
  carries token estimates and no text [obs, `thinking.jsonl` vs `thinking-summarized.jsonl`]. Values:
  `summarized omitted highlights` [kit].
- `--forward-subagent-text` exists as a flag [obs, `--help`]; the spike used the `initialize` field
  `forwardSubagentText: true` instead [obs, `subagent.jsonl`].
- Other flags the kit maps from options [kit]: `--thinking`, `--max-thinking-tokens`, `--effort`,
  `--max-turns`, `--max-budget-usd`, `--fallback-model`, `--agent`, `--json-schema`, `--continue`,
  `--fork-session`, `--resume-session-at <uuid>`, `--session-id <uuid>`, `--no-session-persistence`,
  `--allowedTools`, `--disallowedTools`, `--tools`, `--mcp-config`, `--strict-mcp-config`,
  `--add-dir`, `--plugin-dir`, `--include-hook-events`, `--await-initialize`, `--settings`,
  `--debug-file`.
- `--replay-user-messages` echoes each user message back with `"isReplay": true` and a `timestamp`
  [obs, `slash.jsonl`].

## Environment

Start from the normal user environment. The spike removes every name starting with `CLAUDE` or
`ANTHROPIC_`, plus `AI_AGENT API_TIMEOUT_MS DISABLE_AUTOUPDATER DISABLE_MICROCOMPACT
MCP_CONNECTION_NONBLOCKING MCP_SERVER_CONNECTION_BATCH_SIZE USE_LOCAL_OAUTH USE_STAGING_OAUTH
BUN_ENABLE_CRASH_REPORTING COREPACK_ENABLE_AUTO_PIN GIT_EDITOR NODE_OPTIONS` [obs: the spawn `meta`
line lists the 48 removed here]. None of these are in the owner's persisted user or machine
environment, so Feresa started from Explorer inherits none, but Feresa started from a Claude Code
terminal inherits all of them.

What leaving them in changed [obs, `hello-keep-env.jsonl` vs `error-auth-expired.jsonl`; identity
and IPC variables were never left in]:

- `CLAUDE_CODE_ENTRYPOINT=claude-desktop` gave a Desktop-flavoured session: extra tools `Artifact
  ArtifactComments ArtifactData`, an extra skill and agent.
- `CLAUDE_CODE_EMIT_STARTUP_TIMING` added a `startup_timing` object to `system/init`.
- The job held 28 processes instead of 22.

Variables the driver sets:

- Not `CLAUDE_CODE_ENABLE_TODO_TOOLS=1`, as Progress is set with Feresa's own `set_progress`:
  without it neither haiku nor the default model got the task tools (`TaskCreate TaskUpdate TaskGet TaskList`) [obs, `system/init.tools` in `thinking.jsonl`,
  `timing.jsonl`; with it, `todo.jsonl`]. `CLAUDE_CODE_ENABLE_TASKS=0` gives the old `TodoWrite`
  instead [docs, not observed].
- `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` when resuming, see Resume.
- `BUN_ENABLE_CRASH_REPORTING=0` and no `NODE_OPTIONS`, as the kit does [kit].
- `CLAUDE_CODE_ENTRYPOINT`: the kit sets `sdk-ts` when unset [kit]; the spike left it unset and the
  debug log reported `cc_entrypoint=sdk-cli` [obs].
- `CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1` and `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false`, set for
  `-p` runs too: in a chat turn they made no measurable difference (see Extra model calls); they
  keep a later CLI from starting those calls.

## Framing

- One JSON object per line both ways, UTF-8, ended by `\n`. No CRLF on stdout in any run [obs].
- stdout carries only JSON; stderr was empty except for one line on the bad-model failure
  (`[claude-code:unrecognized_model] {"model":…,"query_source":"sdk"}`) [obs].
- Lines are long: the initialize reply is about 90 KB, `get_context_usage` 56 KB, `system/init`
  20 to 30 KB, an `assistant` message carrying a thinking signature several KB [obs]. Read with a large
  buffer and no line limit.
- Fixture format: `{"ts": <unix ms>, "proc": <n>, "dir": "in"|"out"|"err"|"meta", "line": "<raw line>"}`.
  `proc` numbers the CLI processes of one scenario; `meta` lines are harness events (spawn with args
  and removed env, stdin_closed, kill_tree, exit). Account email and organisation, `sk-ant-` keys and
  JWT-looking strings are replaced before writing; a scan of all fixtures found none left.

## Session lifecycle

1. Spawn. The CLI runs `SessionStart` hooks and reports them (`system/hook_started` /
   `system/hook_response`, `hook_name` `SessionStart:startup`), plus plugin UI lines
   (`system/ui_status`, `system/ui_invalidate`) [obs].
2. Host writes `initialize`. Reply 1.14 to 1.84 s after spawn, median 1.31 s, in 34 of 35
   processes; 4.27 s once [obs, spawn `meta` line to reply in every fixture]. A user
   message written right after `initialize`, before the reply, is accepted and queued [obs, every
   `timing.jsonl` run].
3. Host writes a user message. The CLI answers with `command_lifecycle` `queued` then `started` (keyed
   by the message `uuid`), then `system/init` (once per turn), then `system/status`
   `{"status":"requesting","user_message_uuids":[…]}` [obs].
4. The reply streams as `stream_event` lines with complete `assistant` messages in between, tool
   traffic, `rate_limit_event`, then one `result` [obs]. Then `command_lifecycle` `completed`
   (`cancelled` after an interrupt) [obs].
   A turn the CLI starts by itself, as when a background task reports, has no `command_lifecycle`:
   it opens with `system/init` [obs, `background-tasks.jsonl`, `stop-task.jsonl`].
5. The first turn of a process is slow to complete: `completed` came 0.4 to 19.4 s after its `result`
   (later turns: 4 to 10 ms), and a message queued in that window waits for it [obs, see Follow-up].
6. Idle: nothing but plugin UI lines. No `system/init` before the first user message [obs].
7. Closing stdin makes the CLI exit 0.5 to 1.4 s later with every process of its tree gone [obs, all
   `exit` meta lines; one run took 10.9 s]. The bad-model run exited with code 1.

## Host to CLI messages

User message [obs]:

```json
{"type":"user","session_id":"","message":{"role":"user","content":[{"type":"text","text":"In three short sentences, say what a lighthouse keeper does."}]},"parent_tool_use_id":null,"uuid":"d938e5f3-c74a-49ff-baed-f3ef88da4b19"}
```

- The kit's shape for a string prompt [kit]. The `uuid` is optional; the CLI echoes it in
  `command_lifecycle.command_uuid`, `status.user_message_uuids`, `stream_event.user_message_uuid(s)`,
  `assistant.user_message_uuid(s)` and `result.user_message_uuid(s)` [obs]. Always send one.
- Image: a base64 block before the text block works; haiku named the colour of a 16x16 red PNG [obs,
  `image.jsonl`]: `{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBOR..."}}`.
- Optional fields: `priority` (`"next"` default: delivered at the next tool boundary of a running
  turn; `"later"`: after the turn; `"now"`: interrupt; see Follow-up). From source, not observed: `shouldQuery:false`,
  `client_composed:true` (no `@path` expansion or slash dispatch), `pasted_content` [kit, docs].
- Slash commands are plain user text (`"/context"`) [obs].

Control request and response, same envelope both ways [obs]:

```json
{"type":"control_request","request_id":"feresa-1-2","request":{"subtype":"interrupt"}}
{"type":"control_response","response":{"subtype":"success","request_id":"feresa-1-2","response":{"still_queued":[]}}}
{"type":"control_response","response":{"subtype":"error","request_id":"feresa-1-5","error":"Cannot set permission mode: must be one of acceptEdits, auto, bypassPermissions, default, dontAsk, plan","error_code":"invalid_mode"}}
```

`request_id` is any string unique among the sender's open requests [kit, obs]. `control_cancel_request
{request_id}` withdraws an open request either way; from source, not observed.

## CLI to host messages

Seen [obs]: `stream_event`, `assistant`, `user`, `result`, `rate_limit_event`, `command_lifecycle`,
`conversation_reset`, `control_request`, `control_response`, and `system/` `init status
thinking_tokens task_started task_progress task_updated task_notification compact_boundary
hook_started hook_response commands_changed background_tasks_changed ui_status ui_invalidate`.

`stream_event` [obs, `text-turn.jsonl`]: one Messages API stream event in `event`, plus
`session_id parent_tool_use_id uuid api_message_id`. `message_start` also carries `ttft_ms`,
`thinking_display`, `user_message_uuid(s)` and, on an automatic re-run, `resume_reason:
"interrupted_turn"`.

```json
{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"A lighthouse kee"}},"session_id":"9853c251-…","parent_tool_use_id":null,"uuid":"8e96a91b-…","api_message_id":"msg_011CiBfmzSGRAMGSwtG4RMHQ"}
```

Delta types seen: `text_delta`, `input_json_delta` (tool input), `thinking_delta`, `signature_delta`
[obs].

`assistant` [obs]: one message **per content block**, sent when that block is complete and before
its `content_block_stop`; blocks of one API message share `message.id`. Fields beyond `message`:
`parent_tool_use_id session_id uuid timestamp request_id user_message_uuid(s)`. A failed request
gives a synthetic one (`"model":"<synthetic>"`, `error`, `is_api_error_message: true`, and
`api_error_status`/`api_error_type` when the API answered).

`user` [obs]: tool results (`content:[{"type":"tool_result","tool_use_id",…}]` plus a structured
`tool_use_result`), the interrupt marker `"[Request interrupted by user]"`, a subagent's prompt
(with `parent_tool_use_id` and `agent_id`), and replays with `--replay-user-messages`.

`result` [obs, `text-turn.jsonl`], trimmed:

```json
{"type":"result","subtype":"success","is_error":false,"num_turns":1,"result":"A lighthouse keeper tends a lamp…","stop_reason":"end_turn","terminal_reason":"completed","duration_ms":2309,"duration_api_ms":1357,"total_cost_usd":0.00500258,"usage":{"input_tokens":2,"cache_creation_input_tokens":22985,"cache_read_input_tokens":21878,"output_tokens":116,"output_tokens_details":{"thinking_tokens":0},"service_tier":"standard","iterations":[…]},"modelUsage":{"claude-haiku-5-5":{"inputTokens":1078,"outputTokens":158,"contextWindow":1000000,"maxOutputTokens":128000,"costUSD":0.00500258,…}},"permission_denials":[],"user_message_uuid":"d938e5f3-…","user_message_uuids":["d938e5f3-…"],"queued_turn_count":0,"result_index":0,"model_usage_since_last_result":{…},"subagent_stats":{…},"fast_mode_state":"off","credential_expires_at":"2027-01-18T05:55:47.328Z","session_id":"…","uuid":"…"}
```

`terminal_reason` seen: `completed`, `api_error`, `aborted_streaming` [obs]; the full list is in the
docs. `total_cost_usd` is the list price even on a subscription [obs: `modelUsage[].costBasis:"list"`].

Failed turns [obs]:

| fixture | cause | assistant | result |
|---|---|---|---|
| `error-bad-model.jsonl` | `--model claude-nonexistent-9` | synthetic, `error:"model_not_found"`, `api_error_status:404`, `api_error_type:"not_found_error"` | `subtype:"success"`, `is_error:true`, `terminal_reason:"api_error"`, `api_error_status:404`, `result` = the message |
| `error-auth-expired.jsonl` | expired login | synthetic, `error:"authentication_failed"` | same, `api_error_status:null`, `result:"Failed to authenticate: OAuth session expired and could not be refreshed"` |
| `stop.jsonl` | interrupt | partial text block | `subtype:"error_during_execution"`, `is_error:true`, `terminal_reason:"aborted_streaming"`, `errors:["[ede_diagnostic] …"]` |

Assistant `error` values [kit]: `authentication_failed oauth_org_not_allowed account_on_hold
verification_required billing_error rate_limit overloaded invalid_request model_not_found server_error
unknown max_output_tokens cloud_credential_error`.

Thinking [obs]: `content_block_start {"type":"thinking","thinking":"","signature":""}`, then
`thinking_delta`s, a `signature_delta`, and `system/thinking_tokens {estimated_tokens,
estimated_tokens_delta, user_message_uuid}` beside them. With the default display (`"updates"`) every
`thinking_delta.thinking` is empty; with `--thinking-display summarized` it carries the summary text.
The `assistant[thinking]` message keeps `thinking: ""` plus the signature. Haiku thinks too.

Subagents (`Agent` tool, init lists it as `Task`) [obs, `subagent.jsonl`]: `system/task_started
{task_id, tool_use_id, description, subagent_type, task_type:"local_agent", prompt, is_backgrounded}`,
`task_progress`, `task_updated {patch:{status:"completed"}}`, `task_notification {status, summary,
output_file, usage}`. With `forwardSubagentText: true` in `initialize`, the subagent's whole
conversation arrives as `assistant`/`user` messages carrying `parent_tool_use_id` (the Agent call's
id) and `agent_id`; without it only the subagent's prompt arrived. The Agent result's
`tool_use_result` has `status agentId agentType content resolvedModel totalDurationMs totalTokens
totalToolUseCount usage`. A foreground Bash call also produced `task_started`/`task_notification` with
`task_type:"local_bash"` [obs, `followup-midturn.jsonl`].

Background subagents (`run_in_background: true`) [obs, owner's chats; `background-agent.jsonl` is
built in their shape]: `task_started` has `is_backgrounded: true`; the Agent result comes at once,
its text beginning "Async agent launched successfully." and `tool_use_result {isAsync: true, status:
"async_launched", agentId, outputFile, …}`; the subagent's messages keep arriving with
`parent_tool_use_id` after the turn's `result`. When it stops, Claude Code queues the main agent a
user message `<task-notification>` with `<task-id> <tool-use-id> <output-file> <status> <summary>
<note> <result>`; the same agent may notify again if it is resumed.

Auto mode [obs, owner's chats]: `system/permission_check_status {status: "checking" | "done",
tool_use_id}` brackets each tool call's safety check. Also seen: `system/vcs_state_changed {branch,
cwd, kind}`, `system/dev_intent {kind, trigger}`, and `tool_progress {tool_name, tool_use_id:
"<id>-heartbeat-<n>", parent_tool_use_id: <id>, elapsed_time_seconds, heartbeat: true}` while a tool
call runs long.

Compaction [obs, `compact.jsonl`]: `/compact` gives `system/status`, `SessionStart:compact` hooks,
`system/compact_boundary {compact_metadata:{trigger:"manual",pre_tokens:44842,post_tokens:15839,…}}`,
two string-content `user` messages, and a `result` with `num_turns: 0`.

## Permissions and tools

`can_use_tool` [obs, `permission.jsonl`]:

```json
{"type":"control_request","request_id":"85406828-…","request":{"subtype":"can_use_tool","tool_name":"Bash","display_name":"Bash","input":{"command":"echo feresa-always > always.txt","description":"Write feresa-always string to always.txt"},"description":"Write feresa-always string to always.txt","permission_suggestions":[{"type":"addRules","rules":[{"toolName":"Bash","ruleContent":"echo feresa-always *"}],"behavior":"allow","destination":"localSettings"},{"type":"addDirectories","directories":["D:\\…\\out\\sandbox"],"destination":"session"}],"blocked_path":"D:\\…\\out\\sandbox\\always.txt","tool_use_id":"toolu_01N2yVPc8takq8gsphG2YYKT"}}
```

- Answers [obs]: allow `{"behavior":"allow","updatedInput":<input>}`; deny `{"behavior":"deny","message":"…"}`.
  A denial becomes a `tool_result` with `is_error: true` and the message as content, the model reads
  it, and `result.permission_denials` lists `{tool_name, tool_use_id, tool_input}`. Optional
  `interrupt: true` on deny and `decisionClassification` on allow are from source [kit].
- Read-only commands such as `echo x` did not prompt; `> file` did [obs].
- "Always allow" [obs]: add `updatedPermissions` to the allow answer. The suggestions default to
  `destination: "localSettings"`, which would write the project's `.claude/settings.local.json`;
  rewriting it to `"session"` keeps the rule in memory. For `node -e "…"` the session rule held and
  the repeat ran with no prompt (`always.jsonl`). For a command with a redirect the repeat prompted
  again: the rule covers the command, but the write to `blocked_path` is checked on its own in
  `default` mode (`permission.jsonl`, last turn).
- `Write`/`Edit` prompts carry `description: "<file name>"` and the suggestion `{"type":"setMode",
  "mode":"acceptEdits","destination":"session"}` [obs, `edit-diff.jsonl`].
- MCP tools of the user's servers come through the same request; the spike denied them all.
- Requests can also carry `decision_reason`, `title`, `agent_id`, `suppress_always_allow_rule`,
  `default_to_no`, `matched_ask_rule`: from source, not observed. The CLI may withdraw an open prompt
  with `control_cancel_request`: from source, not observed.

`tool_use_result` shapes [obs]:

| tool | shape |
|---|---|
| Bash | `{stdout, stderr, interrupted, isImage, noOutputExpected}` |
| Write (new file) | `{type:"create", filePath, content, structuredPatch:[], originalFile:null, userModified}` |
| Edit | `{filePath, oldString, newString, originalFile, replaceAll, userModified, structuredPatch:[{oldStart, oldLines, newStart, newLines, lines:[" name = feresa","-colour = red","\\ No newline at end of file","+colour = blue",…]}]}` |
| Read | `{type:"text", file:{filePath, content, numLines, startLine, totalLines}}` |
| denied call | the string `"Error: <deny message>"` |
| AskUserQuestion | `{questions, answers}` |
| ExitPlanMode | `{plan, isAgent, filePath, hasTaskTool}` |
| TaskCreate / TaskUpdate | `{task:{id, subject, description}}` / `{success, taskId, updatedFields, statusChange:{from, to}}` |
| ToolSearch | `{matches, query, total_deferred_tools, pending_mcp_servers?}` |

AskUserQuestion [obs, `ask.jsonl`]: arrives as `can_use_tool` with `input.questions:[{question, header,
options:[{label, description}], multiSelect}]`, no suggestions. Answer allow with `updatedInput` =
the input plus `answers: {"<question>": "<label>"}`; the model gets "Your questions have been
answered: …".

Plan mode [obs, `plan-exit.jsonl`, `modes.jsonl`]: after `set_permission_mode plan` the model wrote
its plan to `~/.claude/plans/<slug>.md` with `Write` (no prompt), loaded `ExitPlanMode` through
`ToolSearch`, then the CLI sent `can_use_tool` for `ExitPlanMode` with `input:{plan, planFilePath}`,
`requires_user_interaction: true`, no suggestions. Allowing it with `updatedPermissions:
[{"type":"setMode","mode":"default","destination":"session"}]` moved the session to `default`
(`system/status {permissionMode:"default"}`) and the model carried out the plan, asking for its
`Write`. Denying it kept the session in plan mode.

To-dos [obs, `todo.jsonl`]: with `CLAUDE_CODE_ENABLE_TODO_TOOLS=1` the model loaded `TaskCreate`
and `TaskUpdate` through `ToolSearch` and called them with no prompt. No separate to-do message
exists; the driver builds the list from these calls and their `tool_use_result`.

Many built-in tools are deferred (`ToolSearch` loads them): `ExitPlanMode`, `TaskCreate`,
`TaskUpdate` here [obs]. An MCP tool whose `tools/list` entry has
`_meta: {"anthropic/alwaysLoad": true}` is not: the model called `set_progress` with no `ToolSearch`
first [obs].

## Control requests, host to CLI

Observed on an idle session [obs, `controls.jsonl`, `account.jsonl`]; replies came 0 to 25 ms after
the request (`get_context_usage` 74 ms):

| request | reply |
|---|---|
| `{"subtype":"initialize"}` | success; payload keys `commands agents output_style available_output_styles models account pid claude_code_version current_permission_mode capabilities …`; envelope also has `pending_permission_requests: []`, `pending_user_dialog_requests: []` |
| `set_permission_mode` `plan` / `acceptEdits` / `default` | `{"mode":"plan"}`, then `system/status {status:null, permissionMode:"plan"}`; the next turn's `system/init.permissionMode` matches |
| `set_permission_mode` `not-a-mode` | error `invalid_mode` |
| `{"subtype":"set_model","model":"sonnet"}` | `{"model":"claude-sonnet-5-5"}`; the next turn ran on it (`modes.jsonl`) |
| `set_model` `default` | `{"model":"claude-opus-5-5"}` |
| `set_model` `not-a-model-xyz` | error `check_failed` ("Unable to validate model"): unknown names are checked against the API |
| `{"subtype":"set_max_thinking_tokens","max_thinking_tokens":2048}` | success, no payload |
| `{"subtype":"interrupt"}` | `{"still_queued":[]}` (idle and mid-turn) |
| `{"subtype":"background_tasks","tool_use_id":"…"}` | `{"backgrounded":true}`, or `false`; see Follow-up |
| `{"subtype":"cancel_async_message","message_uuid":"…"}` | `{"cancelled":true}` while the message is queued, `false` after |
| `mcp_status` | `{"mcpServers":[{name, status, config, transport, scope, source}]}` |
| `get_context_usage` | the `/context` data |
| `get_settings` | `{effective, sources, served_settings_state, applied}` |
| `get_usage` | see "Which account" |
| `no_such_subtype` | error `unsupported_request` |

All request subtypes in the kit [kit]: `initialize interrupt can_use_tool set_permission_mode set_model
set_max_thinking_tokens rename_session set_color mcp_status get_context_usage get_session_cost
list_models get_usage get_binary_version mcp_call file_suggestions hook_callback mcp_message
rewind_files cancel_async_message read_file seed_read_state mcp_set_servers register_repo_root
reload_plugins reload_skills reload_output_styles mcp_reconnect mcp_toggle set_has_subscribers
stop_task background_tasks get_task_output apply_flag_settings get_settings get_hooks_listing
update_settings elicitation request_user_dialog list_permission_rules mcp_read_resource`.

`initialize` fields [kit; `forwardSubagentText` observed]: `hooks`, `sdkMcpServers`, `jsonSchema`,
`systemPrompt`, `appendSystemPrompt`, `planModeInstructions`, `agents`, `title`, `skills`,
`promptSuggestions`, `agentProgressSummaries`, `forwardSubagentText`, `supportedDialogKinds`,
`perTaskStopAffordance`.

## Control requests, CLI to host

- `can_use_tool`: observed, see Permissions.
- `hook_callback {callback_id, input, tool_use_id}`: observed, see Hooks.
- From source, not observed: `mcp_message {server_name, message}` for host-run MCP servers, answered with
  `{"mcp_response": …}`; `elicitation`; `request_user_dialog` (only for kinds declared in
  `supportedDialogKinds`). Every request needs an answer or the turn waits [kit].

## Hooks [obs, `hooks.jsonl`, 2.1.355]

`initialize` takes `hooks: {<event>: [{matcher, hookCallbackIds, timeout}]}`, `timeout` in seconds.
Claude Code then sends `hook_callback` for each matching call. `input` holds `hook_event_name`,
`tool_name`, `tool_input`, `cwd`, `session_id`, `transcript_path`, `prompt_id`, `permission_mode`,
`model`, `tool_use_id`, and after the tool also `tool_response` and `duration_ms`. `agent_id` and
`agent_type` are there only for a call a subagent makes; the `Agent` call itself has none.

- `{}` changes nothing; a permission request may still follow.
- `PostToolUse`, `{hookSpecificOutput: {hookEventName, additionalContext}}`: the agent that made the
  call reads the text with the result, main agent and subagent alike. No turn starts for it. The
  model weighs whether to trust it, so it should state facts and say who speaks.
- `PreToolUse`, `{hookSpecificOutput: {hookEventName, permissionDecision: "deny",
  permissionDecisionReason}}`: the command does not run, and its result is the error
  `PreToolUse:Bash hook error: <reason>`.
- `SubagentStart` [obs, 2.1.358], without a matcher for every kind of agent, `{hookSpecificOutput:
  {hookEventName, additionalContext}}`: the subagent reads the text before its task, `Explore` too,
  and the main agent does not. `input` has `cwd`, `agent_id` and `agent_type`, and no tool.
- `Stop` [obs, 2.1.358], at the end of every turn but an interrupted one and before its `result`:
  `input.session_crons` lists the wake-ups that are set, both `ScheduleWakeup` and `CronCreate`:
  `{id, schedule, recurring, prompt, next_fire_at}`, `next_fire_at` in ms, at times with a fraction,
  and `loop: true` for a `ScheduleWakeup`. One that has come is gone from the next list. A
  `CronCreate` with `durable` is not in it. Its turn starts with a `command_lifecycle` `started` that
  has `wakeup_source` (`loop_wakeup` or `schedule_wakeup`). Nothing tells of one that does not come.
- From the docs, not observed: a call that failed, a command with a non-zero exit code included,
  sends `PostToolUseFailure` in place of `PostToolUse`, with `error` for `tool_response` and the same
  answer under its own `hookEventName`.
- From the docs, not observed: with no answer in time `PostToolUse` carries on and `PreToolUse`
  blocks the call.

## Interrupt [obs, `stop.jsonl`]

Interrupt sent after 15 text deltas, 16.0 s into the turn (most of it thinking). The receipt
`{"still_queued":[]}` came 14 ms later and before the result. Then: the partial text as an
`assistant` message, a `user` message `"[Request interrupted by user]"`, `content_block_stop`,
`message_delta`, `message_stop` with `abandoned_blocks:{api_message_id, from_block_index}`, and the
`result` (`error_during_execution`, `aborted_streaming`) 31 ms after the request. No text deltas after
the interrupt. `command_lifecycle` `cancelled`. The process stayed up and the next turn answered in
1.6 s. `cancel_queued: true` also drops queued messages: from source, not observed.

## Follow-up while a turn runs

- During a tool call [obs, `followup-midturn.jsonl`]: written 3.9 s into the turn while `ping` ran.
  `queued` at once, `started` at 8.3 s when the tool result went back, folded into the same turn: one
  `result` at 9.7 s listing both uuids in `user_message_uuids`, and the answer covered both. No echo
  of the folded message, no second `system/init`.
- Right after a result [obs, `followup-queued.jsonl`]: haiku finished the first answer in 2 s, so
  the follow-up went in 0.2 s after the `result`. It sat `queued` until the first turn's `completed`
  19.4 s later, then ran as its own turn. The first turn of every process showed this tail (0.4 to
  19.4 s); the debug log of a similar run shows the owner's `aws-mcp` server taking 15.2 s to fail
  its connection and the `effortless` plugin running `claude` after the turn. Which of these holds
  the queue was not proven.
- During a text-only answer [obs, `claude` 2.1.332, haiku, scratch folder]: a follow-up written
  mid-answer sat `queued` until the turn's `completed` (no tool call ended in between), then ran as
  its own turn.
- `interrupt` while a follow-up is queued [obs, same run]: the reply was `{"still_queued":[<its
  uuid>]}`, the turn ended `error_during_execution`/`aborted_streaming` with `command_lifecycle`
  `cancelled`, and the queued follow-up `started` 0.2 s later as the next turn.
- `priority: "now"` on the follow-up itself [obs, same run]: the running turn was aborted at once
  (`result` `success`, `terminal_reason: "aborted_streaming"`) and the follow-up started. Not used:
  it throws the reply away. `"later"`: from source, not observed.
- `background_tasks` with the running call's `tool_use_id` [obs, `claude` 2.1.357, haiku, a Bash call
  and an Agent of 20 s each]: the call moves to the background and carries on, and a follow-up that
  was `queued` is `started` at once, in the same turn (one `result` with both uuids). Before the
  `{"backgrounded":true}` reply come `background_tasks_changed` and `task_updated`
  `{patch:{is_backgrounded:true}}`; after it the tool result ("Command was manually backgrounded…",
  "Async agent launched successfully…"). Feresa's "Send now" relies on this.
- The reply is `{"backgrounded":false}`, and nothing moves, until Claude Code has given
  `system/task_started` with `is_backgrounded:false` for that call: at once for an Agent, about 3.3 s
  after it began for a command [obs, same run]. A subagent's own command carries
  `owned_by_subagent:true` and `parent_task_id`.

## Resume [obs, `resume.jsonl`]

- Killing the tree mid-answer (after 12 text deltas) left the user message in the transcript but none
  of the partial answer.
- `--resume <id>` with `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1`: the CLI re-ran the cut-off turn by
  itself, with no user message: `command_lifecycle started` under a CLI-made uuid, `message_start`
  with `resume_reason: "interrupted_turn"` and the original message's uuid, a fresh full answer, a
  normal `result` 13.1 s after spawn. The same happened earlier for a turn that had ended in an API
  error.
- The user line of a message in the transcript has the `uuid` it was sent with, and a copy of the
  first lines under a new id (file name, and `sessionId` in each line) resumes knowing only those
  [obs, `claude` 2.1.358, haiku, in scratch folders]. Rewind and fork are built on both
  (`crates/core/src/rewind/transcript.rs`).
- A message still queued when the process is killed is lost [obs, `claude` 2.1.355, haiku,
  `real_claude_resumes_with_a_message_behind_the_turn` in `crates/agents/tests/claude_real.rs`]: a
  second message written while the turn ran `ping`, then a kill 3 s later, before its `started`. The
  transcript had only an `enqueue` with no text for it, and the resumed process neither named nor
  answered it in the 25 s after its turn. So the host has to write such a message again.
- Every message of the owner's gets a `command_lifecycle started`, in the order written, whether it
  starts a turn (`hello.jsonl`, `slash.jsonl`, `error-auth-expired.jsonl`), waits behind one
  (`followup-queued.jsonl`) or is folded into it (`followup-midturn.jsonl`) [obs]. The core counts a
  message as read only then. The exceptions: `context-usage.jsonl` and `background-tasks.jsonl` hold
  no lifecycle lines at all, where the turn's `result` has to do, and a resume of a conversation that
  is gone gives a `result` with no `started` (`resume-gone.jsonl`).
- A message written during the automatic re-run is an ordinary follow-up [obs, same run]: written at
  the re-run's `command_lifecycle started`, it was `queued` at once, `started` when the re-run's
  tool result went back, and answered in the same turn.
- The re-run's `command_lifecycle started` came 0.1 s before the `initialize` reply [obs,
  `resume.jsonl`], so a resumed process that has replied and started nothing has no turn to re-run
  [inferred, not observed].
- Without the variable the resumed process did nothing for 20 s; a "continue" message then got a
  normal turn.
- Cache: the automatic re-run read 21 878 cached tokens and wrote 23 072; the manual "continue"
  read 44 921 and wrote 5 599. Why the re-run missed the session part of the cache is not known.
- `SessionStart:resume` hooks run and `system/init` carries the old `session_id`. Transcripts live in
  `~/.claude/projects/<cwd with non-alphanumerics replaced by '-'>/<id>.jsonl` [obs, docs].

## Added instructions [obs, 2.1.358, haiku, a code word in each text]

Two texts: `--append-system-prompt`, and the `instructions` of an MCP server's `initialize` answer.

| Chat | Appended text | The server's text |
|---|---|---|
| new | there | there |
| resumed with other texts | the first one | the first one |
| resumed with a text it did not have at first | not there | – |
| resumed with other texts and `--system-prompt-snapshot off` | the new one | the first one |
| after `/compact`, with other texts | the new one | the new one |
| a subagent | not there | not there |

`--system-prompt-snapshot` is `on` by default: the prompt is recorded with the conversation's first
request and sent as recorded until a compaction. With `off`, changed texts had 5,600 and 8,500 of
26,000 tokens written to the prompt cache again; with `on`, about 200.

A server's `instructions` are cut after 4,096 characters, `… [truncated]` included [obs, 2.1.358,
against a pretend API that kept the request, so without tokens]; before 2.1.296 after 2,048, and a
tool's description that is loaded by search after 16,384 [docs]. A hook's `matcher` may be a regular
expression with a lookahead: `mcp__(?!feresa__).*[Cc]ommand.*` fired for another server's
`run_command` and `execute_sequence`, not for its `click_element` nor for Feresa's. A `PreToolUse`
hook's `additionalContext` reaches the model beside the call's result, and the call runs [obs, the
same way].

## Slash commands [obs, `slash.jsonl`]

Local commands answer without a model call: a synthetic `assistant` message with
`local_command_source` and `local_command_run: {command, args}`, then a `result` with `num_turns: 0`.
`/cost` runs as `/usage`. `/clear` emits `conversation_reset {new_conversation_id, trigger:"clear"}`,
`system/background_tasks_changed`, `SessionStart:clear` hooks, and changes `session_id`. Seen: `/cost
/context /model /clear /compact`.

## Timing [obs, `timing.jsonl`, default model `claude-fable-5-2`, 5 runs]

| ms | run 1 | 2 | 3 | 4 | 5 | median |
|---|---|---|---|---|---|---|
| spawn to initialize reply | 1240 | 1261 | 1290 | 1284 | 1375 | 1284 |
| spawn to `system/init` | 2207 | 2193 | 2178 | 2242 | 2436 | 2207 |
| cold: spawn to first text delta | 4473 | 3779 | 4344 | 5186 | 5035 | 4473 |
| warm: message to first text delta | 2896 | 3437 | 2981 | 2565 | 2430 | 2896 |

Cold runs write the message at spawn. Four of five cold answers began with a thinking block. Cache:
runs 1 and 2 read 22.5k and wrote 22.9k tokens; runs 3 to 5 read 45.5k and wrote 0, so the prefix
cache carries across processes. Warm turns read 45.5k and wrote 5.5k. On haiku, message to first text
delta was 1.7 to 1.9 s after the initialize reply (`hello.jsonl`, `text-turn.jsonl`).

## Extra model calls [obs, `extra-calls.jsonl`, haiku, one "hi" turn each]

The debug log counted two `/v1/messages` requests in both runs, with and without
`CLAUDE_CODE_DISABLE_TERMINAL_TITLE=1` and `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false`: the turn
(`source=sdk`) and one `source=side_query` that the log ties to the owner's `effortless` plugin
(`$.model.complete (effortless): claude-haiku-5-5`). No title or prompt-suggestion request was seen in
either. The default-model sessions also list haiku in `modelUsage` for the same reason.

## Windows: find, start, kill

- Find: WinGet puts the package folder on PATH here
  (`%LOCALAPPDATA%\Microsoft\WinGet\Packages\Anthropic.ClaudeCode_Microsoft.Winget.Source_8wekyb3d8bbwe\claude.exe`);
  other installs use a `Links\claude.cmd` or npm `.cmd` shim [obs; T3 Code's `ClaudeExecutable.ts`].
  Walk PATH for `claude.exe` yourself: `CreateProcess` does not apply PATHEXT to a bare name and
  cannot run a `.cmd` without `cmd.exe`.
- Start: `CREATE_NO_WINDOW` (0x08000000), all three streams piped, working directory set [obs]. The
  kit uses Node's `windowsHide: true` [kit].
- Kill: a Job Object with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`; `TerminateJobObject` ended the whole
  tree (16 to 28 processes: MCP servers, hooks, shells) and the job count went to 0 every time; the
  root exits with code 1 [obs]. T3 Code also uses a job; Orca runs `taskkill /pid N /T /F`.
- Graceful stop: end stdin [obs]. The kit ends stdin, waits 2 s, and on Windows 5 s more before a hard
  kill [kit].

## Scenario verdicts

| | scenario | verdict |
|---|---|---|
| a | hello, first text delta | works; haiku 1.7 to 1.9 s message to first delta |
| b | permission allow / deny / always | works; "always" needs the suggestions rewritten to `session`, and does not cover redirect writes |
| c | interrupt mid-answer | works; receipt in 14 ms, result in 31 ms, session usable after |
| d | runtime mode and model change | works; both take effect on the next turn |
| e | follow-up while working | works; folded into the running turn at the next tool boundary |
| f | kill and resume | works; with the variable the cut-off turn re-runs by itself; partial answer is lost |
| g | timing | cold 4.5 s, warm 2.9 s median to first text delta on the default model |
| h | `system/init` fields | works (below) |
| i | extra model calls | none from the CLI in either setting; one per turn from the owner's plugin |
| j | image | works |
| k | extras | thinking, tools, subagents, to-dos, plan exit, AskUserQuestion, compaction, slash commands, two failure kinds all observed; API retries (`system/api_retry`) not observed |

`system/init` fields observed: `type subtype cwd session_id tools mcp_servers model permissionMode
slash_commands terminal_slash_commands apiKeySource claude_code_version output_style agents skills
plugins capabilities analytics_disabled product_feedback_disabled served_by_anthropic uuid
sandbox_enabled memory_paths original_cwd additional_directories messaging_socket_path
fast_mode_state fast_mode_disabled_reason per_turn_effort_active ultrathink_available
ultrathink_typed_raises view_mode powershell_path user_message_uuids` (+ `startup_timing`, see
Environment). `tools` varies between turns (115 to 169) as MCP servers finish connecting; the
`capabilities` list is the feature-detection hook.

## Gotchas

1. A failed turn ends in `result` with `"subtype":"success"` and `"is_error":true`. Check `is_error`.
2. `system/init` comes per turn after the user message, not at process start.
3. `assistant` messages are per content block, not per API message.
4. User settings can set `defaultMode`; always pass `--permission-mode`.
5. Permission suggestions default to `localSettings` (a file write in the user's project).
6. A parent Claude session's environment changes the child; scrub it. `ANTHROPIC_API_KEY` would
   silently switch billing away from the subscription.
7. The task tools need `CLAUDE_CODE_ENABLE_TODO_TOOLS=1` on these models.
8. Default thinking display sends no thinking text; pass `--thinking-display summarized` to show it.
9. The user's plugins, hooks, MCP servers and auto-memory all load. In this spike: the sandbox sat in
   the Feresa repo, so the session read the repo's memory and ran its subagent on Opus "per your
   Feresa subagent rule"; a plugin made its own model call each turn; a broken MCP server held the
   queue after the first turn.
10. `/clear` changes the session id mid-process.
11. The first turn's `completed` can lag its `result` by many seconds; a message sent then waits.
12. Git Bash rewrites a lone `/cost` argument into a path; set `MSYS_NO_PATHCONV=1` for the harness.
13. Job assignment happens just after `CreateProcess`, so a grandchild started in that gap could
    escape. The driver should create the process suspended or use `PROC_THREAD_ATTRIBUTE_JOB_LIST`.
14. Other cargo builds on this PC hold the shared package-cache lock; the spike builds with a private
    `CARGO_HOME` under `out/` and `--offline`.

## Verdict: drive stream-json directly

Feresa's Rust core should speak stream-json to the installed `claude.exe` itself, without the kit
in a helper program. Reasons:

- Every scenario worked over the plain wire from Rust, including the unpublished control messages.
  The kit adds nothing on the wire that the driver cannot send: it starts this same binary with
  flags and exchanges these same lines [kit, obs]. Claude Desktop does the same.
- A helper would bring a Node or Bun runtime, a second process to supervise and kill, and a second
  protocol between the core and the helper, while the job-object tree kill, console-less start and
  env scrubbing would still be needed around it.
- It keeps the official path: the user's own installed CLI, signed in with their subscription, run
  the way the official SDK and Claude Desktop run it.

Risk: the control protocol is unpublished and moves with the CLI, which updates itself. Mitigate:
read `claude --version` and the `capabilities` list in `system/init`, ignore unknown message types
and fields, answer unknown control requests with an error, replay these fixtures in tests, and
re-record them when the CLI's minor version changes. Use the kit's `sdk.d.ts` as the reference for
field meanings, matched to the CLI version.

### Command line and environment for the driver

```
claude.exe --output-format stream-json --verbose --input-format stream-json
           --include-partial-messages --permission-prompt-tool stdio
           --setting-sources user,project,local --permission-mode <default|acceptEdits|plan>
           --thinking-display summarized
           [--model <alias or id>] [--resume <session-id>] [--append-system-prompt <rules>]
```

- Process: `claude.exe` found on PATH (or its shim's target), cwd = the project, `CREATE_NO_WINDOW`,
  stdin/stdout/stderr piped, placed in a kill-on-close Job Object before it runs.
- Environment: the user's environment minus every `CLAUDE*` and `ANTHROPIC_*` name and `AI_AGENT
  API_TIMEOUT_MS DISABLE_AUTOUPDATER DISABLE_MICROCOMPACT MCP_CONNECTION_NONBLOCKING
  MCP_SERVER_CONNECTION_BATCH_SIZE USE_LOCAL_OAUTH USE_STAGING_OAUTH COREPACK_ENABLE_AUTO_PIN GIT_EDITOR
  NODE_OPTIONS`; then set `BUN_ENABLE_CRASH_REPORTING=0` and
  `CLAUDE_CODE_QUESTION_PREVIEW_FORMAT=markdown` (AskUserQuestion's options then carry a `preview`), and
  `CLAUDE_CODE_RESUME_INTERRUPTED_TURN=1` when resuming.
- First line written: `{"type":"control_request","request_id":"…","request":{"subtype":"initialize","forwardSubagentText":true}}`.
  Check the reply's `account` (see "Which account"), then send user messages with a `uuid` each.
- Answer every `can_use_tool`. Stop with `interrupt`; end with stdin close, then `TerminateJobObject`
  after a grace period.

### Fixtures for the driver task

All under `crates/agents/tests/fixtures/`. Model turns on haiku unless noted.

| file | scenario | what it shows |
|---|---|---|
| `text-turn.jsonl` | `hello --prompt …` | plain text turn with partial messages: 31 `text_delta`s, `assistant`, `rate_limit_event`, `result` |
| `hello.jsonl` | `hello` | shortest text turn (one delta); lifecycle, `system/init`, `credential_expires_at` |
| `thinking.jsonl` | `extras --steps thinking` (default model) | thinking with display `updates`: empty `thinking_delta`s, `signature_delta`, `system/thinking_tokens` |
| `thinking-summarized.jsonl` | same, `--thinking-display summarized` | thinking text in `thinking_delta` |
| `permission.jsonl` | `permission` | tool needing permission: allowed (turn 2), denied with message (turn 3), always-allow sent (turn 4), redirect re-prompted (turn 5); turn 1 shows a read-only command that did not prompt |
| `always.jsonl` | `always` | always-allow with a `session` rule honoured on the repeat |
| `edit-diff.jsonl` | `extras --steps edit` | `Write` create and `Edit` with `structuredPatch`, both prompted and allowed |
| `ask.jsonl` | `extras --steps ask` | AskUserQuestion request and answer |
| `plan-exit.jsonl` | `extras --steps plan` | plan mode, plan file write, `ExitPlanMode` allowed with `setMode`, then implementation |
| `modes.jsonl` | `modes` | mode changes, `ExitPlanMode` denied, `set_model` then a turn on the new model |
| `todo.jsonl` | `extras --steps todo --set-env CLAUDE_CODE_ENABLE_TODO_TOOLS=1` | `ToolSearch`, `TaskCreate` x2, `TaskUpdate` |
| `subagent.jsonl` | `extras --steps agent --init '{"forwardSubagentText":true}'` | Agent call, `task_*` events, forwarded subagent messages with `parent_tool_use_id`/`agent_id`, a nested Glob call |
| `stop.jsonl` | `stop` | interrupt mid-answer, receipt, partial `assistant`, interrupted `result`, next turn |
| `followup-midturn.jsonl` | `followup --variants tool` (proc 1 of the run) | follow-up written during a Bash call, folded into the same turn |
| `followup-queued.jsonl` | `followup --variants text` (proc 2 of the run) | follow-up written right after a result, queued until the first turn completes, then its own turn |
| `resume.jsonl` | `resume` | kill mid-answer (procs 1, 3), resume with the variable and automatic re-run (proc 2), resume without it plus a "continue" turn (proc 4) |
| `image.jsonl` | `image` | base64 PNG in a user message, correct answer |
| `error-bad-model.jsonl` | `hello --model claude-nonexistent-9` | failed turn, API 404, synthetic assistant, `is_error` result, exit code 1 |
| `error-auth-expired.jsonl` | `hello` while signed out | failed turn, `authentication_failed` |
| `compact.jsonl` | `extras --steps "…,compact"` | `/compact`, `compact_boundary` |
| `slash.jsonl` | `slash --cmds /cost,/context,/model,/clear --replay` | local slash commands, replays, `conversation_reset` (signed out at the time; local commands need no sign-in) |
| `account.jsonl` | `account` | initialize `account` under the subscription, `get_usage` |
| `controls.jsonl` | `controls` | idle control requests and their errors (signed out at the time) |
| `probe.jsonl` | `probe` | spawn, hooks, initialize, clean exit; signed-out `account` |
| `hooks.jsonl` | `real_claude_hears_its_hooks` in `claude_real.rs` | hook requests and their answers only: text added for the main agent and a subagent, a command refused |
| `timing.jsonl` | `timing --runs 5` (default model) | five cold-plus-warm process runs |
| `extra-calls.jsonl` | `extra-calls` | one turn with and without the two variables |
| `hello-keep-env.jsonl` | `hello --keep-env …` (signed out) | what inherited host variables change in `system/init` |
