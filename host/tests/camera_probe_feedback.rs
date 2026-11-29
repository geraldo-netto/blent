//! T1851. An immediately available complete ACK must not be split by the fault injector.
#[path = "../examples/camera-feedback-probe/feedback.rs"]
mod feedback;
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
};
use tokio::io::AsyncWrite;

#[derive(Default)]
struct Writes(Vec<Vec<u8>>);
impl AsyncWrite for Writes {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.0.push(bytes.to_vec());
        Poll::Ready(Ok(bytes.len()))
    }
    fn poll_flush(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[tokio::test]
async fn t1851_fault_injector_forwards_a_complete_available_feedback_record_in_one_write() {
    let record: Vec<u8> = (0..26).collect();
    let mut writer = Writes::default();
    let mut stalled = false;
    feedback::feedback(
        &mut record.as_slice(),
        &mut writer,
        &mut stalled,
        tokio::time::Instant::now(),
        1,
    )
    .await
    .unwrap();
    assert_eq!(writer.0, [record]);
    assert!(!stalled);
}
