use super::*;
pub(super) fn members(resource: Resource) -> &'static [Channel] {
    if resource == Resource::DisplaySession {
        &[Channel::Control, Channel::Display]
    } else {
        resource.channels()
    }
}
pub(super) fn belongs(resource: Resource, channel: Channel) -> bool {
    members(resource).contains(&channel)
}
pub(super) fn resource(channel: Channel) -> Result<Resource> {
    Ok(match channel {
        Channel::Control | Channel::Display => Resource::DisplaySession,
        Channel::Camera => Resource::Camera,
        Channel::Microphone => Resource::Microphone,
        Channel::Speaker => Resource::Speakers,
        Channel::Nfc => Resource::Nfc,
        Channel::Management => anyhow::bail!("management has no media consumer"),
    })
}
struct Buffer {
    bytes: Box<[u8]>,
    head: usize,
    retained: usize,
    generation: u64,
    borrowed: usize,
    revision: u64,
}
pub(super) struct Channels {
    buffers: [Option<Buffer>; CHANNELS as usize],
    capacity: usize,
}
impl Channels {
    pub fn capacity(&self) -> usize {
        self.capacity
    }
    pub fn new(capacity: u32) -> Self {
        Self {
            buffers: Default::default(),
            capacity: capacity as usize,
        }
    }
    pub fn install(&mut self, resource: Resource, generation: u64) {
        for channel in members(resource) {
            self.buffers[*channel as usize - 1] = Some(Buffer {
                bytes: vec![0; self.capacity].into_boxed_slice(),
                head: 0,
                retained: 0,
                generation,
                borrowed: 0,
                revision: 0,
            });
        }
    }
    fn buffer(&mut self, channel: Channel) -> Result<&mut Buffer> {
        self.buffers
            .get_mut(channel as usize - 1)
            .and_then(Option::as_mut)
            .ok_or_else(|| anyhow::anyhow!("consumer not installed"))
    }
    pub fn readable(&self, channel: Channel) -> bool {
        self.buffers
            .get(channel as usize - 1)
            .and_then(Option::as_ref)
            .is_some_and(|buffer| buffer.retained != 0 && buffer.borrowed == 0)
    }
    fn writable(
        &mut self,
        channel: Channel,
        generation: u64,
        length: usize,
    ) -> Result<&mut Buffer> {
        let buffer = self.buffer(channel)?;
        ensure!(buffer.generation == generation, "stale receive generation");
        ensure!(
            length <= buffer.bytes.len() - buffer.retained,
            "consumer window exceeded"
        );
        Ok(buffer)
    }
    pub fn commit(&mut self, channel: Channel, generation: u64, length: usize) -> Result<()> {
        self.writable(channel, generation, length)?.retained += length;
        Ok(())
    }
    pub fn read(&mut self, channel: Channel, limit: usize) -> Result<Option<Read>> {
        ensure!(
            (1..=MAX_PAYLOAD as usize).contains(&limit),
            "invalid consumer buffer"
        );
        let buffer = self.buffer(channel)?;
        ensure!(buffer.borrowed == 0, "consumer still owns bytes");
        let count = limit.min(buffer.retained);
        if count == 0 {
            return Ok(None);
        }
        ensure!(buffer.revision < MAX_COUNTER, "consumer borrow exhausted");
        buffer.borrowed = count;
        buffer.revision += 1;
        Ok(Some(Read {
            id: buffer.revision,
            count,
        }))
    }
    pub fn segment(&self, channel: Channel, read: Read, offset: usize) -> Result<&[u8]> {
        let buffer = self
            .buffers
            .get(channel as usize - 1)
            .and_then(Option::as_ref)
            .ok_or_else(|| anyhow::anyhow!("consumer not installed"))?;
        ensure!(
            offset < read.count && read.count == buffer.borrowed && read.id == buffer.revision,
            "invalid consumer segment"
        );
        let start = (buffer.head + offset) % buffer.bytes.len();
        let count = (read.count - offset).min(buffer.bytes.len() - start);
        Ok(&buffer.bytes[start..start + count])
    }
    pub fn consumed(&mut self, channel: Channel, read: Read) -> Result<()> {
        let buffer = self.buffer(channel)?;
        ensure!(
            read.count > 0 && buffer.borrowed == read.count && read.id == buffer.revision,
            "stale consumer completion"
        );
        buffer.head = (buffer.head + read.count) % buffer.bytes.len();
        buffer.retained -= read.count;
        buffer.borrowed = 0;
        Ok(())
    }
    /// Call only after actual consumer I/O retirement. Cancellation is not proof.
    pub fn retire(&mut self, resource: Resource) {
        for channel in members(resource) {
            self.buffers[*channel as usize - 1] = None;
        }
    }
}

