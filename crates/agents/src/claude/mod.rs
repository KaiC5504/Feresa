//! The Claude Code driver: one `claude` process per running thread, its stream-json turned into
//! the thread's events and the user's actions into its input. `docs/notes/claude-wire.md` is the
//! reference for every message.

pub mod args;
pub mod control;
pub mod feed;
pub mod map;
pub mod oneshot;
pub mod replay;
mod tasks;
pub mod wire;

use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use feresa_helper_protocol::{Mode, Record, RecordBody};
use tokio::sync::mpsc;
use tokio::time::Instant;

use crate::driver::{ChildLink, Input, Output, Reattach, Reattached, Running, ThreadStart};
use crate::host::{Child, ChildControl, ChildKey, ProcessHost, SpawnSpec, WriteError};
use crate::locate::Install;
use crate::process::Exit;
pub use feed::{Fed, Feed, InTag, Outgoing, Position, SpawnTag, TaggedInput};
use map::Effect;
pub use map::modes;
pub use replay::{ReplayFailure, Replayed, replay};

/// How long the program gets to leave by itself once its input has ended.
const GRACE: Duration = Duration::from_secs(3);
/// How long a child whose records cannot be replayed gets to end once killed.
const KILL_WAIT: Duration = Duration::from_secs(5);
const INPUT_QUEUE: usize = 64;
const OUTPUT_QUEUE: usize = 1024;
const FOLDER_NAME_MAX: usize = 200;

/// Whether Claude Code's words say the conversation it was asked to resume is gone. It says
/// `No conversation found with session ID: <id>` on stderr and in its one result line, then
/// exits with code 1.
pub fn is_conversation_gone(text: &str) -> bool {
    text.to_lowercase()
        .contains("no conversation found with session id")
}

/// Whether this is an id as Claude Code gives its conversations: a UUID in lower case, which can
/// be neither a program argument nor a path.
pub fn is_conversation_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|uuid| uuid.hyphenated().to_string() == id)
}

/// The folder Claude Code keeps a working folder's conversations in, under its projects folder.
pub fn folder_name(cwd: &Path) -> String {
    let mut name = String::new();
    for c in cwd.to_string_lossy().chars() {
        if c.is_ascii_alphanumeric() {
            name.push(c);
        } else {
            // It counts as JavaScript does, where an emoji is two.
            name.extend(std::iter::repeat_n('-', c.len_utf16()));
        }
    }
    name.truncate(FOLDER_NAME_MAX);
    name
}

pub(crate) async fn start(
    install: Install,
    host: Arc<dyn ProcessHost>,
    spec: ThreadStart,
    thread_id: String,
) -> io::Result<Running> {
    // Picked here, outside the mapper, which makes no random numbers.
    let key = ChildKey(uuid::Uuid::now_v7().to_string());
    let prefix = uuid::Uuid::now_v7().simple().to_string();
    let tag = SpawnTag::new(&thread_id, &prefix, spec.clone())
        .encode()
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
    let child = host
        .spawn(SpawnSpec {
            key,
            mode: Mode::Piped,
            exe: install.exe.clone(),
            args: args::args(&spec)?,
            cwd: spec.cwd.clone(),
            env: args::env(std::env::vars_os(), &spec),
            initial_input: Vec::new(),
            tag,
            tape: true,
        })
        .await?;
    let mut feed = Feed::new(&spec, &prefix);
    let initialize = feed.initialize();
    let (mut agent, (running, inputs)) = Agent::new(host, child, feed);
    tokio::spawn(async move {
        let going = agent.write(&initialize) && agent.mark().await;
        agent.run(inputs, !going).await;
    });
    Ok(running)
}

