//! Feresa's MCP server, which each Claude chat starts as `feresa-core mcp --data-dir <dir>
//! --thread <id>`: MCP's stdio transport (one JSON-RPC 2.0 message per line) spoken by hand, with
//! three tools for draft issues, two for the issues Feresa keeps itself, one that proposes issues
//! to work on together, one that proposes a skill on a PC with a skill lock, one that reads a
//! paired iPhone's log, one that finishes the session, one that sets the steps of its work, one
//! that opens a file for the owner, two for the programs the session started, one that moves it to
//! another device, six for the window's web pages, three for its iOS simulator, three for another
//! device's screen, three for the Windows apps in its tabs and one that reads a longer guide. It
//! runs as long as the agent does, across updates of the core (`calls`). Stdout carries nothing but
//! JSON-RPC.

pub(crate) mod calls;
mod phone_log;
mod programs;

use std::cell::OnceCell;
use std::io::{self, BufRead, Write};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use feresa_protocol::{
    AgentCall, AppUse, AppUseParams, BrowserUse, BrowserUseParams, Device, DeviceList, DraftCreate,
    DraftCreateParams, DraftGet, DraftIdParams, DraftPost, DraftPostFound, DraftState, DraftUpdate,
    DraftUpdateParams, Empty, FileAsk, FileAskParams, FolderAsk, FoldersParams, GithubChangeIssue,
    GithubChangeIssueParams, IssueDraft, LocalIssueUpdate, LocalIssueUpdateParams, LocalIssuesRead,
    LocalIssuesReadParams, MAYBE_DONE, MCP_SERVER, MoveCheck, MoveRunning, PageAnswer,
    PhoneLogRead, PhoneStatusGet, ProgramId, ProgramStop, ProgramStopParams, ProgramsList,
    ProgramsListParams, RunningKind, RunningThing, ScreenUse, ScreenUseParams, SessionFinish,
    SessionFinishParams, SessionMove, SessionMoveCheck, SessionMoveCheckParams, SessionMoveParams,
    SimulatorUse, SimulatorUseParams, SkillPropose, SkillProposeParams, ThreadGet, ThreadGetParams,
    ThreadId, draft_result_text, drafted_text, skill_result_text,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::browser_use::COMES_BACK_WITHIN;
use crate::drafts::BEING_POSTED;
use crate::issue_rules::{CATEGORIES, follows, is_low, is_rare, issue_rules, reasoned, with_rare};
use crate::runs::cli::spelled;
use crate::skills::{SkillLock, SystemSkillLock};
use crate::store::now_ms;

/// How this server names itself to the core.
pub(crate) const HELLO_CLIENT: &str = "feresa-mcp";
/// Which tool to use when. Claude Code keeps this and `RULES` as a conversation first got them until
/// it is compacted, so a chat from before an update goes on with the older texts.
const INSTRUCTIONS: &str = include_str!("guides/instructions.md");
/// What holds in every chat, whatever its agent; given to the agent as it starts.
pub(crate) const RULES: &str = include_str!("guides/rules.md");
/// What holds for the agents a chat's agent starts, which are given neither of the texts above;
/// told to each as it starts.
pub(crate) const AGENT_RULES: &str = include_str!("guides/agents.md");
const GUIDES: [(&str, &str); 4] = [
    ("browser", include_str!("guides/browser.md")),
    (
        "issues",
        concat!(include_str!("guides/issues.md"), issue_rules!()),
    ),
    ("finish", include_str!("guides/finish.md")),
    ("devices", include_str!("guides/devices.md")),
];
/// Where a guide has the start of the command line that runs a command on another device.
const RUN_ELSEWHERE: &str = "{run}";
/// How many steps the owner wants to see.
const STEPS: RangeInclusive<usize> = 3..=7;
const STEP_LONGEST: usize = 120;
/// What `open_file` tells the owner stands under one line of the file.
const ASK_LONGEST: usize = 240;
const SKILL_LINE: &str = "- Installing or updating a skill: propose_skill.\n";
/// The line `SKILL_LINE` goes before.
const MOVE_LINE: &str = "- Moving this session to another device";
const BATCH_SHOWN: &str = "Shown to the owner as a card in this chat. They can untick issues and start one session and worktree for the rest, or a session each. Nothing has started yet.";
const NO_ANSWER: &str = "Feresa did not answer in time.";
const MOVE_ACCEPTED: &str = "The move starts when this turn ends. End your turn now.";
const NOT_RUNNING: &str = "Feresa is not running. Open Feresa and try again.";
/// The core finishes what it was asked, also once nobody waits for the answer any more.
const MOVE_UNANSWERED: &str = "Feresa has no answer yet, and the move may still start. If it does, the card in this chat shows it. Do not call move_session again for this move: tell the owner to look at the card, and end your turn now.";
/// Answered when a client's `initialize` names no version of its own.
const LATEST_VERSION: &str = "2025-06-18";
/// Posting waits on `gh`, which gives up after 30 s.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
/// `gh` is asked twice: whose repository it is, then to post.
const POST_FOUND_TIMEOUT: Duration = Duration::from_secs(90);
/// Git reads every worktree of the session, which can be big.
const FINISH_TIMEOUT: Duration = Duration::from_secs(10 * 60);

/// Asked as the chat starts, which waits for it.
const STATUS_TIMEOUT: Duration = Duration::from_secs(3);

const PARSE_ERROR: i64 = -32700;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// Answers stdin's requests until it closes.
pub fn serve(data_dir: PathBuf, thread_id: ThreadId) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let server = Server {
        data_dir,
        thread_id,
        runtime,
        patience: CALL_TIMEOUT,
        comes_back: calls::COMES_BACK,
        has_phone: OnceCell::new(),
    };
    let mut stdout = io::stdout().lock();
    for line in io::stdin().lock().split(b'\n') {
        let line = line?;
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(reply) = server.handle(line) {
            writeln!(stdout, "{reply}")?;
            stdout.flush()?;
        }
    }
    Ok(())
}

struct Server {
    data_dir: PathBuf,
    thread_id: ThreadId,
    runtime: tokio::runtime::Runtime,
    /// How long most calls to the core may take.
    patience: Duration,
    /// How long to wait for a core while none runs.
    comes_back: Duration,
    has_phone: OnceCell<bool>,
}

/// A JSON-RPC error: its code and message.
type Failure = (i64, String);

