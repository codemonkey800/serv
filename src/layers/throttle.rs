//! Failed sign-in limits keyed by the transport peer.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{IpAddr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex};

use std::time::{Duration, Instant};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use axum::extract::{ConnectInfo, Request};

/// Number of failed verifications that starts the first lockout.
const LOCKOUT_THRESHOLD: u32 = 10;
/// The tenth failure starts a one-second lockout.
const FIRST_DELAY: Duration = Duration::from_secs(1);
/// Longest lockout, after repeated failures.
const MAX_DELAY: Duration = Duration::from_secs(5 * 60);
/// An entry expires this long after its last failure.
const ENTRY_TTL: Duration = Duration::from_secs(15 * 60);
/// Maximum number of client keys retained per gate.
const MAX_KEYS: usize = 16_384;
/// Number of locks across which sign-in attempts are distributed.
const VERIFICATION_LOCKS: usize = 64;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ClientKey {
    Ip(IpAddr),
    Local,
}

struct Entry {
    last_failure: Instant,
    failures: u32,
}

impl Entry {
    fn expired(&self, now: Instant) -> bool {
        now.duration_since(self.last_failure) >= ENTRY_TTL
    }

    fn delay(&self) -> Duration {
        if self.failures < LOCKOUT_THRESHOLD {
            return Duration::ZERO;
        }
        FIRST_DELAY
            .saturating_mul(2_u32.saturating_pow(self.failures - LOCKOUT_THRESHOLD))
            .min(MAX_DELAY)
    }
}

pub struct Throttle {
    entries: Mutex<HashMap<ClientKey, Entry>>,
    verification: [Arc<AsyncMutex<()>>; VERIFICATION_LOCKS],
}