/// Rebuilds the agent from its tape and the records the host kept, then carries on live.
pub(crate) async fn reattach(
    host: Arc<dyn ProcessHost>,
    r: Reattach,
) -> Result<Reattached, ReplayFailure> {
    let Reattach {
        mut child,
        tag,
        mut tape,
        saved,
        last_seq,
    } = r;
    let taped = tape.last().map_or(0, |record| record.seq);
    let mut reached = taped;
    while reached < last_seq {
        let Some(record) = child.records.recv().await else {
            break;
        };
        if record.seq <= taped {
            continue;
        }
        reached = record.seq;
        tape.push(record);
    }
    let replayed = match replay(&tag, &tape, saved) {
        Ok(replayed) => replayed,
        Err(failure) => {
            tracing::warn!(key = %child.key, %failure, "the agent cannot be rebuilt; ending it");
            child.control.kill();
            let _ = tokio::time::timeout(KILL_WAIT, async {
                while let Some(record) = child.records.recv().await {
                    if matches!(record.body, RecordBody::Exit { .. }) {
                        return;
                    }
                }
            })
            .await;
            return Err(failure);
        }
    };
    let Replayed {
        feed,
        silent,
        given,
        live,
        unsent,
        stdin_closed,
        exit,
    } = replayed;
    // A hook request is asked again below while it waits, and never once it has its answer.
    let not_hook = |effect: &Effect| !matches!(effect, Effect::Hook(_));
    let silent = silent
        .into_iter()
        .filter(not_hook)
        .filter_map(output)
        .collect();
    let mut live: Vec<Effect> = live.into_iter().filter(not_hook).collect();
    live.extend(feed.open_hooks().iter().cloned().map(Effect::Hook));
    let (mut agent, (running, inputs)) = Agent::new(host, child, feed);
    tokio::spawn(async move {
        let mut going = agent.apply(live).await && agent.mark().await;
        for reply in &unsent {
            going &= agent.write(reply);
        }
        if let Some((exit, _)) = exit {
            let _ = agent.outputs.send(Output::Exited(exit)).await;
            return;
        }
        agent.run(inputs, stdin_closed || !going).await;
    });
    Ok(Reattached {
        running,
        silent,
        given,
    })
}

/// How the loop over inputs and records stopped.
enum Stop {
    Exited(Exit),
    /// The host's records ended without an exit: the core left the host and the child runs on.
    Left,
    Detached,
    /// End input, then kill the tree after the grace period.
    WindDown,
    Killed,
}

/// What one record or input did to the loop.
enum Step {
    Go,
    /// Nobody receives the output, or claude has stopped reading its input.
    End,
    Exited(Exit),
}

struct Agent {
    /// Held so the host and its child outlive whoever let go of the driver.
    _host: Arc<dyn ProcessHost>,
    feed: Feed,
    control: ChildControl,
    records: mpsc::Receiver<Record>,
    outputs: mpsc::Sender<Output>,
}

impl Agent {
    fn new(
        host: Arc<dyn ProcessHost>,
        child: Child,
        feed: Feed,
    ) -> (Agent, (Running, mpsc::Receiver<Input>)) {
        let (input, inputs) = mpsc::channel(INPUT_QUEUE);
        let (outputs, output) = mpsc::channel(OUTPUT_QUEUE);
        let link = ChildLink {
            key: child.key,
            pid: child.pid,
            control: child.control.clone(),
        };
        let agent = Agent {
            _host: host,
            feed,
            control: child.control,
            records: child.records,
            outputs,
        };
        let running = Running {
            input,
            output,
            link: Some(link),
        };
        (agent, (running, inputs))
    }

    /// `Exited`, when the child's exit comes, is the last thing it sends.
    async fn run(mut self, mut inputs: mpsc::Receiver<Input>, winding_down: bool) {
        let stop = if winding_down {
            Stop::WindDown
        } else {
            self.serve(&mut inputs).await
        };
        let exit = match stop {
            Stop::Exited(exit) => Some(exit),
            Stop::Left | Stop::Detached => None,
            Stop::WindDown => {
                self.control.close_stdin();
                self.drain(Some(GRACE)).await
            }
            Stop::Killed => self.drain(None).await,
        };
        if let Some(exit) = exit {
            tracing::info!(code = ?exit.code, "claude exited");
            let _ = self.outputs.send(Output::Exited(exit)).await;
        }
    }

