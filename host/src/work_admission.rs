//! Shared bounded admission for async and native work owners.
//! Adapters retain the same slot until actual join and dependent cleanup.
use blent_config::retirement::{Admission, Pool, PoolCache};
use std::io;

pub fn reserve() -> io::Result<Admission> {
    static POOL: PoolCache = PoolCache::new();
    POOL.configured("BLENT_TASK_LIMIT", 64, 4096, Pool::new)?
        .reserve()
}
