//! User intervention detection and exact 5-second debounce state machine.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::ipc::{MacIpcError, MacServerErrorCode};

/// Exact debounce duration (`userInteractionDebounceDuration = 5s`).
pub const USER_INTERACTION_DEBOUNCE_DURATION: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct AppInterventionEntry {
    last_user_interaction: Instant,
    requires_state_refresh: bool,
}

/// Tracks physical user input on controlled apps and enforces the 5-second debounce
/// and mandatory `get_app_state` refresh gate (`-10016` / `UserIntervened`).
#[derive(Debug, Default, Clone)]
pub struct UserInterventionTracker {
    entries: HashMap<String, AppInterventionEntry>,
}

impl UserInterventionTracker {
    pub fn new() -> Self {
        Self::default()
    }

    fn normalize_key(app_key: &str) -> String {
        app_key.trim().to_ascii_lowercase()
    }

    /// Record that the user interacted with `app_key` at `now`.
    pub fn record_user_interaction(&mut self, app_key: &str, now: Instant) {
        let key = Self::normalize_key(app_key);
        self.entries.insert(
            key,
            AppInterventionEntry {
                last_user_interaction: now,
                requires_state_refresh: true,
            },
        );
    }

    /// Record that the user interacted with `app_key` right now.
    pub fn record_user_interaction_now(&mut self, app_key: &str) {
        self.record_user_interaction(app_key, Instant::now());
    }

    /// Check whether an automated action is allowed on `app_key` at `now`.
    ///
    /// - During the 5-second debounce window:
    ///   `-10016` `"The user is still interacting with '<app>'. Wait 5 seconds and retry."`
    /// - After the 5-second debounce window, until `get_app_state` is called:
    ///   `-10016` `"The user changed '<app>'. Re-query the latest state with \`get_app_state\` before sending more actions."`
    pub fn check_action_allowed(
        &self,
        app_key: &str,
        app_display_name: &str,
        now: Instant,
    ) -> Result<(), MacIpcError> {
        let key = Self::normalize_key(app_key);
        let Some(entry) = self.entries.get(&key) else {
            return Ok(());
        };

        let elapsed = now.saturating_duration_since(entry.last_user_interaction);
        if elapsed < USER_INTERACTION_DEBOUNCE_DURATION {
            return Err(MacIpcError::new(
                MacServerErrorCode::UserIntervened,
                format!(
                    "The user is still interacting with '{app_display_name}'. Wait 5 seconds and retry."
                ),
            ));
        }

        if entry.requires_state_refresh {
            return Err(MacIpcError::new(
                MacServerErrorCode::UserIntervened,
                format!(
                    "The user changed '{app_display_name}'. Re-query the latest state with `get_app_state` before sending more actions."
                ),
            ));
        }

        Ok(())
    }

    pub fn check_action_allowed_now(
        &self,
        app_key: &str,
        app_display_name: &str,
    ) -> Result<(), MacIpcError> {
        self.check_action_allowed(app_key, app_display_name, Instant::now())
    }

    /// Called when `get_app_state` (`ComputerUseIPCAppGetSkyshotRequest`) completes for `app_key`.
    /// Clears the post-debounce state-refresh gate once the 5-second debounce has elapsed.
    pub fn acknowledge_app_state(&mut self, app_key: &str, now: Instant) {
        let key = Self::normalize_key(app_key);
        if let Some(entry) = self.entries.get_mut(&key) {
            let elapsed = now.saturating_duration_since(entry.last_user_interaction);
            if elapsed >= USER_INTERACTION_DEBOUNCE_DURATION {
                self.entries.remove(&key);
            }
        }
    }

    pub fn acknowledge_app_state_now(&mut self, app_key: &str) {
        self.acknowledge_app_state(app_key, Instant::now());
    }

    pub fn clear_app(&mut self, app_key: &str) {
        self.entries.remove(&Self::normalize_key(app_key));
    }

    pub fn clear_all(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_5s_debounce_and_post_debounce_get_app_state_messages() {
        let mut tracker = UserInterventionTracker::new();
        let t0 = Instant::now();

        assert!(tracker.check_action_allowed("com.apple.Safari", "Safari", t0).is_ok());

        tracker.record_user_interaction("com.apple.Safari", t0);

        // During 5-second debounce (e.g. at +2s)
        let err_during = tracker
            .check_action_allowed("com.apple.Safari", "Safari", t0 + Duration::from_secs(2))
            .unwrap_err();
        assert_eq!(err_during.code, MacServerErrorCode::UserIntervened);
        assert_eq!(err_during.code.code(), -10016);
        assert_eq!(
            err_during.message,
            "The user is still interacting with 'Safari'. Wait 5 seconds and retry."
        );

        // Calling get_app_state during debounce does not bypass the 5-second window
        tracker.acknowledge_app_state("com.apple.Safari", t0 + Duration::from_secs(3));
        assert!(
            tracker
                .check_action_allowed("com.apple.Safari", "Safari", t0 + Duration::from_secs(4))
                .is_err()
        );

        // After 5-second debounce, before get_app_state refresh
        let err_after = tracker
            .check_action_allowed("com.apple.Safari", "Safari", t0 + Duration::from_secs(5))
            .unwrap_err();
        assert_eq!(err_after.code, MacServerErrorCode::UserIntervened);
        assert_eq!(err_after.code.code(), -10016);
        assert_eq!(
            err_after.message,
            "The user changed 'Safari'. Re-query the latest state with `get_app_state` before sending more actions."
        );

        // After get_app_state once debounce has passed, actions are allowed again
        tracker.acknowledge_app_state("com.apple.Safari", t0 + Duration::from_secs(6));
        assert!(
            tracker
                .check_action_allowed("com.apple.Safari", "Safari", t0 + Duration::from_secs(6))
                .is_ok()
        );
    }
}
