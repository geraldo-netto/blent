//! T872 host resource orchestration over an already authenticated transport.
//! The owner serializes commands and checks the current pairing before creation.
//! No native endpoint, UI or persistence operation runs inside media dispatch.
use super::transport::{Event as FrameEvent, Transport};
use anyhow::{ensure, Result};
use blent_config::connection::{
    management::{Credential, Decoder, Key, Message, Outcome, Profile, Reason, Resource},
    mux::Multiplexer,
    pairing::Ticket,
    producer::ProducerBlock,
    resources::{Install, Lease, Resources},
    wire::{
        Channel, Header, Kind, AUTHENTICATED_SESSION, CHANNELS, MAX_COUNTER, MAX_CREDIT,
        MAX_PAYLOAD,
    },
};
use std::{
    collections::VecDeque,
    task::{Context, Poll},
    time::Duration,
};
use tokio::io::{AsyncRead, AsyncWrite};
mod cancellation;
pub(crate) use cancellation::cancel_original;
mod channels;
mod endpoint;
mod lifecycle;
mod management;
mod readiness;
pub use blent_config::connection::endpoint::Read;
use channels::Channels;
pub use endpoint::Endpoint;
use management::{Effect, Publication};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    PermissionRequired,
    Admitted,
    Closing,
    Retired,
}
#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    Progress,
    State(Lease, State),
    Readable(Key, Channel),
}
#[derive(Clone, Copy)]
pub struct Limits {
    pub channel_bytes: u32,
    pub queued_messages: usize,
    pub quantum: u32,
    pub io_timeout: Duration,
}
impl Limits {
    pub(crate) const DEFAULT_CHANNEL_BYTES: u32 = 262_144;
    pub(crate) const DEFAULT_QUEUED_MESSAGES: usize = 64;
    pub(crate) const DEFAULT_QUANTUM: u32 = MAX_PAYLOAD;
    pub(crate) const DEFAULT_IO_TIMEOUT_MS: u64 = 5_000;
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            channel_bytes: Self::DEFAULT_CHANNEL_BYTES,
            queued_messages: Self::DEFAULT_QUEUED_MESSAGES,
            quantum: Self::DEFAULT_QUANTUM,
            io_timeout: Duration::from_millis(Self::DEFAULT_IO_TIMEOUT_MS),
        }
    }
}
struct Binding {
    lease: Lease,
    installed: bool,
    closing: bool,
    native_retired: bool,
    channels_retired: bool,
    acknowledged: bool,
    deferred: Option<Message>,
}
pub struct Session<S> {
    transport: Option<Transport<S>>,
    resources: Resources,
    slots: [Option<Binding>; Resource::COUNT],
    channels: Channels,
    decoder: Decoder,
    publications: VecDeque<Publication>,
    active: Option<Publication>,
    events: VecDeque<Event>,
    capabilities: Option<u8>,
    readable: [Option<Key>; CHANNELS as usize],
    readable_cursor: usize,
    bridge_activity: u8,
}
impl<S: AsyncRead + AsyncWrite + Unpin> Session<S> {
    /// `ticket` must come from the current stock-TLS authenticated Pairing lease.
    /// No wire value, registration or saved approval alone satisfies this boundary.
    /// `limits.channel_bytes` must be agreed with the peer over TLS before either
    /// side sends CREDIT; v1 uses a symmetric window. T853/T854 own setup policy.
    pub fn new(stream: S, ticket: Ticket, limits: Limits) -> Result<Self> {
        ensure!(
            (4096..=MAX_CREDIT).contains(&limits.channel_bytes),
            "invalid runtime window"
        );
        let mux = Multiplexer::new(
            AUTHENTICATED_SESSION,
            1,
            limits.channel_bytes,
            limits.queued_messages,
            limits.quantum,
        )?;
        let transport = Transport::new(stream, mux, limits.io_timeout)?;
        Ok(Self {
            transport: Some(transport),
            resources: Resources::new(ticket)?,
            slots: std::array::from_fn(|_| None),
            channels: Channels::new(limits.channel_bytes),
            decoder: Decoder::new(),
            publications: VecDeque::new(),
            active: None,
            events: VecDeque::new(),
            capabilities: None,
            readable: [None; CHANNELS as usize],
            readable_cursor: 0,
            bridge_activity: 0,
        })
    }
    fn transport(&mut self) -> Result<&mut Transport<S>> {
        self.transport
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("link disconnected"))
    }
    fn binding(&mut self, lease: &Lease) -> Result<&mut Binding> {
        let binding = self.slots[lease.key.resource as usize - 1]
            .as_mut()
            .ok_or_else(|| anyhow::anyhow!("resource not registered"))?;
        ensure!(binding.lease == *lease, "stale resource callback");
        Ok(binding)
    }
    pub fn current(&self, lease: &Lease) -> bool {
        self.resources.current(lease)
    }
    /// Capability reported by this peer, once its advertisement arrives.
    pub fn supports(&self, resource: Resource) -> Option<bool> {
        self.capabilities
            .map(|mask| mask & (1 << (resource as u8 - 1)) != 0)
    }
    pub fn register(
        &mut self,
        resource: Resource,
        owner: u64,
        credential: Credential,
        profile: Profile,
        now: i64,
        timeout: i64,
    ) -> Result<Lease> {
        self.transport()?;
        // An offer already in flight before the advertisement is checked by the tablet.
        ensure!(
            self.supports(resource) != Some(false),
            "resource unavailable on tablet"
        );
        self.room()?;
        // Validate before reserving Resources or mutating local ownership.
        let mut profile_bytes = [0; 256];
        profile.encode_for(resource, &mut profile_bytes)?;
        let lease = self.resources.begin(resource, owner, now, timeout)?;
        self.slots[resource as usize - 1] = Some(Binding {
            lease: lease.clone(),
            installed: false,
            closing: false,
            native_retired: false,
            channels_retired: false,
            acknowledged: false,
            deferred: None,
        });
        self.queue(Message::Offer(lease.key, credential, profile), Effect::None)?;
        Ok(lease)
    }
    pub fn offer(
        &mut self,
        lease: &Lease,
        channel: Channel,
        bytes: ProducerBlock,
    ) -> std::result::Result<(), ProducerBlock> {
        if !self.current(lease) || !channels::belongs(lease.key.resource, channel) {
            return Err(bytes);
        }
        match self.transport.as_mut() {
            Some(transport) => transport.multiplexer().offer_producer(channel, bytes),
            None => Err(bytes),
        }
    }
    /// One original ring extent per channel. Return credit only after the local flush.
    pub fn read(&mut self, lease: &Lease, channel: Channel, limit: usize) -> Result<Option<Read>> {
        self.require_consumer(lease, channel)?;
        self.channels.read(channel, limit)
    }
    pub fn segment(
        &self,
        lease: &Lease,
        channel: Channel,
        read: Read,
        offset: usize,
    ) -> Result<&[u8]> {
        self.require_consumer(lease, channel)?;
        self.channels.segment(channel, read, offset)
    }
    fn require_consumer(&self, lease: &Lease, channel: Channel) -> Result<()> {
        ensure!(
            self.current(lease) && channels::belongs(lease.key.resource, channel),
            "inactive consumer"
        );
        Ok(())
    }
    pub fn consumed(&mut self, lease: &Lease, channel: Channel, read: Read) -> Result<()> {
        self.binding(lease)?;
        ensure!(
            channels::belongs(lease.key.resource, channel),
            "wrong resource channel"
        );
        self.channels.consumed(channel, read)?;
        if self.current(lease) {
            self.transport()?
                .multiplexer()
                .release(channel, read.count as u32)?;
            self.mark_readable(lease.key, channel);
        }
        Ok(())
    }
    /// `now` is the owner's monotonic clock in milliseconds. Call again with a
    /// fresh value after each event; tick drives idle offer deadlines separately.
    pub fn poll_event(&mut self, cx: &mut Context<'_>, now: i64) -> Poll<Result<Event>> {
        let result = self.poll_step(cx, now);
        if matches!(result, Poll::Ready(Err(_))) {
            if let Err(error) = self.disconnect() {
                return Poll::Ready(Err(error));
            }
        }
        result
    }
    fn poll_step(&mut self, cx: &mut Context<'_>, now: i64) -> Poll<Result<Event>> {
        ensure_poll_time(now)?;
        if self.transport.is_none() {
            return Poll::Ready(
                self.next_notice()
                    .ok_or_else(|| anyhow::anyhow!("link disconnected")),
            );
        }
        self.publish()?;
        let event = match self
            .transport
            .as_mut()
            .expect("online")
            .poll_into(cx, Some(&mut self.channels))
        {
            Poll::Pending => {
                return self
                    .next_notice()
                    .map_or(Poll::Pending, |event| Poll::Ready(Ok(event)))
            }
            Poll::Ready(result) => result?,
        };
        self.apply_frame(event, now)?;
        self.settle()?;
        Poll::Ready(Ok(self.next_notice().unwrap_or(Event::Progress)))
    }
    pub(super) fn take_bridge_activity(&mut self) -> u8 {
        std::mem::take(&mut self.bridge_activity)
    }

    fn apply_frame(&mut self, event: FrameEvent, now: i64) -> Result<()> {
        let header = match event {
            FrameEvent::Written(header) => {
                self.written(header, now)?;
                if header.kind != Kind::Data {
                    return Ok(());
                }
                header
            }
            FrameEvent::Received { header, deliver } => {
                self.received(header, deliver, now)?;
                if !(header.kind == Kind::Credit || (header.kind == Kind::Data && deliver)) {
                    return Ok(());
                }
                header
            }
        };
        if header.channel != Channel::Management {
            self.bridge_activity |= 1 << (header.channel as u8 - 1);
        }
        Ok(())
    }

    fn received(&mut self, header: Header, deliver: bool, now: i64) -> Result<()> {
        if header.channel == Channel::Management {
            self.management_frame(header, deliver, now)?;
        } else if matches!(header.kind, Kind::Close | Kind::Reset) {
            self.peer_terminal(header.channel)?;
        } else if header.kind == Kind::Data && deliver {
            self.media_frame(header)?;
        }
        self.transport()?.consume()
    }
    fn peer_terminal(&mut self, channel: Channel) -> Result<()> {
        let resource = channels::resource(channel)?;
        let binding = self.slots[resource as usize - 1]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("terminal without resource"))?;
        ensure!(binding.installed, "terminal before resource Commit");
        let lease = binding.lease.clone();
        self.cancel(&lease, Reason::WorkerFailed)
    }
    fn media_frame(&mut self, header: Header) -> Result<()> {
        let resource = channels::resource(header.channel)?;
        let binding = self.slots[resource as usize - 1]
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("media without registration"))?;
        ensure!(
            binding.installed && !binding.closing,
            "media resource inactive"
        );
        self.channels
            .commit(header.channel, header.generation, header.length as usize)?;
        if self.current(&binding.lease) {
            let key = binding.lease.key;
            self.mark_readable(key, header.channel);
        }
        Ok(())
    }
}
fn ensure_poll_time(now: i64) -> Result<()> {
    ensure!(now >= 0, "invalid monotonic time");
    Ok(())
}
#[cfg(test)]
pub(super) mod tests;
