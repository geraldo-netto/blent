//! T1678: independent forward rotation, then mirror and nearest-neighbor placement.
//! Production reads inverse coordinates; this oracle materializes the turned plane.
use super::*;

fn destination(x: usize, y: usize, size: (usize, usize), rotation: u16) -> (usize, usize) {
    match rotation {
        90 => (size.1 - 1 - y, x),
        180 => (size.0 - 1 - x, size.1 - 1 - y),
        270 => (y, size.0 - 1 - x),
        _ => (x, y),
    }
}

fn turned(source: &[u8], size: (usize, usize), image: Image) -> (Vec<u8>, usize) {
    let width = if image.rotation.is_multiple_of(180) {
        size.0
    } else {
        size.1
    };
    let mut result = vec![0; source.len()];
    for y in 0..size.1 {
        for x in 0..size.0 {
            let (column, row) = destination(x, y, size, image.rotation);
            result[row * width + column] = source[y * size.0 + x];
        }
    }
    if image.mirror {
        for row in result.chunks_exact_mut(width) {
            row.reverse();
        }
    }
    (result, width)
}

fn expected(source: &[u8], size: (usize, usize), rect: Rect, image: Image, black: u8) -> Vec<u8> {
    let (rotated, width) = turned(source, size, image);
    let height = rotated.len() / width;
    let mut result = vec![black; source.len()];
    for row in 0..rect.height {
        let source_row = row * height / rect.height;
        for column in 0..rect.width {
            result[(row + rect.top) * size.0 + column + rect.left] =
                rotated[source_row * width + column * width / rect.width];
        }
    }
    result
}

fn verify(profile: CameraProfile, quarter_rect: Rect) {
    let size = (profile.width as usize, profile.height as usize);
    let source: Vec<_> = (0..profile.frame_bytes().unwrap())
        .map(|index| (index % 251) as u8)
        .collect();
    let mut transform = Transform::new(&profile).unwrap();
    let mut spare = vec![0; profile.frame_bytes().unwrap()];
    let pixels = size.0 * size.1;
    for rotation in [270, 270, 0, 180, 90, 90, 0] {
        let rect = if rotation % 180 == 0 {
            Rect {
                left: 0,
                top: 0,
                width: size.0,
                height: size.1,
            }
        } else {
            quarter_rect
        };
        for mirror in [true, false] {
            let image = Image {
                rotation,
                mirror,
                ..Image::from_profile(&profile)
            };
            let mut output = source.clone();
            transform
                .apply(image, None, &mut output, &mut spare)
                .unwrap();
            assert_eq!(
                output[..pixels],
                expected(&source[..pixels], size, rect, image, 16)
            );
            verify_chroma(&source[pixels..], &output[pixels..], size, rect, image);
        }
    }
}

fn verify_chroma(source: &[u8], output: &[u8], size: (usize, usize), rect: Rect, image: Image) {
    let chroma_size = (size.0 / 2, size.1 / 2);
    let chroma_rect = Rect {
        left: rect.left / 2,
        top: rect.top / 2,
        width: rect.width / 2,
        height: rect.height / 2,
    };
    for (input, actual) in source
        .chunks_exact(chroma_size.0 * chroma_size.1)
        .zip(output.chunks_exact(chroma_size.0 * chroma_size.1))
    {
        assert_eq!(
            actual,
            expected(input, chroma_size, chroma_rect, image, 128)
        );
    }
}

#[test]
fn t1678_every_plane_matches_forward_rotation_oracle_across_live_changes() {
    // Expected letterbox rectangles are fixed independently of placement().
    for (width, height, left, top, w, h) in [
        (160, 120, 34, 0, 90, 120),
        (162, 122, 36, 0, 90, 122),
        (160, 1080, 0, 528, 160, 22),
        (1920, 120, 956, 0, 6, 120),
        (160, 160, 0, 0, 160, 160),
    ] {
        verify(
            CameraProfile {
                width,
                height,
                ..Default::default()
            },
            Rect {
                left,
                top,
                width: w,
                height: h,
            },
        );
    }
}

#[test]
fn t2553_partial_tiles_at_720p_and_1080p_match_all_planes() {
    for (width, height, left, active_width) in [(1280, 720, 438, 404), (1920, 1080, 656, 606)] {
        verify(
            CameraProfile {
                width,
                height,
                ..Default::default()
            },
            Rect {
                left,
                top: 0,
                width: active_width,
                height: height as usize,
            },
        );
    }
}

#[test]
fn t1678_invalid_frame_bounds_reject_without_modifying_pixels() {
    let profile = CameraProfile::default();
    let mut transform = Transform::new(&profile).unwrap();
    let mut spare = vec![0; profile.frame_bytes().unwrap()];
    let bytes = profile.frame_bytes().unwrap();
    for size in [0, 1, bytes - 1, bytes + 1] {
        let mut frame = vec![71; size];
        assert!(transform
            .apply(Image::from_profile(&profile), None, &mut frame, &mut spare)
            .is_err());
        assert!(frame.iter().all(|value| *value == 71));
        assert!(transform
            .apply(Image::from_profile(&profile), None, &mut spare, &mut frame)
            .is_err());
        assert!(spare.iter().all(|value| *value == 0));
    }
}

