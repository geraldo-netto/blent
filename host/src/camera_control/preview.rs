//! A visibility interval owns one identity. A worker retains only that identity
//! during conversion. Hiding serializes with publication and clears the sink.
use super::{watch, Arc, CameraPreview, Mutex};

pub(super) struct PreviewSink {
    images: watch::Sender<Option<Arc<CameraPreview>>>,
    interval: Mutex<Option<Arc<()>>>,
}

impl PreviewSink {
    pub(super) fn new(images: watch::Sender<Option<Arc<CameraPreview>>>, visible: bool) -> Self {
        Self {
            images,
            interval: Mutex::new(visible.then(|| Arc::new(()))),
        }
    }

    pub(super) fn current(&self) -> Option<Arc<CameraPreview>> {
        self.images.borrow().clone()
    }

    pub(super) fn set_visible(&self, visible: bool) {
        let mut interval = self.interval.lock().unwrap();
        if interval.is_some() == visible {
            return;
        }
        *interval = visible.then(|| Arc::new(()));
        if !visible {
            self.images.send_replace(None);
        }
    }

    pub(super) fn ticket(&self) -> Option<Arc<()>> {
        self.interval.lock().unwrap().clone()
    }

    pub(super) fn commit(&self, ticket: Arc<()>, frame: Option<Arc<CameraPreview>>) {
        let interval = self.interval.lock().unwrap();
        if interval
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &ticket))
        {
            self.images.send_replace(frame);
        }
    }

    pub(super) fn clear(&self) {
        let mut interval = self.interval.lock().unwrap();
        if interval.is_some() {
            *interval = Some(Arc::new(()));
        }
        self.images.send_replace(None);
    }
}
