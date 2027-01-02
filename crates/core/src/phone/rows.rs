//! A chat's items as the phone's rows: the window's own rows, with runs of steps told in the
//! words of `apps/desktop/src/chat/runs.ts`.

use feresa_phone_protocol as phone;
use feresa_phone_protocol::card::{called, visible};
use feresa_phone_protocol::{
    Ask, AskKind, AskState, CardCommand, Mark, PcCard, PcCardKind, PcCardState, Prompt,
    PromptOption, Proposal, Row, RowBody, Step, StepKind, StepState,
};
use feresa_protocol::{
    AfterMerge, AfterMergeState, Approval, Compacted, Decision, DraftState, FileAttachment,
    GithubLink, HeldCheck, HeldCommand, IssueDraft, Item, ItemBody, NoticeKind, OutsideVerdict,
    SessionPlace, StepStatus, Thread, ThreadStatus, ToolKind, ToolResult, ToolStep, TurnOutcome,
    Worked,
};

use crate::local_issues::is_local;

const TITLE_CHARS: usize = 120;
/// Past this a text is cut, so one row cannot fill a frame.
const TEXT_CHARS: usize = 60_000;
const STEP_CHARS: usize = 2_000;

/// Where a chat is, as an ask names it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct Place {
    pub session_id: String,
    pub thread_id: String,
    pub session_title: String,
    pub project: String,
    /// The project can give a session a worktree of its own.
    pub is_git: bool,
    /// The device its session runs on.
    pub runs: SessionPlace,
    /// The issue drafts its chat shows, as they stand now.
    pub drafts: Vec<IssueDraft>,
    /// The commands after a merge its chat suggests, as they stand now.
    pub suggestions: Vec<AfterMerge>,
    /// What the project's open issues are called, as far as this PC knows.
    pub issue_titles: Vec<(u32, String)>,
    /// This device's name, when the phone has several.
    pub device: Option<String>,
}

/// The rows of `items`, oldest first. Steps a sub-agent took are its own business, but what it
/// asks is the owner's.
pub(super) fn rows(items: &[Item], place: &Place) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut run: Vec<&Item> = Vec::new();
    for item in items {
        if is_folded(&item.body) {
            if item.parent_id.is_none() {
                run.push(item);
            }
            continue;
        }
        if matches!(item.body, ItemBody::Other { .. })
            || (item.parent_id.is_some() && ask_state(&item.body).is_none())
        {
            continue;
        }
        rows.extend(steps(&std::mem::take(&mut run)));
        rows.push(single(item, place));
    }
    rows.extend(steps(&run));
    rows
}

fn single(item: &Item, place: &Place) -> Row {
    let (title, body) = match &item.body {
        ItemBody::UserMessage {
            text,
            images,
            attachments,
            queued,
            given,
            worked,
            ..
        } => {
            let text = typed(text, attachments);
            let title = match (line(text), images.len()) {
                (Some(line), _) => line,
                (None, 1) => "A picture".into(),
                (None, 0) => "Files".into(),
                (None, _) => "Pictures".into(),
            };
            let body = RowBody::You {
                text: cut(text, TEXT_CHARS),
                pictures: images.len() as u32,
                picture_ids: images.iter().map(|image| image.id.clone()).collect(),
                files: attachments.iter().map(|file| file.path.clone()).collect(),
                queued: *queued,
                given: *given,
                worked: worked.map(time_of),
            };
            (title, body)
        }
        ItemBody::AssistantText { text, streaming } => (
            line(text).unwrap_or_else(|| "Reply".into()),
            RowBody::Reply {
                text: cut(text, TEXT_CHARS),
                streaming: *streaming,
                turn: item.turn_id.as_ref().map(|turn| turn.0.clone()),
            },
        ),
        ItemBody::Notice {
            kind,
            text,
            compacted,
        } => (
            line(text).unwrap_or_else(|| "Notice".into()),
            RowBody::Notice {
                text: cut(text, TEXT_CHARS),
                error: *kind == NoticeKind::Error,
                kind: match kind {
                    NoticeKind::Compaction => phone::NoticeKind::Compaction,
                    NoticeKind::Info => phone::NoticeKind::Info,
                    _ => phone::NoticeKind::Other,
                },
                compacted: compacted.map(tokens_of),
            },
        ),
        body if let Some(card) = pc_card(body, place) => {
            let title = match card.title.as_str() {
                "" => card.label.clone(),
                title => format!("{}: {title}", card.label),
            };
            (cut(&title, TITLE_CHARS), RowBody::Card { card })
        }
        _ => match ask(item, place) {
            Some(ask) => (ask_title(&ask.kind), RowBody::Ask { ask }),
            None => (String::new(), RowBody::Unknown),
        },
    };
    Row {
        id: item.id.0.clone(),
        at_ms: item.at_ms,
        title,
        body,
    }
}

