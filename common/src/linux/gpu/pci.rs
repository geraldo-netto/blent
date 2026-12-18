//! Borrow product names for the current GPU catalog rebuild only.
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Eq, Hash, PartialEq)]
struct Id {
    vendor: u16,
    product: u16,
}

impl Id {
    fn parse(value: &str) -> Option<Self> {
        let (vendor, product) = value.split_once(':')?;
        Some(Self {
            vendor: hex_id(vendor)?,
            product: hex_id(product)?,
        })
    }
}

pub(super) struct Products<'a> {
    names: HashMap<Id, Option<&'a str>>,
}

impl<'a> Products<'a> {
    pub(super) fn collect<'s>(
        lines: impl Iterator<Item = &'a str>,
        ids: impl Iterator<Item = &'s str>,
    ) -> Self {
        let mut products = Self {
            names: ids.filter_map(Id::parse).map(|id| (id, None)).collect(),
        };
        if !products.names.is_empty() {
            products.scan(lines);
        }
        products
    }

    pub(super) fn find(&self, value: &str) -> Option<&'a str> {
        self.names.get(&Id::parse(value)?).copied().flatten()
    }

    fn scan(&mut self, lines: impl Iterator<Item = &'a str>) {
        let mut unseen: HashSet<_> = self.names.keys().map(|id| id.vendor).collect();
        let mut vendor = None;
        let mut found = 0;
        for line in lines {
            if let Some(product) = line.strip_prefix('\t') {
                found += usize::from(self.record(vendor, product).is_some());
                if found == self.names.len() {
                    break;
                }
            } else {
                vendor = next_vendor(line, vendor, &mut unseen);
                if vendor.is_none() && unseen.is_empty() {
                    break;
                }
            }
        }
    }

    fn record(&mut self, vendor: Option<u16>, line: &'a str) -> Option<()> {
        let vendor = vendor?;
        let (product, name) = entry(line)?;
        let observed = self.names.get_mut(&Id { vendor, product })?;
        if observed.is_some() {
            return None;
        }
        *observed = Some(name);
        Some(())
    }
}

fn next_vendor(line: &str, current: Option<u16>, unseen: &mut HashSet<u16>) -> Option<u16> {
    if line.is_empty() || line.starts_with('#') {
        return current;
    }
    entry(line).map(|(id, _)| id).filter(|id| unseen.remove(id))
}

fn entry(line: &str) -> Option<(u16, &str)> {
    let code = line.get(..4)?;
    if code.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    Some((hex_id(code)?, line.get(4..)?.strip_prefix("  ")?))
}

fn hex_id(code: &str) -> Option<u16> {
    if code.len() != 4 || !code.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(code, 16).ok()
}
