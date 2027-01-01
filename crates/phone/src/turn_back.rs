//! Taking a chat back to one of the owner's messages, and going on from a reply in another chat.

use feresa_phone_protocol::{Reply, Request, RewindCheck};

use crate::{Phone, PhoneError, broken, safely};

#[uniffi::export]
impl Phone {
    /// What going back to before the message would do.
    pub async fn rewind_check(
        &self,
        thread_id: String,
        item_id: String,
    ) -> Result<RewindCheck, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::RewindCheck { thread_id, item_id };
        match device.call(request).await? {
            Reply::RewindCheck(check) => Ok(check),
            _ => Err(broken()),
        }
    }

    /// `losing` are the files changed outside the chat that the owner was told of. After
    /// `OutOfReach` it may have happened all the same; the chat's page tells.
    pub async fn rewind(
        &self,
        thread_id: String,
        item_id: String,
        files: bool,
        losing: Vec<String>,
    ) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::Rewind {
            thread_id,
            item_id,
            files,
            losing,
        };
        device.act(request).await
    }

    pub async fn rewind_undo(&self, thread_id: String) -> Result<(), PhoneError> {
        let device = self.all.with_page(&thread_id);
        device.act(Request::RewindUndo { thread_id }).await
    }

    /// Whether the files of a session forked from the reply can be as they were then.
    pub async fn fork_check(&self, thread_id: String, item_id: String) -> Result<bool, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::ForkCheck { thread_id, item_id };
        match device.call(request).await? {
            Reply::ForkCheck { files } => Ok(files),
            _ => Err(broken()),
        }
    }

    /// The new chat, beside this one or in a session of its own.
    pub async fn fork(
        &self,
        thread_id: String,
        item_id: String,
        new_session: bool,
    ) -> Result<String, PhoneError> {
        let device = self.all.with_page(&thread_id);
        let request = Request::Fork {
            thread_id,
            item_id,
            new_session,
        };
        match device.call(request).await? {
            Reply::Forked { thread_id } => {
                // Home may not list it yet.
                if let Some(id) = device.id() {
                    self.all.said(thread_id.clone(), id, None);
                }
                Ok(thread_id)
            }
            _ => Err(broken()),
        }
    }

    /// Whether the owner is at the chat's end, where they see an answer come in.
    pub fn follows(&self, thread_id: String, at_end: bool) {
        let device = || self.all.with_page(&thread_id);
        safely(|| {
            device()
                .shared
                .with(|state| state.follow(&thread_id, at_end))
        });
    }
}
