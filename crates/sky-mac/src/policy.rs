//! App access policy, high-risk terminal warnings, embedded AppInstructions catalog,
//! URL shortening, and observed hostname extraction.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use sky_protocol::MacAppPolicyStatus;
use url::Url;

/// Exact hardcoded forbidden bundle IDs blocked by `SkyComputerUseService`.
pub const FORBIDDEN_BUNDLE_IDS: &[&str] = &[
    "com.apple.ScreenContinuity",
    "com.apple.keychainaccess",
    "com.apple.Passwords",
    "com.1password.1password",
    "com.1password.safari",
    "com.bitwarden.desktop",
    "com.dashlane.dashlanephonefinal",
    "com.lastpass.LastPass",
    "com.nordsec.nordpass",
    "me.proton.pass.electron",
    "me.proton.pass.catalyst",
    "com.apple.UserNotificationCenter",
    "com.apple.LocalAuthenticationRemoteService",
    "com.apple.SecurityAgent",
    "com.apple.LocalAuthentication.UIAgent",
];

/// Exact hardcoded high-risk terminal bundle IDs.
pub const HIGH_RISK_TERMINAL_BUNDLE_IDS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "net.kovidgoyal.kitty",
    "com.github.wez.wezterm",
    "com.mitchellh.ghostty",
    "com.raphaelamorim.rio",
    "dev.commandline.waveterm",
];

/// Exact warning subtitle displayed when authorizing high-risk terminal apps.
pub const HIGH_RISK_APP_WARNING_SUBTITLE: &str = "Allowing ChatGPT to use this app introduces new risks, including those related to prompt injection attacks, such as data theft or loss. Carefully monitor ChatGPT while it uses this app.";

/// Maximum number of deduplicated observed hostnames returned per skyshot.
pub const MAX_OBSERVED_HOSTNAMES: usize = 32;

/// Policy decision returned for a given macOS bundle identifier.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPolicyDecision {
    pub bundle_id: String,
    pub status: MacAppPolicyStatus,
    pub high_risk: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning_subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Evaluates app allow/deny/forbidden and high-risk terminal policies.
#[derive(Debug, Clone)]
pub struct AppPolicyEngine {
    allow_forbidden_targets: bool,
    denied_bundle_ids: HashSet<String>,
    allowed_bundle_ids: HashSet<String>,
}

impl Default for AppPolicyEngine {
    fn default() -> Self {
        Self::new(false)
    }
}

impl AppPolicyEngine {
    pub fn new(allow_forbidden_targets: bool) -> Self {
        Self {
            allow_forbidden_targets,
            denied_bundle_ids: HashSet::new(),
            allowed_bundle_ids: HashSet::new(),
        }
    }

    pub fn allow_forbidden_targets(&self) -> bool {
        self.allow_forbidden_targets
    }

    pub fn set_denied(&mut self, bundle_id: &str) {
        let key = bundle_id.trim().to_ascii_lowercase();
        self.allowed_bundle_ids.remove(&key);
        self.denied_bundle_ids.insert(key);
    }

    pub fn set_allowed(&mut self, bundle_id: &str) {
        let key = bundle_id.trim().to_ascii_lowercase();
        self.denied_bundle_ids.remove(&key);
        self.allowed_bundle_ids.insert(key);
    }

    pub fn is_forbidden_bundle_id(bundle_id: &str) -> bool {
        FORBIDDEN_BUNDLE_IDS
            .iter()
            .any(|id| id.eq_ignore_ascii_case(bundle_id.trim()))
    }

    pub fn is_high_risk_terminal(bundle_id: &str) -> bool {
        HIGH_RISK_TERMINAL_BUNDLE_IDS
            .iter()
            .any(|id| id.eq_ignore_ascii_case(bundle_id.trim()))
    }