    async fn serve(&mut self, inputs: &mut mpsc::Receiver<Input>) -> Stop {
        loop {
            tokio::select! {
                record = self.records.recv() => {
                    let Some(record) = record else { return Stop::Left };
                    match self.record(record).await {
                        Step::Go => {}
                        Step::End => return Stop::WindDown,
                        Step::Exited(exit) => return Stop::Exited(exit),
                    }
                }
                input = inputs.recv() => match input {
                    None => return Stop::WindDown,
                    Some(Input::Kill) => {
                        self.control.kill();
                        return Stop::Killed;
                    }
                    Some(Input::Detach) => return Stop::Detached,
                    Some(input) => {
                        if !self.input(input).await {
                            return Stop::WindDown;
                        }
                    }
                },
            }
        }
    }

    /// Applies records until the child's exit; with `grace`, the tree is killed once it has
    /// passed.
    async fn drain(&mut self, grace: Option<Duration>) -> Option<Exit> {
        let mut deadline = grace.map(|grace| Instant::now() + grace);
        loop {
            tokio::select! {
                record = self.records.recv() => match record {
                    None => return None,
                    Some(record) => {
                        if let Step::Exited(exit) = self.record(record).await {
                            return Some(exit);
                        }
                    }
                },
                () = until(deadline) => {
                    self.control.kill();
                    deadline = None;
                }
            }
        }
    }

    async fn record(&mut self, record: Record) -> Step {
        let Record { seq, at_ms, body } = record;
        let mut going = true;
        match body {
            RecordBody::Out { bytes, .. } => {
                let Fed { effects, replies } = self.feed.out(seq, at_ms, &bytes);
                going &= self.apply(effects).await;
                for reply in &replies {
                    going &= self.write(reply);
                }
            }
            RecordBody::In { .. } | RecordBody::StdinClosed => self.feed.seen(seq),
            RecordBody::Exit { code, stderr_tail } => {
                let effects = self.feed.exited(seq, at_ms);
                self.apply(effects).await;
                self.mark().await;
                return Step::Exited(Exit { code, stderr_tail });
            }
        }
        going &= self.mark().await;
        if going { Step::Go } else { Step::End }
    }

    /// False once the agent must end.
    async fn input(&mut self, input: Input) -> bool {
        let (effects, outgoing) = self.feed.input(input);
        let mut going = self.write(&outgoing);
        going &= self.apply(effects).await;
        going & self.mark().await
    }

    /// Sends the effects on; false once nobody receives the output.
    async fn apply(&mut self, effects: Vec<Effect>) -> bool {
        for effect in effects {
            if let Some(out) = output(effect)
                && self.outputs.send(out).await.is_err()
            {
                return false;
            }
        }
        true
    }

    async fn mark(&mut self) -> bool {
        let position = self.feed.position();
        self.outputs.send(Output::Mark(position)).await.is_ok()
    }

    /// False once claude has stopped reading its input.
    fn write(&self, outgoing: &Outgoing) -> bool {
        match self
            .control
            .write(outgoing.after, &outgoing.tag.encode(), &outgoing.bytes)
        {
            Ok(()) => true,
            Err(WriteError::QueueFull) => {
                tracing::warn!("claude has stopped reading its input; ending it");
                false
            }
            // Its exit comes as a record and says the rest.
            Err(WriteError::Gone) => {
                tracing::debug!("stdin is closed; a write for claude was dropped");
                true
            }
        }
    }
}

/// `None` for a write, which goes to the child instead.
fn output(effect: Effect) -> Option<Output> {
    Some(match effect {
        Effect::Write(_) => return None,
        Effect::Event(event) => Output::Event(event),
        Effect::Session(id) => Output::AgentSession(id),
        Effect::Taken(item_id) => Output::Taken(item_id),
        Effect::Dropped(item_id) => Output::Dropped(item_id),
        Effect::Stopped(item_id) => Output::Stopped(item_id),
        Effect::Context(report) => Output::Context(report),
        Effect::Program(version) => Output::Program(version),
        Effect::Commands(commands) => Output::Commands(commands),
        Effect::Hook(ask) => Output::Hook(ask),
    })
}

async fn until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}
