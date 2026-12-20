//! An owned socket half-close latches worker completion through loop startup.
use std::{
    io,
    os::unix::net::UnixStream,
    sync::{atomic::AtomicBool, atomic::Ordering, Arc, Mutex},
};

pub(super) struct Signal {
    pub(super) running: Arc<AtomicBool>,
    writer: Mutex<Option<UnixStream>>,
}

pub(super) fn channel() -> io::Result<(Arc<Signal>, UnixStream)> {
    let (reader, writer) = UnixStream::pair()?;
    let signal = Arc::new(Signal {
        running: Arc::new(AtomicBool::new(true)),
        writer: Mutex::new(Some(writer)),
    });
    Ok((signal, reader))
}

impl Signal {
    pub(super) fn request(&self) {
        self.running.store(false, Ordering::Release);
        // Only one requester closes the writer. No retry or cross-thread
        // native loop call is required, even during partial startup.
        drop(self.writer.lock().unwrap().take());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn t1941_early_stop_latches_and_later_stop_is_idempotent() {
        let (owner, mut reader) = channel().unwrap();
        reader.set_nonblocking(true).unwrap();
        let mut byte = [0];
        assert_eq!(
            reader.read(&mut byte).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );
        assert!(owner.running.load(Ordering::Acquire));
        owner.request();
        owner.request();
        assert!(!owner.running.load(Ordering::Acquire));
        assert_eq!(reader.read(&mut byte).unwrap(), 0);
    }
}
