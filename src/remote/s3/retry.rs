use std::hash::{BuildHasher, Hasher, RandomState};
use std::thread;
use std::time::{Duration, Instant};

const ATTEMPTS: u32 = 8;
const FIRST: Duration = Duration::from_millis(500);
const LONGEST: Duration = Duration::from_secs(10);
const TOTAL: Duration = Duration::from_secs(30);
/// How long one request may take, all attempts and waits included. It is long enough to send
/// the largest object over a slow link, and it is what a request was allowed before retries.
const DEADLINE: Duration = Duration::from_secs(600);

/// Exponential backoff with full jitter: the wait before attempt n+1 is drawn from zero up to
/// `FIRST * 2^(n-1)`, capped at `LONGEST`, so clients that failed together do not come back
/// together. One request makes at most `ATTEMPTS` attempts, sleeps at most `TOTAL` in all, and
/// ends by `DEADLINE` after it started.
pub(super) struct Backoff {
    attempts: u32,
    waited: Duration,
    deadline: Instant,
}

impl Backoff {
    pub(super) fn new() -> Backoff {
        Backoff {
            attempts: 1,
            waited: Duration::ZERO,
            deadline: Instant::now() + DEADLINE,
        }
    }

    pub(super) fn attempts(&self) -> u32 {
        self.attempts
    }

    /// The time the next attempt may take.
    pub(super) fn left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Sleeps before another attempt, or returns false when the request has used up its
    /// attempts or its time.
    pub(super) fn wait(&mut self) -> bool {
        let Some(pause) = pause(self.attempts, self.waited, random()) else {
            return false;
        };
        if pause >= self.left() {
            return false;
        }
        thread::sleep(pause);
        self.attempts += 1;
        self.waited += pause;
        true
    }
}

fn pause(attempts: u32, waited: Duration, fraction: f64) -> Option<Duration> {
    if attempts >= ATTEMPTS || waited >= TOTAL {
        return None;
    }
    let ceiling = FIRST.saturating_mul(1 << (attempts - 1)).min(LONGEST);
    Some(ceiling.mul_f64(fraction).min(TOTAL - waited))
}

/// A number in [0, 1) that differs between calls, threads and processes.
fn random() -> f64 {
    let bits = RandomState::new().build_hasher().finish() >> 11;
    bits as f64 / (1u64 << 53) as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_grow_and_stay_within_both_caps() {
        assert_eq!(pause(1, Duration::ZERO, 0.5), Some(FIRST / 2));
        assert_eq!(pause(2, Duration::ZERO, 0.5), Some(FIRST));
        let (mut attempts, mut waited) = (1, Duration::ZERO);
        while let Some(wait) = pause(attempts, waited, 0.999) {
            assert!(wait <= LONGEST);
            attempts += 1;
            waited += wait;
        }
        assert!(attempts <= ATTEMPTS);
        assert!(waited <= TOTAL);
        assert!(waited > TOTAL / 2);
    }

    #[test]
    fn no_attempt_starts_after_the_deadline() {
        let mut backoff = Backoff::new();
        backoff.deadline = Instant::now();
        assert_eq!(backoff.left(), Duration::ZERO);
        assert!(!backoff.wait());
        assert_eq!(backoff.attempts(), 1);
    }

    #[test]
    fn jitter_covers_the_interval() {
        let draws: Vec<f64> = (0..2000).map(|_| random()).collect();
        assert!(draws.iter().all(|f| (0.0..1.0).contains(f)));
        assert!(draws.iter().any(|f| *f < 0.1));
        assert!(draws.iter().any(|f| *f > 0.9));
    }
}