    pub fn evaluate(&self, bundle_id: &str) -> AppPolicyDecision {
        let trimmed = bundle_id.trim();
        let lowered = trimmed.to_ascii_lowercase();
        let high_risk = Self::is_high_risk_terminal(trimmed);
        let warning_subtitle = high_risk.then(|| HIGH_RISK_APP_WARNING_SUBTITLE.to_string());

        if Self::is_forbidden_bundle_id(trimmed) && !self.allow_forbidden_targets {
            return AppPolicyDecision {
                bundle_id: trimmed.to_string(),
                status: MacAppPolicyStatus::Forbidden,
                high_risk,
                warning_subtitle,
                reason: Some(format!(
                    "Application '{trimmed}' is forbidden from Computer Use automation"
                )),
            };
        }

        if self.denied_bundle_ids.contains(&lowered) {
            return AppPolicyDecision {
                bundle_id: trimmed.to_string(),
                status: MacAppPolicyStatus::Denied,
                high_risk,
                warning_subtitle,
                reason: Some(format!(
                    "Application '{trimmed}' has been denied by the user"
                )),
            };
        }

        AppPolicyDecision {
            bundle_id: trimmed.to_string(),
            status: MacAppPolicyStatus::Allowed,
            high_risk,
            warning_subtitle,
            reason: None,
        }
    }
}

/// Embedded real `AppInstructions/*.md` catalog mapped to exact macOS bundle IDs.
#[derive(Debug, Clone)]
pub struct AppInstructionCatalog {
    by_bundle_id: HashMap<&'static str, &'static str>,
}

const APP_INSTRUCTION_APPLE_MUSIC: &str =
    include_str!("../assets/AppInstructions/AppleMusic.md");
const APP_INSTRUCTION_CLOCK: &str = include_str!("../assets/AppInstructions/Clock.md");
const APP_INSTRUCTION_IPHONE_MIRRORING: &str =
    include_str!("../assets/AppInstructions/iPhone Mirroring.md");
const APP_INSTRUCTION_NOTION: &str = include_str!("../assets/AppInstructions/Notion.md");
const APP_INSTRUCTION_NUMBERS: &str = include_str!("../assets/AppInstructions/Numbers.md");
const APP_INSTRUCTION_SLACK: &str = include_str!("../assets/AppInstructions/Slack.md");
const APP_INSTRUCTION_SPOTIFY: &str = include_str!("../assets/AppInstructions/Spotify.md");

const EMBEDDED_APP_INSTRUCTIONS: &[(&str, &str)] = &[
    ("com.apple.Music", APP_INSTRUCTION_APPLE_MUSIC),
    ("com.apple.clock", APP_INSTRUCTION_CLOCK),
    ("com.apple.ScreenContinuity", APP_INSTRUCTION_IPHONE_MIRRORING),
    ("notion.id", APP_INSTRUCTION_NOTION),
    ("com.apple.iWork.Numbers", APP_INSTRUCTION_NUMBERS),
    ("com.tinyspeck.slackmacgap", APP_INSTRUCTION_SLACK),
    ("com.spotify.client", APP_INSTRUCTION_SPOTIFY),
];

impl Default for AppInstructionCatalog {
    fn default() -> Self {
        Self::new()
    }
}

impl AppInstructionCatalog {
    pub fn new() -> Self {
        let mut by_bundle_id = HashMap::with_capacity(EMBEDDED_APP_INSTRUCTIONS.len());
        for &(bundle_id, markdown) in EMBEDDED_APP_INSTRUCTIONS {
            by_bundle_id.insert(bundle_id, markdown);
        }
        Self { by_bundle_id }
    }

    /// Look up embedded markdown instructions for a bundle ID (case-insensitive).
    pub fn get(&self, bundle_id: &str) -> Option<&'static str> {
        let trimmed = bundle_id.trim();
        if let Some(&md) = self.by_bundle_id.get(trimmed) {
            return Some(md);
        }
        EMBEDDED_APP_INSTRUCTIONS
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(trimmed))
            .map(|(_, md)| *md)
    }

    /// Return all 7 `(bundle_id, markdown)` pairs.
    pub fn entries(&self) -> &'static [(&'static str, &'static str)] {
        EMBEDDED_APP_INSTRUCTIONS
    }
}

/// Ensures each app's instruction markdown is delivered at most once per session.
#[derive(Debug, Default, Clone)]
pub struct AppInstructionDeliveryState {
    delivered: HashSet<(String, String)>,
}

