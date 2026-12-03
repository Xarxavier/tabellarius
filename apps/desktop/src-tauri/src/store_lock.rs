//! One writer for the mail store, ever: an exclusive lock on `mail.lock` in the app's local data
//! folder (so it is scoped to that folder and user), held from before the store is opened until
//! the process exits. The operating system releases it when the process ends, crash included.
//!
//! It keeps a second copy of the app (a second normal start, or the new version after an update
//! while the old one has not exited yet) from opening the store: that copy waits off the UI
//! thread, bounded, and then reports the store as busy instead of opening it.

use std::fs::{File, OpenOptions};
use std::path::Path;
use std::time::{Duration, Instant};

pub const LOCK_FILE: &str = "mail.lock";
const POLL_EVERY: Duration = Duration::from_millis(200);
/// After an update restart: the previous version exits once this one confirmed it started.
pub const WAIT_AFTER_UPDATE: Duration = Duration::from_secs(60);
/// A normal start that finds another copy running.
pub const WAIT_ON_START: Duration = Duration::from_secs(10);

/// Held while the store may be open.
#[derive(Debug)]
pub struct StoreLock(#[allow(dead_code)] File);

/// Takes the lock if nobody holds it (never waits).
pub fn try_acquire(data_dir: &Path) -> Option<StoreLock> {
    std::fs::create_dir_all(data_dir).ok()?;
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data_dir.join(LOCK_FILE))
        .ok()?;
    file.try_lock().ok().map(|()| StoreLock(file))
}

/// Waits (at most `limit`) for the lock. Call off the UI thread.
pub fn acquire(data_dir: &Path, limit: Duration) -> Option<StoreLock> {
    let started = Instant::now();
    loop {
        if let Some(lock) = try_acquire(data_dir) {
            return Some(lock);
        }
        if started.elapsed() >= limit {
            return None;
        }
        std::thread::sleep(POLL_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_holder_opens_the_store() {
        let dir = tempfile::tempdir().unwrap();
        let first = try_acquire(dir.path()).expect("free at first");
        assert!(
            try_acquire(dir.path()).is_none(),
            "a second opener is refused"
        );
        assert!(
            acquire(dir.path(), Duration::from_millis(300)).is_none(),
            "and gives up after the bound"
        );
        drop(first);
        assert!(
            try_acquire(dir.path()).is_some(),
            "free again once released"
        );
    }

    #[test]
    fn a_waiting_opener_gets_it_when_the_holder_lets_go() {
        let dir = tempfile::tempdir().unwrap();
        let held = try_acquire(dir.path()).unwrap();
        let path = dir.path().to_owned();
        let waiter = std::thread::spawn(move || acquire(&path, Duration::from_secs(10)).is_some());
        std::thread::sleep(Duration::from_millis(300));
        drop(held);
        assert!(waiter.join().unwrap());
    }
}
