use super::*;
use tokio::io::ReadBuf;

pub(super) struct Input {
    header_bytes: [u8; HEADER_BYTES],
    bytes: Box<[u8]>,
    offset: usize,
    header: Option<(Header, bool)>,
    timer: Deadline,
    direct: bool,
}
impl Input {
    pub fn new() -> Self {
        Self {
            header_bytes: [0; HEADER_BYTES],
            bytes: vec![0; MAX_PAYLOAD as usize].into_boxed_slice(),
            offset: 0,
            header: None,
            timer: Deadline::default(),
            direct: false,
        }
    }
    pub fn payload(&self) -> &[u8] {
        if self.direct {
            return &[];
        }
        let length = self.header.map_or(0, |(header, _)| header.length as usize);
        &self.bytes[..length]
    }
    pub fn clear(&mut self) {
        self.offset = 0;
        self.header = None;
        self.timer.disarm();
    }
    pub fn poll<S: AsyncRead + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        mut stream: Pin<&mut S>,
        mux: &mut Multiplexer,
        timeout: Duration,
        held: &[Option<u64>; CHANNELS as usize],
        media: &mut Destination<'_>,
    ) -> Poll<Result<(Header, bool)>> {
        self.timer.poll(cx, "receive frame deadline")?;
        if self.header.is_none() {
            std::task::ready!(self.read_header(cx, stream.as_mut(), timeout))?;
            let header = Header::decode(&self.header_bytes)?;
            if header.channel != Channel::Management
                && held[header.channel as usize - 1] == Some(header.generation)
            {
                return Poll::Pending;
            }
            let deliver = mux.receive(header)?;
            self.direct = deliver && header.channel != Channel::Management && media.is_some();
            self.header = Some((header, deliver));
            self.offset = 0;
        }
        let (header, deliver) = self.header.expect("decoded header");
        let live = deliver && mux.accepts_data(header.channel, header.generation);
        let length = header.length as usize;
        let target = if self.direct && live {
            media.as_mut().expect("fixed session destination").window(
                header.channel,
                header.generation,
                length,
                self.offset,
            )?
        } else {
            &mut self.bytes[self.offset..length]
        };
        std::task::ready!(read_part(cx, stream, target, &mut self.offset, length))?;
        self.timer.disarm();
        Poll::Ready(Ok((header, live)))
    }
    fn read_header<S: AsyncRead + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: Pin<&mut S>,
        timeout: Duration,
    ) -> Poll<Result<()>> {
        let result = read_part(
            cx,
            stream,
            &mut self.header_bytes[self.offset..],
            &mut self.offset,
            HEADER_BYTES,
        );
        if !self.timer.active() && self.offset > 0 {
            self.timer.start(timeout);
            self.timer.poll(cx, "receive frame deadline")?;
        }
        result
    }
}
fn read_part<S: AsyncRead + Unpin>(
    cx: &mut Context<'_>,
    mut stream: Pin<&mut S>,
    bytes: &mut [u8],
    offset: &mut usize,
    length: usize,
) -> Poll<Result<()>> {
    if *offset == length {
        return Poll::Ready(Ok(()));
    }
    let mut buffer = ReadBuf::new(bytes);
    std::task::ready!(stream.as_mut().poll_read(cx, &mut buffer))?;
    if buffer.filled().is_empty() {
        return Poll::Ready(Err(anyhow::anyhow!("connection EOF in frame")));
    }
    *offset += buffer.filled().len();
    if *offset == length {
        Poll::Ready(Ok(()))
    } else {
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
