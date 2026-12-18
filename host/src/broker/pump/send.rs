use super::super::transport::deadline::Deadline;
use super::*;
use blent_config::connection::producer::{ProducerBlock, ProducerScratch};
use bytes::BufMut;
use std::pin::Pin;
use tokio_util::io::poll_read_buf;

pub(super) struct Send {
    scratch: ProducerScratch,
    pending: Option<ProducerBlock>,
    block: usize,
    deadline: Deadline,
    timeout: Duration,
}
impl Send {
    pub fn new(block: usize, timeout: Duration) -> Self {
        Self {
            scratch: ProducerScratch::default(),
            pending: None,
            block,
            deadline: Deadline::default(),
            timeout,
        }
    }
    pub fn poll<S: AsyncRead + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: &mut S,
        endpoint: &mut dyn Endpoint,
    ) -> Poll<Result<()>> {
        let bytes = match self.pending.take() {
            Some(original) => original,
            None => {
                let limit = self.block.min(endpoint.capacity());
                let bytes = std::task::ready!(self.read(cx, stream, limit))?;
                self.deadline.start(self.timeout);
                bytes
            }
        };
        self.deadline
            .poll(cx, "local producer backpressure deadline expired")?;
        match endpoint.offer(bytes) {
            Ok(()) => {
                self.deadline.disarm();
                Poll::Ready(Ok(()))
            }
            Err(bytes) => {
                self.pending = Some(bytes);
                Poll::Pending
            }
        }
    }

    fn read<S: AsyncRead + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: &mut S,
        limit: usize,
    ) -> Poll<Result<ProducerBlock>> {
        self.scratch.with_bytes(|scratch| {
            scratch.reserve_exact(limit);
            let count = std::task::ready!(poll_read_buf(
                Pin::new(stream),
                cx,
                &mut (&mut *scratch).limit(limit)
            ))?;
            require(count > 0, "local producer closed")?;
            if count == scratch.capacity() {
                return Poll::Ready(Ok(self.scratch.loan(std::mem::take(scratch))));
            }
            let payload = scratch.to_vec();
            scratch.clear();
            Poll::Ready(Ok(payload.into()))
        })
    }
}