impl AppInstructionDeliveryState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns instructions on first call for `(session_id, bundle_id)`, and `None` thereafter.
    pub fn take_for_session(
        &mut self,
        catalog: &AppInstructionCatalog,
        session_id: &str,
        bundle_id: &str,
    ) -> Option<&'static str> {
        let instructions = catalog.get(bundle_id)?;
        let key = (
            session_id.trim().to_string(),
            bundle_id.trim().to_ascii_lowercase(),
        );
        if self.delivered.insert(key) {
            Some(instructions)
        } else {
            None
        }
    }

    pub fn has_delivered(&self, session_id: &str, bundle_id: &str) -> bool {
        self.delivered.contains(&(
            session_id.trim().to_string(),
            bundle_id.trim().to_ascii_lowercase(),
        ))
    }

    pub fn reset_session(&mut self, session_id: &str) {
        let target = session_id.trim();
        self.delivered.retain(|(sess, _)| sess != target);
    }

    pub fn clear(&mut self) {
        self.delivered.clear();
    }
}

/// Shortens verbose URLs in accessibility trees while preserving scheme, host, and key path.
#[derive(Debug, Clone)]
pub struct UrlShortener {
    max_len: usize,
}

impl Default for UrlShortener {
    fn default() -> Self {
        Self { max_len: 96 }
    }
}

impl UrlShortener {
    pub fn new(max_len: usize) -> Self {
        Self {
            max_len: max_len.max(16),
        }
    }

    /// Shorten a URL string cleanly (strip tracking query params, drop default ports, truncate long tails).
    pub fn shorten(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.len() <= self.max_len {
            if let Ok(mut parsed) = Url::parse(trimmed) {
                self.strip_tracking_params(&mut parsed);
                return parsed.to_string();
            }
            return trimmed.to_string();
        }

        if let Ok(mut parsed) = Url::parse(trimmed) {
            self.strip_tracking_params(&mut parsed);
            let cleaned = parsed.to_string();
            if cleaned.len() <= self.max_len {
                return cleaned;
            }
            // Drop query & fragment if still too long
            parsed.set_query(None);
            parsed.set_fragment(None);
            let no_query = parsed.to_string();
            if no_query.len() <= self.max_len {
                return format!("{no_query}...");
            }
            return truncate_chars(&no_query, self.max_len);
        }

        truncate_chars(trimmed, self.max_len)
    }

    fn strip_tracking_params(&self, parsed: &mut Url) {
        let kept: Vec<(String, String)> = parsed
            .query_pairs()
            .filter(|(k, _)| {
                let lower = k.to_ascii_lowercase();
                !lower.starts_with("utm_")
                    && lower != "fbclid"
                    && lower != "gclid"
                    && lower != "mc_cid"
                    && lower != "mc_eid"
                    && lower != "si"
            })
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();

        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            let mut pairs = parsed.query_pairs_mut();
            pairs.clear();
            for (k, v) in kept {
                pairs.append_pair(&k, &v);
            }
        }
    }
}

fn truncate_chars(s: &str, max_len: usize) -> String {
    let keep = max_len.saturating_sub(3);
    let mut out = String::with_capacity(max_len);
    for (idx, ch) in s.chars().enumerate() {
        if idx >= keep {
            break;
        }
        out.push(ch);
    }
    out.push_str("...");
    out
}

/// Validate a hostname according to RFC 1035 / RFC 1123 rules.
pub fn is_valid_rfc_hostname(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() == 1 && !host.eq_ignore_ascii_case("localhost") {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return false;
        }
    }
    // Reject purely numeric TLDs (unless it is a valid IPv4 address).
    if let Some(tld) = labels.last() {
        if tld.bytes().all(|b| b.is_ascii_digit()) {
            return host.parse::<std::net::Ipv4Addr>().is_ok();
        }
    }
    true
}

