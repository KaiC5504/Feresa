//! A chat's rows as they are drawn: under each of the owner's messages a line with the time the
//! agent worked on it, and a finished turn folded behind that line, all but its answers and its
//! cards. The rule is the window's, `apps/desktop/src/chat/turns.ts`.

use std::collections::HashSet;

use feresa_phone_protocol::{
    AskKind, ChatPage, Mark, NoticeKind, Outcome, ReadMark, Row, RowBody, Step, StepState, Worked,
};

/// A last answer shorter than this says little by itself, such as "The update is staged".
const SHORT: usize = 600;

/// How the owner left the chat they read, by the ids in `Line`.
#[derive(Debug, Clone, Default, PartialEq, uniffi::Record)]
pub struct Reader {
    /// The turns they opened.
    pub open: Vec<String>,
    /// Answers that stay in sight, as they were new and the owner is still among them.
    pub held: Vec<String>,
    /// Answers that had a line of their own, which keep it.
    pub lined: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DrawnChat {
    pub lines: Vec<Line>,
    /// The turn under way.
    pub live: Option<String>,
    pub wait: Option<Wait>,
}

/// A turn is under way and nothing of it moves on the page.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Wait {
    /// The page's last row; anything after it starts the wait over.
    pub after: String,
    /// When the message it answers was sent, while nothing has come after that.
    pub sent_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
#[expect(clippy::large_enum_variant, reason = "nearly every line is a row")]
pub enum Line {
    Turn {
        id: String,
        turn: Turn,
    },
    Row {
        row: Row,
        mark: Option<AnswerMark>,
        can_fork: bool,
    },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Turn {
    pub state: TurnState,
    /// How long it took, without the turn under way.
    pub ms: u64,
    /// What its seconds count from while they go up.
    pub since_ms: Option<i64>,
    /// Something is folded behind it.
    pub folds: bool,
    pub open: bool,
    /// When its first answer in sight was said.
    pub at_ms: Option<i64>,
    /// The first answer has the thin line and the time itself.
    pub bare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TurnState {
    Working,
    Completed,
    Stopped,
    Failed,
    /// Steps whose message is further up than the page goes.
    Earlier,
}

/// The thin line above an answer.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AnswerMark {
    pub at_ms: i64,
    pub is_new: bool,
    /// Right under the turn's own line.
    pub first: bool,
}

#[uniffi::export]
pub fn drawn_chat(page: ChatPage, reader: Reader) -> DrawnChat {
    let running = match &page.about {
        Some(about) => about.can_stop,
        None => page.mark == Mark::Running,
    };
    let wait = wait(&page, running);
    // An older PC does not say which turn a row is of.
    let tells = page.rows.iter().any(|row| {
        matches!(
            &row.body,
            RowBody::Reply { turn: Some(_), .. }
                | RowBody::You {
                    worked: Some(_),
                    ..
                }
        )
    });
    let mut drawing = Drawing {
        reader,
        read: page.read,
        has_older: page.first_item > 0,
        running,
        lines: Vec::new(),
        live: None,
    };
    if !tells {
        drawing.lines = page.rows.into_iter().map(plain).collect();
        return drawing.done(wait);
    }
    // A message that waits for its turn is not yet part of any.
    let is_queued = |row: &Row| matches!(row.body, RowBody::You { queued: true, .. });
    let (queued, rows): (Vec<Row>, Vec<Row>) = page.rows.into_iter().partition(is_queued);
    let mut message = None;
    let mut part = Vec::new();
    for row in rows {
        if !matches!(row.body, RowBody::You { .. }) {
            part.push(row);
            continue;
        }
        if message.is_some() || !part.is_empty() {
            drawing.close(message.take(), std::mem::take(&mut part), false);
        }
        message = Some(row);
    }
    drawing.close(message, part, true);
    drawing.lines.extend(queued.into_iter().map(plain));
    drawing.done(wait)
}

fn plain(row: Row) -> Line {
    Line::Row {
        row,
        mark: None,
        can_fork: false,
    }
}

fn wait(page: &ChatPage, running: bool) -> Option<Wait> {
    let compacts = page.about.as_ref().is_some_and(|a| a.compacting.is_some());
    if !running || page.mark != Mark::Running || compacts {
        return None;
    }
    let is_message = |row: &&Row| matches!(row.body, RowBody::You { .. });
    let sent = |row: &&Row| !matches!(row.body, RowBody::You { queued: true, .. });
    let mut rows = page.rows.iter().rev().filter(sent);
    let last = rows.clone().next()?;
    let moves = |row: &Row| match &row.body {
        RowBody::Reply { streaming, .. } => *streaming,
        RowBody::Steps { steps } => steps.iter().any(|step| step.state == StepState::Running),
        _ => false,
    };
    // A step that was allowed runs above the row that asked for it.
    if rows.by_ref().take_while(|row| !is_message(row)).any(moves) {
        return None;
    }
    Some(Wait {
        after: last.id.clone(),
        sent_ms: is_message(&last).then_some(last.at_ms),
    })
}

struct Drawing {
    reader: Reader,
    read: Option<ReadMark>,
    has_older: bool,
    running: bool,
    lines: Vec<Line>,
    live: Option<String>,
}

impl Drawing {
    fn done(self, wait: Option<Wait>) -> DrawnChat {
        DrawnChat {
            lines: self.lines,
            live: self.live,
            wait,
        }
    }

