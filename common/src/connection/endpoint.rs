//! Nonblocking media-channel boundary for local byte-stream adapters.
//! A single owner serializes these calls with connection/resource revocation.
use super::producer::ProducerBlock;
use anyhow::Result;

/// Exact outstanding consumer borrow; equal byte counts are not interchangeable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    /// Nonzero identity unique to this installed channel and lease. A
    /// replacement receives a fresh identity even when counters restart.
    pub owner: u64,
    pub id: u64,
    pub count: usize,
}

pub trait Endpoint {
    /// Maximum retained allocation accepted by the outbound queue. Constant
    /// for this endpoint lease; payload length alone does not bound allocation.
    fn capacity(&self) -> usize;
    fn identity(&self) -> (&super::resources::Lease, super::wire::Channel);
    /// Full current connection/resource/channel authority, not cached readiness.
    fn active(&self) -> bool;
    /// On backpressure return the same allocation, without consuming bytes.
    fn offer(&mut self, block: ProducerBlock) -> std::result::Result<(), ProducerBlock>;
    /// At most one outstanding borrow. Credit remains charged until consumed.
    fn read(&mut self, limit: usize) -> Result<Option<Read>>;
    /// Contiguous original bytes starting at offset within this exact borrow.
    /// The slice ends at the extent or a ring boundary; it cannot outlive this call's borrow.
    fn segment(&self, read: Read, offset: usize) -> Result<&[u8]>;
    /// Caller has completed the entire local write and flush for this borrow.
    fn consumed(&mut self, read: Read) -> Result<()>;
}
