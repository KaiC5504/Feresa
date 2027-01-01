//! An answer from a phone, given through the window's own handlers. Those only say it is on its
//! way, so what it came to is read from the item itself.

use std::sync::Arc;
use std::time::Duration;

use feresa_phone_protocol::{Answer, Answered, AskState, Failure, Reply};
use feresa_protocol::{
    AfterMergeDecide, AfterMergeDecideParams, AfterMergeState, ApprovalAnswer,
    ApprovalAnswerParams, Decision, Empty, ErrorCode, Item, ItemBody, ItemId, PlanAnswer,
    PlanAnswerParams, QuestionAnswer, QuestionAnswerParams, RpcError, ThreadEvent, ThreadId,
};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::Message;

use super::once::once;
use super::{Client, Heard, rows, store};
use crate::Core;
use crate::events::OUTBOUND_QUEUE;
use crate::landing::after;
use crate::router::not_found;
use crate::store::now_ms;
use crate::threads::{Command, Wanted};

/// How long the change that made an answer too late may still be on its way here.
const LATE_WAIT: Duration = Duration::from_secs(1);

/// Gives the answer, or finds out what the same one came to before. It is given even when the
/// phone goes away meanwhile, so it can ask again, as it does when the agent takes its time.
pub(super) fn give(
    core: &Arc<Core>,
    phone: &str,
    answer_id: String,
    thread_id: ThreadId,
    item_id: ItemId,
    answer: Answer,
) -> impl Future<Output = Reply> + Send + use<> {
    let key = format!("{phone}/{answer_id}");
    let (giving, mine) = (core.clone(), key.clone());
    let replied = once(core, key, async move {
        decide(&giving, &mine, &thread_id, &item_id, &answer).await
    });
    let wait = core.config.phone_waits.answer;
    async move {
        let replied = tokio::time::timeout(wait, replied).await;
        replied.unwrap_or_else(|_| not_taken())
    }
}

/// What the answer comes to, however long the agent leaves it.
async fn decide(
    core: &Arc<Core>,
    key: &str,
    thread_id: &ThreadId,
    item_id: &ItemId,
    answer: &Answer,
) -> Reply {
    let id = key.to_owned();
    let earlier = match core
        .store
        .call(move |db| store::sent::<Answered>(db, &id))
        .await
    {
        Ok(earlier) => earlier,
        Err(err) => {
            tracing::error!("reading a phone's kept answer failed: {err:#}");
            return failed(Failure::Unavailable, "Feresa could not keep that answer.");
        }
    };
    if let Some(done) = earlier
        .as_ref()
        .filter(|done| done.state != AskState::Pending)
    {
        return Reply::Answered(done.clone());
    }

    let (frames, mut queue) = mpsc::channel(OUTBOUND_QUEUE);
    let client = Client::open(core, frames);
    let wait = core.config.phone_waits.answer;
    // Given only while the phone waits for it: later the owner may have changed their mind.
    let found = tokio::time::timeout(wait, find(core, &client, thread_id, item_id)).await;
    let item = match found {
        Ok(Ok(item)) => item,
        Ok(Err(err)) => return refused(err),
        Err(_) => return not_taken(),
    };
    if !fits(answer, &item.body) {
        return failed(Failure::Other, "That cannot be answered this way.");
    }
    if let Answer::Proposal { id, approve } = answer {
        return match decide_proposal(core, &client, thread_id, id.clone(), *approve).await {
            Ok(answered) => keep(core, key, answered).await,
            Err(err) => refused(err),
        };
    }
    let state = state_of(&item);
    if state != AskState::Pending {
        // Decided before this came, unless it came once already and was passed on.
        let yours = earlier.is_some() && is_from(answer, &item.body);
        return keep(core, key, Answered { state, yours }).await;
    }

    let passed_on = match pass_on(core, &client, thread_id, item_id, answer).await {
        Ok(()) => true,
        Err(err) if err.code == ErrorCode::Conflict => false,
        Err(err) => return refused(err),
    };
    let item = if passed_on {
        let pending = Answered {
            state: AskState::Pending,
            yours: true,
        };
        keep(core, key, pending).await;
        loop {
            if let Some(item) = decided(&mut queue, item_id, wait).await {
                break item;
            }
            // A chat that was deleted says nothing more.
            match find(core, &client, thread_id, item_id).await {
                Ok(item) if state_of(&item) == AskState::Pending => {}
                Ok(item) => break item,
                Err(err) => return refused(err),
            }
        }
    } else {
        match decided(&mut queue, item_id, LATE_WAIT).await {
            Some(item) => item,
            None => return not_taken(),
        }
    };
    let answered = Answered {
        state: state_of(&item),
        yours: passed_on && is_from(answer, &item.body),
    };
    keep(core, key, answered).await
}

/// The suggestion decides itself whether it is still open.
async fn decide_proposal(
    core: &Arc<Core>,
    client: &Client,
    thread_id: &ThreadId,
    id: String,
    approve: bool,
) -> Result<Answered, RpcError> {
    let session = core.chat(thread_id).await?.session_id;
    let (_, _working) = core.work_in(&session).await?;
    let params = AfterMergeDecideParams {
        id: id.clone(),
        approve,
    };
    let decided = core
        .phones
        .call::<AfterMergeDecide>(core, &client.conn, params);
    let (it, yours) = match decided.await {
        Ok(it) => (it, true),
        Err(err) if err.code == ErrorCode::Conflict => (after::get(core, id).await?, false),
        Err(err) => return Err(err),
    };
    let state = match it.state {
        AfterMergeState::Open => AskState::Pending,
        AfterMergeState::Approved => AskState::Allowed,
        AfterMergeState::Declined => AskState::Denied,
        AfterMergeState::Replaced => AskState::Expired,
    };
    Ok(Answered { state, yours })
}

