use blent_config::{
    model::FileConfig,
    storage::ConfigStore,
    tablet_media::{self, Preferences},
    tablets::Identity,
};
use std::sync::mpsc::{self, Receiver};

pub(super) struct Draft {
    pub(super) edited: Preferences,
    saved: Preferences,
    pending: Option<Receiver<Result<Preferences, String>>>,
    pub(super) message: String,
}

impl Draft {
    pub(super) fn load(store: &ConfigStore, identity: &Identity, defaults: &FileConfig) -> Self {
        let (saved, message) = match tablet_media::load(store, identity) {
            Ok(Some(saved)) => (saved, String::new()),
            Ok(None) => (Preferences::from_host(defaults), String::new()),
            Err(error) => (
                Preferences::from_host(defaults),
                format!("Unable to load tablet preferences: {error:#}"),
            ),
        };
        Self {
            edited: saved.clone(),
            saved,
            pending: None,
            message,
        }
    }

    pub(super) fn dirty(&self) -> bool {
        self.edited != self.saved
    }

    pub(super) fn saving(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn discard(&mut self) {
        self.edited = self.saved.clone();
        self.message.clear();
    }

    pub(super) fn save(&mut self, store: ConfigStore, identity: Identity) {
        let edited = self.edited.clone();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.message = "Saving tablet preferences…".into();
        std::thread::spawn(move || {
            let result = tablet_media::save(&store, &identity, &edited)
                .map(|()| edited)
                .map_err(|error| format!("Could not save tablet preferences: {error:#}"));
            let _ = tx.send(result);
        });
    }

    pub(super) fn poll(&mut self) {
        let Some(pending) = &self.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => {
                Err("Tablet preference save result was lost.".into())
            }
        };
        self.pending = None;
        self.message = match result {
            Ok(saved) => {
                self.saved = saved;
                "Tablet preferences saved.".into()
            }
            Err(error) => error,
        };
    }
}
