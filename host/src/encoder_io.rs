#[path = "encoder_fifo.rs"]
mod fifo;
#[cfg(feature = "inproc-encoder")]
pub(crate) use fifo::FifoReader;
pub(crate) use fifo::StopSignal;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Waiting {
    Data,
    Writer,
}
pub(crate) trait FrameSource: std::io::Read {
    fn wait(&mut self, waiting: Waiting, stop: &StopSignal) -> std::io::Result<bool>;
}
enum ReadStep {
    Data(usize),
    Wait(Waiting),
}
fn read_step(source: &mut impl std::io::Read, bytes: &mut [u8]) -> std::io::Result<ReadStep> {
    use std::io::ErrorKind;
    match source.read(bytes) {
        Ok(0) => Ok(ReadStep::Wait(Waiting::Writer)),
        Ok(count) => Ok(ReadStep::Data(count)),
        Err(error) if error.kind() == ErrorKind::Interrupted => Ok(ReadStep::Data(0)),
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(ReadStep::Wait(Waiting::Data)),
        Err(error) => Err(error),
    }
}

/// A logical packed frame whose storage can occupy separate planes.
pub(crate) trait FrameTarget {
    fn len(&self) -> usize;
    /// Nonempty writable suffix within one contiguous region at packed offset.
    fn chunk(&mut self, offset: usize) -> &mut [u8];
}
impl FrameTarget for [u8] {
    fn len(&self) -> usize {
        <[u8]>::len(self)
    }
    fn chunk(&mut self, offset: usize) -> &mut [u8] {
        &mut self[offset..]
    }
}

pub(crate) fn read_frame(
    fifo: &mut impl FrameSource,
    buf: &mut [u8],
    stop: &StopSignal,
) -> std::io::Result<bool> {
    read_frame_into(fifo, buf, stop)
}

/// Fill one complete logical frame, possibly across disjoint writable planes.
/// EOF resets the whole packed offset, including already filled planes. T226
/// also replaces the inode on interrupted writes; cancellation never submits
/// partial input. The target borrow holds its storage until the read ends.
pub(crate) fn read_frame_into<T: FrameTarget + ?Sized>(
    fifo: &mut impl FrameSource,
    target: &mut T,
    stop: &StopSignal,
) -> std::io::Result<bool> {
    let mut filled = 0;
    while filled < target.len() {
        if stop.requested() {
            return Ok(false);
        }
        match read_step(fifo, target.chunk(filled))? {
            ReadStep::Data(count) => filled += count,
            ReadStep::Wait(waiting) => {
                if waiting == Waiting::Writer {
                    filled = 0;
                }
                if !fifo.wait(waiting, stop)? {
                    return Ok(false);
                }
            }
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::VecDeque,
        io::{self, Read},
    };

    struct ReconnectingWriter(VecDeque<Option<Vec<u8>>>);
    impl Read for ReconnectingWriter {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self
                .0
                .pop_front()
                .expect("reader consumed more than one new frame")
            {
                None => Ok(0),
                Some(bytes) => {
                    let n = buf.len().min(bytes.len());
                    buf[..n].copy_from_slice(&bytes[..n]);
                    if n < bytes.len() {
                        self.0.push_front(Some(bytes[n..].to_vec()));
                    }
                    Ok(n)
                }
            }
        }
    }

    impl FrameSource for ReconnectingWriter {
        fn wait(&mut self, _: Waiting, stop: &StopSignal) -> io::Result<bool> {
            Ok(!stop.requested())
        }
    }

    #[test]
    fn t027_discards_partial_frame_when_fifo_writer_disconnects() {
        let mut reader = ReconnectingWriter(VecDeque::from([
            Some(vec![1, 2]),
            None,
            Some(vec![3, 4, 5, 6]),
            Some(vec![7, 8, 9, 10]),
        ]));
        let stop = StopSignal::new().unwrap();
        let mut frame = [0; 4];
        assert!(read_frame(&mut reader, &mut frame, &stop).unwrap());
        assert_eq!(frame, [3, 4, 5, 6]);
        assert!(read_frame(&mut reader, &mut frame, &stop).unwrap());
        assert_eq!(frame, [7, 8, 9, 10]);
    }
}
