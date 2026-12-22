//! Portable ownership of one explicit USB media invitation. Resource-specific
//! adapters project their profile/credential to Request; this owner supervises
//! the original source, exact route and independently proven retirement.
use crate::connection_discovery::{Candidate, Discovery};
use anyhow::{ensure, Result};
use blent_config::connection::{
    management::Resource,
    registration_client::{Client, Factory, Inconsistent, Observation, Phase, Request},
};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Registering,
    Active,
    Retiring,
    Retired,
}

pub struct MediaRegistration {
    source: Discovery,
    factory: Box<dyn Factory>,
    request: Request,
    candidate: Option<Candidate>,
    client: Option<Box<dyn Client>>,
    observation: Observation,
    permission_required: bool,
    closing: bool,
}

impl MediaRegistration {
    pub fn new(request: Request, source: Discovery, factory: Box<dyn Factory>) -> Result<Self> {
        ensure!(
            request.resource != Resource::DisplaySession,
            "media registration requires a media resource"
        );
        request.profile.validate(request.resource)?;
        Ok(Self {
            source,
            factory,
            request,
            candidate: None,
            client: None,
            observation: Observation::default(),
            permission_required: false,
            closing: false,
        })
    }

    /// One registration only. A fresh invitation creates a new owner/credential;
    /// failure never quietly redirects this lifetime to a replacement source.
    pub fn poll(&mut self, now: Instant) -> Result<()> {
        let result = self.advance(now);
        if result.is_err() {
            self.close();
        }
        result
    }

    fn advance(&mut self, now: Instant) -> Result<()> {
        if self.closing {
            return Ok(());
        }
        if let Some(candidate) = &self.candidate {
            self.source.advance(now)?;
            ensure!(
                self.source.current(candidate),
                "original USB media connection unavailable"
            );
        } else if let Some(candidate) = self
            .source
            .poll(now)?
            .into_iter()
            .find(|candidate| candidate.peer() == &self.request.peer)
        {
            self.candidate = Some(candidate);
            self.client = Some(self.factory.start(self.request.clone())?);
        }
        self.observe()
    }

    fn observe(&mut self) -> Result<()> {
        let Some(client) = &self.client else {
            return Ok(());
        };
        let status = client.status();
        ensure!(!client.retired(), "USB media registration unavailable");
        self.observation.accept(&status).map_err(|error| {
            anyhow::anyhow!(match error {
                Inconsistent::Unavailable => "USB media registration unavailable",
                Inconsistent::ChangedRoute => "USB media registration changed route",
                Inconsistent::WithdrawnAdmission => "USB media admission withdrawn",
            })
        })?;
        self.permission_required = status.phase == Phase::PermissionRequired;
        Ok(())
    }

    pub fn state(&self) -> State {
        if self.closing {
            if self.retired() {
                State::Retired
            } else {
                State::Retiring
            }
        } else if self.observation.active() {
            State::Active
        } else if self.client.is_some() {
            State::Registering
        } else {
            State::Waiting
        }
    }

    pub fn permission_required(&self) -> bool {
        !self.closing && self.permission_required
    }

    pub fn close(&mut self) {
        self.closing = true;
        self.source.close();
        if let Some(client) = &self.client {
            client.close();
        }
    }

    pub fn retired(&self) -> bool {
        self.closing
            && self.source.retired()
            && self.client.as_ref().is_none_or(|client| client.retired())
    }
}

impl Drop for MediaRegistration {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests;