impl Server {
    /// The reply to one message; notifications and the client's own replies get none.
    fn handle(&self, line: &str) -> Option<Value> {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            return Some(error_reply(
                Value::Null,
                (PARSE_ERROR, "That line is not JSON.".into()),
            ));
        };
        let id = message.get("id")?.clone();
        let method = message.get("method")?.as_str()?;
        let params = &message["params"];
        let result = match method {
            "initialize" => Ok(initialized(params, self.has_phone())),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({ "tools": tools(self.has_phone()) })),
            "tools/call" => self.call_tool(params),
            _ => Err((METHOD_NOT_FOUND, format!("Unknown method {method}."))),
        };
        Some(match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(failure) => error_reply(id, failure),
        })
    }

    /// A tool's own failure is its answer with `isError`, which Claude reads and can act on.
    fn call_tool(&self, params: &Value) -> Result<Value, Failure> {
        let name = params["name"].as_str().unwrap_or_default();
        let arguments = match &params["arguments"] {
            Value::Null => json!({}),
            arguments => arguments.clone(),
        };
        if let Some(answer) = self.browse(name, &arguments) {
            return Ok(match answer {
                Ok(answer) => shown(answer),
                Err(text) => said(text, true),
            });
        }
        let answer = match name {
            "draft_issue" => self.draft(arguments),
            "update_draft_issue" => self.update(arguments),
            "post_issue" => self.post(arguments),
            "read_local_issues" => self.read_issues(arguments),
            "update_local_issue" => self.update_issue(arguments),
            "change_issue" => self.change_issue(arguments),
            "propose_issue_batch" => propose_batch(arguments),
            "propose_skill" => self.propose_skill(arguments),
            "finish_session" => self.finish(arguments),
            "ask_to_delete" => self.ask_to_delete(arguments),
            "move_session" => self.move_session(arguments),
            "open_file" => self.open_file(arguments),
            "set_progress" => set_progress(arguments),
            "list_programs" => self.list_programs(),
            "stop_program" => self.stop_program(arguments),
            "guide" => guide(arguments, &self.data_dir),
            phone_log::NAME => self.phone_log(arguments),
            _ => return Err((INVALID_PARAMS, format!("Unknown tool {name}."))),
        };
        Ok(match answer {
            Ok(text) => said(text, false),
            Err(text) => said(text, true),
        })
    }

    /// `None` for a tool that is not one of the browser's, the simulator's, the screen's or the apps'.
    fn browse(&self, name: &str, arguments: &Value) -> Option<Result<PageAnswer, String>> {
        let task = match name {
            "simulator_open" | "screen_open" | "app_open" => "open",
            "simulator_look" | "screen_look" | "app_look" => "look",
            "simulator_act" | "screen_act" | "app_act" => "act",
            "browser_open" => "open",
            "browser_read" => "read",
            "browser_act" => "act",
            "browser_screenshot" => "screenshot",
            "browser_script" => "script",
            "browser_log" => "log",
            _ => return None,
        };
        let mut arguments = arguments.clone();
        if let Some(arguments) = arguments.as_object_mut() {
            arguments.insert("tool".into(), task.into());
        }
        let thread_id = self.thread_id.clone();
        if name.starts_with("simulator_") {
            return Some(parse(name, arguments).and_then(|task| {
                self.call_window::<SimulatorUse>(SimulatorUseParams { thread_id, task })
            }));
        }
        if name.starts_with("screen_") {
            return Some(parse(name, arguments).and_then(|task| {
                self.call_window::<ScreenUse>(ScreenUseParams { thread_id, task })
            }));
        }
        if name.starts_with("app_") {
            return Some(
                parse(name, arguments)
                    .and_then(|task| self.call_window::<AppUse>(AppUseParams { thread_id, task })),
            );
        }
        Some(
            parse(name, arguments).and_then(|task| {
                self.call_window::<BrowserUse>(BrowserUseParams { thread_id, task })
            }),
        )
    }

    /// `call` for what Claude does in the window, which the core too waits for after an update.
    fn call_window<M: AgentCall>(&self, params: M::Params) -> Result<M::Result, String> {
        self.call_within::<M>(params, self.patience + COMES_BACK_WITHIN)
    }

    fn draft(&self, arguments: Value) -> Result<String, String> {
        let args: DraftArgs = parse("draft_issue", arguments)?;
        let (why_low, why_rare) = (args.why_low.as_deref(), args.why_rare.as_deref());
        let labels = reasoned(args.labels, why_low, why_rare)?;
        let params = DraftCreateParams {
            thread_id: self.thread_id.clone(),
            title: args.title,
            body: args.body,
            labels,
            assignees: args.assignees,
        };
        let draft = self.call::<DraftCreate>(params)?;
        if args.owner_brought_it_up {
            return Ok(draft_result_text(&draft.id));
        }
        // The draft is made either way, so a post that fails is no failed call: its card must show.
        Ok(drafted_text(&draft.id, &self.post_found(&draft.id)))
    }

    /// Posts the draft and says what became of it.
    fn post_found(&self, id: &str) -> String {
        let asked = || DraftIdParams {
            draft_id: id.to_owned(),
        };
        let why = match self.call_within::<DraftPostFound>(asked(), POST_FOUND_TIMEOUT) {
            Ok(draft) => return posted_text(&draft),
            Err(why) => why,
        };
        // The owner may have posted or discarded it first, or only the answer was lost.
        match self.call::<DraftGet>(asked()) {
            Ok(draft) if draft.state == DraftState::Posted => posted_text(&draft),
            Ok(draft) if draft.state == DraftState::Discarded => format!("Not posted: {why}"),
            _ if why == BEING_POSTED => why,
            _ if why == MAYBE_DONE => format!(
                "{why}\nLook for it among the open issues. If it is there, tell the owner its number and that they can discard the draft. If not, tell them they can post it from its card in this chat."
            ),
            _ => format!(
                "Not posted: {why}\nIt stays a draft on its card in this chat, where the owner can post it. Tell them so."
            ),
        }
    }

    fn update(&self, arguments: Value) -> Result<String, String> {
        let args: UpdateArgs = parse("update_draft_issue", arguments)?;
        follows(args.title.as_deref(), args.labels.as_deref())
            .map_err(|missing| format!("Nothing was changed. {missing}"))?;
        let draft = self.ensure_ours(&args.draft)?;
        let labels = match changed_labels(&draft.labels, &args) {
            None => None,
            Some(changed) => {
                Some(changed.map_err(|missing| format!("Nothing was changed. {missing}"))?)
            }
        };
        let params = DraftUpdateParams {
            draft_id: args.draft,
            title: args.title,
            body: args.body,
            labels,
            assignees: args.assignees,
        };
        let draft = self.call::<DraftUpdate>(params)?;
        Ok(format!("Changed {}.", draft.id))
    }

    fn post(&self, arguments: Value) -> Result<String, String> {
        let args: PostArgs = parse("post_issue", arguments)?;
        let draft = self.ensure_ours(&args.draft)?;
        if draft.state == DraftState::Draft {
            follows(Some(&draft.title), Some(&draft.labels)).map_err(|missing| {
                format!("Not posted. {missing} Set that with update_draft_issue, then post it.")
            })?;
        }
        let draft = self.call::<DraftPost>(DraftIdParams {
            draft_id: args.draft,
        })?;
        Ok(posted_text(&draft))
    }

    fn read_issues(&self, arguments: Value) -> Result<String, String> {
        let args: ReadIssuesArgs = parse("read_local_issues", arguments)?;
        let read = self.call::<LocalIssuesRead>(LocalIssuesReadParams {
            thread_id: self.thread_id.clone(),
            issue: args.issue,
            closed: args.closed,
        })?;
        Ok(read.text)
    }

    fn change_issue(&self, arguments: Value) -> Result<String, String> {
        let args: ChangeIssueArgs = parse("change_issue", arguments)?;
        let priority = args
            .priority
            .map(|priority| format!("priority: {priority}"));
        let given: Vec<String> = priority.iter().cloned().collect();
        let given = reasoned(given, args.why_low.as_deref(), args.why_rare.as_deref())?;
        let changed = self.call::<GithubChangeIssue>(GithubChangeIssueParams {
            thread_id: self.thread_id.clone(),
            issue: args.issue,
            title: args.title,
            rare: priority.is_some().then(|| is_rare(&given)),
            priority,
        })?;
        Ok(format!(
            "#{} is now \"{}\", labelled {}.",
            args.issue,
            changed.title,
            changed.labels.join(", ")
        ))
    }

    fn update_issue(&self, arguments: Value) -> Result<String, String> {
        let args: UpdateIssueArgs = parse("update_local_issue", arguments)?;
        let done = self.call::<LocalIssueUpdate>(LocalIssueUpdateParams {
            thread_id: self.thread_id.clone(),
            issue: args.issue,
            comment: args.comment,
            open: args.state.map(|state| matches!(state, IssueState::Open)),
        })?;
        Ok(done.text)
    }

    /// The words go to the card from the call itself, so the core is not sent them.
    fn finish(&self, arguments: Value) -> Result<String, String> {
        let args: FinishArgs = parse("finish_session", arguments)?;
        if args.summary.trim().is_empty() {
            return Err("Say in one line what the session did.".into());
        }
        let says = |lines: &[String]| lines.iter().any(|line| !line.trim().is_empty());
        if !args.completed.iter().any(|one| says(&one.done)) {
            return Err("Say in completed what this session did, for the owner to read on the card: short lines, for each issue it finished, or without one.".into());
        }
        if !says(&args.how_to_test) {
            return Err("Say in how_to_test how the owner can try it and what they should see. When nothing changed that they could try, say that in one line.".into());
        }
        let params = SessionFinishParams {
            thread_id: self.thread_id.clone(),
            scratch_repositories: args.scratch_repositories,
        };
        let report = self.call_within::<SessionFinish>(params, FINISH_TIMEOUT)?;
        Ok(report.text())
    }

    /// Installs nothing: the owner approves it, on the card.
    fn propose_skill(&self, arguments: Value) -> Result<String, String> {
        let args: SkillArgs = parse("propose_skill", arguments)?;
        let proposal = self.call::<SkillPropose>(SkillProposeParams {
            thread_id: self.thread_id.clone(),
            name: args.name,
            source: args.source,
        })?;
        Ok(skill_result_text(&proposal.id))
    }

    /// Deletes nothing: the owner does, on the card.
    fn ask_to_delete(&self, arguments: Value) -> Result<String, String> {
        let args: AskDeleteArgs = parse("ask_to_delete", arguments)?;
        let params = FoldersParams {
            thread_id: self.thread_id.clone(),
            folders: args.folders,
        };
        let asked = self.call_within::<FolderAsk>(params, FINISH_TIMEOUT)?;
        if asked.shown.is_empty() {
            return Err(format!(
                "None of these can be deleted, so the owner was not asked:\n{}",
                listed(asked.stay.into_iter())
            ));
        }
        Ok(asked.text())
    }

    fn open_file(&self, arguments: Value) -> Result<String, String> {
        let args: OpenFileArgs = parse("open_file", arguments)?;
        let message = args.message.trim();
        if message.is_empty() || message.contains('\n') || message.chars().count() > ASK_LONGEST {
            return Err(format!(
                "Say in message what the owner is to do there, in one line of at most {ASK_LONGEST} characters."
            ));
        }
        if args.line == Some(0) {
            return Err("The first line is 1.".into());
        }
        let asked = self.call::<FileAsk>(FileAskParams {
            thread_id: self.thread_id.clone(),
            path: args.path,
            line: args.line,
            message: message.into(),
        })?;
        Ok(format!(
            "{} is open for the owner, with your line in it. When they press Done there, it comes as their message. If you cannot go on without it, end your turn now. Never ask for a password or key in the chat instead.",
            asked.path
        ))
    }

    /// Moves nothing while something is left for the owner to say; the answer is then what to ask.
    fn move_session(&self, arguments: Value) -> Result<String, String> {
        let args: MoveArgs = parse("move_session", arguments)?;
        let devices = self.call::<DeviceList>(Empty {})?.devices;
        if devices.is_empty() {
            return Err(
                "No other device is paired. The owner pairs one on Feresa's Devices page.".into(),
            );
        }
        let Some(device) = named(&devices, args.device.as_deref()) else {
            return Ok(which_device(&devices));
        };
        let thread = self.call::<ThreadGet>(ThreadGetParams {
            thread_id: self.thread_id.clone(),
        })?;
        let check = self.call::<SessionMoveCheck>(SessionMoveCheckParams {
            session_id: thread.session_id.clone(),
            device_id: device.id.clone(),
            thread_id: Some(self.thread_id.clone()),
        })?;
        // The check knows no folder, and naming one can be what settles its problem.
        if let (Some(problem), None) = (&check.problem, &args.project_folder) {
            return Err(problem.clone());
        }
        if let Some(open) = left_open(&check, &args, device) {
            return Ok(open);
        }
        let params = SessionMoveParams {
            session_id: thread.session_id,
            device_id: device.id.clone(),
            thread_id: Some(self.thread_id.clone()),
            running: args.running,
            project_folder: args.project_folder,
            continue_with: args.continue_with,
        };
        let asked = self.answer_in_time::<SessionMove>(params, self.patience);
        let answer = match asked {
            Some(accepted) => accepted.map(|_| MOVE_ACCEPTED)?,
            None => MOVE_UNANSWERED,
        };
        if check.shares_folder.is_empty() {
            return Ok(answer.into());
        }
        Ok(format!(
            "Tell the owner first that the uncommitted changes in this folder go along, and that these sessions work in it too:\n{}\n{answer}",
            listed(
                check
                    .shares_folder
                    .iter()
                    .map(|title| format!("\"{title}\""))
            )
        ))
    }

    fn list_programs(&self) -> Result<String, String> {
        let thread_id = self.thread_id.clone();
        let now = self.call::<ProgramsList>(ProgramsListParams { thread_id })?;
        Ok(programs::listed(&now, now_ms()))
    }

    fn stop_program(&self, arguments: Value) -> Result<String, String> {
        let args: StopProgramArgs = parse("stop_program", arguments)?;
        let program = match args.program {
            Value::String(id) => id,
            id => id.to_string(),
        };
        let went = self.call::<ProgramStop>(ProgramStopParams {
            thread_id: self.thread_id.clone(),
            program: ProgramId(program),
        })?;
        programs::stopped(&went)
    }

    /// The core takes any chat's draft id, so this keeps Claude to its own chat's drafts.
    fn ensure_ours(&self, draft_id: &str) -> Result<IssueDraft, String> {
        let draft = self.call::<DraftGet>(DraftIdParams {
            draft_id: draft_id.to_owned(),
        })?;
        if draft.thread_id.as_ref() != Some(&self.thread_id) {
            return Err("That draft belongs to another chat.".into());
        }
        Ok(draft)
    }

    /// Whether a phone was paired when this chat began; without one there is no log to read.
    fn has_phone(&self) -> bool {
        *self.has_phone.get_or_init(|| {
            let status = self.answer_in_time::<PhoneStatusGet>(Empty {}, STATUS_TIMEOUT);
            matches!(status, Some(Ok(status)) if !status.phones.is_empty())
        })
    }

    fn phone_log(&self, arguments: Value) -> Result<String, String> {
        let asked = parse::<phone_log::Args>(phone_log::NAME, arguments)?.asked()?;
        let page = self.call::<PhoneLogRead>(asked)?;
        let status = self.call::<PhoneStatusGet>(Empty {})?;
        phone_log::told(&status.phones, &page)
    }

    /// The error is the message to give Claude.
    fn call<M: AgentCall>(&self, params: M::Params) -> Result<M::Result, String> {
        self.call_within::<M>(params, self.patience)
    }

    fn call_within<M: AgentCall>(
        &self,
        params: M::Params,
        limit: Duration,
    ) -> Result<M::Result, String> {
        let unanswered = if M::acts(&params) {
            MAYBE_DONE
        } else {
            NO_ANSWER
        };
        self.answer_in_time::<M>(params, limit)
            .unwrap_or_else(|| Err(unanswered.into()))
    }

    /// `None` when there is no answer: the core may have done what it was asked, or still do it.
    fn answer_in_time<M: AgentCall>(
        &self,
        params: M::Params,
        limit: Duration,
    ) -> Option<Result<M::Result, String>> {
        let call = calls::call::<M>(&self.data_dir, params, self.comes_back, |_| ());
        self.runtime
            .block_on(async { tokio::time::timeout(limit, call).await })
            .ok()
            .flatten()
    }
}

