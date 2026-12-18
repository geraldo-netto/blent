//! Shared authenticated USB discovery. A broker snapshot never admits media by
//! itself; each media owner still requires its exact Active registration route.
use anyhow::{ensure, Result};
use blent_config::connection::{
    control::State,
    control_client::{Client, Factory, Phase, Status},
    control_view::{Lifetime, View},
    pairing::{PeerId, Ticket},
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Candidate {
    origin: Lifetime,
    connection: u64,
    ticket: Ticket,
}
impl Candidate {
    pub fn peer(&self) -> &PeerId {
        &self.ticket.peer
    }
    pub fn connection(&self) -> u64 {
        self.connection
    }
    #[cfg(test)]
    /// Persisted identity and counters can repeat after broker replacement.
    pub fn same_connection(&self, other: &Self) -> bool {
        self.origin.same_as(&other.origin)
            && self.connection == other.connection
            && self.ticket == other.ticket
    }
    fn current_in(&self, view: &View) -> bool {
        self.origin.same_as(&view.lifetime())
            && view
                .snapshot()
                .links()
                .get(&self.connection)
                .is_some_and(|link| {
                    link.state == State::Authenticated && link.ticket.as_ref() == Some(&self.ticket)
                })
    }
}

fn candidates(view: &View) -> Vec<Candidate> {
    let mut counts = BTreeMap::<&str, usize>::new();
    for link in view
        .snapshot()
        .links()
        .values()
        .filter(|link| link.state == State::Authenticated)
    {
        if let Some(ticket) = &link.ticket {
            *counts.entry(ticket.peer.as_str()).or_default() += 1;
        }
    }
    view.snapshot()
        .links()
        .iter()
        .rev()
        .filter_map(|(&connection, link)| {
            let ticket = link.ticket.as_ref()?;
            (link.state == State::Authenticated && counts.get(ticket.peer.as_str()) == Some(&1))
                .then(|| Candidate {
                    origin: view.lifetime(),
                    connection,
                    ticket: ticket.clone(),
                })
        })
        .collect()
}

/// One retained control client. Failed/closing workers cannot be replaced until
/// they actually retire; retry deadlines are absolute and never slide on polls.
pub struct Discovery {
    factory: Box<dyn Factory>,
    client: Option<Box<dyn Client>>,
    retry: Duration,
    next: Option<Instant>,
    closed: bool,
    last: Option<Status>,
}
impl Discovery {
    pub fn new(factory: Box<dyn Factory>, retry: Duration, now: Instant) -> Result<Self> {
        ensure!(
            blent_config::retirement_limits::valid_deadline(retry),
            "invalid USB discovery retry"
        );
        Ok(Self {
            factory,
            client: None,
            retry,
            next: Some(now),
            closed: false,
            last: None,
        })
    }
    pub fn poll(&mut self, now: Instant) -> Result<Vec<Candidate>> {
        let view = self.advance(now)?;
        Ok(view.as_ref().map(candidates).unwrap_or_default())
    }

    /// Supervise the original control source without constructing candidates.
    pub(crate) fn advance(&mut self, now: Instant) -> Result<Option<View>> {
        if self.closed {
            return Ok(None);
        }
        if self.client.is_none() && self.next.is_some_and(|deadline| now >= deadline) {
            self.next = None;
            match self.factory.start() {
                Ok(client) => self.client = Some(client),
                Err(error) => {
                    self.next = now.checked_add(self.retry);
                    self.last = Some(terminal(Status {
                        phase: Phase::Failed,
                        view: None,
                        message: Some(format!("{error:#}")),
                        outcome: None,
                    }));
                    return Err(error);
                }
            }
        }
        Ok(self.observe(now))
    }
    fn observe(&mut self, now: Instant) -> Option<View> {
        let client = self.client.as_ref()?;
        let status = client.status();
        if matches!(status.phase, Phase::Closing | Phase::Closed | Phase::Failed)
            || client.retired()
        {
            client.close();
            if client.retired() {
                self.last = Some(terminal(status));
                self.client = None;
                self.next = now.checked_add(self.retry);
            }
            return None;
        }
        if !matches!(status.phase, Phase::Ready | Phase::Busy) {
            return None;
        }
        status.view
    }
    pub fn status(&self) -> Option<Status> {
        self.client
            .as_ref()
            .map(|client| client.status())
            .or_else(|| self.last.clone())
    }
    /// Existing registrations retain their exact link when another selected
    /// location proves the same certificate. Ambiguity blocks new admission.
    pub fn current(&self, candidate: &Candidate) -> bool {
        if self.closed {
            return false;
        }
        let Some(client) = &self.client else {
            return false;
        };
        let status = client.status();
        !client.retired()
            && matches!(status.phase, Phase::Ready | Phase::Busy)
            && status
                .view
                .as_ref()
                .is_some_and(|view| candidate.current_in(view))
    }
    pub fn close(&mut self) {
        self.closed = true;
        self.next = None;
        if let Some(client) = &self.client {
            client.close();
        }
    }
    pub fn retired(&self) -> bool {
        self.closed && self.client.as_ref().is_none_or(|client| client.retired())
    }
}
fn terminal(mut status: Status) -> Status {
    if !matches!(status.phase, Phase::Closing | Phase::Closed | Phase::Failed) {
        status.phase = Phase::Closed;
    }
    status.view = None;
    status.outcome = None;
    status.message = status
        .message
        .map(|message| message.chars().take(512).collect());
    status
}
impl Drop for Discovery {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
