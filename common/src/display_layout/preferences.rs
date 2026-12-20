//! Store only durable anchors. Connector numbers are local to one snapshot.
use crate::{
    display_layout::{Placement, Request, Snapshot},
    file_storage::{self, PublishOptions},
    tablets::Identity,
    Position,
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    anchor: String,
    edge: Position,
    offset: i64,
}
impl Saved {
    pub fn from_request(scene: &Snapshot, request: &Request) -> Result<Option<Self>> {
        scene.plan(request).map_err(anyhow::Error::msg)?;
        let p = request.placement;
        let anchor = scene.output(p.anchor).context("Anchor disappeared")?;
        Ok(anchor.stable.clone().map(|anchor| Self {
            anchor,
            edge: p.edge,
            offset: p.offset,
        }))
    }
    pub fn restore(&self, scene: &Snapshot) -> Result<Option<Request>> {
        let mut anchors = scene
            .outputs
            .iter()
            .filter(|o| o.stable.as_ref() == Some(&self.anchor));
        let anchor = anchors
            .next()
            .context("Saved monitor unavailable. Review layout.")?;
        ensure!(anchors.next().is_none(), "Ambiguous saved monitor");
        let p = Placement {
            anchor: anchor.key,
            edge: self.edge,
            offset: self.offset,
        };
        let request = scene.request(p).map_err(anyhow::Error::msg)?;
        let plan = scene.plan(&request).map_err(anyhow::Error::msg)?;
        Ok((!plan.unchanged).then_some(request))
    }
}
pub fn path() -> Result<PathBuf> {
    Ok(crate::storage::config_path()?.with_file_name("display-layouts.json"))
}
const LIMIT: u64 = 65536;
fn records(path: &Path) -> Result<Vec<(Identity, Saved)>> {
    let bytes = match file_storage::read_regular_file_no_follow(path, LIMIT) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let rows: Vec<(Identity, Saved)> = serde_json::from_slice(&bytes)?;
    let mut keys = std::collections::HashSet::new();
    for (tablet, saved) in &rows {
        tablet.validate()?;
        ensure!(
            keys.insert(tablet)
                && !saved.anchor.is_empty()
                && crate::connection::control::names::valid_identity(&saved.anchor),
            "Invalid layout record"
        );
    }
    Ok(rows)
}
pub fn load(path: &Path, tablet: &Identity) -> Result<Option<Saved>> {
    Ok(records(path)?
        .into_iter()
        .find(|r| &r.0 == tablet)
        .map(|r| r.1))
}
pub fn save(path: &Path, tablet: &Identity, saved: Option<Saved>) -> Result<()> {
    let mut rows = records(path)?;
    rows.retain(|r| &r.0 != tablet);
    if let Some(saved) = saved {
        rows.push((tablet.clone(), saved));
    }
    let bytes = serde_json::to_vec(&rows)?;
    ensure!(
        bytes.len() as u64 <= LIMIT,
        "Tablet layout capacity exceeded"
    );
    std::fs::create_dir_all(path.parent().context("Missing settings directory")?)?;
    file_storage::publish(path, &bytes, PublishOptions::REPLACE_SYNC_PARENT)?;
    Ok(())
}
