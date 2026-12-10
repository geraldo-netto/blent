//! The selection belongs to the sprite window on its capture worker's X connection.
//! X releases it on connection loss alongside that client's cursor hide and window.
use super::X;
use anyhow::Result;
use x11rb::{cookie::VoidCookie, protocol::xproto::ConnectionExt as _, CURRENT_TIME, NONE};

pub(super) struct Selection {
    pub(super) atom: u32,
    window: u32,
}

impl Selection {
    pub(super) fn new(c: &X, screen: usize, window: u32) -> Result<Self> {
        let name = format!("_BLENT_CONTINUOUS_CURSOR_S{screen}");
        let atom = c.intern_atom(false, name.as_bytes())?.reply()?.atom;
        Ok(Self { atom, window })
    }

    pub(super) fn reconcile(&self, c: &X, claim: bool) -> Result<u32> {
        let owner = c.get_selection_owner(self.atom)?.reply()?.owner;
        if self.desired_owner(owner, claim) == owner {
            return Ok(owner);
        }
        // Only a claim or release needs arbitration. Re-read under the grab so
        // simultaneous starts cannot steal the selection or clear a successor.
        let grab = c.grab_server()?;
        let pending = self.update(c, claim);
        c.ungrab_server()?.check()?;
        grab.check()?;
        let (owner, change) = pending?;
        if let Some(request) = change {
            request.check()?;
        }
        Ok(owner)
    }

    fn update<'a>(&self, c: &'a X, claim: bool) -> Result<(u32, Option<VoidCookie<'a, X>>)> {
        let owner = c.get_selection_owner(self.atom)?.reply()?.owner;
        let next = self.desired_owner(owner, claim);
        let change = if next != owner {
            Some(c.set_selection_owner(next, self.atom, CURRENT_TIME)?)
        } else {
            None
        };
        Ok((next, change))
    }

    fn desired_owner(&self, owner: u32, claim: bool) -> u32 {
        if claim && owner == NONE {
            self.window
        } else if !claim && owner == self.window {
            NONE
        } else {
            owner
        }
    }
}