fn time_of(worked: Worked) -> phone::Worked {
    phone::Worked {
        ms: worked.ms,
        since_ms: worked.since_ms,
        outcome: worked.outcome.map(|outcome| match outcome {
            TurnOutcome::Completed => phone::Outcome::Completed,
            TurnOutcome::Stopped => phone::Outcome::Stopped,
            TurnOutcome::Failed => phone::Outcome::Failed,
        }),
    }
}

pub(super) fn tokens_of(compacted: Compacted) -> phone::Compacted {
    phone::Compacted {
        before: compacted.before,
        after: compacted.after,
        ms: compacted.duration_ms,
    }
}

/// What Claude put to the owner beside its asks; `None` for any other item.
fn pc_card(body: &ItemBody, place: &Place) -> Option<PcCard> {
    let is_open = |status: &StepStatus| matches!(status, StepStatus::Pending | StepStatus::Running);
    let pc = called(place.device.as_deref());
    let bare = |kind, label: &str| PcCard {
        kind,
        label: label.into(),
        title: String::new(),
        text: String::new(),
        lines: Vec::new(),
        note: String::new(),
        state: PcCardState::Open,
        proposal: None,
    };
    let card = match body {
        ItemBody::IssueDraft {
            draft_id,
            title,
            status,
        } => {
            let same = |draft: &&IssueDraft| Some(&draft.id) == draft_id.as_ref();
            let draft = place.drafts.iter().find(same);
            let (state, label, note) = match draft {
                Some(draft) => match (draft.state, &draft.posted) {
                    (DraftState::Draft, _) => (
                        PcCardState::Open,
                        "Draft issue".into(),
                        format!("Edit and post it on {pc}"),
                    ),
                    (DraftState::Posted, Some(link)) => {
                        (PcCardState::Done, posted(link, pc), String::new())
                    }
                    (DraftState::Posted, None) => {
                        (PcCardState::Done, "Posted".into(), String::new())
                    }
                    (DraftState::Discarded, _) => {
                        (PcCardState::Closed, "Discarded".into(), String::new())
                    }
                },
                None if is_open(status) => (
                    PcCardState::Open,
                    "Draft issue".into(),
                    "Being drafted".into(),
                ),
                None => (
                    PcCardState::Closed,
                    "This draft is gone".into(),
                    String::new(),
                ),
            };
            let shown = draft.filter(|_| state != PcCardState::Closed);
            PcCard {
                title: draft.map_or(title, |draft| &draft.title).clone(),
                text: shown.map(|draft| draft.body.clone()).unwrap_or_default(),
                lines: shown.map(|draft| draft.labels.clone()).unwrap_or_default(),
                note,
                state,
                ..bare(PcCardKind::DraftIssue, &label)
            }
        }
        ItemBody::IssueBatch {
            issues,
            kept,
            reason,
            ..
        } => {
            let numbers: Vec<String> = issues.iter().map(|n| format!("#{n}")).collect();
            let called = |n: &u64| match kept {
                Some(kept) => kept
                    .iter()
                    .find(|issue| u64::from(issue.number) == *n)
                    .map(|issue| &issue.title),
                None => place
                    .issue_titles
                    .iter()
                    .find(|(known, _)| u64::from(*known) == *n)
                    .map(|(_, title)| title),
            };
            let lines = issues.iter().map(|n| match called(n) {
                Some(title) => format!("#{n} {title}"),
                None => format!("#{n}"),
            });
            PcCard {
                title: numbers.join(", "),
                text: reason.clone(),
                lines: lines.collect(),
                note: format!("Start it on {pc}"),
                ..bare(PcCardKind::IssueBatch, "Issues for one session")
            }
        }
        ItemBody::SafeToRemove {
            summary,
            facts,
            still_here,
            completed,
            how_to_test,
            status,
        } => {
            let (kind, label, note) = match status {
                StepStatus::Done => (
                    PcCardKind::SafeToRemove,
                    "Safe to remove",
                    format!("Delete it with the bin on Home, or on {pc}"),
                ),
                status if is_open(status) => (
                    PcCardKind::Other,
                    "Checking whether this session can go",
                    String::new(),
                ),
                _ => (PcCardKind::NotSafe, "Not safe to remove yet", String::new()),
            };
            let still = still_here
                .iter()
                .map(|folder| format!("Still here: {folder}"));
            let done = completed.iter().flat_map(|one| {
                one.done.iter().map(|line| match one.issue {
                    Some(issue) => format!("#{issue}: {line}"),
                    None => line.clone(),
                })
            });
            let test = how_to_test.iter().map(|step| format!("To test: {step}"));
            let facts = facts.iter().cloned();
            PcCard {
                text: summary.clone(),
                lines: done.chain(test).chain(facts).chain(still).collect(),
                note,
                ..bare(kind, label)
            }
        }
        ItemBody::DeleteAsk { folders, status } => {
            let label = match (status, folders.len()) {
                (status, _) if is_open(status) => "Looking at the folders to delete",
                (StepStatus::Done, 1) => "Asks to delete a folder",
                (StepStatus::Done, 2..) => "Asks to delete folders",
                _ => "No folder to delete was shown",
            };
            let note = match folders.is_empty() {
                true => String::new(),
                false => format!("Only {pc} deletes them"),
            };
            PcCard {
                lines: folders.clone(),
                note,
                ..bare(PcCardKind::Folders, label)
            }
        }
        ItemBody::SkillCard { name, .. } => PcCard {
            title: name.clone(),
            note: format!("Read its review and decide on {pc}"),
            ..bare(PcCardKind::Skill, "Skill")
        },
        ItemBody::ProjectCard { name, .. } => PcCard {
            title: name.clone(),
            note: format!("Create the project on {pc}"),
            ..bare(PcCardKind::Other, "New project")
        },
        ItemBody::AfterMergeCard {
            suggestion_id,
            command,
            status,
        } => {
            let same = |it: &&AfterMerge| Some(&it.id) == suggestion_id.as_ref();
            match place.suggestions.iter().find(same) {
                Some(it) => after_merge(it, pc, place.runs == SessionPlace::Here),
                None => {
                    let (state, note) = match (is_open(status), suggestion_id) {
                        (true, _) => (PcCardState::Open, "Getting its card ready"),
                        (false, None) => (PcCardState::Closed, "This card was not made"),
                        (false, Some(_)) => (PcCardState::Closed, "No longer kept"),
                    };
                    PcCard {
                        text: visible(command),
                        note: note.into(),
                        state,
                        ..bare(PcCardKind::Other, "After a merge")
                    }
                }
            }
        }
        _ => return None,
    };
    Some(PcCard {
        title: cut(&card.title, TITLE_CHARS),
        text: cut(&card.text, TEXT_CHARS),
        ..card
    })
}

