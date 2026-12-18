use super::*;

#[tokio::test]
async fn t816_retained_readers_full_pool_and_generation_stay_immutable() {
    let mut pool = Pool::new(4, 2).unwrap();
    let first = pool.read(&mut &b"aaaa"[..]).await.unwrap().unwrap();
    let second = pool.read(&mut &b"bbbb"[..]).await.unwrap().unwrap();
    let pointer = first.as_ptr();
    assert!(pool.read(&mut &b"cccc"[..]).await.unwrap().is_none());
    assert_eq!(&**first, b"aaaa");
    assert_eq!(&**second, b"bbbb");
    drop(first);
    let third = pool.read(&mut &b"dddd"[..]).await.unwrap().unwrap();
    assert_eq!(third.as_ptr(), pointer);
    drop(pool); // Stop drops ownership, not outstanding frame leases.
    let mut replacement = Pool::new(4, 2).unwrap();
    let fresh = replacement.read(&mut &b"eeee"[..]).await.unwrap().unwrap();
    assert_eq!(&**second, b"bbbb");
    assert_eq!(&**third, b"dddd");
    assert_eq!(&**fresh, b"eeee");
}

#[tokio::test]
async fn t816_partial_eof_and_cancel_never_publish_incomplete_frames() {
    let mut pool = Pool::new(4, 2).unwrap();
    for len in 0..4 {
        assert!(pool.read(&mut &b"abcd"[..len]).await.is_err());
    }
    let held = pool.read(&mut &b"abcd"[..]).await.unwrap().unwrap();
    let (mut input, mut writer) = tokio::io::duplex(8);
    use tokio::io::AsyncWriteExt;
    writer.write_all(b"ef").await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(10), pool.read(&mut input))
            .await
            .is_err()
    );
    drop(pool); // cancelled connection discards its partial frame and pool
    assert_eq!(&**held, b"abcd");
    let mut next = Pool::new(4, 2).unwrap();
    writer.write_all(b"ghij").await.unwrap();
    assert_eq!(&**next.read(&mut input).await.unwrap().unwrap(), b"ghij");
}

#[test]
fn t816_invalid_capacities_and_lengths_are_bounded() {
    for bytes in [0, MAX_BYTES + 1, usize::MAX] {
        assert!(Pool::new(bytes, 2).is_err());
    }
    for slots in [0, 1, 17, usize::MAX] {
        assert!(Pool::new(1, slots).is_err());
    }
    for slots in 2..=16 {
        assert!(Pool::new(1, slots).is_ok());
    }
    assert!(Pool::new(MAX_BYTES, 2).is_ok());
    assert!(Pool::configured(4).is_ok());
}

#[tokio::test]
async fn t816_bounded_lease_schedule_property() {
    let mut seed = 17u32;
    // T2629 covers every admitted pool size and consumes exactly one frame.
    for slots in 2..=16 {
        let mut pool = Pool::new(32, slots).unwrap();
        let mut held: Vec<(Arc<Vec<u8>>, u8)> = Vec::new();
        for step in 0..128u8 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            if !held.is_empty() && seed & 3 == 0 {
                held.remove(seed as usize % held.len());
            }
            let full = held.len() == slots;
            let source = [step; 64];
            let mut input = source.as_slice();
            let frame = pool.read(&mut input).await.unwrap();
            assert_eq!(input, &source[32..]);
            assert_eq!(frame.is_none(), full);
            if let Some(frame) = frame {
                held.push((frame, step));
            }
            for (frame, expected) in &held {
                assert!(frame.iter().all(|value| value == expected));
            }
        }
    }
}

#[tokio::test]
async fn t1450_brightness_precedes_publication_without_mutating_readers() {
    let profile = blent_config::camera::CameraProfile {
        width: 160,
        height: 120,
        shadow_mode: blent_config::camera::ShadowMode::Auto,
        ..Default::default()
    };
    let mut pool = Pool::for_session(crate::camera_live::Session::new(profile.clone())).unwrap();
    let mut source = vec![128; profile.frame_bytes().unwrap()];
    source[..19200].fill(40);
    let first = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
    let frozen = (*first).clone();
    assert!(first[0] > 40);
    assert_eq!(&first[19200..], &source[19200..]);
    for _ in 0..64 {
        let next = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
        assert!(next[0] >= first[0]);
        assert_eq!(*first, frozen);
    }
    let weak = Arc::downgrade(&first);
    drop(pool);
    assert_eq!(*first, frozen);
    drop(first);
    assert!(weak.upgrade().is_none());
}

#[tokio::test]
async fn t1450_disabled_adjustment_preserves_exact_bytes_and_rejects_invalid_profile() {
    let profile = blent_config::camera::CameraProfile {
        shadow_mode: blent_config::camera::ShadowMode::Off,
        width: 160,
        height: 120,
        ..Default::default()
    };
    let mut pool = Pool::for_session(crate::camera_live::Session::new(profile.clone())).unwrap();
    let source = vec![40; profile.frame_bytes().unwrap()];
    let output = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
    assert_eq!(*output, source);
    assert!(Pool::for_session(crate::camera_live::Session::new(
        blent_config::camera::CameraProfile {
            width: 0,
            ..profile.clone()
        }
    ))
    .is_err());
    assert!(Pool::for_session(crate::camera_live::Session::new(
        blent_config::camera::CameraProfile {
            shadow_mode: blent_config::camera::ShadowMode::Auto,
            fps: 0,
            ..profile
        }
    ))
    .is_err());
}

