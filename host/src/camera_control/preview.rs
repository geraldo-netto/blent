//! A visibility interval owns one identity. A worker retains only that identity
//! during conversion. Hiding serializes with publication and clears the sink.
use super::{watch, Arc, CameraPreview, Mutex};
use blent_config::camera::PreviewWake;

pub(super) struct PreviewSink {
    images: watch::Sender<Option<Arc<CameraPreview>>>,
    interval: Mutex<Option<Arc<PreviewWake>>>,
}

impl PreviewSink {
    pub(super) fn new(
        images: watch::Sender<Option<Arc<CameraPreview>>>,
        wake: Option<PreviewWake>,
    ) -> Self {
        Self {
            images,
            interval: Mutex::new(wake.map(Arc::new)),
        }
    }

    pub(super) fn current(&self) -> Option<Arc<CameraPreview>> {
        self.images.borrow().clone()
    }

    pub(super) fn set_visible(&self, wake: Option<PreviewWake>) {
        let mut interval = self.interval.lock().unwrap();
        if interval.is_some() == wake.is_some() {
            return;
        }
        *interval = wake.map(Arc::new);
        if interval.is_none() {
            self.images.send_replace(None);
        }
    }

    pub(super) fn ticket(&self) -> Option<Arc<PreviewWake>> {
        self.interval.lock().unwrap().clone()
    }

    pub(super) fn commit(
        &self,
        ticket: Arc<PreviewWake>,
        frame: Option<Arc<CameraPreview>>,
    ) -> bool {
        let interval = self.interval.lock().unwrap();
        if interval
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(active, &ticket))
        {
            self.images.send_replace(frame);
            return true;
        }
        false
    }

    pub(super) fn clear(&self) {
        let mut interval = self.interval.lock().unwrap();
        if let Some(active) = interval.as_ref() {
            *interval = Some(Arc::new((**active).clone()));
        }
        self.images.send_replace(None);
    }
}