fn posted(link: &GithubLink, pc: &str) -> String {
    match is_local(link) {
        true => format!("#{} on {pc}", link.number),
        false => format!("#{} Posted", link.number),
    }
}

/// `here` while its session is on this device, which alone can take the owner's word for it.
fn after_merge(it: &AfterMerge, pc: &str, here: bool) -> PcCard {
    let open = it.state == AfterMergeState::Open;
    let paths = it.app_paths.as_deref();
    let (label, title, approved, newer) = match paths {
        None => (
            "After a merge",
            format!("Run this after a merge in {}?", it.project),
            "Runs after every merge",
            "A newer card has the latest command",
        ),
        Some(_) => (
            "iPhone app",
            format!("Install the iPhone app after a merge in {}?", it.project),
            "Installs the iPhone app after a merge",
            "A newer card has the latest way to install the app",
        ),
    };
    let when = |paths: &[String]| match paths {
        [] => "after every merge".to_owned(),
        paths => format!("only when {} changes", visible(&paths.join(" or "))),
    };
    let (state, note) = match it.state {
        AfterMergeState::Open => (PcCardState::Open, format!("Approve or decline it on {pc}")),
        AfterMergeState::Approved => (PcCardState::Done, approved.into()),
        AfterMergeState::Declined => (PcCardState::Closed, "Declined".into()),
        AfterMergeState::Replaced => (PcCardState::Closed, newer.into()),
    };
    let command = visible(&it.command);
    let about = it.about.as_ref();
    let about = about.map(|about| format!("While it runs, the bar says “{}”.", visible(about)));
    let same = it.before.as_ref() == Some(&it.command) && it.app_paths_before == it.app_paths;
    let now = it.before.as_ref().filter(|_| !same);
    let now = now.map(|before| CardCommand {
        label: match it.app_paths_before.as_deref() {
            Some(before) if paths.is_some() => {
                format!("Runs now, {}, until you approve", when(before))
            }
            _ => "Runs now, until you approve".into(),
        },
        command: visible(before),
    });
    let instead = now.as_ref().map(|_| "Runs instead once you approve".into());
    PcCard {
        kind: PcCardKind::Other,
        label: label.into(),
        title,
        // For an app that does not know proposals.
        text: command.clone(),
        lines: paths
            .map(|paths| format!("Installed {}", when(paths)))
            .into_iter()
            .chain(about)
            .collect(),
        note,
        state,
        proposal: Some(Proposal {
            id: (open && here).then(|| it.id.clone()),
            why: visible(&it.why),
            now,
            new: CardCommand {
                label: instead.unwrap_or_default(),
                command,
            },
        }),
    }
}

