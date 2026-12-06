//! Locks that outlive a panic. A thread that panics while holding a std lock
//! poisons it, and `lock().unwrap()` would then bring every other thread
//! down too. The panic is already logged (see `main`); the data behind the
//! lock is kept as the panicking thread left it, so the pedalboard goes on.

use std::sync::{
    Condvar, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
};
use std::time::Duration;

pub trait MutexExt<T: ?Sized> {
    /// Lock, even after a panic of another holder
    fn locked(&self) -> MutexGuard<'_, T>;
}

impl<T: ?Sized> MutexExt<T> for Mutex<T> {
    fn locked(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub trait RwLockExt<T: ?Sized> {
    /// Read, even after a panic of a writer
    fn read_locked(&self) -> RwLockReadGuard<'_, T>;
    /// Write, even after a panic of another writer
    fn write_locked(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T: ?Sized> RwLockExt<T> for RwLock<T> {
    fn read_locked(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_locked(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

pub trait CondvarExt {
    /// `Condvar::wait`, even after a panic of another holder
    fn wait_locked<'a, T>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T>;
    /// `Condvar::wait_timeout`, even after a panic of another holder
    fn wait_timeout_locked<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        timeout: Duration,
    ) -> MutexGuard<'a, T>;
}

impl CondvarExt for Condvar {
    fn wait_locked<'a, T>(&self, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
        self.wait(guard).unwrap_or_else(PoisonError::into_inner)
    }

    fn wait_timeout_locked<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        timeout: Duration,
    ) -> MutexGuard<'a, T> {
        self.wait_timeout(guard, timeout)
            .map_or_else(|e| e.into_inner().0, |(guard, _)| guard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_poisoned_lock_still_opens() {
        let shared = Arc::new(Mutex::new(1));
        let other = shared.clone();
        let _ = std::thread::spawn(move || {
            let _guard = other.lock().unwrap();
            panic!("poison");
        })
        .join();
        assert!(shared.is_poisoned());
        *shared.locked() += 1;
        assert_eq!(*shared.locked(), 2);
    }
}

/// Values worked out from files, kept while the file times they were
/// worked out at are unchanged
pub struct MtimeCache<K, V>(
    Mutex<Option<std::collections::HashMap<K, (std::time::SystemTime, V)>>>,
);

impl<K, V> Default for MtimeCache<K, V> {
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> MtimeCache<K, V> {
    pub const fn new() -> Self {
        Self(Mutex::new(None))
    }
}

impl<K: Eq + std::hash::Hash, V: Clone> MtimeCache<K, V> {
    /// The value of `key` kept at `time`, else `work()` kept for next time.
    /// No `time` (the file is unreadable): `work()`, not kept.
    pub fn get_or(
        &self,
        key: K,
        time: Option<std::time::SystemTime>,
        work: impl FnOnce() -> Option<V>,
    ) -> Option<V> {
        let Some(time) = time else {
            return work();
        };
        if let Some((at, value)) = self.0.locked().as_ref().and_then(|m| m.get(&key)) {
            if *at == time {
                return Some(value.clone());
            }
        }
        let value = work()?;
        self.0
            .locked()
            .get_or_insert_with(Default::default)
            .insert(key, (time, value.clone()));
        Some(value)
    }
}

/// Last modification time of `path`, if it can be read
pub fn modified(path: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod mtime_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn work_runs_again_only_when_the_time_changes() {
        let cache = MtimeCache::new();
        let t = SystemTime::UNIX_EPOCH + Duration::from_secs(5);
        assert_eq!(cache.get_or("a", Some(t), || Some(1)), Some(1));
        assert_eq!(cache.get_or("a", Some(t), || Some(2)), Some(1));
        let later = t + Duration::from_secs(1);
        assert_eq!(cache.get_or("a", Some(later), || Some(3)), Some(3));
        assert_eq!(cache.get_or("a", None, || Some(4)), Some(4));
        assert_eq!(cache.get_or("a", Some(later), || Some(5)), Some(3));
    }
}
