//! Commands that run in the order they were sent and answer later. An `async` command would not:
//! Tauri runs each as a task of its own, on several threads.

use std::pin::Pin;
use std::task::{Context, Poll};

use tauri::Runtime;
use tauri::ipc::{InvokeError, InvokeResolver, IpcResponse};

pub struct Answer<T>(Pin<Box<dyn Future<Output = Result<T, String>> + Send>>);

impl<T> Answer<T> {
    pub fn new(answer: impl Future<Output = Result<T, String>> + Send + 'static) -> Self {
        Self(Box::pin(answer))
    }

    /// Tauri's `command` macro asks a result this way how to send it.
    pub fn blocking_kind(&self) -> Later {
        Later
    }
}

impl<T> Future for Answer<T> {
    type Output = Result<T, String>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        self.0.as_mut().poll(context)
    }
}

pub struct Later;

impl Later {
    pub fn block<R: Runtime, T: IpcResponse + Send + 'static>(
        self,
        answer: Answer<T>,
        resolver: InvokeResolver<R>,
    ) {
        resolver.respond_async(async move { answer.await.map_err(InvokeError::from) });
    }
}
