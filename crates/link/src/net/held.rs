//! A pairing stream holds a place among the few allowed, from the event that brings it to the
//! moment the core drops it, and its connection a little longer.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use iroh::endpoint::{RecvStream, SendStream};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{OwnedSemaphorePermit, oneshot};
use tokio::time::timeout;

use super::{GREETING, Inner};
use crate::Stream;

struct Held<T> {
    half: T,
    _place: Arc<Place>,
}

struct Place {
    _taken: Option<OwnedSemaphorePermit>,
    _dropped: oneshot::Sender<()>,
}

impl Inner {
    /// The connection has no owner but this stream and would close with it, losing what is still
    /// on its way. So it is kept until all of it arrived, or for a while.
    pub(super) fn pairing_stream(
        &self,
        send: SendStream,
        recv: RecvStream,
        taken: Option<OwnedSemaphorePermit>,
    ) -> Stream {
        let (dropping, dropped) = oneshot::channel();
        let arrived = send.stopped();
        self.spawn(async move {
            let _ = dropped.await;
            let _ = timeout(GREETING, arrived).await;
        });
        let place = Arc::new(Place {
            _taken: taken,
            _dropped: dropping,
        });
        Stream {
            send: Box::new(Held {
                half: send,
                _place: place.clone(),
            }),
            recv: Box::new(Held {
                half: recv,
                _place: place,
            }),
        }
    }
}

impl AsyncRead for Held<RecvStream> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.half).poll_read(cx, buf)
    }
}

impl AsyncWrite for Held<SendStream> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        AsyncWrite::poll_write(Pin::new(&mut self.half), cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        AsyncWrite::poll_flush(Pin::new(&mut self.half), cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        AsyncWrite::poll_shutdown(Pin::new(&mut self.half), cx)
    }
}