/// The suggestions these items show, by id.
pub(super) fn suggested(items: &[Item]) -> impl Iterator<Item = &String> {
    items.iter().filter_map(|item| match &item.body {
        ItemBody::AfterMergeCard { suggestion_id, .. } => suggestion_id.as_ref(),
        _ => None,
    })
}

/// A run of steps as one row; none for an empty run.
fn steps(run: &[&Item]) -> Option<Row> {
    let first = run.first()?;
    Some(Row {
        id: first.id.0.clone(),
        at_ms: first.at_ms,
        title: summary(run.iter().map(|item| &item.body)),
        body: RowBody::Steps {
            steps: run.iter().filter_map(|item| step(&item.body)).collect(),
        },
    })
}

fn is_folded(body: &ItemBody) -> bool {
    tally(body).is_some()
}

/// The kinds a run counts, in the order the counts are read in.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Tally {
    Command,
    Read,
    Edit,
    Search,
    Web,
    Issue,
    Draft,
    Browser,
    Mcp,
    Tool,
    Message,
    Agent,
    Thought,
    Plan,
}

// The titles the core gives Claude's calls to Feresa's own tools.
const POSTED: &str = "Posted issue";
const DRAFTED: &str = "Changed a draft";
const BROWSED: &str = "Browser";

fn tally(body: &ItemBody) -> Option<Tally> {
    Some(match body {
        ItemBody::Thinking { .. } => Tally::Thought,
        ItemBody::Subagent { .. } => Tally::Agent,
        ItemBody::Todo { .. } => Tally::Plan,
        ItemBody::ToolStep(step) => match (step.title.as_str(), step.kind) {
            (POSTED, _) => Tally::Issue,
            (DRAFTED, _) => Tally::Draft,
            (BROWSED, ToolKind::Mcp) => Tally::Browser,
            (_, ToolKind::Command) => Tally::Command,
            (_, ToolKind::Read) => Tally::Read,
            (_, ToolKind::Edit | ToolKind::Write) => Tally::Edit,
            (_, ToolKind::Search) => Tally::Search,
            (_, ToolKind::WebFetch | ToolKind::WebSearch) => Tally::Web,
            (_, ToolKind::Mcp) => Tally::Mcp,
            ("SendMessage", ToolKind::Other) => Tally::Message,
            (_, ToolKind::Other) => Tally::Tool,
        },
        _ => return None,
    })
}