/// Extract deduplicated RFC-valid hostnames from arbitrary text/URLs, capped at 32 entries.
pub fn extract_observed_hostnames(texts: &[&str]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut result = Vec::new();

    for text in texts {
        if result.len() >= MAX_OBSERVED_HOSTNAMES {
            break;
        }
        for token in text.split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    '"' | '\'' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';'
                )
        }) {
            if result.len() >= MAX_OBSERVED_HOSTNAMES {
                break;
            }
            let candidate = token.trim_matches(|c: char| matches!(c, '.' | ':' | '!' | '?'));
            if candidate.is_empty() || !candidate.contains("://") {
                continue;
            }
            let Ok(parsed) = Url::parse(candidate) else {
                continue;
            };
            if !matches!(parsed.scheme(), "http" | "https" | "ws" | "wss") {
                continue;
            }
            let Some(host_str) = parsed.host_str() else {
                continue;
            };
            let normalized = host_str.trim_end_matches('.').to_ascii_lowercase();
            if is_valid_rfc_hostname(&normalized) && seen.insert(normalized.clone()) {
                result.push(normalized);
            }
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forbidden_and_high_risk_policy_evaluation() {
        let engine = AppPolicyEngine::new(false);

        for &bundle_id in FORBIDDEN_BUNDLE_IDS {
            let decision = engine.evaluate(bundle_id);
            assert_eq!(decision.status, MacAppPolicyStatus::Forbidden);
        }

        for &bundle_id in HIGH_RISK_TERMINAL_BUNDLE_IDS {
            let decision = engine.evaluate(bundle_id);
            assert_eq!(decision.status, MacAppPolicyStatus::Allowed);
            assert!(decision.high_risk);
            assert_eq!(
                decision.warning_subtitle.as_deref(),
                Some(HIGH_RISK_APP_WARNING_SUBTITLE)
            );
        }

        let safari = engine.evaluate("com.apple.Safari");
        assert_eq!(safari.status, MacAppPolicyStatus::Allowed);
        assert!(!safari.high_risk);
        assert!(safari.warning_subtitle.is_none());

        let override_engine = AppPolicyEngine::new(true);
        let overridden = override_engine.evaluate("com.apple.Passwords");
        assert_eq!(overridden.status, MacAppPolicyStatus::Allowed);
    }

    #[test]
    fn embeds_all_seven_app_instructions_with_once_per_session_delivery() {
        let catalog = AppInstructionCatalog::new();
        assert_eq!(catalog.entries().len(), 7);

        let expected = [
            "com.apple.Music",
            "com.apple.clock",
            "com.apple.ScreenContinuity",
            "notion.id",
            "com.apple.iWork.Numbers",
            "com.tinyspeck.slackmacgap",
            "com.spotify.client",
        ];

        let mut delivery = AppInstructionDeliveryState::new();
        for bundle_id in expected {
            let first = delivery.take_for_session(&catalog, "sess-1", bundle_id);
            assert!(
                first.is_some_and(|md| !md.trim().is_empty()),
                "missing embedded instructions for {bundle_id}"
            );
            let second = delivery.take_for_session(&catalog, "sess-1", bundle_id);
            assert!(
                second.is_none(),
                "expected one-time delivery for {bundle_id}"
            );

            // Different session receives it again once
            let other_session = delivery.take_for_session(&catalog, "sess-2", bundle_id);
            assert!(other_session.is_some());
        }
    }

    #[test]
    fn extracts_deduped_rfc_hostnames_capped_at_32() {
        let mut urls = Vec::new();
        for i in 0..40 {
            urls.push(format!("https://Host-{i}.Example.com/path?a=1"));
        }
        urls.push("https://host-0.example.com/duplicate".to_string());
        urls.push("https://-bad.example.com/nope".to_string());
        urls.push("file:///Users/test/a.txt".to_string());

        let refs: Vec<&str> = urls.iter().map(String::as_str).collect();
        let hosts = extract_observed_hostnames(&refs);
        assert_eq!(hosts.len(), MAX_OBSERVED_HOSTNAMES);
        assert_eq!(hosts[0], "host-0.example.com");
        assert_eq!(hosts[31], "host-31.example.com");
    }

    #[test]
    fn url_shortener_strips_tracking_and_truncates() {
        let shortener = UrlShortener::new(48);
        let cleaned = shortener
            .shorten("https://open.spotify.com/track/123?si=abcdef&utm_source=copy");
        assert_eq!(cleaned, "https://open.spotify.com/track/123");

        let long = shortener.shorten(
            "https://example.com/very/long/path/segment/one/two/three/four/five/six",
        );
        assert!(long.len() <= 48);
        assert!(long.ends_with("..."));
    }
}
