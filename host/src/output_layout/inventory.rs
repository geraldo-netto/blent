use super::*;
use crate::vdisplay::EvdiConnector;
use sha2::{Digest, Sha256};

pub(super) fn stable(bytes: &[u8]) -> Option<String> {
    blent_config::edid::valid_edid(bytes)
        .then(|| crate::hash_text::encode(Sha256::digest(bytes).into()))
}

fn assignment(owner: &Owner, screens: &[Output], cards: &[EvdiConnector]) -> Option<Assignment> {
    let mut owned = cards.iter().filter(|c| c.connected && c.card == owner.card);
    let id = stable(&owned.next()?.edid)?;
    let duplicates = cards
        .iter()
        .filter(|c| c.connected && stable(&c.edid).as_ref() == Some(&id))
        .count();
    if owned.next().is_some() || duplicates != 1 {
        return None;
    }
    let mut matching = screens.iter().filter(|o| o.stable.as_ref() == Some(&id));
    let output = matching.next()?.key;
    matching.next().is_none().then(|| Assignment {
        tablet: owner.tablet.clone(),
        generation: owner.generation,
        output,
    })
}

fn group(screens: &mut [Output]) {
    for i in 0..screens.len() {
        let mut same = screens.iter().filter(|o| o.bounds == screens[i].bounds);
        let first = same.next().map(|o| o.key);
        if same.next().is_some() {
            screens[i].mirror = first;
        }
    }
}
fn ambiguous_ids(screens: &mut [Output]) {
    let mut seen = std::collections::HashSet::new();
    let mut duplicates = std::collections::HashSet::new();
    for id in screens.iter().filter_map(|s| s.stable.as_ref()) {
        if !seen.insert(id) {
            duplicates.insert(id.clone());
        }
    }
    for screen in screens {
        if screen
            .stable
            .as_ref()
            .is_some_and(|id| duplicates.contains(id))
        {
            screen.stable = None;
        }
    }
}

pub(super) fn snapshot(
    screens: Vec<(Output, String)>,
    owner: Option<Owner>,
    cards: &[EvdiConnector],
) -> Result<Snapshot> {
    let (mut outputs, modes): (Vec<_>, Vec<_>) = screens.into_iter().unzip();
    ensure!(outputs.len() <= 128, "Too many monitors");
    outputs.sort_by_key(|s| s.key);
    let mut hash = DefaultHasher::new();
    modes.hash(&mut hash);
    for output in &outputs {
        output.stable.hash(&mut hash);
    }
    owner.hash(&mut hash);
    let assignment = owner.as_ref().and_then(|o| assignment(o, &outputs, cards));
    group(&mut outputs);
    ambiguous_ids(&mut outputs);
    let unavailable = assignment
        .is_none()
        .then(|| "No unique active output for the selected tablet".to_owned());
    let mut snapshot = Snapshot {
        revision: 0,
        outputs,
        assignment,
        unavailable,
    };
    snapshot.validate().map_err(anyhow::Error::msg)?;
    snapshot.revision = hash.finish() ^ layout_hash(&snapshot);
    Ok(snapshot)
}

pub(super) fn pixels(w: i64, h: i64, rotation: Rotation) -> Result<(u32, u32)> {
    let (w, h) = (u32::try_from(w)?, u32::try_from(h)?);
    Ok(match rotation {
        Rotation::Clockwise90 | Rotation::Clockwise270 => (h, w),
        _ => (w, h),
    })
}

pub(super) fn layout_hash(snapshot: &Snapshot) -> u64 {
    let mut state = DefaultHasher::new();
    snapshot.outputs.hash(&mut state);
    snapshot.assignment.hash(&mut state);
    state.finish()
}