fn counted(tally: Tally, n: usize) -> String {
    let (verb, one, many) = match tally {
        Tally::Command => ("ran", "command", "commands"),
        Tally::Read => ("read", "file", "files"),
        Tally::Edit => ("edited", "file", "files"),
        Tally::Search => ("searched", "time", "times"),
        Tally::Web => ("looked at", "web page", "web pages"),
        Tally::Issue => ("posted", "issue", "issues"),
        Tally::Draft => ("changed", "draft", "drafts"),
        Tally::Browser => ("used the browser", "time", "times"),
        Tally::Mcp => ("used", "MCP tool", "MCP tools"),
        Tally::Tool => ("used", "tool", "tools"),
        Tally::Message => ("messaged", "agent", "agents"),
        Tally::Agent => ("started", "agent", "agents"),
        Tally::Thought => ("thought", "time", "times"),
        Tally::Plan if n == 1 => return "updated the plan".into(),
        Tally::Plan => ("updated the plan", "time", "times"),
    };
    format!("{verb} {n} {}", if n == 1 { one } else { many })
}

/// Finished steps counted by kind, how many failed, and the latest one still running.
fn summary<'a>(run: impl Iterator<Item = &'a ItemBody>) -> String {
    let mut counts = std::collections::BTreeMap::<Tally, usize>::new();
    let mut failures = 0;
    let mut now = None;
    for body in run {
        let Some(tally) = tally(body) else { continue };
        match running(body) {
            Some(going) => now = Some(going),
            None => *counts.entry(tally).or_default() += 1,
        }
        if step_state(body) == StepState::Failed {
            failures += 1;
        }
    }
    let mut phrases: Vec<String> = counts.into_iter().map(|(t, n)| counted(t, n)).collect();
    if failures > 0 {
        phrases.push(format!("{failures} failed"));
    }
    let text = capitalised(&phrases.join(", "));
    match now {
        None => text,
        Some(now) if text.is_empty() => capitalised(&now),
        Some(now) => format!("{text} · {now}"),
    }
}

/// What a step is doing while it runs, in the words of a run's line.
fn running(body: &ItemBody) -> Option<String> {
    match body {
        ItemBody::Thinking { streaming, .. } => streaming.then(|| "thinking".into()),
        // A background agent's step is over once it has started.
        ItemBody::Subagent {
            label,
            status: StepStatus::Running,
            background: false,
            ..
        } => Some(format!("running {label}")),
        ItemBody::ToolStep(step) if is_running(step) => Some(match step.title.as_str() {
            POSTED => "posting an issue".into(),
            DRAFTED => "changing a draft".into(),
            BROWSED => "using the browser".into(),
            title => format!("running {}", first_line(command(step).unwrap_or(title))),
        }),
        _ => None,
    }
}

