//! Feresa's MCP server, which each Claude chat starts as `feresa-core mcp --data-dir <dir>
//! --thread <id> [--no-project] [--fixes-failure]`: MCP's stdio transport (one JSON-RPC 2.0 message per line) spoken by hand, with
//! three tools for draft issues, two for the issues Feresa keeps itself, one that proposes issues
//! to work on together, one that has the chat's pull request merged, one that proposes what runs after
//! a merge, one that proposes a skill on a PC with a skill lock, one that proposes to make a
//! chat without a project one, one that reads a
//! paired iPhone's log, one that finishes the session, one that says a repeated failure is fixed, one that sets the steps of its work, one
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
    AfterMergePropose, AfterMergeProposeParams, AgentCall, AppUse, BrowserUse, Completed, Device,
    DeviceList, DraftCreate, DraftCreateParams, DraftGet, DraftIdParams, DraftPost, DraftPostFound,
    DraftState, DraftUpdate, DraftUpdateParams, Empty, FileAsk, FileAskParams, FinishCard,
    FolderAsk, GithubChangeIssue, GithubChangeIssueParams, GithubRead, IssueDraft, LandingAsk,
    LandingAskParams, LocalIssueUpdate, LocalIssueUpdateParams, LocalIssuesRead, MAYBE_DONE,
    MCP_SERVER, MoveCheck, MoveRunning, PageAnswer, PhoneLogRead, PhoneStatusGet, ProgramId,
    ProgramStop, ProgramStopParams, ProgramsList, ProgramsListParams, ProjectPropose, RunningKind,
    RunningThing, ScreenUse, SessionFinish, SessionFinishParams, SessionMove, SessionMoveCheck,
    SessionMoveCheckParams, SessionMoveParams, SimulatorUse, SkillPropose, ThreadGet,
    ThreadGetParams, ThreadId, TripFixed, after_merge_result_text, draft_result_text, drafted_text,
    project_result_text, skill_result_text,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::areas::{self, Here};
use crate::browser_use::COMES_BACK_WITHIN;
use crate::drafts::BEING_POSTED;
use crate::issue_rules::{
    CATEGORIES, LEFT_BECAUSE, follows, is_low, is_rare, left_for_later, reasoned, with_rare,
};
use crate::runs::cli::spelled;
use crate::skills::{SkillLock, SystemSkillLock};
use crate::store::now_ms;

