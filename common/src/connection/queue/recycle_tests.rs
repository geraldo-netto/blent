use super::*;
use crate::connection::producer::ProducerScratch;

const CREDIT: [u32; CHANNELS as usize] = [MAX_CREDIT; CHANNELS as usize];

fn transfer(scratch: &ProducerScratch, data: &[u8]) -> ProducerBlock {
    scratch.with_bytes(|bytes| {
        assert!(bytes.is_empty());
        bytes.extend_from_slice(data);
        scratch.loan(std::mem::take(bytes))
    })
}

#[test]
fn t2632_only_a_fully_written_original_fragment_returns_its_buffer() {
    let owner = ProducerScratch::default();
    let mut queue = Scheduler::new(8, 1, 2).unwrap();
    let expected = [1, 2, 3, 4, 5, 6, 7, 8];
    let packet = transfer(&owner, &expected);
    let original = packet.as_ptr();
    queue.offer_producer(Channel::Camera, packet).unwrap();

    let competing_owner = ProducerScratch::default();
    let contested = transfer(&competing_owner, &expected);
    let contested_address = contested.as_ptr();
    let refused = queue
        .offer_producer(Channel::Camera, contested)
        .unwrap_err();
    assert_eq!(refused.as_ptr(), contested_address);

    for data in expected.as_chunks::<2>().0 {
        let written = queue.next(&CREDIT).unwrap().unwrap();
        assert_eq!(written.bytes, data);
        owner.with_bytes(|bytes| assert_eq!(bytes.capacity(), 0));
        queue.finish(true).unwrap();
    }
    owner.with_bytes(|bytes| {
        assert!(bytes.is_empty());
        assert_eq!(bytes.as_ptr(), original);
    });
    competing_owner.with_bytes(|bytes| assert_eq!(bytes.capacity(), 0));
    queue.offer_producer(Channel::Camera, refused).unwrap();
}

#[test]
fn t2632_unsent_and_discarded_fragments_cannot_return_a_scratch() {
    let owner = ProducerScratch::default();
    let mut queue = Scheduler::new(8, 1, 2).unwrap();
    let packet = transfer(&owner, &[9; 8]);
    let original = packet.as_ptr();
    queue.offer_producer(Channel::Camera, packet).unwrap();
    assert_eq!(
        queue.next(&CREDIT).unwrap().unwrap().bytes.as_ptr(),
        original
    );
    assert!(queue.clear(Channel::Camera).is_err());
    queue.finish(false).unwrap();
    assert_eq!(
        queue.next(&CREDIT).unwrap().unwrap().bytes.as_ptr(),
        original
    );
    queue.finish(true).unwrap();
    owner.with_bytes(|bytes| assert_eq!(bytes.capacity(), 0));
    queue.clear(Channel::Camera).unwrap();
    owner.with_bytes(|bytes| assert_eq!(bytes.capacity(), 0));
}

#[test]
fn t2632_return_leaves_an_occupied_or_replaced_scratch_alone() {
    let owner = ProducerScratch::default();
    let mut queue = Scheduler::new(16, 2, 8).unwrap();
    let packet = transfer(&owner, &[1; 8]);
    queue.offer_producer(Channel::Camera, packet).unwrap();
    let newer = owner.with_bytes(|bytes| {
        bytes.extend_from_slice(&[2; 8]);
        bytes.as_ptr()
    });
    assert_eq!(queue.next(&CREDIT).unwrap().unwrap().bytes, [1; 8]);
    queue.finish(true).unwrap();
    owner.with_bytes(|bytes| {
        assert_eq!(bytes.as_ptr(), newer);
        assert_eq!(bytes.as_slice(), [2; 8]);
    });

    let stale = owner.with_bytes(|bytes| owner.loan(std::mem::take(bytes)));
    queue.offer_producer(Channel::Camera, stale).unwrap();
    drop(owner);
    let replacement = ProducerScratch::default();
    assert_eq!(queue.next(&CREDIT).unwrap().unwrap().bytes, [2; 8]);
    queue.finish(true).unwrap();
    replacement.with_bytes(|bytes| assert_eq!(bytes.capacity(), 0));
}