fn posted_text(draft: &IssueDraft) -> String {
    match &draft.posted {
        Some(issue) if issue.url.is_empty() => format!(
            "Posted {} as #{}. It is kept only in Feresa on this PC, not on GitHub.",
            draft.id, issue.number
        ),
        Some(issue) => format!("Posted {} as #{}: {}", draft.id, issue.number, issue.url),
        None => format!("Posted {}.", draft.id),
    }
}

fn said(text: String, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn shown(answer: PageAnswer) -> Value {
    let mut reply = said(answer.text, answer.failed);
    if let (Some(image), Some(content)) = (answer.image, reply["content"].as_array_mut()) {
        content.push(json!({
            "type": "image",
            "data": image.data_base64,
            "mimeType": image.media_type,
        }));
    }
    reply
}

#[derive(Deserialize)]
struct DraftArgs {
    title: String,
    body: String,
    owner_brought_it_up: bool,
    #[serde(default)]
    labels: Vec<String>,
    why_low: Option<String>,
    why_rare: Option<String>,
    #[serde(default)]
    assignees: Vec<String>,
}

#[derive(Deserialize)]
struct UpdateArgs {
    draft: String,
    title: Option<String>,
    body: Option<String>,
    labels: Option<Vec<String>>,
    why_low: Option<String>,
    why_rare: Option<String>,
    assignees: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PostArgs {
    draft: String,
}

#[derive(Deserialize)]
struct ReadIssuesArgs {
    issue: Option<u32>,
    #[serde(default)]
    closed: bool,
}

#[derive(Deserialize)]
struct ChangeIssueArgs {
    issue: u32,
    title: Option<String>,
    priority: Option<String>,
    why_low: Option<String>,
    why_rare: Option<String>,
}

#[derive(Deserialize)]
struct UpdateIssueArgs {
    issue: u32,
    comment: Option<String>,
    state: Option<IssueState>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum IssueState {
    Open,
    Closed,
}

#[derive(Deserialize)]
struct BatchArgs {
    issues: Vec<u64>,
    reason: String,
}

#[derive(Deserialize)]
struct OpenFileArgs {
    path: String,
    line: Option<u32>,
    message: String,
}

#[derive(Deserialize)]
struct AskDeleteArgs {
    folders: Vec<String>,
}

#[derive(Deserialize)]
struct SkillArgs {
    name: String,
    source: String,
}

#[derive(Deserialize)]
struct FinishArgs {
    summary: String,
    #[serde(default)]
    completed: Vec<CompletedArgs>,
    #[serde(default)]
    how_to_test: Vec<String>,
    scratch_repositories: Option<String>,
}

#[derive(Deserialize)]
struct CompletedArgs {
    #[serde(default)]
    done: Vec<String>,
}

#[derive(Deserialize)]
struct StopProgramArgs {
    /// A process id alone may come as a number.
    program: Value,
}

#[derive(Deserialize)]
struct ProgressArgs {
    steps: Vec<String>,
    current: usize,
    #[serde(default, rename = "done")]
    _done: bool,
}

#[derive(Deserialize)]
struct GuideArgs {
    topic: String,
}

#[derive(Deserialize)]
struct MoveArgs {
    device: Option<String>,
    running: Option<MoveRunning>,
    project_folder: Option<String>,
    continue_with: Option<String>,
}

fn named<'a>(devices: &'a [Device], name: Option<&str>) -> Option<&'a Device> {
    let name = name?.trim().to_lowercase();
    let mut same = devices.iter().filter(|it| it.name.to_lowercase() == name);
    // Two of one name are for the owner to tell apart.
    same.next().filter(|_| same.next().is_none())
}

fn which_device(devices: &[Device]) -> String {
    let devices = devices.iter().map(|device| {
        let state = if device.online { "on" } else { "off" };
        format!("{} ({state})", device.name)
    });
    format!(
        "Paired devices:\n{}\nAsk the owner which one.",
        listed(devices)
    )
}

/// What the owner still has to say before the session can move.
fn left_open(check: &MoveCheck, args: &MoveArgs, device: &Device) -> Option<String> {
    let mut open = Vec::new();
    if !check.running.is_empty() && args.running.is_none() {
        open.push(format!(
            "Still running:\n{}\nAsk the owner whether to wait or stop.",
            listed(check.running.iter().map(still_running))
        ));
    }
    if let (Some(missing), None) = (&check.missing_project, &args.project_folder) {
        open.push(format!(
            "The project is not on {}. It takes {} MB and would go into {} there.\nAsk the owner if that folder is right.",
            device.name,
            missing.bytes.div_ceil(1_000_000).max(1),
            missing.folder
        ));
    }
    (!open.is_empty()).then(|| open.join("\n\n"))
}

fn still_running(thing: &RunningThing) -> String {
    let what = match thing.kind {
        RunningKind::Chat => "the answer in the chat",
        RunningKind::Question => "an unanswered question in the chat",
        RunningKind::BackgroundAgent => "the background agent",
        RunningKind::BackgroundCommand => "the background command",
        RunningKind::Terminal => "a program in the terminal",
        RunningKind::OtherSession => "another session in this folder,",
    };
    let limit = match (thing.can_wait, thing.can_stop) {
        (true, true) => "",
        (false, true) => " (never ends by itself: it can only be stopped)",
        (true, false) => " (can only be waited for)",
        (false, false) => " (needs the owner's answer there first)",
    };
    format!("{what} \"{}\"{limit}", thing.name)
}

fn listed(lines: impl Iterator<Item = String>) -> String {
    let lines: Vec<_> = lines.map(|line| format!("- {line}")).collect();
    lines.join("\n")
}

/// The card is the chat's own item, made from the call itself, so the core is not asked.
fn propose_batch(arguments: Value) -> Result<String, String> {
    let args: BatchArgs = parse("propose_issue_batch", arguments)?;
    if args.issues.is_empty() || args.issues.contains(&0) {
        return Err("Name at least one issue, by its number.".into());
    }
    if args.reason.trim().is_empty() {
        return Err("Say in one line why these issues go together.".into());
    }
    Ok(BATCH_SHOWN.into())
}

/// The driver reads the steps from the call itself; this only keeps to the owner's limits.
fn set_progress(arguments: Value) -> Result<String, String> {
    let args: ProgressArgs = parse("set_progress", arguments)?;
    let steps = args.steps.len();
    if !STEPS.contains(&steps) {
        let (least, most) = (STEPS.start(), STEPS.end());
        return Err(format!(
            "Nothing was set: {steps} steps, and the owner wants {least} to {most}."
        ));
    }
    if args.steps.iter().any(|step| step.trim().is_empty()) {
        return Err("Nothing was set: a step has no text.".into());
    }
    if args
        .steps
        .iter()
        .any(|it| it.chars().count() > STEP_LONGEST)
    {
        return Err(format!(
            "Nothing was set: a step is a few words, {STEP_LONGEST} characters at most."
        ));
    }
    if !(1..=steps).contains(&args.current) {
        return Err(format!("Nothing was set: current is 1 to {steps}."));
    }
    Ok("Shown to the owner.".into())
}

fn guide(arguments: Value, data_dir: &Path) -> Result<String, String> {
    let args: GuideArgs = parse("guide", arguments)?;
    let guide = GUIDES.iter().find(|(topic, _)| *topic == args.topic);
    let Some((_, text)) = guide else {
        let topics: Vec<_> = GUIDES.iter().map(|(topic, _)| *topic).collect();
        return Err(format!(
            "There is no such guide. Topics: {}.",
            topics.join(", ")
        ));
    };
    if !text.contains(RUN_ELSEWHERE) {
        return Ok((*text).into());
    }
    let run = spelled(data_dir, "<device>").ok_or("Feresa cannot find its own program.")?;
    Ok(text.replace(RUN_ELSEWHERE, &run))
}

fn parse<T: DeserializeOwned>(tool: &str, arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|err| format!("Wrong arguments for {tool}: {err}."))
}