/// What Home says a chat does while this item is the latest one going on.
pub(super) fn doing(body: &ItemBody) -> Option<String> {
    let text = match body {
        ItemBody::AssistantText {
            streaming: true, ..
        } => "Writing".into(),
        ItemBody::ToolStep(step) if is_running(step) => doing_step(step),
        _ => capitalised(&running(body)?),
    };
    Some(cut(&text, TITLE_CHARS))
}

/// A step of a plan, as the line of its session on Home.
pub(super) fn step_line(text: &str) -> Option<String> {
    line(text).map(|text| cut(&text, TITLE_CHARS))
}

fn doing_step(step: &ToolStep) -> String {
    let title = first_line(&step.title);
    match step.kind {
        _ if step.title == POSTED => "Posting an issue".into(),
        _ if step.title == DRAFTED => "Changing a draft".into(),
        // Claude's own words for it, unless it gave none.
        ToolKind::Command if command(step).is_some_and(|it| first_line(it) != title) => {
            title.into()
        }
        ToolKind::Command => format!("Running {title}"),
        ToolKind::Read => format!("Reading {title}"),
        ToolKind::Edit | ToolKind::Write => format!("Editing {title}"),
        ToolKind::Search => format!("Searching for {title}"),
        ToolKind::WebFetch => format!("Looking at {title}"),
        ToolKind::WebSearch => format!("Searching the web for {title}"),
        ToolKind::Mcp | ToolKind::Other => format!("Using {title}"),
    }
}

fn did_step(step: &ToolStep) -> String {
    let title = first_line(&step.title);
    match step.kind {
        _ if step.title == POSTED || step.title == DRAFTED => title.into(),
        // Claude's own words for what the command does; the command itself is the detail.
        ToolKind::Command => title.into(),
        ToolKind::Read => format!("Read {title}"),
        ToolKind::Edit => format!("Edited {title}"),
        ToolKind::Write => format!("Wrote {title}"),
        ToolKind::Search => format!("Searched for {title}"),
        ToolKind::WebFetch => format!("Looked at {title}"),
        ToolKind::WebSearch => format!("Searched the web for {title}"),
        ToolKind::Mcp | ToolKind::Other => format!("Used {title}"),
    }
}

fn step(body: &ItemBody) -> Option<Step> {
    let state = step_state(body);
    let (title, detail) = match body {
        ItemBody::Thinking { streaming, .. } => {
            let title = if *streaming { "Thinking" } else { "Thought" };
            (title.to_owned(), None)
        }
        ItemBody::Subagent { label, summary, .. } => (label.clone(), summary.clone()),
        ItemBody::Todo { .. } => ("Updated the plan".into(), None),
        ItemBody::ToolStep(step) => {
            let title = if is_running(step) && step.kind != ToolKind::Command {
                doing_step(step)
            } else {
                did_step(step)
            };
            (title, step.detail.clone())
        }
        _ => return None,
    };
    Some(Step {
        title: cut(&title, TITLE_CHARS),
        detail: detail.map(|detail| cut(&detail, STEP_CHARS)),
        state,
        thought: matches!(body, ItemBody::Thinking { .. }),
        kind: step_kind(body),
    })
}

/// By what the PC picks the step's icon by.
fn step_kind(body: &ItemBody) -> StepKind {
    match body {
        ItemBody::Thinking { .. } => StepKind::Thought,
        ItemBody::Subagent { .. } => StepKind::Agent,
        ItemBody::Todo { .. } => StepKind::Plan,
        ItemBody::ToolStep(step) => match step.kind {
            ToolKind::Command => StepKind::Command,
            ToolKind::Read => StepKind::Read,
            ToolKind::Edit => StepKind::Edit,
            ToolKind::Write => StepKind::Write,
            ToolKind::Search => StepKind::Search,
            ToolKind::WebFetch | ToolKind::WebSearch => StepKind::Web,
            ToolKind::Mcp => StepKind::Mcp,
            ToolKind::Other => StepKind::Other,
        },
        _ => StepKind::Other,
    }
}

