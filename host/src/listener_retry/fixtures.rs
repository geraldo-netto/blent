//! Run only in an isolated test process. The old limit is restored by its owner.
use std::{future::Future, time::Duration};
use tokio::time::timeout;

struct FileLimit(libc::rlimit);

impl FileLimit {
    fn exhausted() -> Self {
        let mut original = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        assert_eq!(
            unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut original) },
            0
        );
        let limited = libc::rlimit {
            rlim_cur: 0,
            rlim_max: original.rlim_max,
        };
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limited) }, 0);
        Self(original)
    }
}

impl Drop for FileLimit {
    fn drop(&mut self) {
        assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &self.0) }, 0);
    }
}

pub(crate) async fn survives_exhausted_accept(work: &mut (impl Future + Unpin)) -> bool {
    let original = FileLimit::exhausted();
    let pending = timeout(Duration::from_millis(25), work).await.is_err();
    drop(original);
    pending
}
