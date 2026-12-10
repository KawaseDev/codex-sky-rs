use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const DEFAULT_POST_ACTION_SLEEP_MS: u64 = 100;

/// Monotonic post-action settling timer matching `@oai/sky`'s `ActionSettler`.
///
/// Calling [`defer`](Self::defer) after a desktop mutation pushes an internal
/// monotonic deadline to `max(deadline, now + post_action_sleep_ms)`.
/// Calling [`wait`](Self::wait) sleeps for any remaining duration until that
/// deadline. Setting `post_action_sleep_ms` to `0` disables settling entirely.
#[derive(Debug)]
pub struct ActionSettler {
    post_action_sleep_ms: u64,
    deadline: Mutex<Option<Instant>>,
}

impl Default for ActionSettler {
    fn default() -> Self {
        Self::new(None)
    }
}

impl ActionSettler {
    pub fn new(post_action_sleep_ms: Option<u64>) -> Self {
        Self {
            post_action_sleep_ms: post_action_sleep_ms.unwrap_or(DEFAULT_POST_ACTION_SLEEP_MS),
            deadline: Mutex::new(None),
        }
    }

    pub fn post_action_sleep_ms(&self) -> u64 {
        self.post_action_sleep_ms
    }

    /// Returns the remaining duration until the current deadline, if any.
    pub fn remaining(&self) -> Option<Duration> {
        if self.post_action_sleep_ms == 0 {
            return None;
        }
        let guard = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        (*guard).and_then(|d| d.checked_duration_since(Instant::now()))
    }

    /// Advance the settling deadline monotonically to `max(deadline, now + post_action_sleep_ms)`.
    pub fn defer(&self) {
        if self.post_action_sleep_ms == 0 {
            return;
        }
        let target = Instant::now() + Duration::from_millis(self.post_action_sleep_ms);
        let mut guard = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(match *guard {
            Some(existing) if existing > target => existing,
            _ => target,
        });
    }

    /// Sleep until the monotonic settling deadline has elapsed.
    pub async fn wait(&self) {
        if self.post_action_sleep_ms == 0 {
            return;
        }
        loop {
            let sleep_for = {
                let mut guard = self.deadline.lock().unwrap_or_else(|e| e.into_inner());
                match *guard {
                    Some(deadline) => match deadline.checked_duration_since(Instant::now()) {
                        Some(rem) if !rem.is_zero() => Some(rem),
                        _ => {
                            *guard = None;
                            None
                        }
                    },
                    None => None,
                }
            };
            match sleep_for {
                Some(dur) => tokio::time::sleep(dur).await,
                None => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_sleep_is_100ms() {
        let settler = ActionSettler::default();
        assert_eq!(settler.post_action_sleep_ms(), 100);
        assert!(settler.remaining().is_none());
    }

    #[tokio::test]
    async fn zero_disables_defer_and_wait() {
        let settler = ActionSettler::new(Some(0));
        assert_eq!(settler.post_action_sleep_ms(), 0);
        settler.defer();
        assert!(settler.remaining().is_none());
        let start = Instant::now();
        settler.wait().await;
        assert!(start.elapsed() < Duration::from_millis(20));
    }

    #[tokio::test]
    async fn wait_without_defer_is_immediate() {
        let settler = ActionSettler::new(Some(50));
        let start = Instant::now();
        settler.wait().await;
        assert!(start.elapsed() < Duration::from_millis(20));
    }

    #[tokio::test]
    async fn defer_and_wait_sleeps_until_deadline() {
        let settler = ActionSettler::new(Some(40));
        settler.defer();
        let rem1 = settler.remaining().unwrap();
        assert!(rem1 <= Duration::from_millis(40));
        let start = Instant::now();
        settler.wait().await;
        assert!(start.elapsed() >= Duration::from_millis(30));
        assert!(settler.remaining().is_none());
    }

    #[test]
    fn defer_is_monotonic() {
        let settler = ActionSettler::new(Some(50));
        settler.defer();
        let first_deadline = {
            let g = settler.deadline.lock().unwrap();
            g.unwrap()
        };
        std::thread::sleep(Duration::from_millis(5));
        settler.defer();
        let second_deadline = {
            let g = settler.deadline.lock().unwrap();
            g.unwrap()
        };
        assert!(second_deadline >= first_deadline);
    }
}