fn step_state(body: &ItemBody) -> StepState {
    if running(body).is_some() {
        return StepState::Running;
    }
    match body {
        ItemBody::Subagent {
            status: StepStatus::Running,
            ..
        } => StepState::Background,
        ItemBody::ToolStep(ToolStep { status, .. }) | ItemBody::Subagent { status, .. }
            if matches!(status, StepStatus::Failed | StepStatus::Denied) =>
        {
            match held(body) {
                true => StepState::Held,
                false => StepState::Failed,
            }
        }
        _ => StepState::Done,
    }
}

/// Whether Feresa kept the call from running, which is no failure: `heldReason` in `runs.ts`.
fn held(body: &ItemBody) -> bool {
    let said = match body {
        ItemBody::ToolStep(ToolStep {
            result: Some(ToolResult::Error { message }),
            ..
        }) => message,
        ItemBody::Subagent {
            summary: Some(summary),
            ..
        } => summary,
        _ => return false,
    };
    let behind = said
        .strip_prefix("PreToolUse:")
        .and_then(|said| said.split_once(" hook error: "));
    let said = behind.map_or(said.as_str(), |(_, said)| said);
    ["Feresa held this ", "Feresa stopped this"]
        .iter()
        .any(|start| said.starts_with(start))
}

fn is_running(step: &ToolStep) -> bool {
    matches!(step.status, StepStatus::Running | StepStatus::Pending)
}

fn command(step: &ToolStep) -> Option<&str> {
    match step.kind {
        ToolKind::Command => step.detail.as_deref(),
        _ => None,
    }
}

/// The item as something that waits for the owner, or did; `None` for any other item.
pub(super) fn ask(item: &Item, place: &Place) -> Option<Ask> {
    let kind = match &item.body {
        ItemBody::Approval(approval) => AskKind::Permission {
            title: visible(&asks_to(approval)),
            detail: approval.detail.as_deref().map(visible),
            command: approval.kind == ToolKind::Command && approval.detail.is_some(),
            can_allow_for_session: approval.can_allow_for_session,
            held: approval.held.as_ref().map(held_command),
        },
        ItemBody::Question(question) => AskKind::Question {
            prompts: question
                .prompts
                .iter()
                .map(|prompt| Prompt {
                    header: prompt.header.clone(),
                    question: prompt.question.clone(),
                    multi_select: prompt.multi_select,
                    options: prompt
                        .options
                        .iter()
                        .map(|option| PromptOption {
                            label: option.label.clone(),
                            description: option.description.clone(),
                        })
                        .collect(),
                })
                .collect(),
            answers: question.answers.clone(),
        },
        ItemBody::PlanProposal { markdown, .. } => AskKind::Plan {
            markdown: markdown.clone(),
        },
        _ => return None,
    };
    Some(Ask {
        session_id: place.session_id.clone(),
        thread_id: place.thread_id.clone(),
        item_id: item.id.0.clone(),
        session_title: place.session_title.clone(),
        project: place.project.clone(),
        at_ms: item.at_ms,
        state: ask_state(&item.body)?,
        kind,
    })
}

/// Claude's words too can quote what a stranger wrote.
fn held_command(held: &HeldCommand) -> phone::HeldCommand {
    phone::HeldCommand {
        // As `detail` is told, which begins with this.
        why: visible(&held.why),
        check: match &held.check {
            HeldCheck::Reading => phone::HeldCheck::Reading,
            HeldCheck::Said { verdict, why } => phone::HeldCheck::Said {
                verdict: match verdict {
                    OutsideVerdict::LooksFine => phone::HeldVerdict::LooksFine,
                    OutsideVerdict::NotSure => phone::HeldVerdict::NotSure,
                    OutsideVerdict::DontAllow => phone::HeldVerdict::DontAllow,
                },
                why: visible(why),
            },
            HeldCheck::Failed { problem } => phone::HeldCheck::Failed {
                problem: visible(problem),
            },
        },
    }
}