fn error_reply(id: Value, (code, message): Failure) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

/// Whether skills are approved in Feresa on this PC.
fn has_skill_lock() -> bool {
    SystemSkillLock::of_this_pc().is_some_and(|lock| lock.is_here())
}

fn instructions(has_skill_lock: bool, has_phone: bool) -> String {
    let skill = if has_skill_lock { SKILL_LINE } else { "" };
    let phone = if has_phone { phone_log::LINE } else { "" };
    INSTRUCTIONS.replacen(MOVE_LINE, &format!("{skill}{phone}{MOVE_LINE}"), 1)
}

fn initialized(params: &Value, has_phone: bool) -> Value {
    let version = params["protocolVersion"].as_str().unwrap_or(LATEST_VERSION);
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": MCP_SERVER, "version": env!("CARGO_PKG_VERSION")},
        "instructions": instructions(has_skill_lock(), has_phone),
    })
}

/// The labels a draft gets, `None` when they stay. One that is low already needs no reason again.
fn changed_labels(now: &[String], args: &UpdateArgs) -> Option<Result<Vec<String>, String>> {
    let said = |why: &Option<String>| why.as_deref().is_some_and(|why| !why.trim().is_empty());
    let silent = !said(&args.why_low) && !said(&args.why_rare);
    let labels = match &args.labels {
        None if silent => return None,
        labels => labels.clone().unwrap_or_else(|| now.to_vec()),
    };
    if silent && is_low(now) && (is_rare(now) || !is_rare(&labels)) {
        return Some(Ok(with_rare(is_rare(now) && is_low(&labels), labels)));
    }
    // The label alone says nothing new of a draft whose reason is given now.
    let labels = if args.labels.is_none() {
        with_rare(false, labels)
    } else {
        labels
    };
    Some(reasoned(
        labels,
        args.why_low.as_deref(),
        args.why_rare.as_deref(),
    ))
}

