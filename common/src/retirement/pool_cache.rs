//! A single admission domain keeps its first initialization result for its lifetime.
use super::Pool;
use std::{io, sync::OnceLock};

pub struct PoolCache<T = Pool>(OnceLock<io::Result<T>>);

impl<T> PoolCache<T> {
    pub const fn new() -> Self {
        Self(OnceLock::new())
    }

    /// Reading during process shutdown must never create a new worker or grant.
    pub fn get(&self) -> Option<&io::Result<T>> {
        self.0.get()
    }

    pub fn get_or_init(&self, create: impl FnOnce() -> io::Result<T>) -> io::Result<&T> {
        self.0
            .get_or_init(create)
            .as_ref()
            .map_err(|error| io::Error::new(error.kind(), error.to_string()))
    }

    pub fn configured(
        &self,
        name: &str,
        default: usize,
        maximum: usize,
        create: impl FnOnce(usize) -> io::Result<T>,
    ) -> io::Result<&T> {
        self.get_or_init(|| {
            create(crate::retirement_limits::configured(
                name, default, maximum,
            )?)
        })
    }
}

impl<T> Default for PoolCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn t2167_owners_retain_separate_grants_and_cached_errors() {
        let first = PoolCache::default();
        let other = PoolCache::new();
        assert!(first.get().is_none());
        let pool = first
            .configured("BLENT_T2167_PRIVATE_CAPACITY", 1, 4, Pool::new)
            .unwrap();
        assert!(std::ptr::eq(first.get().unwrap().as_ref().unwrap(), pool));
        let grant = pool.reserve().unwrap();
        assert!(first
            .get_or_init(|| panic!("replacement"))
            .unwrap()
            .reserve()
            .is_err());
        let independent = other
            .get_or_init(|| Pool::new(1))
            .unwrap()
            .reserve()
            .unwrap();
        drop((grant, independent));

        let failed = PoolCache::<Pool>::new();
        let error = || {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "capacity unavailable",
            ))
        };
        assert_eq!(
            failed.get_or_init(error).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert!(failed.get().unwrap().is_err());
        assert_eq!(
            failed
                .get_or_init(|| panic!("retry"))
                .unwrap_err()
                .to_string(),
            "capacity unavailable"
        );
    }
}
