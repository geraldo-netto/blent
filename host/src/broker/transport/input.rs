use super::*;
use tokio::io::ReadBuf;

#[derive(Clone, Copy)]
struct Admission {
    header: Header,
    deliver: bool,
    direct: bool,
}

enum HeaderState {
    Unparsed,
    Held(Header),
    Admitted(Admission),
}

pub(super) struct Input {
    header_bytes: [u8; HEADER_BYTES],
    bytes: Box<[u8]>,
    offset: usize,
    header: HeaderState,
    timer: Deadline,
}
impl Input {
    pub fn new() -> Self {
        Self {
            header_bytes: [0; HEADER_BYTES],
            bytes: vec![0; MAX_PAYLOAD as usize].into_boxed_slice(),
            offset: 0,
            header: HeaderState::Unparsed,
            timer: Deadline::default(),
        }
    }
    pub fn payload(&self) -> &[u8] {
        match self.header {
            HeaderState::Admitted(Admission {
                header,
                direct: false,
                ..
            }) => &self.bytes[..header.length as usize],
            _ => &[],
        }
    }
    pub fn clear(&mut self) {
        self.offset = 0;
        self.header = HeaderState::Unparsed;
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
        let Admission {
            header,
            deliver,
            direct,
        } = std::task::ready!(self.admission(
            cx,
            stream.as_mut(),
            mux,
            timeout,
            held,
            media.is_some()
        ))?;
        let live = deliver && mux.accepts_data(header.channel, header.generation);
        let length = header.length as usize;
        let target = if direct && live {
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
    fn admission<S: AsyncRead + Unpin>(
        &mut self,
        cx: &mut Context<'_>,
        stream: Pin<&mut S>,
        mux: &mut Multiplexer,
        timeout: Duration,
        held: &[Option<u64>; CHANNELS as usize],
        direct_target: bool,
    ) -> Poll<Result<Admission>> {
        let header = match self.header {
            HeaderState::Admitted(admission) => return Poll::Ready(Ok(admission)),
            HeaderState::Held(header) => header,
            HeaderState::Unparsed => {
                std::task::ready!(self.read_header(cx, stream, timeout))?;
                Header::decode(&self.header_bytes)?
            }
        };
        let media = header.channel != Channel::Management;
        if media && held[header.channel as usize - 1] == Some(header.generation) {
            self.header = HeaderState::Held(header);
            return Poll::Pending;
        }
        let deliver = mux.receive(header)?;
        let admission = Admission {
            header,
            deliver,
            direct: deliver && media && direct_target,
        };
        self.header = HeaderState::Admitted(admission);
        self.offset = 0;
        Poll::Ready(Ok(admission))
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
