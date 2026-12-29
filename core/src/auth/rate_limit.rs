use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant};

const LOGIN_WINDOW: Duration = Duration::from_secs(5 * 60);
pub(super) const LOGIN_MAX_FAILURES: usize = 10;
const LOGIN_LOCKOUT: Duration = Duration::from_secs(60);
const LOGIN_MAX_ENTRIES: usize = 1024;

struct RateLimitEntry {
    failures: Vec<Instant>,
    locked_until: Option<Instant>,
}

type LoginKey = (Option<IpAddr>, String);

pub(super) struct LoginRateLimiter {
    entries: StdMutex<HashMap<LoginKey, RateLimitEntry>>,
}

impl LoginRateLimiter {
    pub(super) fn new() -> Self {
        Self {
            entries: StdMutex::new(HashMap::new()),
        }
    }

    pub(super) fn is_locked(&self, key: &LoginKey, now: Instant) -> bool {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = entries.get_mut(key) else {
            return false;
        };
        if let Some(until) = entry.locked_until {
            if now < until {
                return true;
            }
            entry.locked_until = None;
        }
        entry
            .failures
            .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
        if entry.failures.is_empty() {
            entries.remove(key);
        }
        false
    }

    pub(super) fn record_failure(&self, key: LoginKey, now: Instant) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if !entries.contains_key(&key) && entries.len() >= LOGIN_MAX_ENTRIES {
            entries.retain(|_, entry| {
                let locked = entry.locked_until.is_some_and(|until| now < until);
                entry
                    .failures
                    .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
                locked || !entry.failures.is_empty()
            });
            if entries.len() >= LOGIN_MAX_ENTRIES {
                if let Some(evict_key) = entries
                    .iter()
                    .min_by_key(|(_, entry)| {
                        entry
                            .locked_until
                            .or_else(|| entry.failures.last().copied())
                    })
                    .map(|(k, _)| k.clone())
                {
                    entries.remove(&evict_key);
                }
            }
        }
        let entry = entries.entry(key).or_insert_with(|| RateLimitEntry {
            failures: Vec::new(),
            locked_until: None,
        });
        entry
            .failures
            .retain(|timestamp| now.duration_since(*timestamp) < LOGIN_WINDOW);
        entry.failures.push(now);
        if entry.failures.len() >= LOGIN_MAX_FAILURES {
            entry.locked_until = Some(now + LOGIN_LOCKOUT);
            entry.failures.clear();
        }
    }

    pub(super) fn clear(&self, key: &LoginKey) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.remove(key);
    }
}
