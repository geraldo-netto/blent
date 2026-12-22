//! T2818. The monitor supplies a current slot lease and tablet identity.
//! Capture additionally proves the original route, card publication and display demand.
use anyhow::{ensure, Context, Result};
use blent::capture_contract::{ProfileLease, ProfileSource};
use blent::output_layout::{self, Owner};
use blent_config::{
    display_control::Assignment,
    display_layout::{Request, Snapshot},
};
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex, Weak,
};
use tokio::sync::watch;

use blent_config::display_layout::preferences;
static TRANSACTION: Mutex<()> = Mutex::new(());
#[cfg(test)]
mod tests;
static SLOTS: [Mutex<Weak<Session>>; 4] = [const { Mutex::new(Weak::new()) }; 4];
static GENERATION: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Session {
    generation: u64,
    profile: Box<dyn ProfileLease>,
    card: watch::Receiver<Option<u32>>,
    display: watch::Receiver<bool>,
    shutdown: watch::Receiver<bool>,
}

impl Session {
    pub(crate) fn publish(
        slot: u32,
        source: &dyn ProfileSource,
        card: watch::Receiver<Option<u32>>,
        display: &watch::Receiver<bool>,
        shutdown: &watch::Receiver<bool>,
    ) -> Option<Arc<Self>> {
        let entry = SLOTS.get(slot as usize)?;
        let generation = GENERATION
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .ok()?;
        let mut display = display.clone();
        let mut shutdown = shutdown.clone();
        display.borrow_and_update();
        shutdown.borrow_and_update();
        let session = Arc::new(Self {
            generation,
            profile: source.profile(),
            card,
            display,
            shutdown,
        });
        *entry.lock().ok()? = Arc::downgrade(&session);
        Some(session)
    }
    pub(crate) fn current(&self) -> bool {
        self.profile.active() && self.output_live()
    }
    fn output_live(&self) -> bool {
        self.card.has_changed().ok() == Some(false)
            && self.display.has_changed().ok() == Some(false)
            && *self.display.borrow()
            && self.shutdown.has_changed().ok() == Some(false)
            && !*self.shutdown.borrow()
    }
}

#[derive(Clone)]
pub(crate) struct Binding {
    session: Weak<Session>,
    owner: Owner,
    backend: fn(&Self, Option<&Request>) -> Result<Snapshot>,
}

impl Binding {
    pub(crate) fn resolve(entry: &Assignment) -> Option<Self> {
        if !entry.phase.can_arrange() {
            return None;
        }
        let session = SLOTS
            .get(entry.lease.slot as usize)?
            .lock()
            .ok()?
            .upgrade()?;
        let card = (*session.card.borrow())?;
        let owner = Owner {
            tablet: entry.target.clone(),
            generation: session.generation,
            card,
        };
        session.current().then(|| Self {
            session: Arc::downgrade(&session),
            owner,
            backend: Self::linux,
        })
    }
    pub(crate) fn generation(&self) -> u64 {
        self.owner.generation
    }
    pub(crate) fn retained(&self) -> bool {
        self.session
            .upgrade()
            .is_some_and(|session| session.output_live())
    }
    fn current(&self) -> Option<Owner> {
        self.session
            .upgrade()?
            .current()
            .then(|| self.owner.clone())
    }
    fn linux(&self, request: Option<&Request>) -> Result<Snapshot> {
        ensure!(self.current().is_some(), "Tablet display changed");
        match request {
            None => output_layout::snapshot(|| self.current()),
            Some(r) => output_layout::apply(|| self.current(), r),
        }
    }
    pub(crate) fn inspect(&self) -> Result<Snapshot> {
        (self.backend)(self, None)
    }
    pub(crate) fn apply(&self, request: &Request) -> Result<Snapshot> {
        let _guard = TRANSACTION
            .lock()
            .map_err(|_| anyhow::anyhow!("Layout transaction unavailable"))?;
        let file = preferences::path()?;
        let before = self.inspect()?;
        let saved = preferences::Saved::from_request(&before, request)?;
        let result = (self.backend)(self, Some(request))?;
        ensure!(
            self.current().is_some(),
            "Tablet changed after Apply. Layout was not saved."
        );
        preferences::save(&file, &self.owner.tablet, saved)
            .context("Placement applied but could not save the tablet layout")?;
        Ok(result)
    }
    pub(crate) fn restore(&self) -> Result<()> {
        let _guard = TRANSACTION
            .lock()
            .map_err(|_| anyhow::anyhow!("Layout transaction unavailable"))?;
        let file = preferences::path()?;
        let Some(saved) = preferences::load(&file, &self.owner.tablet)? else {
            return Ok(());
        };
        let scene = self.inspect()?;
        if let Some(request) = saved.restore(&scene)? {
            (self.backend)(self, Some(&request))?;
        }
        Ok(())
    }
}