#[tokio::test]
async fn t1931_profile_pool_uses_the_admitted_live_owner_from_construction() {
    let mut requested = blent_config::camera::CameraProfile {
        width: 160,
        height: 120,
        ..Default::default()
    };
    let live = crate::camera_live::Session::new(requested.clone());
    let mut pool = Pool::for_session(live.clone()).unwrap();
    assert!(Arc::ptr_eq(&pool.processing.as_ref().unwrap().live, &live));
    requested.mirror = true;
    assert!(live.update(&requested).unwrap().pending);
    let bytes = vec![128; requested.frame_bytes().unwrap()];
    assert!(pool.read(&mut bytes.as_slice()).await.unwrap().is_some());
    assert!(!live.status().pending);
}

#[tokio::test]
async fn t1467_live_shadow_and_mirror_updates_preserve_reader_and_pool() {
    let mut profile = blent_config::camera::CameraProfile {
        width: 160,
        height: 120,
        shadow_mode: blent_config::camera::ShadowMode::Off,
        ..Default::default()
    };
    let live = crate::camera_live::Session::new(profile.clone());
    let mut pool = Pool::for_session(live.clone()).unwrap();
    let mut source = vec![128; profile.frame_bytes().unwrap()];
    source[..19200].fill(40);
    source[159] = 200;
    let retained = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
    let frozen = (*retained).clone();
    profile.mirror = true;
    profile.shadow_mode = blent_config::camera::ShadowMode::Manual;
    assert!(live.update(&profile).unwrap().pending);
    let updated = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
    assert_eq!(updated[0], 200);
    assert!(updated[159] > 40);
    assert!(!live.status().pending);
    assert_eq!(*retained, frozen);
    assert!(pool.orient(4).is_err());
    pool.orient(2).unwrap();
    drop(updated);
    let rotated = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
    assert_eq!(rotated[19199], 200);
    assert_eq!(pool.slots.len(), 3);
}

#[tokio::test]
async fn t2311_shadow_meter_excludes_quarter_turn_bars() {
    use blent_config::camera::{CameraProfile, ShadowMode};
    let profile = CameraProfile {
        width: 1280,
        height: 720,
        shadow_mode: ShadowMode::Auto,
        shadow_strength: 100,
        ..Default::default()
    };
    for rotation in [0, 1, 3] {
        let mut pool =
            Pool::for_session(crate::camera_live::Session::new(profile.clone())).unwrap();
        pool.orient(rotation).unwrap();
        let mut scene = vec![128; profile.frame_bytes().unwrap()];
        let center = 360 * 1280 + 640;
        let grey = pool.read(&mut scene.as_slice()).await.unwrap().unwrap();
        assert_eq!(
            grey[center], 128,
            "uniform grey at {rotation} quarter-turns"
        );
        scene[..1280 * 720].fill(235);
        for y in 180..540 {
            scene[y * 1280 + 320..y * 1280 + 960].fill(40);
        }
        let backlit = pool.read(&mut scene.as_slice()).await.unwrap().unwrap();
        assert!(backlit[center] > 40);
        if rotation != 0 {
            for frame in [grey, backlit] {
                for row in frame[..1280 * 720].as_chunks::<1280>().0 {
                    assert!(row[..438].iter().chain(&row[842..]).all(|&y| y == 16));
                }
                assert!(frame[1280 * 720..].iter().all(|&c| c == 128));
            }
        }
    }
}

#[tokio::test]
async fn t2424_quarter_turn_exchanges_unpublished_storage_and_never_a_lease() {
    let profile = blent_config::camera::CameraProfile {
        width: 160,
        height: 120,
        ..Default::default()
    };
    let source = vec![92; profile.frame_bytes().unwrap()];
    let mut pool = Pool::for_session(crate::camera_live::Session::new(profile)).unwrap();
    pool.orient(1).unwrap();
    let mut held = Vec::new();
    for index in 0..pool.slots.len() {
        let target = pool.discard.as_ptr();
        let input = pool.slots[index].as_ptr();
        let frame = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
        assert_eq!(frame.as_ptr(), target);
        assert_eq!(pool.discard.as_ptr(), input);
        held.push(frame);
    }
    let frozen = (*held[0]).clone();
    assert!(pool.read(&mut source[..45].as_ref()).await.is_err());
    assert!(pool.read(&mut source.as_slice()).await.unwrap().is_none());
    drop(pool);
    assert_eq!(*held[0], frozen);
}

#[tokio::test]
async fn t2552_meter_full_picture_but_leave_quarter_turn_source_untouched() {
    use blent_config::camera::{
        adjustments::Image, brightness::AutoBrightness, transform::Transform, CameraProfile,
        ShadowMode,
    };
    let mut profile = CameraProfile {
        width: 160,
        height: 120,
        shadow_mode: ShadowMode::Auto,
        shadow_strength: 100,
        ..Default::default()
    };
    let live = crate::camera_live::Session::new(profile.clone());
    let mut pool = Pool::for_session(live.clone()).unwrap();
    let mut meter = AutoBrightness::new(&profile).unwrap();
    let mut transform = Transform::new(&profile).unwrap();
    let mut spare = vec![0; profile.frame_bytes().unwrap()];
    for rotation in [1, 3, 2, 0, 3, 1, 1, 0] {
        profile.mirror = !profile.mirror;
        assert!(live.update(&profile).unwrap().pending);
        pool.orient(rotation).unwrap();
        let image = Image::from_profile(&profile).oriented(rotation).unwrap();
        let source: Vec<_> = (0..spare.len()).map(|i| (16 + i % 45) as u8).collect();
        let mut expected = source.clone();
        meter.apply(&mut expected).unwrap();
        transform
            .apply(image, None, &mut expected, &mut spare)
            .unwrap();
        let result = pool.read(&mut source.as_slice()).await.unwrap().unwrap();
        assert_eq!(*result, expected);
        assert!(!live.status().pending);
        if rotation % 2 == 1 {
            assert!(pool.discard == source, "T2552: quarter turn rewrote source");
        }
    }
}