/// How a permission, question or plan stands; `None` for any other item.
pub(super) fn ask_state(body: &ItemBody) -> Option<AskState> {
    let decision = match body {
        ItemBody::Approval(approval) => approval.state,
        ItemBody::Question(question) => question.state,
        ItemBody::PlanProposal { state, .. } => *state,
        _ => return None,
    };
    Some(match decision {
        Decision::Pending => AskState::Pending,
        Decision::Allowed => AskState::Allowed,
        Decision::AllowedForSession => AskState::AllowedForSession,
        Decision::Denied => AskState::Denied,
        Decision::Expired => AskState::Expired,
    })
}

/// The PC's own card stands under the step it is about; the phone's has to say what is done.
fn asks_to(approval: &Approval) -> String {
    let title = &approval.title;
    let verb = match approval.kind {
        // Claude Code can ask in a whole sentence of its own.
        _ if title.starts_with("Claude ") => return title.clone(),
        ToolKind::Read => "Read",
        ToolKind::Edit => "Edit",
        ToolKind::Write => "Write",
        ToolKind::Search => "Search for",
        ToolKind::WebFetch => "Open",
        ToolKind::WebSearch => "Search the web for",
        ToolKind::Command | ToolKind::Mcp | ToolKind::Other => return title.clone(),
    };
    format!("{verb} {title}")
}

fn ask_title(kind: &AskKind) -> String {
    let (title, otherwise) = match kind {
        AskKind::Permission { title, .. } => (Some(title.as_str()), "Permission"),
        AskKind::Question { prompts, .. } => {
            let question = prompts.first().map(|prompt| prompt.question.as_str());
            (question, "Question")
        }
        AskKind::Plan { .. } | AskKind::Unknown => (None, "Plan"),
    };
    title.and_then(line).unwrap_or_else(|| otherwise.into())
}

/// A chat's mark, as the window draws it. One that is not here can keep the status of a turn its
/// move cut off, though nothing works on that turn here.
pub(super) fn mark(thread: &Thread, session: &SessionPlace) -> Mark {
    match session {
        SessionPlace::Here => {}
        SessionPlace::Moving { .. } => return Mark::Running,
        SessionPlace::Moved { .. } | SessionPlace::Arriving { .. } => return Mark::Idle,
    }
    match thread.status {
        ThreadStatus::NeedsApproval | ThreadStatus::NeedsAnswer => Mark::NeedsYou,
        _ if thread.background_agents > 0 => Mark::Running,
        ThreadStatus::Starting | ThreadStatus::Running | ThreadStatus::Resuming => Mark::Running,
        ThreadStatus::Failed => Mark::Failed,
        ThreadStatus::Idle if thread.unread => Mark::Finished,
        ThreadStatus::Idle => Mark::Idle,
    }
}

/// How a chat that has stopped ended: why it failed, or the first line of its last reply.
pub(super) fn ending(items: &[Item], failed: bool) -> Option<String> {
    items.iter().rev().find_map(|item| match &item.body {
        ItemBody::Notice {
            kind: NoticeKind::Error,
            text,
            ..
        } if failed => line(text),
        ItemBody::AssistantText { text, .. } if !failed && item.parent_id.is_none() => line(text),
        _ => None,
    })
}

/// The message without the references its attachments were sent as, which follow it.
pub(super) fn typed<'a>(text: &'a str, attachments: &[FileAttachment]) -> &'a str {
    if attachments.is_empty() {
        return text;
    }
    match text.rsplit_once("\n\n") {
        Some((typed, _)) => typed,
        None if text.starts_with('@') => "",
        None => text,
    }
}

fn line(text: &str) -> Option<String> {
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(cut(line, TITLE_CHARS))
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn cut(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests;