/// The item as it stands; `client` hears of its changes from then on.
async fn find(
    core: &Arc<Core>,
    client: &Client,
    thread_id: &ThreadId,
    item_id: &ItemId,
) -> Result<Item, RpcError> {
    let (conn, wanted) = (client.conn.clone(), item_id.clone());
    let wanted: Wanted = Arc::new(move |item| item.id == wanted);
    let watching = core
        .threads
        .ask(core, thread_id, move |reply| Command::Watch {
            conn: conn.clone(),
            wanted: wanted.clone(),
            reply,
        });
    let mut watched = watching.await?;
    let gone = || not_found("That is not in the chat any more.");
    watched.items.pop().ok_or_else(gone)
}

async fn pass_on(
    core: &Arc<Core>,
    client: &Client,
    thread_id: &ThreadId,
    item_id: &ItemId,
    answer: &Answer,
) -> Result<(), RpcError> {
    let (thread_id, item_id) = (thread_id.clone(), item_id.clone());
    let (phones, conn) = (&core.phones, &client.conn);
    let decide = |decision| {
        let params = ApprovalAnswerParams {
            thread_id: thread_id.clone(),
            item_id: item_id.clone(),
            decision,
        };
        phones.call::<ApprovalAnswer>(core, conn, params)
    };
    let Empty {} = match answer {
        Answer::Allow => decide(Decision::Allowed).await?,
        Answer::AllowForSession => decide(Decision::AllowedForSession).await?,
        Answer::Deny => decide(Decision::Denied).await?,
        Answer::Question { answers } => {
            let params = QuestionAnswerParams {
                thread_id,
                item_id,
                answers: answers.clone(),
            };
            phones.call::<QuestionAnswer>(core, conn, params).await?
        }
        Answer::Plan { approve, feedback } => {
            let params = PlanAnswerParams {
                thread_id,
                item_id,
                approve: *approve,
                feedback: feedback.clone(),
            };
            phones.call::<PlanAnswer>(core, conn, params).await?
        }
        Answer::Proposal { .. } => unreachable!("it goes to no agent"),
    };
    Ok(())
}

/// The item once it no longer waits.
async fn decided(
    queue: &mut mpsc::Receiver<Message>,
    item_id: &ItemId,
    wait: Duration,
) -> Option<Item> {
    let until = Instant::now() + wait;
    loop {
        let message = tokio::time::timeout_at(until, queue.recv()).await.ok()??;
        let Some(Heard::Event(data)) = Heard::parse(&message) else {
            continue;
        };
        if let ThreadEvent::Upsert { item } = data.event
            && item.id == *item_id
            && state_of(&item) != AskState::Pending
        {
            return Some(item);
        }
    }
}

/// Keeps what the answer came to. One that cannot be kept was still given.
async fn keep(core: &Arc<Core>, key: &str, answered: Answered) -> Reply {
    let (id, result) = (key.to_owned(), answered.clone());
    let kept = core
        .store
        .call(move |db| store::keep_sent(db, &id, &result, now_ms()))
        .await;
    if let Err(err) = kept {
        tracing::error!("keeping a phone's answer failed: {err:#}");
    }
    Reply::Answered(answered)
}

fn state_of(item: &Item) -> AskState {
    rows::ask_state(&item.body).unwrap_or(AskState::Expired)
}

fn fits(answer: &Answer, body: &ItemBody) -> bool {
    if let (
        Answer::Proposal { id, .. },
        ItemBody::AfterMergeCard {
            suggestion_id: Some(shown),
            ..
        },
    ) = (answer, body)
    {
        return id == shown;
    }
    matches!(
        (answer, body),
        (
            Answer::Allow | Answer::AllowForSession | Answer::Deny,
            ItemBody::Approval(_)
        ) | (Answer::Question { .. }, ItemBody::Question(_))
            | (Answer::Plan { .. }, ItemBody::PlanProposal { .. })
    )
}

/// Whether the item ended as this answer would have it. Two answers that agree cannot be told
/// apart, and need not be.
fn is_from(answer: &Answer, body: &ItemBody) -> bool {
    let (state, answers) = match body {
        ItemBody::Approval(approval) => (approval.state, None),
        ItemBody::Question(question) => (question.state, question.answers.as_ref()),
        ItemBody::PlanProposal { state, .. } => (*state, None),
        _ => return false,
    };
    match answer {
        Answer::Allow => state == Decision::Allowed,
        // The agent may only take it for this once.
        Answer::AllowForSession => {
            matches!(state, Decision::Allowed | Decision::AllowedForSession)
        }
        Answer::Deny => state == Decision::Denied,
        Answer::Question { answers: given } if given.iter().all(Vec::is_empty) => {
            state == Decision::Denied
        }
        Answer::Question { answers: given } => {
            state == Decision::Allowed && answers.is_none_or(|answers| answers == given)
        }
        Answer::Plan { approve: true, .. } => {
            matches!(state, Decision::Allowed | Decision::AllowedForSession)
        }
        Answer::Plan { approve: false, .. } => state == Decision::Denied,
        Answer::Proposal { .. } => false,
    }
}

fn not_taken() -> Reply {
    failed(
        Failure::Unavailable,
        "The agent has not taken your answer yet.",
    )
}

pub(super) fn failed(code: Failure, message: &str) -> Reply {
    Reply::Failed {
        code,
        message: message.to_owned(),
    }
}

/// A handler's own words, which are written for the owner.
pub(super) fn refused(err: RpcError) -> Reply {
    let code = match err.code {
        ErrorCode::NotFound => Failure::NotFound,
        ErrorCode::Unavailable | ErrorCode::AgentBusy => Failure::Unavailable,
        _ => Failure::Other,
    };
    failed(code, &err.message)
}
