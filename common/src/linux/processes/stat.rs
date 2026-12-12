//! A single /proc stat snapshot. A truncated optional field stays unknown.
use std::path::Path;

pub struct Stat {
    name: String,
    state: char,
    pub parent: Option<u32>,
    pub start_ticks: Option<u64>,
    pub cpu_ticks: Option<u64>,
    pub resident_pages: Option<u64>,
}

impl Stat {
    pub fn read(pid: u32) -> Option<Self> {
        Self::read_from(&Path::new("/proc").join(pid.to_string()))
    }

    pub(in crate::linux) fn read_from(directory: &Path) -> Option<Self> {
        Self::parse(&std::fs::read_to_string(directory.join("stat")).ok()?)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (prefix, rest) = text.rsplit_once(") ")?;
        let (_, name) = prefix.split_once(" (")?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?.parse().ok()?;
        let parent = fields.next().and_then(|field| field.parse().ok());
        // Linux stat field numbers: utime 14, stime 15, starttime 22, rss 24.
        let user: Option<u64> = fields.nth(9).and_then(|field| field.parse().ok());
        let system = fields.next().and_then(|field| field.parse().ok());
        let start_ticks = fields.nth(6).and_then(|field| field.parse().ok());
        let resident_pages = fields.nth(1).and_then(|field| field.parse().ok());
        Some(Self {
            name: name.to_owned(),
            state,
            parent,
            cpu_ticks: user.zip(system).and_then(|(u, s)| u.checked_add(s)),
            start_ticks,
            resident_pages,
        })
    }

    pub(in crate::linux) fn running_daemon(&self) -> bool {
        self.name == "blent" && !matches!(self.state, 'X' | 'Z')
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t2239_state_and_name_come_from_the_same_snapshot() {
        for (text, running) in [
            ("12 (blent) S", true),
            ("12 (blent) Z", false),
            ("12 (blent) X", false),
            ("12 (a) (blent) R", false),
        ] {
            let stat = Stat::parse(text).unwrap();
            assert_eq!(stat.running_daemon(), running);
            assert_eq!(stat.start_ticks, None);
        }
    }
}
