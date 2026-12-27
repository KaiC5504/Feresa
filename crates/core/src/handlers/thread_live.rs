//! The thread methods a thread's own task answers. Each handler queues its command before it
//! returns, while requests are still being dispatched in arrival order, so one connection's
//! commands reach a thread in the order they were sent.

use std::future::{Future, ready};

use feresa_protocol::{
    ApprovalAnswerParams, ContextReport, Decision, Empty, Item, ItemBody, ItemId, PlanAnswerParams,
    QuestionAnswerParams, QueueEditParams, QueueHoldParams, QueueMoveParams, QueueRemoveParams,
    RewindCheck, RewindParams, RewindUndoParams, RpcError, ThreadCardsParams, ThreadCloseParams,
    ThreadContextParams, ThreadId, ThreadItemsParams, ThreadOpenParams, ThreadPointParams,
    ThreadPrewarmParams, ThreadRemoteControlParams, ThreadRetryParams, ThreadSendNowParams,
    ThreadSendParams, ThreadSendResult, ThreadSetModeParams, ThreadSetModelParams, ThreadSnapshot,
    ThreadStopParams, ThreadStopTaskParams,
};
use futures_util::future::Either;

use crate::router::{Ctx, bad_request};
use crate::threads::{Answer, Change, Command};
use crate::{drafts, skills};

pub(super) fn open(
    ctx: Ctx,
    params: ThreadOpenParams,
) -> impl Future<Output = Result<ThreadSnapshot, RpcError>> + Send {
    let conn = ctx.conn;
    let tail = params.tail;
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, move |reply| Command::Open {
            conn: conn.clone(),
            tail,
            reply,
        })
}

pub(super) fn close(
    ctx: Ctx,
    params: ThreadCloseParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core.threads.tell(
        &params.thread_id,
        Command::Unsubscribe {
            conn: ctx.conn.id(),
        },
    );
    ready(Ok(Empty {}))
}

pub(super) fn items(
    ctx: Ctx,
    params: ThreadItemsParams,
) -> impl Future<Output = Result<Vec<Item>, RpcError>> + Send {
    let ThreadItemsParams {
        thread_id,
        start,
        limit,
    } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::Items {
            start,
            limit,
            reply,
        })
}

pub(super) fn cards(
    ctx: Ctx,
    params: ThreadCardsParams,
) -> impl Future<Output = Result<Vec<Item>, RpcError>> + Send {
    let asked = ctx
        .core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::Cards {
            reply,
        });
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
                _ => false,
            };
            if waits {
                undecided.push(card);
            }
        }
        Ok(undecided)
    }
}

pub(super) fn send(
    ctx: Ctx,
    params: ThreadSendParams,
) -> impl Future<Output = Result<ThreadSendResult, RpcError>> + Send {
    let ThreadSendParams {
        thread_id,
        text,
        images,
        mentions,
        attachments,
    } = params;
    let threads = &ctx.core.threads;
    let sent = threads.ask(&ctx.core, &thread_id, move |reply| Command::Send {
        id: None,
        text: text.clone(),
        images: images.clone(),
        mentions: mentions.clone(),
        attachments: attachments.clone(),
        reply,
    });
    // Whoever writes back has seen what was said until then.
    threads.tell(&thread_id, Command::ReadSoFar);
    sent
}

pub(super) fn send_now(
    ctx: Ctx,
    params: ThreadSendNowParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ThreadSendNowParams { thread_id, item_id } = params;
    queue(ctx, thread_id, item_id, || Change::SendNow)
}

pub(super) fn queue_hold(
    ctx: Ctx,
    params: QueueHoldParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let QueueHoldParams {
        thread_id,
        item_id,
        hold,
    } = params;
    let conn = ctx.conn.id();
    queue(ctx, thread_id, item_id, move || Change::Hold { conn, hold })
}

pub(super) fn queue_remove(
    ctx: Ctx,
    params: QueueRemoveParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let QueueRemoveParams { thread_id, item_id } = params;
    queue(ctx, thread_id, item_id, || Change::Remove)
}

pub(super) fn queue_move(
    ctx: Ctx,
    params: QueueMoveParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let QueueMoveParams {
        thread_id,
        item_id,
        before,
    } = params;
    queue(ctx, thread_id, item_id, move || {
        Change::Move(before.clone())
    })
}

