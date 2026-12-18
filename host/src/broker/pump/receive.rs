use super::super::transport::deadline::Deadline;
use super::*;
use blent_config::connection::endpoint::Read;
use std::pin::Pin;

pub(super) struct Receive {
    block: usize,
    read: Option<Read>,
    written: usize,
    deadline: Deadline,
    timeout: Duration,
}
impl Receive {
    pub fn new(block: usize, timeout: Duration) -> Self {
        Self {
            block,
            read: None,
            written: 0,
            deadline: Deadline::default(),
            timeout,
        }
    }
    pub fn poll<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: &mut S,
        endpoint: &mut dyn Endpoint,
    ) -> Poll<Result<()>> {
        if self.read.is_none() {
            let Some(read) = endpoint.read(self.block)? else {
                return Poll::Pending;
            };
            require(
                read.owner > 0 && read.id > 0 && read.count > 0 && read.count <= self.block,
                "invalid bridge consumer extent",
            )?;
            self.read = Some(read);
            self.written = 0;
            self.deadline.start(self.timeout);
        }
        self.deadline.poll(cx, "local consumer deadline expired")?;
        self.write(cx, stream, endpoint)
    }
    fn write<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: &mut S,
        endpoint: &mut dyn Endpoint,
    ) -> Poll<Result<()>> {
        let read = self.read.expect("consumer owns bytes");
        if self.written == read.count {
            return self.flush(cx, stream, endpoint, read);
        }
        let count = std::task::ready!(self.submit(cx, stream, endpoint, read))?;
        self.written += count;
        if self.written == read.count {
            // A blocked flush keeps the read leased. The write still made
            // progress, so the pump can service the other direction.
            let _ = self.flush(cx, stream, endpoint, read)?;
        }
        Poll::Ready(Ok(()))
    }

    fn submit<S: AsyncWrite + Unpin>(
        &self,
        cx: &mut Context<'_>,
        stream: &mut S,
        endpoint: &dyn Endpoint,
        read: Read,
    ) -> Poll<Result<usize>> {
        let remaining = read.count - self.written;
        let first = endpoint.segment(read, self.written)?;
        require(
            !first.is_empty() && first.len() <= remaining,
            "invalid consumer segment",
        )?;
        let (submitted, progress) = if first.len() < remaining && stream.is_write_vectored() {
            let second = endpoint.segment(read, self.written + first.len())?;
            require(
                !second.is_empty() && second.len() <= remaining - first.len(),
                "invalid consumer segment",
            )?;
            let slices = [std::io::IoSlice::new(first), std::io::IoSlice::new(second)];
            (
                first.len() + second.len(),
                Pin::new(stream).poll_write_vectored(cx, &slices),
            )
        } else {
            (first.len(), Pin::new(stream).poll_write(cx, first))
        };
        let count = std::task::ready!(progress)?;
        require(
            count > 0 && count <= submitted,
            "invalid local write progress",
        )?;
        Poll::Ready(Ok(count))
    }

    fn flush<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: &mut S,
        endpoint: &mut dyn Endpoint,
        read: Read,
    ) -> Poll<Result<()>> {
        std::task::ready!(Pin::new(stream).poll_flush(cx))?;
        endpoint.consumed(read)?;
        self.read = None;
        self.deadline.disarm();
        Poll::Ready(Ok(()))
    }
}
