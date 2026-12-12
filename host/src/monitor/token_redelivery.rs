//! Token delivery cadence and per-device scheduling for assigned tablets.
use super::*;
use blent_config::backoff::Backoff;

fn token_backoff() -> Backoff {
    Backoff::new(Duration::from_secs(5), Duration::from_secs(600)).unwrap()
}

pub(crate) struct RelaunchBackoff {
    next: Option<Instant>,
    delays: Backoff,
}
impl Default for RelaunchBackoff {
    fn default() -> Self {
        Self {
            next: None,
            delays: token_backoff(),
        }
    }
}
impl RelaunchBackoff {
    pub(crate) fn ready(&self, now: Instant) -> bool {
        self.next.is_none_or(|next| now >= next)
    }

    pub(crate) fn allow(&mut self, now: Instant) -> bool {
        if !self.ready(now) {
            return false;
        }
        self.next = Some(now + self.delays.advance());
        true
    }
}

pub(super) struct PrimaryRetry {
    last: Option<Instant>,
    pub(super) delays: Backoff,
    pub(super) attempts: u32,
}

impl Default for PrimaryRetry {
    fn default() -> Self {
        Self {
            last: None,
            delays: token_backoff(),
            attempts: 0,
        }
    }
}

impl PrimaryRetry {
    pub(super) fn allow(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now < last + self.delays.current())
        {
            return false;
        }
        self.last = Some(now);
        self.attempts = self.attempts.saturating_add(1);
        if self.attempts == 3 {
            warn!("Repeated missing-token connections; update the Android app. Token retries back off to ten minutes.");
        }
        self.delays.advance();
        true
    }
}

#[derive(Default)]
pub(super) struct TokenRedelivery {
    pub(super) primary: PrimaryRetry,
    pub(super) extras: HashMap<String, RelaunchBackoff>,
}

impl TokenRedelivery {
    pub(super) fn reset_primary(&mut self) {
        self.primary.attempts = 0;
        self.primary.delays.reset();
    }

    pub(super) fn prepared(&mut self, serial: String) {
        self.extras.insert(serial, RelaunchBackoff::default());
    }

    pub(super) fn forget(&mut self, serial: &str) {
        self.extras.remove(serial);
    }
}

impl Monitor {
    pub(super) fn redeliver(&mut self, serial: String) {
        if !self.ready.contains(&serial)
            || self.mutations.contains(&serial)
            || is_fake_serial(&serial)
        {
            return;
        }
        let adb = self.config.adb.clone();
        let Some(Ok(token)) = self
            .attachments
            .get(&serial)
            .map(attachment::Attachment::token)
        else {
            return;
        };
        let job_serial = serial.clone();
        self.mutations.schedule(serial, async move {
            redeliver_token_using(&job_serial, token.as_deref(), &adb).await;
            Mutation::Token
        });
    }

    pub(super) fn primary_token(&mut self, now: Instant) {
        let Some(serial) = self.current.clone() else {
            return;
        };
        if !self.mutations.contains(&serial) && self.tokens.primary.allow(now) {
            self.redeliver(serial);
        }
    }

    pub(super) fn extra_token(&mut self, serial: String, now: Instant) {
        if self.mutations.contains(&serial) {
            return;
        }
        if self
            .tokens
            .extras
            .get_mut(&serial)
            .is_some_and(|policy| policy.allow(now))
        {
            self.redeliver(serial);
        }
    }
}