    fn is_new(&self, row: &Row) -> bool {
        let read = |mark: &ReadMark| row.at_ms <= mark.to_ms || mark.after.contains(&row.id);
        self.read.as_ref().is_some_and(|mark| !read(mark))
    }

    /// Draws a message and what followed it, up to the next one.
    fn close(&mut self, message: Option<Row>, part: Vec<Row>, end: bool) {
        let worked = message.as_ref().and_then(|row| match &row.body {
            RowBody::You { worked, .. } => *worked,
            _ => None,
        });
        let sent_ms = message.as_ref().map(|row| row.at_ms);
        let id = match &message {
            Some(row) => format!("turn:{}", row.id),
            None => "turn:first".into(),
        };
        self.lines.extend(message.map(plain));

        let live = self.running && end;
        let is_reply = |row: &Row| matches!(row.body, RowBody::Reply { .. });
        let fork = part.iter().rposition(is_reply).filter(|_| !live);
        let past = match worked {
            // Woken by a background agent, it leaves what it had finished before folded.
            Some(Worked {
                since_ms: Some(since),
                outcome: Some(Outcome::Completed),
                ..
            }) if live => part
                .iter()
                .position(|row| row.at_ms >= since)
                .unwrap_or(part.len()),
            _ if live => 0,
            _ => part.len(),
        };
        let Kept { answers, mut stays } = kept(&part[..past], worked);
        let new: HashSet<usize> = answers
            .iter()
            .copied()
            .filter(|at| self.is_new(&part[*at]))
            .collect();
        stays.extend(chosen(&part, &answers));
        let held = |at: &&usize| new.contains(at) || self.reader.held.contains(&part[**at].id);
        stays.extend(answers.iter().filter(held));

        let folds = (0..past).any(|at| !stays.contains(&at) && !all_background(&part[at]));
        // Before the first message there is nothing to fold behind, unless it is just not loaded yet.
        let headless = match sent_ms {
            None => part.is_empty() || !self.has_older,
            Some(_) => !live && worked.is_none() && !folds,
        };
        let open = !folds || headless || self.reader.open.contains(&id);
        let mut turn = (!headless).then(|| Turn {
            state: match (live, worked.and_then(|worked| worked.outcome)) {
                _ if sent_ms.is_none() => TurnState::Earlier,
                (true, _) => TurnState::Working,
                (_, Some(Outcome::Stopped)) => TurnState::Stopped,
                (_, Some(Outcome::Failed)) => TurnState::Failed,
                _ => TurnState::Completed,
            },
            ms: match (worked, sent_ms, part.last()) {
                (Some(worked), ..) => worked.ms,
                (None, Some(sent), Some(last)) => (last.at_ms - sent).max(0) as u64,
                _ => 0,
            },
            since_ms: match worked {
                _ if !live => None,
                None => sent_ms,
                Some(worked) => worked.since_ms.map(|since| since - worked.ms as i64),
            },
            folds,
            open: open && folds,
            at_ms: None,
            bare: false,
        });

        let mut shown = Vec::new();
        let mut seen = 0;
        for (at, mut row) in part.into_iter().enumerate() {
            if at < past && !open && !stays.contains(&at) {
                let Some(agents) = background(&row) else {
                    continue;
                };
                row = agents;
            }
            let is_first = shown.is_empty();
            let mut mark = None;
            if answers.contains(&at) {
                let is_new = new.contains(&at);
                let first = is_first && turn.is_some();
                if seen > 0 || is_new || self.reader.lined.contains(&row.id) {
                    mark = Some(AnswerMark {
                        at_ms: row.at_ms,
                        is_new,
                        first,
                    });
                }
                match &mut turn {
                    Some(turn) if first && mark.is_some() => turn.bare = true,
                    Some(turn) if seen == 0 && mark.is_none() => turn.at_ms = Some(row.at_ms),
                    _ => {}
                }
                seen += 1;
            } else if at == past && seen > 0 && is_reply(&row) {
                // What comes in now is no part of the answer above it.
                mark = Some(AnswerMark {
                    at_ms: row.at_ms,
                    is_new: false,
                    first: false,
                });
            }
            shown.push(Line::Row {
                row,
                mark,
                can_fork: fork == Some(at),
            });
        }
        if live && turn.is_some() {
            self.live = Some(id.clone());
        }
        self.lines.extend(turn.map(|turn| Line::Turn { id, turn }));
        self.lines.extend(shown);
    }
}

struct Kept {
    answers: Vec<usize>,
    stays: HashSet<usize>,
}

/// The answers in a finished turn, and what else stays when it is folded: the cards, and what
/// went wrong at the end.
fn kept(part: &[Row], worked: Option<Worked>) -> Kept {
    let outcome = worked.and_then(|worked| worked.outcome);
    let cut_short = matches!(outcome, Some(Outcome::Stopped | Outcome::Failed));
    let mut stays = HashSet::new();
    let mut answers = Vec::new();
    let mut answered = HashSet::new();
    let mut trailing = true;
    let mut steps_after = false;
    // A question's own lead-in: the text right before it.
    let mut leads_in = false;
    for (at, row) in part.iter().enumerate().rev() {
        match &row.body {
            RowBody::Ask { ask } => {
                stays.insert(at);
                leads_in = matches!(ask.kind, AskKind::Question { .. } | AskKind::Plan { .. });
            }
            // One this app does not know may wait for the owner.
            RowBody::Card { .. } | RowBody::Unknown | RowBody::You { .. } => {
                stays.insert(at);
                leads_in = false;
            }
            RowBody::Reply { turn, .. } => {
                let after_the_cut = cut_short && steps_after && answered.is_empty();
                if answered.insert(turn) && !after_the_cut {
                    answers.push(at);
                }
                if leads_in {
                    stays.insert(at);
                }
                leads_in = false;
            }
            RowBody::Notice { error, kind, .. } => {
                let failed = *error && outcome != Some(Outcome::Completed);
                if trailing || failed || *kind != NoticeKind::Other {
                    stays.insert(at);
                }
                continue;
            }
            RowBody::Steps { steps } if steps.iter().all(|step| step.thought) => continue,
            RowBody::Steps { .. } => {
                steps_after = true;
                leads_in = false;
            }
        }
        trailing = false;
    }
    answers.reverse();
    Kept { answers, stays }
}

/// Of several answers to one message, those that stay when it is folded: the first, which answers
/// the owner, the last, and with a short last one the nearest before it that says more.
fn chosen(part: &[Row], answers: &[usize]) -> Vec<usize> {
    let length = |at: usize| match &part[at].body {
        RowBody::Reply { text, .. } => text.encode_utf16().count(),
        _ => 0,
    };
    let [first, .., last] = answers else {
        return answers.to_vec();
    };
    let says = length(*last);
    let longer = answers
        .iter()
        .rfind(|at| says < SHORT && 2 * length(**at) >= 3 * says && *at != last);
    [first, last].into_iter().chain(longer).copied().collect()
}

fn at_work(steps: &[Step]) -> impl Iterator<Item = &Step> {
    steps
        .iter()
        .filter(|step| step.state == StepState::Background)
}

fn all_background(row: &Row) -> bool {
    matches!(&row.body, RowBody::Steps { steps } if at_work(steps).count() == steps.len())
}

/// The agents of a run of steps that still work in the background, as a row of their own.
fn background(row: &Row) -> Option<Row> {
    let RowBody::Steps { steps } = &row.body else {
        return None;
    };
    let agents: Vec<Step> = at_work(steps).cloned().collect();
    let title = match &agents[..] {
        [] => return None,
        [agent] => format!("Running {}", agent.title),
        _ => format!("Running {} agents", agents.len()),
    };
    Some(Row {
        title,
        body: RowBody::Steps { steps: agents },
        ..row.clone()
    })
}

#[cfg(test)]
mod tests;