impl crate::broker::transport::MediaInput for Channels {
    fn window(
        &mut self,
        channel: Channel,
        generation: u64,
        length: usize,
        offset: usize,
    ) -> Result<&mut [u8]> {
        ensure!(offset < length, "invalid media offset");
        let buffer = self.writable(channel, generation, length)?;
        // A consumer advances head by exactly what it subtracts from retained.
        // The unpublished tail therefore remains fixed between input polls.
        let capacity = buffer.bytes.len();
        let start = (buffer.head + buffer.retained + offset) % capacity;
        let count = (length - offset).min(capacity - start);
        Ok(&mut buffer.bytes[start..start + count])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::transport::MediaInput;
    impl Channels {
        fn push(&mut self, channel: Channel, bytes: &[u8]) -> Result<()> {
            let mut offset = 0;
            while offset < bytes.len() {
                let window = self.window(channel, 1, bytes.len(), offset)?;
                window.copy_from_slice(&bytes[offset..offset + window.len()]);
                offset += window.len();
            }
            self.commit(channel, 1, bytes.len())
        }
    }

    #[test]
    fn t2479_wrapped_loan_is_hidden_through_drain_and_generation_loss() {
        let mut rings = Channels::new(8);
        let c = Channel::Camera;
        rings.install(Resource::Camera, 1);
        rings.push(c, b"abcdef").unwrap();
        let first = rings.read(c, 5).unwrap().unwrap();
        rings.consumed(c, first).unwrap();
        let held = rings.read(c, 1).unwrap().unwrap();
        rings.window(c, 1, 5, 0).unwrap().copy_from_slice(b"gh");
        assert_eq!(rings.segment(c, held, 0).unwrap(), b"f");
        rings.consumed(c, held).unwrap();
        assert!(!rings.readable(c));
        rings.window(c, 1, 5, 2).unwrap().copy_from_slice(b"ijk");
        assert!(!rings.readable(c));
        rings.commit(c, 1, 5).unwrap();
        let read = rings.read(c, 5).unwrap().unwrap();
        assert_eq!(rings.segment(c, read, 0).unwrap(), b"gh");
        assert_eq!(rings.segment(c, read, 2).unwrap(), b"ijk");
        rings.retire(Resource::Camera);
        rings.install(Resource::Camera, 2);
        assert!(rings.window(c, 1, 5, 2).is_err());
        assert!(rings.commit(c, 1, 5).is_err());
        assert!(!rings.readable(c));
        assert!(rings.window(c, 2, 5, 5).is_err());
    }
    #[test]
    fn t872_consumer_boundaries_wraparound_and_exhaustion() {
        let mut channels = Channels::new(128);
        for resource in [
            Resource::DisplaySession,
            Resource::Camera,
            Resource::Microphone,
            Resource::Speakers,
        ] {
            channels.install(resource, 1);
        }
        assert!(super::resource(Channel::Management).is_err());
        assert!(channels.push(Channel::Management, b"x").is_err());
        channels.push(Channel::Camera, &[1; 128]).unwrap();
        assert!(channels.push(Channel::Camera, b"x").is_err());
        let first = channels.read(Channel::Camera, 100).unwrap().unwrap();
        assert!(channels.push(Channel::Camera, b"x").is_err());
        channels.consumed(Channel::Camera, first).unwrap();
        channels.push(Channel::Camera, &[2; 100]).unwrap();

        let read = channels.read(Channel::Camera, 128).unwrap().unwrap();
        assert_eq!(
            channels.segment(Channel::Camera, read, 0).unwrap(),
            &[1; 28]
        );
        assert_eq!(
            channels.segment(Channel::Camera, read, 28).unwrap(),
            &[2; 100]
        );
        assert!(channels.segment(Channel::Camera, read, 128).is_err());
        assert!(channels.segment(Channel::Management, read, 0).is_err());
        channels.consumed(Channel::Camera, read).unwrap();
        assert!(channels.read(Channel::Camera, 128).unwrap().is_none());
        for length in [0, MAX_PAYLOAD as usize + 1] {
            assert!(channels.read(Channel::Camera, length).is_err());
        }
        channels.buffer(Channel::Camera).unwrap().revision = MAX_COUNTER;
        channels.push(Channel::Camera, b"x").unwrap();
        assert!(channels.read(Channel::Camera, 1).is_err());
        channels.retire(Resource::Camera);
        assert!(!channels.readable(Channel::Camera));
    }
}