pub(super) fn queue_edit(
    ctx: Ctx,
    params: QueueEditParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let QueueEditParams {
        thread_id,
        item_id,
        text,
        images,
        mentions,
        attachments,
    } = params;
    queue(ctx, thread_id, item_id, move || Change::Edit {
        text: text.clone(),
        images: images.clone(),
        mentions: mentions.clone(),
        attachments: attachments.clone(),
    })
}

fn queue(
    ctx: Ctx,
    thread_id: ThreadId,
    item_id: ItemId,
    change: impl Fn() -> Change + Send + 'static,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::Queue {
            item_id: item_id.clone(),
            change: change(),
            reply,
        })
}

pub(super) fn stop(
    ctx: Ctx,
    params: ThreadStopParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::Stop {
            reply,
        })
}

pub(super) fn stop_task(
    ctx: Ctx,
    params: ThreadStopTaskParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ThreadStopTaskParams { thread_id, task_id } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::StopTask {
            task_id: task_id.clone(),
            reply,
        })
}

pub(super) fn prewarm(
    ctx: Ctx,
    params: ThreadPrewarmParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::Prewarm {
            reply,
        })
}

pub(super) fn retry(
    ctx: Ctx,
    params: ThreadRetryParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::Retry {
            reply,
        })
}

pub(super) fn set_model(
    ctx: Ctx,
    params: ThreadSetModelParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ThreadSetModelParams {
        thread_id,
        model,
        effort,
    } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::SetModel {
            model: model.clone(),
            effort: effort.clone(),
            reply,
        })
}

pub(super) fn set_mode(
    ctx: Ctx,
    params: ThreadSetModeParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ThreadSetModeParams { thread_id, mode } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::SetMode {
            mode: mode.clone(),
            reply,
        })
}

pub(super) fn remote_control(
    ctx: Ctx,
    params: ThreadRemoteControlParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ThreadRemoteControlParams { thread_id, enabled } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::RemoteControl {
            enabled,
            reply,
        })
}

pub(super) fn context(
    ctx: Ctx,
    params: ThreadContextParams,
) -> impl Future<Output = Result<ContextReport, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::Context {
            reply,
        })
}

pub(super) fn answer_approval(
    ctx: Ctx,
    params: ApprovalAnswerParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let ApprovalAnswerParams {
        thread_id,
        item_id,
        decision,
    } = params;
    if matches!(decision, Decision::Pending | Decision::Expired) {
        return Either::Left(ready(Err(bad_request("An answer allows or denies."))));
    }
    Either::Right(
        ctx.core
            .threads
            .ask(&ctx.core, &thread_id, move |reply| Command::Answer {
                item_id: item_id.clone(),
                answer: Answer::Approval(decision),
                reply,
            }),
    )
}

pub(super) fn answer_question(
    ctx: Ctx,
    params: QuestionAnswerParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let QuestionAnswerParams {
        thread_id,
        item_id,
        answers,
    } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::Answer {
            item_id: item_id.clone(),
            answer: Answer::Question(answers.clone()),
            reply,
        })
}

pub(super) fn answer_plan(
    ctx: Ctx,
    params: PlanAnswerParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let PlanAnswerParams {
        thread_id,
        item_id,
        approve,
        feedback,
    } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::Answer {
            item_id: item_id.clone(),
            answer: Answer::Plan {
                approve,
                feedback: feedback.clone(),
            },
            reply,
        })
}

pub(super) fn rewind_check(
    ctx: Ctx,
    params: ThreadPointParams,
) -> impl Future<Output = Result<RewindCheck, RpcError>> + Send {
    let ThreadPointParams { thread_id, item_id } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::RewindCheck {
            item_id: item_id.clone(),
            reply,
        })
}

pub(super) fn rewind(
    ctx: Ctx,
    params: RewindParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    let RewindParams {
        thread_id,
        item_id,
        files,
        losing,
    } = params;
    ctx.core
        .threads
        .ask(&ctx.core, &thread_id, move |reply| Command::Rewind {
            item_id: item_id.clone(),
            files,
            losing: losing.clone(),
            reply,
        })
}

pub(super) fn rewind_undo(
    ctx: Ctx,
    params: RewindUndoParams,
) -> impl Future<Output = Result<Empty, RpcError>> + Send {
    ctx.core
        .threads
        .ask(&ctx.core, &params.thread_id, |reply| Command::RewindUndo {
            reply,
        })
}
