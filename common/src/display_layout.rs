//! T2816. Desktop coordinates are logical units after rotation and scaling.
//! This module has no permission to change a display.
// T2880: durable layout records need file storage; the layout model stays portable.
#[cfg(feature = "storage")]
pub mod preferences;
use crate::{
    connection::control::names::valid_identity, input_mapping::Rotation, tablets::Identity,
    Position,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rect {
    pub x: i64,
    pub y: i64,
    pub width: i64,
    pub height: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub key: u32,
    pub stable: Option<String>,
    pub label: String,
    pub bounds: Rect,
    pub pixels: (u32, u32),
    pub scale: (u32, u32),
    pub rotation: Rotation,
    pub primary: bool,
    pub mirror: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub tablet: Identity,
    pub generation: u64,
    pub output: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub revision: u64,
    /// Active displays only. A mirrored group shares one logical rectangle.
    pub outputs: Vec<Output>,
    pub assignment: Option<Assignment>,
    /// Read-only reason supplied by the adapter.
    pub unavailable: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Placement {
    pub anchor: u32,
    pub edge: Position,
    /// Positive values go down on vertical edges and right on horizontal edges.
    pub offset: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub revision: u64,
    pub assignment: Assignment,
    pub placement: Placement,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    pub bounds: Rect,
    pub unchanged: bool,
}

type Result<T> = std::result::Result<T, &'static str>;

// Bound the canvas as well as each dimension. Differences, translated positions
// and distances then fit i64, including a desktop spanning the full i32 range.
const LIMIT: i64 = u32::MAX as i64;

impl Rect {
    fn valid(self) -> bool {
        [self.x, self.y]
            .into_iter()
            .all(|v| (-LIMIT..=LIMIT).contains(&v))
            && [self.width, self.height]
                .into_iter()
                .all(|v| (1..=LIMIT).contains(&v))
            && self.x + self.width <= LIMIT
            && self.y + self.height <= LIMIT
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    fn adjacent(self, tablet: Self, placement: Placement) -> Result<Self> {
        use Position::*;
        let offset = placement.offset;
        let (along, span) = match placement.edge {
            Left | Right => (tablet.height, self.height),
            Above | Below => (tablet.width, self.width),
        };
        if offset <= -along || offset >= span {
            return Err("The displays must share part of an edge.");
        }
        let (x, y) = match placement.edge {
            Left => (self.x - tablet.width, self.y + offset),
            Right => (self.x + self.width, self.y + offset),
            Above => (self.x + offset, self.y - tablet.height),
            Below => (self.x + offset, self.y + self.height),
        };
        Ok(Self { x, y, ..tablet })
    }
}

impl Output {
    fn valid(&self) -> bool {
        self.bounds.valid()
            && valid_identity(&self.label)
            && self.stable.as_deref().is_none_or(valid_identity)
            && ![self.pixels.0, self.pixels.1, self.scale.0, self.scale.1].contains(&0)
    }

    fn conflicts(&self, other: &Self) -> bool {
        let mirrors = self.mirror.is_some() && self.mirror == other.mirror;
        self.key == other.key
            || self.stable.is_some() && self.stable == other.stable
            || if mirrors {
                self.bounds != other.bounds
            } else {
                self.bounds.overlaps(other.bounds)
            }
    }
}

impl Snapshot {
    pub fn output(&self, key: u32) -> Option<&Output> {
        self.outputs.iter().find(|o| o.key == key)
    }

    pub fn validate(&self) -> Result<()> {
        if self
            .unavailable
            .as_deref()
            .is_some_and(|text| !valid_identity(text))
        {
            return Err("Invalid placement status.");
        }
        if !(1..=128).contains(&self.outputs.len()) {
            return Err("Expected between 1 and 128 active displays.");
        }
        for (i, output) in self.outputs.iter().enumerate() {
            if !output.valid() || self.outputs[..i].iter().any(|o| output.conflicts(o)) {
                return Err("Invalid or ambiguous display inventory.");
            }
        }
        self.validate_assignment()
    }

    fn validate_assignment(&self) -> Result<()> {
        if let Some(owner) = &self.assignment {
            owner
                .tablet
                .validate()
                .map_err(|_| "Invalid tablet identity.")?;
            self.output(owner.output)
                .ok_or("Tablet output disappeared.")?;
        }
        Ok(())
    }

    pub fn tablet(&self) -> Result<&Output> {
        self.validate()?;
        if self.unavailable.is_some() {
            return Err("Display placement is unavailable.");
        }
        let tablet = self
            .assignment
            .as_ref()
            .and_then(|a| self.output(a.output))
            .ok_or("Connect a tablet in display mode.")?;
        if tablet.mirror.is_some() {
            return Err("Extend the tablet display before moving it.");
        }
        Ok(tablet)
    }

    pub fn request(&self, placement: Placement) -> Result<Request> {
        let request = Request {
            revision: self.revision,
            assignment: self.assignment.clone().ok_or("No assigned tablet.")?,
            placement,
        };
        self.plan(&request)?;
        Ok(request)
    }

    pub fn plan(&self, request: &Request) -> Result<Plan> {
        if self.revision != request.revision
            || self.assignment.as_ref() != Some(&request.assignment)
        {
            return Err("The desktop or tablet changed. Refresh the layout.");
        }
        let tablet = self.tablet()?;
        let anchor = self
            .output(request.placement.anchor)
            .ok_or("Anchor disappeared.")?;
        self.place(tablet, anchor, request.placement)
    }

    fn place(&self, tablet: &Output, anchor: &Output, placement: Placement) -> Result<Plan> {
        if anchor.key == tablet.key {
            return Err("Select another display as the anchor.");
        }
        let bounds = anchor.bounds.adjacent(tablet.bounds, placement)?;
        if !bounds.valid()
            || self
                .outputs
                .iter()
                .any(|o| o.key != tablet.key && o.bounds.overlaps(bounds))
        {
            return Err("Choose a free edge within desktop limits.");
        }
        Ok(Plan {
            bounds,
            unchanged: bounds == tablet.bounds,
        })
    }
}

#[cfg(test)]
mod tests;

impl Snapshot {
    /// Select the nearest valid edge to a proposed tablet origin. The tolerance
    /// applies only to aligning the start, centre or end of the shared edge.
    pub fn snap(&self, x: i64, y: i64, tolerance: i64) -> Result<Placement> {
        if !(0..=LIMIT).contains(&tolerance)
            || [x, y].into_iter().any(|v| !(-LIMIT..=LIMIT).contains(&v))
        {
            return Err("Drag outside desktop limits.");
        }
        let tablet = self.tablet()?;
        self.nearest(tablet, x, y, tolerance)
    }

    fn nearest(&self, tablet: &Output, x: i64, y: i64, tolerance: i64) -> Result<Placement> {
        let mut nearest = None;
        for anchor in self.outputs.iter().filter(|o| o.key != tablet.key) {
            for edge in [
                Position::Left,
                Position::Right,
                Position::Above,
                Position::Below,
            ] {
                let offset = anchor.bounds.offset(edge, tablet.bounds, x, y, tolerance);
                let candidate = Placement {
                    anchor: anchor.key,
                    edge,
                    offset,
                };
                if let Ok(Plan { bounds, .. }) = self.place(tablet, anchor, candidate) {
                    let distance =
                        i128::from(x - bounds.x).pow(2) + i128::from(y - bounds.y).pow(2);
                    if nearest.is_none_or(|(best, _)| distance < best) {
                        nearest = Some((distance, candidate));
                    }
                }
            }
        }
        nearest
            .map(|(_, choice)| choice)
            .ok_or("No available edge.")
    }
}

fn aligned(offset: i64, span: i64, length: i64, tolerance: i64) -> i64 {
    let end = span - length;
    let target = [0, end / 2, end]
        .into_iter()
        .min_by_key(|v| v.abs_diff(offset))
        .unwrap();
    if (target - offset).abs() <= tolerance {
        target
    } else {
        offset.clamp(1 - length, span - 1)
    }
}

impl Rect {
    fn offset(self, edge: Position, tablet: Rect, x: i64, y: i64, tolerance: i64) -> i64 {
        match edge {
            Position::Left | Position::Right => {
                aligned(y - self.y, self.height, tablet.height, tolerance)
            }
            _ => aligned(x - self.x, self.width, tablet.width, tolerance),
        }
    }
}