fn tools(has_phone: bool) -> Value {
    let strings = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let labels = strings(
        "Always one priority: \"priority: high\" (before other work: something lost, broken or slow in normal use, private data or safety at risk, or other work waits), \"priority: medium\" (soon) or \"priority: low\" (only what is truly rare or waits for something else). Judge by the effect on the owner in normal use, never by how small or easy the fix is, and in doubt take the higher. Feresa adds the label of the title's category and \"rare\" itself, so leave those out. On GitHub any others must exist in the repository.",
    );
    let title = json!({
        "type": "string",
        "description": format!(
            "Starts with one category in square brackets, as in \"[BUG] The list jumps\": {}.",
            CATEGORIES.join(", ")
        ),
    });
    let why_low = json!({
        "type": "string",
        "description": "Only with \"priority: low\", which is refused without this or why_rare: what it waits for, or that the owner asked for low.",
    });
    let why_rare = json!({
        "type": "string",
        "description": "Only with \"priority: low\": what makes this truly rare in normal use. Feresa then labels it \"rare\", which folds it away in the owner's list.",
    });
    let assignees = strings("GitHub logins.");
    let draft = json!({
        "type": "string",
        "description": "The draft's id, as draft_issue answered it (d-…).",
    });
    let topics = GUIDES.map(|(topic, _)| topic);
    let page = json!({"type": "string", "description": "A page's id; default the last one used."});
    let paged = |name: &str, description: &str| {
        json!({
            "name": name,
            "description": description,
            "inputSchema": {
                "type": "object",
                "properties": {"page": page},
                "additionalProperties": false,
            },
        })
    };
    let mut tools = json!([
        {
            "name": "draft_issue",
            "description": "Write an issue for this chat's project, instead of creating it with gh. What you found yourself is posted at once, without asking: to GitHub, or into Feresa itself for a project without a GitHub remote. In a repository the owner cannot write to it stays a draft. What the owner brought up stays a draft on a card in the chat, which they can edit, post or discard. Look at the open issues first, so none is filed twice. The repository may be public and nobody reads yours before it is posted: no names, paths of the owner's PC, keys or anything else private.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": title,
                    "body": {"type": "string", "description": "The issue's description, in Markdown."},
                    "labels": labels,
                    "why_low": why_low,
                    "why_rare": why_rare,
                    "assignees": assignees,
                    "owner_brought_it_up": {"type": "boolean", "description": "false: you found the problem or the possible improvement yourself, so it is posted now. true: the owner told you of it, or asked for this issue or for drafts, so it waits for them."},
                },
                "required": ["title", "body", "labels", "owner_brought_it_up"],
                "additionalProperties": false,
            },
        },
        {
            "name": "update_draft_issue",
            "description": "Change a draft made with draft_issue. Only the fields given change.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "draft": draft,
                    "title": title,
                    "body": {"type": "string", "description": "Markdown."},
                    "labels": labels,
                    "why_low": why_low,
                    "why_rare": why_rare,
                    "assignees": assignees,
                },
                "required": ["draft"],
                "additionalProperties": false,
            },
        },
        {
            "name": "post_issue",
            "description": "Post a draft as an issue, as it is now, with the owner's edits: to GitHub, or into Feresa itself for a project without a GitHub remote. Only when the owner asks; what you found yourself is posted by draft_issue.",
            "inputSchema": {
                "type": "object",
                "properties": {"draft": draft},
                "required": ["draft"],
                "additionalProperties": false,
            },
        },
        {
            "name": "read_local_issues",
            "description": "Read the issues Feresa keeps itself, for a project without a GitHub remote: the list, or one in full with its comments. Issues on GitHub are read with gh.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issue": {"type": "integer", "minimum": 1, "description": "The number of one to read in full."},
                    "closed": {"type": "boolean", "description": "List the closed ones instead of the open ones."},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "update_local_issue",
            "description": "Comment on an issue Feresa keeps itself, close it or open it again. Close the one you worked on once its work is finished and merged into the main branch.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issue": {"type": "integer", "minimum": 1},
                    "comment": {"type": "string", "description": "Markdown."},
                    "state": {"type": "string", "enum": ["open", "closed"]},
                },
                "required": ["issue"],
                "additionalProperties": false,
            },
        },
        {
            "name": "change_issue",
            "description": "Give a posted issue on GitHub another title or priority. Feresa changes the category's label with the title, so that they always match, and \"rare\" with the priority and its reason: to mark an issue rare, or not rare any more, give priority low, also when it is low already, with why_rare or why_low. Every other label stays. gh is not for this.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issue": {"type": "integer", "minimum": 1},
                    "title": title,
                    "priority": {"type": "string", "enum": ["high", "medium", "low"]},
                    "why_low": why_low,
                    "why_rare": why_rare,
                },
                "required": ["issue"],
                "additionalProperties": false,
            },
        },
        {
            "name": "propose_issue_batch",
            "description": "Propose open issues of this chat's project that one session can work on together, in one worktree. It shows in the chat as a card the owner starts the session from; nothing starts until they press it. Call it once per batch. In a project on GitHub the numbers are GitHub's: an issue kept only in Feresa has to be posted there first.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "issues": {
                        "type": "array",
                        "items": {"type": "integer", "minimum": 1},
                        "minItems": 1,
                        "description": "The issues' numbers.",
                    },
                    "reason": {"type": "string", "description": "One line on why they go together."},
                },
                "required": ["issues", "reason"],
                "additionalProperties": false,
            },
        },
        {
            "name": "finish_session",
            "description": "When the work this session was started for is finished, or the owner asks whether the session can be removed: check that everything is saved, then call this. Feresa checks it with git, removes the extra worktrees and temp files this session made, and shows the owner that the session is safe to remove, or tells you what is left. Never delete other sessions' worktrees, branches or files; ask the owner about anything you are not sure is yours.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "summary": {"type": "string", "description": "One line on what the session did."},
                    "completed": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "issue": {"type": "integer"},
                                "done": {"type": "array", "items": {"type": "string"}, "minItems": 1, "description": "What was fixed or built, one short line each."},
                            },
                            "required": ["done"],
                        },
                        "minItems": 1,
                        "description": "What the owner reads on the card: one entry for each issue finished, and one without issue for other work.",
                    },
                    "how_to_test": {"type": "array", "items": {"type": "string"}, "minItems": 1, "description": "The steps for the owner to try it, and what they should see. When nothing changed that they could try, one line saying so."},
                    "scratch_repositories": {"type": "string", "description": "Only when Feresa's answer asks for it, once you have checked that the repositories it tells of are leftovers of your own commands: the code it gave. It deletes them."},
                },
                "required": ["summary", "completed", "how_to_test"],
                "additionalProperties": false,
            },
        },
        {
            "name": "ask_to_delete",
            "description": "Ask the owner to delete folders that Feresa stopped you from deleting, as they are not known to be this session's: a worktree, or the folder of a project without sessions. It shows in the chat as a card with what each holds; only the owner's click deletes one. Call it once with all the folders, and only for ones the owner wants gone or that this work left behind. Never for another session's.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folders": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": 1,
                        "description": "The folders' full Windows paths.",
                    },
                },
                "required": ["folders"],
                "additionalProperties": false,
            },
        },
        {
            "name": "open_file",
            "description": "Open a file of this session in a tab for the owner, at the line that needs their own hand: a value only they have, such as a key in .env, or a text only they can judge. Write the file first, with everything else in place. Not for showing what you changed, and not for what you can do yourself.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "The file, from the session's folder or in full."},
                    "line": {"type": "integer", "minimum": 1, "description": "The line to change."},
                    "message": {"type": "string", "description": "One plain line on what to do there, shown under that line."},
                },
                "required": ["path", "message"],
                "additionalProperties": false,
            },
        },
        {
            "name": "set_progress",
            "description": "Set the list of steps the owner follows as Progress, with the one you are at, and again when all is finished. After a new message from the owner set it for what you do now, keeping what is unfinished as a step. Ending your turn on the last step finishes it. Feresa holds your calls when the list is missing or old.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": STEPS.start(),
                        "maxItems": STEPS.end(),
                        "description": "All the steps in order, each a few plain words.",
                    },
                    "current": {"type": "integer", "minimum": 1, "maximum": STEPS.end(), "description": "The step you are at, from 1. Those before it are done."},
                    "done": {"type": "boolean", "description": "All steps are finished."},
                },
                "required": ["steps", "current"],
                "additionalProperties": false,
            },
            // Claude Code otherwise hides it until searched for.
            "_meta": {"anthropic/alwaysLoad": true},
        },
        {
            "name": "list_programs",
            "description": "The programs this session's commands started, here and on other devices: what runs and what ended, since when, exit code, CPU and RAM. Use it instead of searching Windows' processes to tell whether something still runs or has stopped.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
        },
        {
            "name": "stop_program",
            "description": "Stop one program of this session with everything it started. Answers once Feresa has seen all of it end, or names what is left. Use it instead of taskkill, Stop-Process or kill.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "program": {"type": "string", "description": "Its id, as list_programs gives it."},
                },
                "required": ["program"],
                "additionalProperties": false,
            },
        },
        {
            "name": "move_session",
            "description": "Move this session, with its chats and files, to another of the owner's paired devices, where it carries on. Only when the owner asks. Never choose the device: without one, this lists them for you to ask the owner. Pass continue_with as two short plain-text lists: State, then Next, numbered.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "device": {"type": "string", "description": "The name the owner gave."},
                    "running": {
                        "type": "string",
                        "enum": ["wait", "stop"],
                        "description": "The owner's choice for what else still runs.",
                    },
                    "project_folder": {
                        "type": "string",
                        "description": "Full path there for a project that device lacks, once the owner agreed.",
                    },
                    "continue_with": {"type": "string"},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "browser_open",
            "description": "Open a web address, dev server or local HTML file in a new tab of Feresa's browser, or in page. For every page you open, test, or show the owner; leave open what you made for them. It holds the owner's sign-ins: use a signed-in site only as far as the task needs, and never look for cookies, tokens or passwords. Answers with the page's id and content, with refs like e12 on what can be used.",
            "inputSchema": {
                "type": "object",
                "properties": {"url": {"type": "string"}, "page": page},
                "required": ["url"],
                "additionalProperties": false,
            },
        },
        {
            "name": "browser_read",
            "description": "Read a page's content again.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "page": page,
                    "from": {"type": "integer", "minimum": 0, "description": "The line to go on from."},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "browser_act",
            "description": "Do one thing on a page. Answers with what is new on it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["click", "hover", "type", "press", "select", "scroll", "wait", "back", "forward", "reload", "close"],
                    },
                    "at": {"type": "string", "description": "A ref, or x,y in a screenshot."},
                    "text": {
                        "type": "string",
                        "description": "type: replaces the field's text. press: a key, like Enter or Ctrl+A. select: the option. scroll: up, down, or nothing to bring at into view. wait: text to wait for.",
                    },
                    "page": page,
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        paged("browser_screenshot", "See a page as a picture."),
        {
            "name": "browser_script",
            "description": "Run JavaScript in a page and get what it returns; await works. It sees the page's DOM, not its variables or cookies.",
            "inputSchema": {
                "type": "object",
                "properties": {"script": {"type": "string"}, "page": page},
                "required": ["script"],
                "additionalProperties": false,
            },
        },
        paged("browser_log", "A page's console messages and network requests."),
        {
            "name": "simulator_open",
            "description": "Start or take up an iOS simulator on the owner's Mac, shown in this session's simulator tab; nothing shows on the Mac. Without a name it takes the one in the tab or the project's own. Waits until it takes input, and answers with its udid (for simctl over ssh, to install or launch an app) and a picture.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "simulator": {"type": "string", "description": "A simulator's name or udid."},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "simulator_look",
            "description": "See the simulator's screen as a picture.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
        },
        {
            "name": "simulator_act",
            "description": "Do one thing in the simulator. Answers with a picture of the screen once it is still.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["tap", "swipe", "type", "press", "turn"]},
                    "at": {"type": "string", "description": "tap, swipe: x,y in the last picture."},
                    "to": {"type": "string", "description": "swipe: where it ends, x,y. The same place as at is a long press."},
                    "text": {
                        "type": "string",
                        "description": "type: goes into the field that has the cursor. press: home, lock, switcher, enter, backspace, tab, escape, up, down, left or right.",
                    },
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "screen_open",
            "description": "Take up the screen of another of the owner's computers, such as the laptop, shown in this session's Screen tab. Without a name it takes the one in the tab or the only one paired. Answers with a picture.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "device": {"type": "string", "description": "The computer's name in Feresa."},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "screen_look",
            "description": "See that computer's screen as a picture. Its mouse pointer is not in it.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
        },
        {
            "name": "screen_act",
            "description": "Do one thing with that computer's mouse or keyboard. Answers with a picture of the screen once it is still. Refused while its lock screen or an admin prompt is in view: those are the owner's.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["click", "double_click", "right_click", "drag", "scroll", "type", "press"]},
                    "at": {"type": "string", "description": "click, double_click, right_click, drag, scroll: x,y in the last picture."},
                    "to": {"type": "string", "description": "drag: where it ends, x,y."},
                    "text": {
                        "type": "string",
                        "description": "type: goes where the keyboard's focus is. press: a key or several held together, such as enter, ctrl+c, alt+f4 or win+r. scroll: up, down, left or right, with how many notches after it, such as down 5.",
                    },
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "app_open",
            "description": "Run a Godot project, or open its editor, in this session's app tab, where the owner sees it; nothing opens on the owner's screen. A game you run again closes the one you ran before. Answers with a picture and what it printed.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "app": {"type": "string", "enum": ["godot"]},
                    "folder": {"type": "string", "description": "The one with project.godot; default this session's."},
                    "editor": {"type": "boolean", "description": "Open the project in the editor instead of running it."},
                    "args": strings("Further arguments for Godot, such as a scene, or -- and what the project itself reads."),
                    "program": {"type": "string", "description": "The full path of Godot's exe. Only needed when Feresa answers that it does not know it."},
                },
                "required": ["app"],
                "additionalProperties": false,
            },
        },
        {
            "name": "app_look",
            "description": "See the app in the tab as a picture, with what it printed since the last answer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "window": {"type": "integer", "minimum": 1, "description": "With several windows, its number in the last answer's list."},
                },
                "additionalProperties": false,
            },
        },
        {
            "name": "app_act",
            "description": "Do one thing in the app's window that the last picture shows. Answers with a new picture and what was printed since.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {"type": "string", "enum": ["click", "double_click", "right_click", "drag", "hover", "scroll", "type", "press", "close"]},
                    "at": {"type": "string", "description": "click, double_click, right_click, drag, hover, scroll: x,y in the last picture."},
                    "to": {"type": "string", "description": "drag: where it ends, x,y."},
                    "text": {
                        "type": "string",
                        "description": "type: the text. press: a key or several held together, such as Enter, W or Ctrl+S. scroll: up or down.",
                    },
                    "ms": {"type": "integer", "minimum": 0, "description": "How long the key or the mouse button is held, in milliseconds."},
                },
                "required": ["action"],
                "additionalProperties": false,
            },
        },
        {
            "name": "guide",
            "description": "How to do longer work with Feresa's tools well. browser: using, testing and showing pages. issues: writing GitHub issues. finish: ending the session and cleaning up. devices: running heavy commands on another of the owner's devices. Read devices before the first command there, issues before the first issue you write in a chat, a single one too, and the others once before work of several steps, not for a single one.",
            "inputSchema": {
                "type": "object",
                "properties": {"topic": {"type": "string", "enum": topics}},
                "required": ["topic"],
                "additionalProperties": false,
            },
        },
    ]);
    if let (true, Some(tools)) = (has_skill_lock(), tools.as_array_mut()) {
        let at = tools
            .iter()
            .position(|tool| tool["name"] == "finish_session");
        tools.insert(at.unwrap_or(tools.len()), propose_skill());
    }
    if let (true, Some(tools)) = (has_phone, tools.as_array_mut()) {
        tools.push(phone_log::described());
    }
    tools
}