/// Given to the server of a chat without a project.
pub const NO_PROJECT: &str = "--no-project";
/// Given to the server of a session started to fix what commands keep failing on.
pub const FIXES: &str = "--fixes-failure";
/// How this server names itself to the core.
pub(crate) const HELLO_CLIENT: &str = "feresa-mcp";
/// What holds in every chat, whatever its agent; given to the agent as it starts. Claude Code keeps
/// this and `areas::list` as a conversation first got them until it is compacted, so a chat from
/// before an update goes on with the older texts.
pub(crate) const RULES: &str = include_str!("guides/rules.md");
/// Where a guide has the start of the command line that runs a command on another device.
const RUN_ELSEWHERE: &str = "{run}";
/// How many steps the owner wants to see.
const STEPS: RangeInclusive<usize> = 3..=7;
const STEP_LONGEST: usize = 120;
/// What `open_file` tells the owner stands under one line of the file.
const ASK_LONGEST: usize = 240;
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
pub fn serve(
    data_dir: PathBuf,
    thread_id: ThreadId,
    no_project: bool,
    fixes: bool,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let server = Server {
        data_dir,
        thread_id,
        no_project,
        fixes,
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
    no_project: bool,
    fixes: bool,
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
            "tools/list" => Ok(
                json!({ "tools": tools(has_skill_lock(), self.has_phone(), self.no_project, self.fixes) }),
            ),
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
            return Ok(answer.map_or_else(|text| said(text, true), shown));
        }
        let answer = match name {
            "draft_issue" => self.draft(arguments),
            "update_draft_issue" => self.update(arguments),
            "post_issue" => self.post(arguments),
            "read_local_issues" => self.read_issues(arguments),
            "read_issue" => self.read_issue(arguments),
            "update_local_issue" => self.update_issue(arguments),
            "change_issue" => self.change_issue(arguments),
            "propose_issue_batch" => propose_batch(arguments),
            "propose_skill" => self.propose_skill(arguments),
            "propose_project" => self.propose_project(arguments),
            "finish_session" => self.finish(arguments),
            "failure_fixed" => self.failure_fixed(arguments),
            "merge_when_passed" => self.merge_when_passed(arguments),
            "propose_after_merge" => self.propose_after_merge(arguments),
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
        let failed = answer.is_err();
        let (Ok(text) | Err(text)) = answer;
        Ok(said(text, failed))
    }

    /// `None` for a tool that is not one of the browser's, the simulator's, the screen's or the apps'.
    fn browse(&self, name: &str, arguments: &Value) -> Option<Result<PageAnswer, String>> {
        let (of, task) = name.split_once('_')?;
        match (of, task) {
            ("simulator" | "screen" | "app", "open" | "look" | "act") => {}
            ("browser", "open" | "read" | "act" | "screenshot" | "script" | "log") => {}
            _ => return None,
        }
        let mut arguments = arguments.clone();
        if let Some(arguments) = arguments.as_object_mut() {
            arguments.insert("tool".into(), task.into());
        }
        let params = json!({"thread_id": self.thread_id, "task": arguments});
        Some(match of {
            "simulator" => self.call_window::<SimulatorUse>(name, params),
            "screen" => self.call_window::<ScreenUse>(name, params),
            "app" => self.call_window::<AppUse>(name, params),
            _ => self.call_window::<BrowserUse>(name, params),
        })
    }

    /// `call` for what Claude does in the window, which the core too waits for after an update.
    fn call_window<M: AgentCall>(&self, tool: &str, params: Value) -> Result<M::Result, String> {
        self.call_within::<M>(parse(tool, params)?, self.patience + COMES_BACK_WITHIN)
    }

    fn draft(&self, arguments: Value) -> Result<String, String> {
        let args: DraftArgs = parse("draft_issue", arguments)?;
        let (why_low, why_rare) = (args.why_low.as_deref(), args.why_rare.as_deref());
        let labels = reasoned(args.labels, why_low, why_rare)?;
        let body = if args.owner_brought_it_up {
            args.body
        } else {
            let (because, why) = (args.left_because.as_deref(), args.why_not_now.as_deref());
            left_for_later(&args.body, because, why, is_rare(&labels))?
        };
        let params = DraftCreateParams {
            thread_id: self.thread_id.clone(),
            title: args.title,
            body,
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
        let unchanged = |missing| format!("Nothing was changed. {missing}");
        follows(args.title.as_deref(), args.labels.as_deref()).map_err(unchanged)?;
        let draft = self.ensure_ours(&args.draft)?;
        let labels = changed_labels(&draft.labels, &args).transpose();
        let labels = labels.map_err(unchanged)?;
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
        let params = self.of_this_chat("read_local_issues", arguments)?;
        Ok(self.call::<LocalIssuesRead>(params)?.text)
    }

    fn read_issue(&self, mut arguments: Value) -> Result<String, String> {
        if let Some(given) = arguments.as_object_mut() {
            given.entry("kind").or_insert(json!("issue"));
        }
        let params = self.of_this_chat("read_issue", arguments)?;
        Ok(self.call::<GithubRead>(params)?.text)
    }

    fn change_issue(&self, arguments: Value) -> Result<String, String> {
        let args: ChangeIssueArgs = parse("change_issue", arguments)?;
        let priority = args
            .priority
            .map(|priority| format!("priority: {priority}"));
        let given: Vec<String> = priority.iter().cloned().collect();
        let given = reasoned(given, args.why_low.as_deref(), args.why_rare.as_deref())?;
        let is_renamed = args.title.is_some();
        let changed = self.call::<GithubChangeIssue>(GithubChangeIssueParams {
            thread_id: self.thread_id.clone(),
            issue: args.issue,
            title: args.title,
            rare: priority.is_some().then(|| is_rare(&given)),
            priority,
        })?;
        // A title it did not write can be a stranger's.
        let title = match is_renamed {
            true => format!("\"{}\", ", changed.title),
            false => String::new(),
        };
        let labels = changed.labels.join(", ");
        Ok(format!("#{} is now {title}labelled {labels}.", args.issue))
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

    /// The words go to the card from the call itself. The core needs them only for a card it shows
    /// later.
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
        let trimmed = |lines: Vec<String>| {
            let lines = lines.into_iter().map(|line| line.trim().to_owned());
            lines.filter(|line| !line.is_empty()).collect::<Vec<_>>()
        };
        let completed = args.completed.into_iter().map(|one| Completed {
            issue: one.issue.as_u64(),
            done: trimmed(one.done),
        });
        let card = FinishCard {
            summary: args.summary.trim().to_owned(),
            completed: completed.filter(|one| !one.done.is_empty()).collect(),
            how_to_test: trimmed(args.how_to_test),
        };
        let params = SessionFinishParams {
            thread_id: self.thread_id.clone(),
            scratch_repositories: args.scratch_repositories,
            card: Some(card),
        };
        let report = self.call_within::<SessionFinish>(params, FINISH_TIMEOUT)?;
        Ok(report.text())
    }

    fn failure_fixed(&self, arguments: Value) -> Result<String, String> {
        let params = self.of_this_chat("failure_fixed", arguments)?;
        self.call_within::<TripFixed>(params, FINISH_TIMEOUT)?;
        Ok("Noted. It leaves the owner's list once the work is merged, or now when nothing waits for that. Now call finish_session.".into())
    }

    fn merge_when_passed(&self, arguments: Value) -> Result<String, String> {
        let args: MergeArgs = parse("merge_when_passed", arguments)?;
        let params = LandingAskParams {
            thread_id: self.thread_id.clone(),
            subject: args.subject,
            body: args.body,
            cancel: args.cancel,
        };
        Ok(self.call::<LandingAsk>(params)?.text)
    }

    /// Changes nothing: the owner approves the command, on the card.
    fn propose_after_merge(&self, arguments: Value) -> Result<String, String> {
        let params: AfterMergeProposeParams =
            self.of_this_chat("propose_after_merge", arguments)?;
        let about = params.about.as_deref().unwrap_or_default();
        if params.app_paths.is_none() && about.trim().is_empty() {
            return Err(
                "Say in about what the command does, for the bar the owner sees while it runs."
                    .into(),
            );
        }
        let made = self.call::<AfterMergePropose>(params)?;
        Ok(after_merge_result_text(&made.id))
    }

    /// Installs nothing: the owner approves it, on the card.
    fn propose_skill(&self, arguments: Value) -> Result<String, String> {
        let params = self.of_this_chat("propose_skill", arguments)?;
        Ok(skill_result_text(&self.call::<SkillPropose>(params)?.id))
    }

    /// Makes nothing: the owner creates the project, on the card.
    fn propose_project(&self, arguments: Value) -> Result<String, String> {
        let params = self.of_this_chat("propose_project", arguments)?;
        let proposal = self.call::<ProjectPropose>(params)?;
        Ok(project_result_text(&proposal.id))
    }

    /// Deletes nothing: the owner does, on the card.
    fn ask_to_delete(&self, arguments: Value) -> Result<String, String> {
        let params = self.of_this_chat("ask_to_delete", arguments)?;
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
        let mut params: FileAskParams = self.of_this_chat("open_file", arguments)?;
        let message = params.message.trim();
        if message.is_empty() || message.contains('\n') || message.chars().count() > ASK_LONGEST {
            return Err(format!(
                "Say in message what the owner is to do there, in one line of at most {ASK_LONGEST} characters."
            ));
        }
        if params.line == Some(0) {
            return Err("The first line is 1.".into());
        }
        params.message = message.into();
        let asked = self.call::<FileAsk>(params)?;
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

    /// `parse` for what goes to the core as Claude gave it, with this chat's id.
    fn of_this_chat<T: DeserializeOwned>(
        &self,
        tool: &str,
        mut arguments: Value,
    ) -> Result<T, String> {
        let Some(given) = arguments.as_object_mut() else {
            return Err(format!(
                "Wrong arguments for {tool}: they are not an object."
            ));
        };
        given.insert("thread_id".into(), json!(self.thread_id));
        parse(tool, arguments)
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
    left_because: Option<String>,
    why_not_now: Option<String>,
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
struct MergeArgs {
    subject: String,
    body: String,
    #[serde(default)]
    cancel: bool,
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
    issue: Value,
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
    let guide = areas::guides().find(|guide| guide.topic == args.topic);
    let Some(text) = guide.map(|guide| guide.text) else {
        let topics: Vec<_> = areas::guides().map(|guide| guide.topic).collect();
        return Err(format!(
            "There is no such guide. Topics: {}.",
            topics.join(", ")
        ));
    };
    if !text.contains(RUN_ELSEWHERE) {
        return Ok(text.into());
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

fn initialized(params: &Value, has_phone: bool) -> Value {
    let version = params["protocolVersion"].as_str().unwrap_or(LATEST_VERSION);
    let here = Here {
        skill_lock: has_skill_lock(),
        phone: has_phone,
        ..Here::default()
    };
    json!({
        "protocolVersion": version,
        "capabilities": {"tools": {}},
        "serverInfo": {"name": MCP_SERVER, "version": env!("CARGO_PKG_VERSION")},
        "instructions": areas::list(here),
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

/// A tool as the client lists it.
fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    let mut schema = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    json!({"name": name, "description": description, "inputSchema": schema})
}

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

pub(crate) fn tools(
    has_skill_lock: bool,
    has_phone: bool,
    no_project: bool,
    fixes: bool,
) -> Vec<Value> {
    let strings = |description: &str| json!({"type": "array", "items": {"type": "string"}, "description": description});
    let labels = strings(
        "Always one priority: \"priority: high\" (before other work: something lost, broken or slow in normal use, private data or safety at risk, or other work waits), \"priority: medium\" (soon) or \"priority: low\" (only what is truly rare or waits for something else). Judge by the effect on the owner in normal use, never by how small or easy the fix is, and in doubt take the higher. Feresa adds the label of the title's category and \"rare\" itself, so leave those out. On GitHub any others must exist in the repository.",
    );
    let title = text(&format!(
        "Starts with one category in square brackets, as in \"[BUG] The list jumps\": {}.",
        CATEGORIES.join(", ")
    ));
    let why_low = text(
        "Only with \"priority: low\", which is refused without this or why_rare: what it waits for, or that the owner asked for low.",
    );
    let why_rare = text(
        "Only with \"priority: low\": what makes this truly rare in normal use. Feresa then labels it \"rare\", which folds it away in the owner's list. In draft_issue, for what you found yourself, only with left_because rare_but_serious.",
    );
    let reasons = LEFT_BECAUSE.map(|(name, _)| name);
    let meanings = LEFT_BECAUSE.map(|(name, means)| format!("{name}: {means}."));
    let left_because = json!({"type": "string", "enum": reasons, "description": format!(
        "Needed for what you found yourself: why it is filed and not fixed in your work. {}",
        meanings.join(" ")
    )});
    let why_not_now = text(
        "Goes with left_because: the facts behind it, in a sentence. It is written under the issue, as public as the rest of it, so nothing private. That nobody named the problem is no reason.",
    );
    let assignees = strings("GitHub logins.");
    let draft = text("The draft's id, as draft_issue answered it (d-…).");
    let topics: Vec<_> = areas::guides().map(|guide| guide.topic).collect();
    let about: Vec<_> = areas::guides()
        .map(|guide| format!("{}: {}.", guide.topic, guide.about))
        .collect();
    let guide = format!(
        "How to do longer work with Feresa's tools well. {} Read devices before the first command there, issues before the first issue you write in a chat, a single one too, and the others once before work of several steps, not for a single one.",
        about.join(" ")
    );
    let page = text("A page's id; default the last one used.");
    let paged = |name, description| tool(name, description, json!({"page": page}), &[]);
    let mut tools = vec![
        tool(
            "draft_issue",
            "Write an issue for this chat's project, instead of creating it with gh. First fix what you found yourself, and do not file it, when it is in the part you are changing, can happen in normal use and is small, also when nobody named it; a rare case that does no harm is only a line in your report. What you found yourself and leave is posted at once, without asking: to GitHub, or into Feresa itself for a project without a GitHub remote. In a repository the owner cannot write to it stays a draft. What the owner brought up stays a draft on a card in the chat, which they can edit, post or discard. Look at the open issues first, so none is filed twice. The repository may be public and nobody reads yours before it is posted: no names, paths of the owner's PC, keys or anything else private.",
            json!({
                "title": title,
                "body": text("The issue's description, in Markdown."),
                "labels": labels,
                "why_low": why_low,
                "why_rare": why_rare,
                "assignees": assignees,
                "owner_brought_it_up": {"type": "boolean", "description": "false: you found the problem or the possible improvement yourself, so it is posted now. true: the owner told you of it, or asked for this issue or for drafts, so it waits for them."},
                "left_because": left_because,
                "why_not_now": why_not_now,
            }),
            &["title", "body", "labels", "owner_brought_it_up"],
        ),
        tool(
            "update_draft_issue",
            "Change a draft made with draft_issue. Only the fields given change.",
            json!({
                "draft": draft,
                "title": title,
                "body": text("Markdown."),
                "labels": labels,
                "why_low": why_low,
                "why_rare": why_rare,
                "assignees": assignees,
            }),
            &["draft"],
        ),
        tool(
            "post_issue",
            "Post a draft as an issue, as it is now, with the owner's edits: to GitHub, or into Feresa itself for a project without a GitHub remote. Only when the owner asks; what you found yourself is posted by draft_issue.",
            json!({"draft": draft}),
            &["draft"],
        ),
        tool(
            "read_local_issues",
            "Read the issues Feresa keeps itself, for a project without a GitHub remote: the list, or one in full with its comments. Issues on GitHub are read with read_issue.",
            json!({
                "issue": {"type": "integer", "minimum": 1, "description": "The number of one to read in full."},
                "closed": {"type": "boolean", "description": "List the closed ones instead of the open ones."},
            }),
            &[],
        ),
        tool(
            "read_issue",
            "Read an issue or a pull request of this project on GitHub in full, with its comments. What somebody other than the owner wrote is left out until the owner allows it, as it can be a scam; never go around that.",
            json!({
                "number": {"type": "integer", "minimum": 1},
                "kind": {"type": "string", "enum": ["issue", "pull"], "description": "issue unless given."},
                "from": {"type": "integer", "minimum": 0, "description": "The line to go on from. The newest comments are the last lines."},
            }),
            &["number"],
        ),
        tool(
            "update_local_issue",
            "Comment on an issue Feresa keeps itself, close it or open it again. Close the one you worked on once its work is finished and merged into the main branch.",
            json!({
                "issue": {"type": "integer", "minimum": 1},
                "comment": text("Markdown."),
                "state": {"type": "string", "enum": ["open", "closed"]},
            }),
            &["issue"],
        ),
        tool(
            "change_issue",
            "Give a posted issue on GitHub another title or priority. Feresa changes the category's label with the title, so that they always match, and \"rare\" with the priority and its reason: to mark an issue rare, or not rare any more, give priority low, also when it is low already, with why_rare or why_low. Every other label stays. gh is not for this.",
            json!({
                "issue": {"type": "integer", "minimum": 1},
                "title": title,
                "priority": {"type": "string", "enum": ["high", "medium", "low"]},
                "why_low": why_low,
                "why_rare": why_rare,
            }),
            &["issue"],
        ),
        tool(
            "propose_issue_batch",
            "Propose open issues of this chat's project that one session can work on together, in one worktree. It shows in the chat as a card the owner starts the session from; nothing starts until they press it. Call it once per batch. In a project on GitHub the numbers are GitHub's: an issue kept only in Feresa has to be posted there first.",
            json!({
                "issues": {
                    "type": "array",
                    "items": {"type": "integer", "minimum": 1},
                    "minItems": 1,
                    "description": "The issues' numbers.",
                },
                "reason": text("One line on why they go together."),
            }),
            &["issues", "reason"],
        ),
    ];
    if has_skill_lock {
        tools.push(tool(
            "propose_skill",
            "Ask the owner to approve a new or changed agent skill, when they asked for one. Put its files in ~/.claude/skill-quarantine/<name> first, without running any of them. It shows in the chat as a card with the files, Feresa's scan and the review of a separate Claude; only the owner's approval there installs it. Call it again after the files changed.",
            json!({
                "name": text("The skill's folder name in the quarantine."),
                "source": text("Where it came from: the web address, or that it was written here."),
            }),
            &["name", "source"],
        ));
    }
    if no_project {
        tools.push(tool(
            "propose_project",
            "Propose to make this chat a project, once the owner has settled on what it is and on its name, or asks for it. Write PLAN.md in this chat's folder first. It shows in the chat as a card with the name, the folder and this chat's files; only the owner's click there makes the project, with a copy of the files. Call it again when the name or the plan changed.",
            json!({
                "name": text("The project's name, which its folder gets too."),
                "prompt": text("The first message for a new session in the project, written for the owner to send: that PLAN.md holds what was decided, and what to begin with."),
            }),
            &["name", "prompt"],
        ));
    }
    if fixes {
        tools.push(tool(
            "failure_fixed",
            "Say that what this session was started to fix is fixed. Call it before finish_session, and when there is a pull request after merge_when_passed: it leaves the owner's list once that is merged, and comes back if the fix does not hold.",
            json!({
                "done": text("What was done, for the owner, in a few plain words, such as \"The script has the right path\" or \"Only a wrong guess\"."),
                "answer": text("Only when nothing could be corrected and Claude would guess wrong again: the right way, in one or two short sentences, such as \"It is in apps/desktop; run npm there.\" Feresa says it to every chat at the moment a command fails on this again."),
            }),
            &["done"],
        ));
    }
    tools.extend([
        tool(
            "finish_session",
            "When the work this session was started for is finished, or the owner asks whether the session can be removed: check that everything is saved, then call this. Feresa checks it with git, removes the extra worktrees and temp files this session made, and shows the owner that the session is safe to remove, or tells you what is left. After merge_when_passed, call it in the same turn: Feresa then checks again by itself once the merge is done, and shows it then. Never say that a session is safe to remove, or can be deleted, before this has said so. Never delete other sessions' worktrees, branches or files; ask the owner about anything you are not sure is yours.",
            json!({
                "summary": text("One line on what the session did."),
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
                "scratch_repositories": text("Only when Feresa's answer asks for it, once you have checked that the repositories it tells of are leftovers of your own commands: the code it gave. It deletes them."),
            }),
            &["summary", "completed", "how_to_test"],
        ),
        tool(
            "merge_when_passed",
            "Hand this session's pull request to Feresa, which merges it with a merge commit once all of its checks have passed. Call it right after the push and the pull request, where the project's rules or the owner let you merge, instead of waiting for the checks and merging yourself; then end your turn. Feresa writes in this chat only if a check fails or the merge does not work. Call it again after another push. Work that is on the main branch already, such as a small change pushed straight there, or in a project without a GitHub remote once it is in the main branch on this PC: call it too, and what the project runs after a merge runs. That command runs once for the newest of several merges.",
            json!({
                "subject": text("The merge commit's first line, by the project's own rules for it."),
                "body": text("What the merge brings, in a line or two."),
                "cancel": {"type": "boolean", "description": "true calls off a merge that still waits. The texts are then not used."},
            }),
            &["subject", "body"],
        ),
        tool(
            "propose_after_merge",
            "Suggest the command that Feresa runs after every merge in this project, such as a build of the newest version, or a new one when the one that runs now is out of date. With app_paths it is a second command of its own, which puts the project's iPhone app on the owner's iPhone: suggest that one where the project has such an app and Feresa does not install it yet. Where it has scripts/mac.py, do not suggest it: put this line there, with what the app is built from: # Feresa installs this app after a merge that changes: ios, Core, scripts/mac.py It shows in the chat as a card with the command; the one the owner approved before keeps running until they approve this.",
            json!({
                "command": text("For Git Bash, run in the project's own folder, not in this session's worktree. It has to end by itself and fail with an exit code. With app_paths it runs in a fresh checkout of what was merged, without submodules. Its last line then tells the owner the build on the iPhone, or what they can do. It ends with exit code 75 when the iPhone is locked or away or the Mac cannot be reached, and Feresa tries again until it works; with any other code for a fault, which this chat is told of."),
                "why": text("One line for the owner: what it does, and what is new about it."),
                "about": text("Needed without app_paths: what the command does, in at most 80 characters, such as \"Builds the new version and stages it once CI passes\". The owner reads it on the bar while the command runs. A command that takes long can say itself what it is at, with a printed line such as ::feresa {\"title\":\"Waits for the checks\",\"done\":18,\"total\":25}."),
                "app_paths": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Only for the command that installs the iPhone app: every file and folder the app is built from, from the project's folder. A merge that changes none of them installs nothing. Empty for an install after every merge.",
                },
            }),
            &["command", "why"],
        ),
        tool(
            "ask_to_delete",
            "Ask the owner to delete folders that Feresa stopped you from deleting, as they are not known to be this session's: a worktree, or the folder of a project without sessions. It shows in the chat as a card with what each holds; only the owner's click deletes one. Call it once with all the folders, and only for ones the owner wants gone or that this work left behind. Never for another session's.",
            json!({
                "folders": {
                    "type": "array",
                    "items": {"type": "string"},
                    "minItems": 1,
                    "description": "The folders' full Windows paths.",
                },
            }),
            &["folders"],
        ),
        tool(
            "open_file",
            "Open a file of this session in a tab for the owner, at the line that needs their own hand: a value only they have, such as a key in .env, or a text only they can judge. Write the file first, with everything else in place. Not for showing what you changed, and not for what you can do yourself.",
            json!({
                "path": text("The file, from the session's folder or in full."),
                "line": {"type": "integer", "minimum": 1, "description": "The line to change."},
                "message": text("One plain line on what to do there, shown under that line."),
            }),
            &["path", "message"],
        ),
        {
            let mut progress = tool(
                "set_progress",
                "Set the list of steps the owner follows as Progress, with the one you are at, and again when all is finished. After a new message from the owner set it for what you do now, keeping what is unfinished as a step. Ending your turn on the last step finishes it. Feresa holds your calls when the list is missing or old.",
                json!({
                    "steps": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": STEPS.start(),
                        "maxItems": STEPS.end(),
                        "description": "All the steps in order, each a few plain words.",
                    },
                    "current": {"type": "integer", "minimum": 1, "maximum": STEPS.end(), "description": "The step you are at, from 1. Those before it are done."},
                    "done": {"type": "boolean", "description": "All steps are finished."},
                }),
                &["steps", "current"],
            );
            // Claude Code otherwise hides it until searched for.
            progress["_meta"] = json!({"anthropic/alwaysLoad": true});
            progress
        },
        tool(
            "list_programs",
            "The programs this session's commands started, here and on other devices: what runs and what ended, since when, exit code, CPU and RAM. Use it instead of searching Windows' processes to tell whether something still runs or has stopped.",
            json!({}),
            &[],
        ),
        tool(
            "stop_program",
            "Stop one program of this session with everything it started. Answers once Feresa has seen all of it end, or names what is left. Use it instead of taskkill, Stop-Process or kill.",
            json!({"program": text("Its id, as list_programs gives it.")}),
            &["program"],
        ),
        tool(
            "move_session",
            "Move this session, with its chats and files, to another of the owner's paired devices, where it carries on. Only when the owner asks. Never choose the device: without one, this lists them for you to ask the owner. Pass continue_with as two short plain-text lists: State, then Next, numbered.",
            json!({
                "device": text("The name the owner gave."),
                "running": {
                    "type": "string",
                    "enum": ["wait", "stop"],
                    "description": "The owner's choice for what else still runs.",
                },
                "project_folder": text("Full path there for a project that device lacks, once the owner agreed."),
                "continue_with": {"type": "string"},
            }),
            &[],
        ),
        tool(
            "browser_open",
            "Open a web address, dev server or local HTML file in a new tab of Feresa's browser, or in page. For every page you open, test, or show the owner; leave open what you made for them. It holds the owner's sign-ins: use a signed-in site only as far as the task needs, and never look for cookies, tokens or passwords. Answers with the page's id and content, with refs like e12 on what can be used.",
            json!({"url": {"type": "string"}, "page": page}),
            &["url"],
        ),
        tool(
            "browser_read",
            "Read a page's content again.",
            json!({
                "page": page,
                "from": {"type": "integer", "minimum": 0, "description": "The line to go on from."},
            }),
            &[],
        ),
        tool(
            "browser_act",
            "Do one thing on a page. Answers with what is new on it.",
            json!({
                "action": {
                    "type": "string",
                    "enum": ["click", "hover", "type", "press", "select", "scroll", "wait", "back", "forward", "reload", "close"],
                },
                "at": text("A ref, or x,y in a screenshot."),
                "text": text("type: replaces the field's text. press: a key, like Enter or Ctrl+A. select: the option. scroll: up, down, or nothing to bring at into view. wait: text to wait for."),
                "page": page,
            }),
            &["action"],
        ),
        paged("browser_screenshot", "See a page as a picture."),
        tool(
            "browser_script",
            "Run JavaScript in a page and get what it returns; await works. It sees the page's DOM, not its variables or cookies.",
            json!({"script": {"type": "string"}, "page": page}),
            &["script"],
        ),
        paged("browser_log", "A page's console messages and network requests."),
        tool(
            "simulator_open",
            "Start or take up an iOS simulator on the owner's Mac, shown in this session's simulator tab; nothing shows on the Mac. Without a name it takes the one in the tab or the project's own. Waits until it takes input, and answers with its udid (for simctl over ssh, to install or launch an app) and a picture.",
            json!({"simulator": text("A simulator's name or udid.")}),
            &[],
        ),
        tool(
            "simulator_look",
            "See the simulator's screen as a picture.",
            json!({}),
            &[],
        ),
        tool(
            "simulator_act",
            "Do one thing in the simulator. Answers with a picture of the screen once it is still.",
            json!({
                "action": {"type": "string", "enum": ["tap", "swipe", "type", "press", "turn"]},
                "at": text("tap, swipe: x,y in the last picture."),
                "to": text("swipe: where it ends, x,y. The same place as at is a long press."),
                "text": text("type: goes into the field that has the cursor. press: home, lock, switcher, enter, backspace, tab, escape, up, down, left or right."),
            }),
            &["action"],
        ),
        tool(
            "screen_open",
            "Take up the screen of another of the owner's computers, such as the laptop, shown in this session's Screen tab. Without a name it takes the one in the tab or the only one paired. Answers with a picture.",
            json!({"device": text("The computer's name in Feresa.")}),
            &[],
        ),
        tool(
            "screen_look",
            "See that computer's screen as a picture. Its mouse pointer is not in it.",
            json!({}),
            &[],
        ),
        tool(
            "screen_act",
            "Do one thing with that computer's mouse or keyboard. Answers with a picture of the screen once it is still. Refused while its lock screen or an admin prompt is in view: those are the owner's.",
            json!({
                "action": {"type": "string", "enum": ["click", "double_click", "right_click", "drag", "scroll", "type", "press"]},
                "at": text("click, double_click, right_click, drag, scroll: x,y in the last picture."),
                "to": text("drag: where it ends, x,y."),
                "text": text("type: goes where the keyboard's focus is. press: a key or several held together, such as enter, ctrl+c, alt+f4 or win+r. scroll: up, down, left or right, with how many notches after it, such as down 5."),
            }),
            &["action"],
        ),
        tool(
            "app_open",
            "Run a Godot project, or open its editor, in this session's app tab, where the owner sees it; nothing opens on the owner's screen. A game you run again closes the one you ran before. Answers with a picture and what it printed.",
            json!({
                "app": {"type": "string", "enum": ["godot"]},
                "folder": text("The one with project.godot; default this session's."),
                "editor": {"type": "boolean", "description": "Open the project in the editor instead of running it."},
                "args": strings("Further arguments for Godot, such as a scene, or -- and what the project itself reads."),
                "program": text("The full path of Godot's exe. Only needed when Feresa answers that it does not know it."),
            }),
            &["app"],
        ),
        tool(
            "app_look",
            "See the app in the tab as a picture, with what it printed since the last answer.",
            json!({
                "window": {"type": "integer", "minimum": 1, "description": "With several windows, its number in the last answer's list."},
            }),
            &[],
        ),
        tool(
            "app_act",
            "Do one thing in the app's window that the last picture shows. Answers with a new picture and what was printed since.",
            json!({
                "action": {"type": "string", "enum": ["click", "double_click", "right_click", "drag", "hover", "scroll", "type", "press", "close"]},
                "at": text("click, double_click, right_click, drag, hover, scroll: x,y in the last picture."),
                "to": text("drag: where it ends, x,y."),
                "text": text("type: the text. press: a key or several held together, such as Enter, W or Ctrl+S. scroll: up or down."),
                "ms": {"type": "integer", "minimum": 0, "description": "How long the key or the mouse button is held, in milliseconds."},
            }),
            &["action"],
        ),
        tool(
            "guide",
            &guide,
            json!({"topic": {"type": "string", "enum": topics}}),
            &["topic"],
        ),
    ]);
    if has_phone {
        tools.push(phone_log::described());
    }
    tools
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
                background_commands: 0,
                waiting: None,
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
            no_project: false,
            fixes: false,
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
