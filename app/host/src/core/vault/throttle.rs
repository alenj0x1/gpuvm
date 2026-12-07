//! Online guessing: after each wrong password or recovery key the next attempt on that machine waits twice as long
//! (1 s, 2 s, 4 s ... up to 15 min). The count survives restarts in the service's protected data folder; a right
//! answer clears it. Offline guessing against a copied vault is slowed by Argon2id alone.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;

pub const MAX_DELAY: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Attempts {
    pub failures: u32,
    /// Seconds since 1970 of the last wrong answer.
    pub last: u64,
}

/// How long after the last wrong answer the next attempt has to wait.
pub fn delay(failures: u32) -> Duration {
    if failures == 0 {
        return Duration::ZERO;
    }
    Duration::from_secs(1u64 << (failures - 1).min(20)).min(MAX_DELAY)
}

impl Attempts {
    /// None when an attempt may be made at `now`, else how long to wait. A clock set back doesn't shorten the wait.
    pub fn wait_at(&self, now: u64) -> Option<Duration> {
        let until = self.last.saturating_add(delay(self.failures).as_secs());
        let now = now.max(self.last);
        (now < until).then(|| Duration::from_secs(until - now))
    }

    pub fn failed_at(&self, now: u64) -> Attempts {
        Attempts { failures: self.failures.saturating_add(1), last: now.max(self.last) }
    }
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The attempts file of one machine.
pub struct Throttle {
    pub file: PathBuf,
}

impl Throttle {
    pub fn new(dir: &Path, name: &str) -> Throttle {
        Throttle { file: dir.join(format!("{name}.json")) }
    }

    /// An unreadable file counts as the maximum wait from now: deleting or damaging it is not a way around the wait
    /// for anyone who can't also write the service's folder.
    pub fn load(&self) -> Attempts {
        match std::fs::read(&self.file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Attempts::default(),
            Err(_) => Attempts { failures: 21, last: now() },
            Ok(bytes) => serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| Some(Attempts { failures: v["failures"].as_u64()?.min(u32::MAX as u64) as u32, last: v["last"].as_u64()? }))
                .unwrap_or(Attempts { failures: 21, last: now() }),
        }
    }

    pub fn check(&self) -> Result<(), Duration> {
        match self.load().wait_at(now()) {
            Some(wait) => Err(wait),
            None => Ok(()),
        }
    }

    pub fn record_failure(&self) -> Result<(), String> {
        let next = self.load().failed_at(now());
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        crate::core::state::write(&self.file, &json!({ "failures": next.failures, "last": next.last }))
    }

    pub fn clear(&self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delay_doubles_up_to_fifteen_minutes() {
        assert_eq!(delay(0), Duration::ZERO);
        assert_eq!(delay(1), Duration::from_secs(1));
        assert_eq!(delay(2), Duration::from_secs(2));
        assert_eq!(delay(5), Duration::from_secs(16));
        assert_eq!(delay(10), Duration::from_secs(512));
        assert_eq!(delay(11), MAX_DELAY);
        assert_eq!(delay(u32::MAX), MAX_DELAY);
        assert!((1..30).all(|n| delay(n + 1) >= delay(n)));
    }

    #[test]
    fn each_failure_waits_longer_and_the_clock_cant_be_turned_back() {
        let a = Attempts::default();
        assert_eq!(a.wait_at(1000), None);
        let a = a.failed_at(1000);
        assert_eq!(a.wait_at(1000), Some(Duration::from_secs(1)));
        assert_eq!(a.wait_at(1001), None);
        let a = a.failed_at(1001).failed_at(1001);
        assert_eq!(a.failures, 3);
        assert_eq!(a.wait_at(1002), Some(Duration::from_secs(3)));
        assert_eq!(a.wait_at(10), Some(Duration::from_secs(4)));
        assert_eq!(a.failed_at(5).last, 1001);
    }

    #[test]
    fn file_round_trips_and_damage_means_waiting() {
        let dir = std::env::temp_dir().join(format!("gpuvm-throttle-{}", crate::win::random_hex()));
        let t = Throttle::new(&dir, "m1");
        assert_eq!(t.load(), Attempts::default());
        assert!(t.check().is_ok());
        t.record_failure().unwrap();
        let first = t.load();
        assert_eq!(first.failures, 1);
        // Read at the instant it was written: check() reads the clock, which may pass the second before it runs.
        assert_eq!(first.wait_at(first.last), Some(Duration::from_secs(1)));
        t.record_failure().unwrap();
        assert_eq!(t.load().failures, 2);
        t.clear();
        assert_eq!(t.load(), Attempts::default());
        std::fs::write(&t.file, b"{broken").unwrap();
        assert!(t.check().unwrap_err() >= Duration::from_secs(60));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
