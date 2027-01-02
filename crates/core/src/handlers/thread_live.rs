//! The thread methods a thread's own task answers. Each handler queues its command before it
//! returns, while requests are still being dispatched in arrival order, so one connection's
//! commands reach a thread in the order they were sent.

use std::future::{Future, ready};

use feresa_protocol::{
    ApprovalAnswer, Decision, Empty, HeldCheckAgain, ItemBody, PlanAnswer, QuestionAnswer,
    QueueEdit, QueueHold, QueueMove, QueueRemove, RewindCheckGet, RpcError, ThreadCards,
    ThreadClose, ThreadContext, ThreadId, ThreadItems, ThreadOpen, ThreadPrewarm,
    ThreadRemoteControl, ThreadRetry, ThreadRewind, ThreadRewindUndo, ThreadSend, ThreadSendNow,
    ThreadSendParams, ThreadSetMode, ThreadSetModel, ThreadStop, ThreadStopTask,
};
use futures_util::future::Either;

use crate::router::{Ctx, Router, bad_request};
use crate::threads::{Act, Answer, Change, Command};
use crate::{chats, drafts, landing, skills};

pub(super) fn register(router: &mut Router) {
    router.on::<ThreadOpen, _, _>(|ctx, params| {
        let threads = &ctx.core.threads;
        threads.ask(&ctx.core, &params.thread_id, move |reply| Command::Open {
            conn: ctx.conn,
            tail: params.tail,
            reply,
        })
    });
    router.on::<ThreadClose, _, _>(|ctx, params| {
        let conn = ctx.conn.id();
        let threads = &ctx.core.threads;
        threads.tell(&params.thread_id, Command::Unsubscribe { conn });
        ready(Ok(Empty {}))
    });
    router.on::<ThreadItems, _, _>(|ctx, params| {
        let threads = &ctx.core.threads;
        threads.ask(&ctx.core, &params.thread_id, move |reply| Command::Items {
            start: params.start,
            limit: params.limit,
            reply,
        })
    });
    router.on::<ThreadCards, _, _>(|ctx, params| {
        let (threads, id) = (&ctx.core.threads, params.thread_id);
        let asked = threads.ask(&ctx.core, &id, |reply| Command::Cards { reply });
        async move {
            let cards = asked.await?;
            let mut undecided = Vec::new();
            for card in cards {
                let waits = match &card.body {
                    ItemBody::IssueDraft {
                        draft_id: Some(id), ..
                    } => drafts::is_open(&ctx.core, id.clone()).await?,
                    ItemBody::SkillCard {
                        skill_id: Some(id), ..
                    } => skills::is_open(&ctx.core, id).await.unwrap_or_else(|err| {
                        tracing::warn!(skill = id, "cannot read a card's skill: {}", err.message);
                        false
                    }),
                    ItemBody::ProjectCard {
                        proposal_id: Some(id),
                        ..
                    } => chats::is_open(&ctx.core, id.clone()).await?,
                    ItemBody::AfterMergeCard {
                        suggestion_id: Some(id),
                        ..
                    } => landing::after::is_open(&ctx.core, id.clone()).await?,
                    ItemBody::Approval(approval) => approval.state == Decision::Pending,
                    _ => false,
                };
                if waits {
                    undecided.push(card);
                }
            }
            Ok(undecided)
        }
    });
    router.on::<ThreadSend, _, _>(|ctx, params| {
        let ThreadSendParams {
            thread_id,
            text,
            images,
            mentions,
            attachments,
        } = params;
        let threads = &ctx.core.threads;
        let sent = threads.ask(&ctx.core, &thread_id, |reply| Command::Send {
            id: None,
            text,
            images,
            mentions,
            attachments,
            reply,
        });
        // Whoever writes back has seen what was said until then.
        threads.tell(&thread_id, Command::ReadSoFar);
        sent
    });
    router.on::<ThreadSendNow, _, _>(|ctx, params| {
        act(
            &ctx,
            &params.thread_id,
            Act::Queue(params.item_id, Change::SendNow),
        )
    });
    router.on::<QueueHold, _, _>(|ctx, params| {
        let (conn, hold) = (ctx.conn.id(), params.hold);
        let change = Change::Hold { conn, hold };
        act(&ctx, &params.thread_id, Act::Queue(params.item_id, change))
    });
    router.on::<QueueRemove, _, _>(|ctx, params| {
        act(
            &ctx,
            &params.thread_id,
            Act::Queue(params.item_id, Change::Remove),
        )
    });
    router.on::<QueueMove, _, _>(|ctx, params| {
        let change = Change::Move(params.before);
        act(&ctx, &params.thread_id, Act::Queue(params.item_id, change))
    });
    router.on::<QueueEdit, _, _>(|ctx, params| {
        let (thread, item) = (params.thread_id.clone(), params.item_id.clone());
        act(&ctx, &thread, Act::Queue(item, Change::Edit(params)))
    });
    router.on::<ThreadStop, _, _>(|ctx, params| act(&ctx, &params.thread_id, Act::Stop));
    router.on::<ThreadStopTask, _, _>(|ctx, params| {
        act(&ctx, &params.thread_id, Act::StopTask(params.task_id))
    });
    router.on::<ThreadPrewarm, _, _>(|ctx, params| act(&ctx, &params.thread_id, Act::Prewarm));
    router.on::<ThreadRetry, _, _>(|ctx, params| act(&ctx, &params.thread_id, Act::Retry));
    router.on::<ThreadSetModel, _, _>(|ctx, params| {
        let (model, effort) = (params.model, params.effort);
        act(&ctx, &params.thread_id, Act::SetModel { model, effort })
    });
    router.on::<ThreadSetMode, _, _>(|ctx, params| {
        act(&ctx, &params.thread_id, Act::SetMode(params.mode))
    });
    router.on::<ThreadRemoteControl, _, _>(|ctx, params| {
        act(&ctx, &params.thread_id, Act::RemoteControl(params.enabled))
    });
    router.on::<ThreadContext, _, _>(|ctx, params| {
        let (threads, id) = (&ctx.core.threads, params.thread_id);
        threads.ask(&ctx.core, &id, |reply| Command::Context { reply })
    });
    router.on::<ApprovalAnswer, _, _>(|ctx, params| {
        let decision = params.decision;
        if matches!(decision, Decision::Pending | Decision::Expired) {
            return Either::Left(ready(Err(bad_request("An answer allows or denies."))));
        }
        let answer = Act::Answer(params.item_id, Answer::Approval(decision));
        Either::Right(act(&ctx, &params.thread_id, answer))
    });
    router.on::<HeldCheckAgain, _, _>(|ctx, params| {
        act(&ctx, &params.thread_id, Act::CheckAgain(params.item_id))
    });
    router.on::<QuestionAnswer, _, _>(|ctx, params| {
        let answer = Act::Answer(params.item_id, Answer::Question(params.answers));
        act(&ctx, &params.thread_id, answer)
    });
    router.on::<PlanAnswer, _, _>(|ctx, params| {
        let (approve, feedback) = (params.approve, params.feedback);
        let answer = Act::Answer(params.item_id, Answer::Plan { approve, feedback });
        act(&ctx, &params.thread_id, answer)
    });
    router.on::<RewindCheckGet, _, _>(|ctx, params| {
        let threads = &ctx.core.threads;
        threads.ask(&ctx.core, &params.thread_id, |reply| Command::RewindCheck {
            item_id: params.item_id,
            reply,
        })
    });
    router.on::<ThreadRewind, _, _>(|ctx, params| {
        act(&ctx, &params.thread_id.clone(), Act::Rewind(params))
    });
    router
        .on::<ThreadRewindUndo, _, _>(|ctx, params| act(&ctx, &params.thread_id, Act::RewindUndo));
}

fn act(
    ctx: &Ctx,
    thread: &ThreadId,
    act: Act,
) -> impl Future<Output = Result<Empty, RpcError>> + Send + use<> {
    let threads = &ctx.core.threads;
    threads.ask(&ctx.core, thread, |reply| Command::Act { act, reply })
}
