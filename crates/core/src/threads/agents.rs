//! The agents that have not exited yet, by the chat each works for, from its start on. A chat's
//! task is no measure of it: it can let go of its agent, or break, before the agent has ended.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use feresa_agents::ChildLink;
use feresa_protocol::ThreadId;
use tokio::sync::watch;

#[derive(Clone, Default)]
pub(super) struct Agents {
    alive: Arc<watch::Sender<HashMap<u64, Alive>>>,
}

struct Alive {
    thread: ThreadId,
    link: Option<ChildLink>,
}

/// Keeps an agent listed until it is dropped.
pub(super) struct Listed {
    agents: Agents,
    key: u64,
}

impl Agents {
    /// Lists an agent that has started. One that runs as a child of the host is taken off when
    /// that child has exited; for any other, whoever sees its exit drops what this returns.
    pub fn list(&self, thread: &ThreadId, link: Option<&ChildLink>) -> Option<Listed> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let key = NEXT.fetch_add(1, Ordering::Relaxed);
        let agent = Alive {
            thread: thread.clone(),
            link: link.cloned(),
        };
        self.alive.send_modify(|all| {
            all.insert(key, agent);
        });
        let listed = Listed {
            agents: self.clone(),
            key,
        };
        let Some(control) = link.map(|link| link.control.clone()) else {
            return Some(listed);
        };
        tokio::spawn(async move {
            control.exited().await;
            drop(listed);
        });
        None
    }

    pub fn any(&self, thread: &ThreadId) -> bool {
        self.alive.borrow().values().any(|a| a.thread == *thread)
    }

    /// Ends every agent of the chat and returns once all have exited.
    pub async fn end(&self, thread: &ThreadId) {
        let mut alive = self.alive.subscribe();
        for agent in alive.borrow().values() {
            if let Some(link) = agent.link.as_ref().filter(|_| agent.thread == *thread) {
                link.control.kill();
            }
        }
        // Fails only when the sender is gone, and `self` holds it.
        let _ = alive
            .wait_for(|all| all.values().all(|a| a.thread != *thread))
            .await;
    }
}

impl Drop for Listed {
    fn drop(&mut self) {
        self.agents.alive.send_modify(|all| {
            all.remove(&self.key);
        });
    }
}
