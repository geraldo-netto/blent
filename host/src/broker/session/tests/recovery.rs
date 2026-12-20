//! T2826: reset one live USB channel while its siblings continue exchanging data.
use super::*;

const RESOURCES: [Resource; 4] = [
    Resource::DisplaySession,
    Resource::Camera,
    Resource::Microphone,
    Resource::Speakers,
];

fn transfer(rig: &mut Rig, lease: &Lease, channel: Channel, phase: u8) {
    let payload = vec![phase, channel as u8];
    rig.peer.offer(channel, payload.clone()).unwrap();
    rig.host
        .offer(lease, channel, payload.clone().into())
        .unwrap();
    rig.pump(3).unwrap();
    assert_eq!(rig.received.pop(), Some((channel, payload.clone())));
    let read = rig.host.read(lease, channel, 16).unwrap().unwrap();
    assert_eq!(rig.host.segment(lease, channel, read, 0).unwrap(), payload);
    rig.host.consumed(lease, channel, read).unwrap();
}

fn traffic(rig: &mut Rig, leases: &[Lease], skip: Option<Resource>, phase: u8) {
    for lease in leases {
        if Some(lease.key.resource) == skip {
            continue;
        }
        assert!(rig.host.current(lease));
        for &channel in lease.key.resource.channels() {
            transfer(rig, lease, channel, phase);
        }
    }
    assert!(rig.received.is_empty());
}

fn retire(rig: &mut Rig, old: &Lease) {
    let key = old.key;
    for &channel in key.resource.channels() {
        rig.peer.consumer_retired(channel, key.generation).unwrap();
        rig.peer
            .replace_channel(channel, key.generation + 1)
            .unwrap();
    }
    rig.message(Message::Result(key, Outcome::Revoked));
    rig.pump(4).unwrap();
    assert!(rig.try_register(key.resource).is_err());
    rig.host.native_retired(old).unwrap();
    let events = rig.pump(5).unwrap();
    assert!(events.contains(&Event::State(old.clone(), State::Retired)));
}

fn cycle(rig: &mut Rig, leases: &mut [Lease], index: usize, interrupted: Channel) {
    let old = &leases[index];
    let resource = old.key.resource;
    rig.peer.close(interrupted, Kind::Reset).unwrap();
    let events = rig.pump(3).unwrap();
    assert!(events.contains(&Event::State(old.clone(), State::Closing)));
    assert!(!rig.host.current(old));
    traffic(rig, leases, Some(resource), 1);
    retire(rig, old);
    let next = rig.admit(resource);
    assert_eq!(next.key.generation, old.key.generation + 1);
    assert_ne!(next.key.request, old.key.request);
    assert!(rig.host.native_retired(old).is_err());
    assert!(rig.host.cancel(old, Reason::Requested).is_err());
    assert!(rig.host.offer(old, interrupted, vec![1].into()).is_err());
    leases[index] = next;
    traffic(rig, leases, None, 2);
}

#[tokio::test]
async fn t2826_recover_each_resource_with_other_channels_live() {
    let mut rig = Rig::new();
    let mut leases = RESOURCES.map(|resource| rig.admit(resource));
    traffic(&mut rig, &leases, None, 0);
    for (index, resource) in RESOURCES.iter().enumerate() {
        for &channel in resource.channels() {
            cycle(&mut rig, &mut leases, index, channel);
        }
    }
    rig.host.disconnect().unwrap();
    for lease in leases {
        assert!(!rig.host.current(&lease));
        rig.host.native_retired(&lease).unwrap();
    }
    assert!(rig.host.slots.iter().all(Option::is_none));
}