fn propose_skill() -> Value {
    json!({
        "name": "propose_skill",
        "description": "Ask the owner to approve a new or changed agent skill, when they asked for one. Put its files in ~/.claude/skill-quarantine/<name> first, without running any of them. It shows in the chat as a card with the files, Feresa's scan and the review of a separate Claude; only the owner's approval there installs it. Call it again after the files changed.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "name": {"type": "string", "description": "The skill's folder name in the quarantine."},
                "source": {"type": "string", "description": "Where it came from: the web address, or that it was written here."},
            },
            "required": ["name", "source"],
            "additionalProperties": false,
        },
    })
}

#[cfg(test)]
mod tests {
    use feresa_protocol::{
        AgentKind, DeviceId, DeviceKind, Devices, Hello, HelloResult, Move, PROTOCOL_VERSION,
        RpcError, SessionId, Thread, ThreadStatus,
    };

    use super::*;
    use crate::router::Router;
    use crate::{CoreConfig, start};

    /// Claude Code cuts a server's instructions off after this many characters.
    const KEPT: usize = 2048;

    #[test]
    fn claude_code_keeps_the_longest_list_whole() {
        let longest = instructions(true, true);
        for line in [SKILL_LINE, phone_log::LINE] {
            assert!(longest.contains(line), "{longest}");
        }
        assert!(
            longest.len() <= KEPT,
            "the list of what to use when has {} characters of {KEPT}: how to do one kind of work \
             goes in a guide, and what a tool does in its description (docs/decisions.md §3)",
            longest.len()
        );
    }