#[test]
fn t2313_straight_transforms_leave_quarter_turn_storage_untouched() {
    let profile = CameraProfile {
        width: 162,
        height: 122,
        ..Default::default()
    };
    let mut transform = Transform::new(&profile).unwrap();
    let mut spare = vec![0; profile.frame_bytes().unwrap()];
    let mut frame: Vec<_> = (0..profile.frame_bytes().unwrap())
        .map(|i| (i % 251) as u8)
        .collect();
    spare.fill(239);
    for rotation in [0, 180] {
        for mirror in [true, false] {
            let image = Image {
                rotation,
                mirror,
                ..Image::from_profile(&profile)
            };
            transform
                .apply(image, None, &mut frame, &mut spare)
                .unwrap();
            assert!(spare.iter().all(|&b| b == 239));
        }
    }
}

fn verify_straight_correction(profile: CameraProfile) {
    let size = (profile.width as usize, profile.height as usize);
    let luma = size.0 * size.1;
    let lengths = profile.frame_bytes().unwrap();
    let original: Vec<_> = (0..lengths).map(|i| (i * 13 + i / 17) as u8).collect();
    let rect = Rect {
        left: 0,
        top: 0,
        width: size.0,
        height: size.1,
    };
    let identity = std::array::from_fn(|value| value as u8);
    let mapped = std::array::from_fn(|value| (value as u8).wrapping_mul(37).rotate_left(2));
    let mut transform = Transform::new(&profile).unwrap();
    let mut spare = vec![237; lengths];
    for (rotation, mirror) in [(0, false), (0, true), (180, false), (180, true)] {
        let image = Image {
            rotation,
            mirror,
            ..Image::from_profile(&profile)
        };
        let (expected, _) = turned(&original[..luma], size, image);
        for table in [None, Some(&identity), Some(&mapped)] {
            let mut actual = original.clone();
            let allocation = actual.as_ptr();
            transform
                .apply(image, table, &mut actual, &mut spare)
                .unwrap();
            let expected: Vec<_> = expected
                .iter()
                .copied()
                .map(|value| table.map_or(value, |table| table[value as usize]))
                .collect();
            assert_eq!(actual[..luma], expected);
            assert_eq!(actual.as_ptr(), allocation);
            assert!(spare.iter().all(|&pixel| pixel == 237));
            verify_chroma(&original[luma..], &actual[luma..], size, rect, image);
        }
    }
}

#[test]
fn t2734_straight_luma_uses_each_original_pixel_and_preserves_every_plane() {
    for (width, height) in [(162, 122), (640, 360)] {
        verify_straight_correction(CameraProfile {
            width,
            height,
            ..Default::default()
        });
    }
}

#[test]
fn t2554_cached_columns_map_active_luma_and_leave_bars_black() {
    let profile = CameraProfile {
        width: 160,
        height: 120,
        ..Default::default()
    };
    let mut transform = Transform::new(&profile).unwrap();
    let mut source = vec![90; profile.frame_bytes().unwrap()];
    let mut spare = vec![0; source.len()];
    let image = Image {
        rotation: 90,
        ..Image::from_profile(&profile)
    };
    transform
        .apply(image, None, &mut source, &mut spare)
        .unwrap();
    let baseline = source.clone();
    let curve = std::array::from_fn(|value| (value as u8).wrapping_add(17));
    transform
        .apply(image, Some(&curve), &mut spare, &mut source)
        .unwrap();
    for (row, old) in spare[..160 * 120]
        .as_chunks::<160>()
        .0
        .iter()
        .zip(baseline.as_chunks::<160>().0)
    {
        assert_eq!(&row[..34], &old[..34]);
        assert!(row[34..124].iter().all(|pixel| *pixel == curve[90]));
        assert_eq!(&row[124..], &old[124..]);
    }
    assert_eq!(&spare[160 * 120..], &baseline[160 * 120..]);
}

#[test]
fn t2554_column_cache_refreshes_for_new_geometry_and_effective_direction() {
    for profile in [
        CameraProfile {
            width: 160,
            height: 120,
            ..Default::default()
        },
        CameraProfile {
            width: 160,
            height: 1080,
            ..Default::default()
        },
    ] {
        let base = Image::from_profile(&profile);
        let mut transform = Transform::new(&profile).unwrap();
        let dim = (profile.width as usize, profile.height as usize);
        let mut frame: Vec<_> = (0..profile.frame_bytes().unwrap())
            .map(|i| (i % 251) as u8)
            .collect();
        let source = frame.clone();
        let mut spare = vec![0; frame.len()];
        let luma = dim.0 * dim.1;
        let rect = placement(dim.0, dim.1);
        let retained = rect.width + rect.width / 2;
        assert_eq!(transform.quarter.offsets.capacity(), retained);
        super::tests::COLUMN_TABLES.set(0);
        for (rotation, mirror, rebuilds) in [
            (90, false, 2),
            (90, false, 2),
            (270, true, 2),
            (270, false, 4),
            (90, false, 6),
        ] {
            let image = Image {
                rotation,
                mirror,
                ..base
            };
            frame.copy_from_slice(&source);
            transform
                .apply(image, None, &mut frame, &mut spare)
                .unwrap();
            assert_eq!(
                frame[..luma],
                expected(&source[..luma], dim, rect, image, 16)
            );
            verify_chroma(&source[luma..], &frame[luma..], dim, rect, image);
            assert_eq!(super::tests::COLUMN_TABLES.get(), rebuilds);
            assert_eq!(transform.quarter.offsets.capacity(), retained);
        }
    }
}