impl Throttle {
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            verification: std::array::from_fn(|_| Arc::new(AsyncMutex::new(()))),
        }
    }

    pub fn key_of(req: &Request) -> ClientKey {
        match req.extensions().get::<ConnectInfo<SocketAddr>>() {
            Some(ConnectInfo(addr)) => match addr.ip() {
                IpAddr::V4(ip) => ClientKey::Ip(ip.into()),
                IpAddr::V6(ip) => {
                    let prefix = Ipv6Addr::from_bits((ip.to_bits() >> 64) << 64);
                    ClientKey::Ip(prefix.into())
                }
            },
            None => ClientKey::Local,
        }
    }

    /// Keeps the check, verification and outcome ordered for a key while leaving the table
    /// unlocked during verification.
    pub(super) async fn lock_client(&self, key: &ClientKey) -> OwnedMutexGuard<()> {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let index = (hasher.finish() % VERIFICATION_LOCKS as u64) as usize;
        self.verification[index].clone().lock_owned().await
    }

    /// Returns the remaining lockout without recording another failure.
    pub fn check(&self, key: &ClientKey, now: Instant) -> Result<(), Duration> {
        let entries = self.entries.lock().unwrap();
        if let Some(entry) = entries.get(key).filter(|entry| !entry.expired(now)) {
            let remaining = entry
                .delay()
                .saturating_sub(now.duration_since(entry.last_failure));
            if !remaining.is_zero() {
                return Err(remaining);
            }
        }
        Ok(())
    }

    pub fn failed(&self, key: &ClientKey, now: Instant) {
        let mut entries = self.entries.lock().unwrap();
        if entries.len() == MAX_KEYS && !entries.contains_key(key) {
            entries.retain(|_, entry| !entry.expired(now));
            if entries.len() == MAX_KEYS
                && let Some(oldest) = entries
                    .iter()
                    .min_by_key(|(_, entry)| entry.last_failure)
                    .map(|(key, _)| *key)
            {
                entries.remove(&oldest);
            }
        }

        let entry = entries.entry(*key).or_insert(Entry {
            last_failure: now,
            failures: 0,
        });
        if entry.expired(now) {
            entry.failures = 0;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last_failure = now;
    }

    pub fn succeeded(&self, key: &ClientKey) {
        self.entries.lock().unwrap().remove(key);
    }

    /// Whether no client has a failure on record.
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.lock().unwrap().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_attempts_then_exponential_lockout() {
        let throttle = Throttle::new();
        let key = ClientKey::Local;
        let mut now = Instant::now();
        for _ in 0..9 {
            assert_eq!(throttle.check(&key, now), Ok(()));
            throttle.failed(&key, now);
        }
        for seconds in [1, 2, 4, 8, 16, 32, 64, 128, 256, 300, 300] {
            let delay = Duration::from_secs(seconds);
            assert_eq!(throttle.check(&key, now), Ok(()));
            throttle.failed(&key, now);
            assert_eq!(throttle.check(&key, now), Err(delay));
            let half = delay / 2;
            assert_eq!(throttle.check(&key, now + half), Err(delay - half));
            now += delay;
        }
    }

    #[test]
    fn success_resets_the_failure_count() {
        let throttle = Throttle::new();
        let key = ClientKey::Local;
        let now = Instant::now();
        for _ in 0..9 {
            throttle.failed(&key, now);
        }
        throttle.succeeded(&key);
        throttle.failed(&key, now);
        assert_eq!(throttle.check(&key, now), Ok(()));
    }

    #[test]
    fn keys_use_only_the_transport_address() {
        let mut req = Request::default();
        req.headers_mut()
            .insert("x-forwarded-for", "192.0.2.100".parse().unwrap());
        assert_eq!(Throttle::key_of(&req), ClientKey::Local);

        for (address, expected) in [
            ("192.0.2.1:1010", "192.0.2.1"),
            ("192.0.2.1:2020", "192.0.2.1"),
            ("[2001:db8:1:2::123]:1010", "2001:db8:1:2::"),
            ("[2001:db8:1:2:ffff::456]:2020", "2001:db8:1:2::"),
            ("[2001:db8:1:3::123]:1010", "2001:db8:1:3::"),
        ] {
            req.extensions_mut()
                .insert(ConnectInfo(address.parse::<SocketAddr>().unwrap()));
            assert_eq!(
                Throttle::key_of(&req),
                ClientKey::Ip(expected.parse().unwrap())
            );
        }
    }

    #[test]
    fn expiry_is_measured_from_the_last_failure() {
        let throttle = Throttle::new();
        let key = ClientKey::Local;
        let now = Instant::now();
        let last_failure = now + ENTRY_TTL / 2;
        for _ in 0..9 {
            throttle.failed(&key, now);
        }
        throttle.failed(&key, last_failure);
        assert!(!throttle.entries.lock().unwrap()[&key].expired(now + ENTRY_TTL));

        let expired = last_failure + ENTRY_TTL;
        assert_eq!(throttle.check(&key, expired), Ok(()));
        throttle.failed(&key, expired);
        assert_eq!(throttle.check(&key, expired), Ok(()));
        assert_eq!(throttle.entries.lock().unwrap()[&key].failures, 1);
    }

    #[test]
    fn capacity_prunes_expired_entries_before_evicting_the_oldest() {
        let throttle = Throttle::new();
        let ip = |n: usize| ClientKey::Ip(std::net::Ipv4Addr::from_bits(n as u32).into());
        let start = Instant::now();
        let step = Duration::from_millis(1);
        throttle.failed(&ip(0), start);
        throttle.failed(&ip(1), start);
        throttle.failed(&ip(2), start + step);
        for n in 3..MAX_KEYS {
            throttle.failed(&ip(n), start + step * 2);
        }

        let now = start + ENTRY_TTL;
        throttle.failed(&ip(MAX_KEYS), now);
        {
            let entries = throttle.entries.lock().unwrap();
            assert_eq!(entries.len(), MAX_KEYS - 1);
            assert!(!entries.contains_key(&ip(0)));
            assert!(!entries.contains_key(&ip(1)));
            assert!(entries.contains_key(&ip(2)));
        }
        throttle.failed(&ip(MAX_KEYS + 1), now);
        throttle.failed(&ClientKey::Local, now);
        let entries = throttle.entries.lock().unwrap();
        assert_eq!(entries.len(), MAX_KEYS);
        assert!(!entries.contains_key(&ip(2)));
        assert!(entries.contains_key(&ClientKey::Local));
    }
}