    /// A core that takes a move and never says so.
    fn silent_about_moves() -> Router {
        let mut router = Router::new();
        router.on::<Hello, _, _>(|_, _| async {
            Ok(HelloResult {
                protocol_version: PROTOCOL_VERSION,
                core_version: "0".into(),
                dev: true,
                restored_from_ms: None,
            })
        });
        router.on::<DeviceList, _, _>(|_, _| async {
            Ok(Devices {
                id: None,
                name: "PC".into(),
                kind: DeviceKind::default(),
                linked: true,
                built_ms: None,
                addresses: Vec::new(),
                runs_folder: None,
                devices: vec![Device {
                    id: DeviceId("ab12".into()),
                    name: "Laptop".into(),
                    kind: DeviceKind::default(),
                    online: true,
                    last_seen_ms: None,
                    built_ms: None,
                    update: None,
                    files: None,
                }],
                pairing: None,
            })
        });
        router.on::<ThreadGet, _, _>(|_, params| async {
            Ok(Thread {
                id: params.thread_id,
                session_id: SessionId("s-1".into()),
                agent: AgentKind::Claude,
                title: "Chat".into(),
                status: ThreadStatus::Running,
                unread: false,
                agent_session_id: None,
                background_agents: 0,
                read: None,
                created_ms: 0,
                updated_ms: 0,
            })
        });
        router.on::<SessionMoveCheck, _, _>(|_, _| async {
            Ok(MoveCheck {
                problem: None,
                running: Vec::new(),
                missing_project: None,
                shares_folder: vec!["The other one".into()],
            })
        });
        router.on::<SessionMove, _, _>(|_, _| std::future::pending::<Result<Move, RpcError>>());
        router
    }

