use super::*;

pub(super) struct Output {
    header: [u8; HEADER_BYTES],
    header_offset: usize,
    body_offset: usize,
    timer: Deadline,
}
impl Default for Output {
    fn default() -> Self {
        Self {
            header: [0; HEADER_BYTES],
            header_offset: 0,
            body_offset: 0,
            timer: Deadline::default(),
        }
    }
}
impl Output {
    pub fn poll<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        mut stream: Pin<&mut S>,
        mux: &mut Multiplexer,
        timeout: Duration,
    ) -> Poll<Result<Header>> {
        if !self.timer.active() {
            let Some(frame) = mux.next_frame()? else {
                return Poll::Pending;
            };
            frame.header.encode(&mut self.header)?;
            self.timer.start(timeout);
        }
        self.timer.poll(cx, "write frame deadline")?;
        let frame = mux
            .reserved()
            .ok_or_else(|| anyhow::anyhow!("writer reservation lost"))?;
        std::task::ready!(self.submit(cx, stream.as_mut(), frame.bytes))?;
        std::task::ready!(stream.as_mut().poll_flush(cx))?;
        let header = frame.header;
        mux.finish(true)?;
        self.header_offset = 0;
        self.body_offset = 0;
        self.timer.disarm();
        Poll::Ready(Ok(header))
    }

    fn submit<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        mut stream: Pin<&mut S>,
        body: &[u8],
    ) -> Poll<Result<()>> {
        if self.header_offset < self.header.len() && !body.is_empty() && stream.is_write_vectored()
        {
            return self.write_pair(cx, stream, body);
        }
        std::task::ready!(write_part(
            cx,
            stream.as_mut(),
            &self.header,
            &mut self.header_offset
        ))?;
        write_part(cx, stream, body, &mut self.body_offset)
    }

    fn write_pair<S: AsyncWrite + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        mut stream: Pin<&mut S>,
        body: &[u8],
    ) -> Poll<Result<()>> {
        let header = &self.header[self.header_offset..];
        let payload = &body[self.body_offset..];
        let spans = [
            std::io::IoSlice::new(header),
            std::io::IoSlice::new(payload),
        ];
        let count = std::task::ready!(stream.as_mut().poll_write_vectored(cx, &spans))?;
        if count == 0 {
            return Poll::Ready(Err(anyhow::anyhow!("connection zero-byte write")));
        }
        if count > header.len() + payload.len() {
            return Poll::Ready(Err(anyhow::anyhow!(
                "connection vectored write exceeded supplied bytes"
            )));
        }
        let accepted_header = count.min(header.len());
        self.header_offset += accepted_header;
        self.body_offset += count - accepted_header;
        if self.body_offset == body.len() {
            Poll::Ready(Ok(()))
        } else {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}
fn write_part<S: AsyncWrite + Unpin>(
    cx: &mut Context<'_>,
    mut stream: Pin<&mut S>,
    bytes: &[u8],
    offset: &mut usize,
) -> Poll<Result<()>> {
    if *offset == bytes.len() {
        return Poll::Ready(Ok(()));
    }
    let count = std::task::ready!(stream.as_mut().poll_write(cx, &bytes[*offset..]))?;
    if count == 0 {
        return Poll::Ready(Err(anyhow::anyhow!("connection zero-byte write")));
    }
    *offset += count;
    if *offset == bytes.len() {
        Poll::Ready(Ok(()))
    } else {
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