    fn server(data_dir: &Path, comes_back: Duration) -> Server {
        Server {
            data_dir: data_dir.to_path_buf(),
            thread_id: ThreadId("t-1".into()),
            runtime: tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            patience: Duration::from_secs(3),
            comes_back,
            has_phone: OnceCell::new(),
        }
    }

    #[test]
    fn a_call_that_no_core_takes_says_that_feresa_is_not_running() {
        let dir = tempfile::tempdir().unwrap();
        let server = server(dir.path(), Duration::ZERO);
        let draft = json!({"title": "Tick", "body": "Late.", "labels": ["bug"], "owner_brought_it_up": true});
        let answer = server.draft(draft);
        assert_eq!(answer, Err(NOT_RUNNING.into()));
    }

    #[test]
    fn a_move_without_an_answer_in_time_is_not_called_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let core = tokio::runtime::Runtime::new().unwrap();
        let config = CoreConfig::new(dir.path().to_path_buf(), true);
        let _running = core.block_on(start(config, silent_about_moves())).unwrap();
        let server = server(dir.path(), calls::COMES_BACK);
        let asked = json!({"name": "move_session", "arguments": {"device": "Laptop"}});
        let answer = server.call_tool(&asked).unwrap();
        let text = answer["content"][0]["text"].as_str().unwrap();
        assert_eq!(answer["isError"], false, "{text}");
        for said in [
            "no answer yet",
            "may still start",
            "card in this chat",
            "Do not call move_session again",
            "The other one",
        ] {
            assert!(text.contains(said), "{said:?} is not in {text:?}");
        }
    }
}
