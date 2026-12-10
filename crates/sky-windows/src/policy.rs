use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sky_protocol::WindowsApprovalRequest;

/// Windows product blocklist: password managers, AV/EDR agents, terminals, and system shell hosts.
pub const BLOCKED_PASSWORD_MANAGERS: &[&str] = &[
    "1password",
    "bitwarden",
    "keepass",
    "keepassxc",
    "dashlane",
    "lastpass",
    "nordpass",
    "enpass",
    "roboform",
    "protonpass",
    "keeper",
    "passwarden",
];

pub const BLOCKED_AV_EDR: &[&str] = &[
    "msmpeng",
    "msseces",
    "securityhealthsystray",
    "securityhealthhost",
    "securityhealthservice",
    "csfalconservice",
    "csfalconcontainer",
    "sentinelagent",
    "sentinelui",
    "cb",
    "repux",
    "bdagent",
    "avp",
    "avpui",
    "ekrn",
    "egui",
    "mbam",
    "mcshield",
    "nortonsecurity",
    "sophosui",
    "avgui",
    "avastui",
    "wdagutilityaccount",
];

pub const BLOCKED_TERMINALS: &[&str] = &[
    "windowsterminal",
    "wt",
    "cmd",
    "powershell",
    "pwsh",
    "conhost",
    "openconsole",
    "alacritty",
    "wezterm-gui",
    "mintty",
    "git-bash",
    "putty",
    "kitty",
    "hyper",
    "tabby",
];

pub const BLOCKED_SHELL_HOSTS: &[&str] = &[
    "startmenuexperiencehost",
    "shellexperiencehost",
    "searchhost",
    "lockapp",
    "textinputhost",
    "consent",
    "winlogon",
    "logonui",
    "credentialuibroker",
    "lsass",
];

/// High-risk applications that disallow persistent approval when prompted.
pub const HIGH_RISK_APPS: &[&str] = &[
    "regedit",
    "mmc",
    "taskmgr",
    "secpol",
    "gpedit",
    "diskmgmt",
    "control",
    "systemsettings",
];

/// Normalize a Windows app identifier, executable name, or full path into a lowercase stem
/// (e.g. `C:\Windows\System32\Consent.exe` -> `consent`).
pub fn normalize_app_key(app: &str) -> String {
    let trimmed = app.trim();
    let basename = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    let lower = basename.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_string()
}

/// Produce a human-readable display name from a Windows app identifier.
pub fn display_name_for_app(app: &str) -> String {
    let trimmed = app.trim();
    let basename = trimmed
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(trimmed)
        .trim();
    let stem = basename
        .strip_suffix(".exe")
        .or_else(|| basename.strip_suffix(".EXE"))
        .unwrap_or(basename);
    if stem.is_empty() {
        "Unknown Application".to_string()
    } else {
        let mut chars = stem.chars();
        match chars.next() {
            Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
            None => "Unknown Application".to_string(),
        }
    }
}

/// Check whether an app matches the Windows product blocklist.
pub fn blocked_app_category(app: &str) -> Option<&'static str> {
    let key = normalize_app_key(app);
    if BLOCKED_SHELL_HOSTS.contains(&key.as_str()) {
        return Some("windows_shell_host");
    }
    if BLOCKED_PASSWORD_MANAGERS.contains(&key.as_str()) {
        return Some("password_manager");
    }
    if BLOCKED_AV_EDR.contains(&key.as_str()) {
        return Some("antivirus_edr");
    }
    if BLOCKED_TERMINALS.contains(&key.as_str()) {
        return Some("terminal");
    }
    None
}

pub fn is_blocked_app(app: &str) -> bool {
    blocked_app_category(app).is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppPolicyDecision {
    Allowed,
    Blocked { category: &'static str, reason: String },
    ApprovalRequired(WindowsApprovalRequest),
}

/// Session-scoped policy engine handling blocklist enforcement and `x-oai-cua-approved-app` approvals.
#[derive(Debug, Clone, Default)]
pub struct AppPolicyEngine {
    approved_apps: HashSet<String>,
    require_approval: bool,
}

impl AppPolicyEngine {
    pub fn new(require_approval: bool) -> Self {
        Self {
            approved_apps: HashSet::new(),
            require_approval,
        }
    }

    pub fn set_require_approval(&mut self, require: bool) {
        self.require_approval = require;
    }

    pub fn approve_app(&mut self, app: &str) {
        let key = normalize_app_key(app);
        if !key.is_empty() {
            self.approved_apps.insert(key);
        }
    }

    pub fn is_approved(&self, app: &str) -> bool {
        self.approved_apps.contains(&normalize_app_key(app))
    }

    pub fn clear_approvals(&mut self) {
        self.approved_apps.clear();
    }

    /// Evaluate whether an app may be accessed, honoring `meta["x-oai-cua-approved-app"]`.
    pub fn check_app(&mut self, app: &str, approved_meta_app: Option<&str>) -> AppPolicyDecision {
        if let Some(category) = blocked_app_category(app) {
            return AppPolicyDecision::Blocked {
                category,
                reason: format!("Application '{app}' is blocked by Windows Computer Use policy ({category})."),
            };
        }

        let key = normalize_app_key(app);

        if let Some(approved) = approved_meta_app {
            if normalize_app_key(approved) == key && !key.is_empty() {
                self.approved_apps.insert(key);
                return AppPolicyDecision::Allowed;
            }
        }

        if !self.require_approval || self.approved_apps.contains(&key) {
            return AppPolicyDecision::Allowed;
        }

        let is_high_risk = HIGH_RISK_APPS.contains(&key.as_str());
        let risk_level = if is_high_risk { "high" } else { "standard" };
        AppPolicyDecision::ApprovalRequired(WindowsApprovalRequest {
            app: app.to_string(),
            display_name: display_name_for_app(app),
            risk_level: Some(risk_level.to_string()),
            allow_persistent_approval: !is_high_risk,
        })
    }
}

/// Decode a ROT13-encoded string (used by Windows `UserAssist` registry keys).
pub fn rot13_decode(input: &str) -> String {
    input
        .chars()
        .map(|c| match c {
            'a'..='m' | 'A'..='M' => ((c as u8) + 13) as char,
            'n'..='z' | 'N'..='Z' => ((c as u8) - 13) as char,
            other => other,
        })
        .collect()
}

/// Number of 100-nanosecond intervals between 1601-01-01T00:00:00Z and 1970-01-01T00:00:00Z.
const FILETIME_UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
const TICKS_PER_SECOND: u64 = 10_000_000;

/// Convert a Windows `FILETIME` (100ns ticks since 1601-01-01 UTC) to an ISO 8601 UTC timestamp.
///
/// Returns `None` for zero or pre-Unix-epoch timestamps (`< 1970-01-01T00:00:00Z`).
pub fn filetime_to_iso8601(filetime: u64) -> Option<String> {
    if filetime == 0 || filetime < FILETIME_UNIX_EPOCH_TICKS {
        return None;
    }

    let unix_ticks = filetime - FILETIME_UNIX_EPOCH_TICKS;
    let total_secs = unix_ticks / TICKS_PER_SECOND;
    let rem_ticks = unix_ticks % TICKS_PER_SECOND;
    let millis = rem_ticks / 10_000;

    let days = (total_secs / 86_400) as i64;
    let secs_of_day = total_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let (year, month, day) = civil_from_days(days);
    if year < 1970 || year > 9999 {
        return None;
    }

    if millis == 0 {
        Some(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z"
        ))
    } else {
        Some(format!(
            "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
        ))
    }
}

/// Howard Hinnant's civil-from-days algorithm converting days since 1970-01-01 to `(year, month, day)`.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

/// Decoded Windows `UserAssist` registry app usage history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserAssistEntry {
    pub decoded_path: String,
    pub run_count: u32,
    pub focus_count: u32,
    pub focus_time_ms: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_executed_at: Option<String>,
}

/// Parse a Windows 7+ 72-byte `UserAssist` `Count` registry binary value.
pub fn parse_user_assist_entry(encoded_name: &str, data: &[u8]) -> Option<UserAssistEntry> {
    if data.len() < 68 {
        return None;
    }
    let decoded_path = rot13_decode(encoded_name);
    let run_count = u32::from_le_bytes(data[4..8].try_into().ok()?);
    let focus_count = u32::from_le_bytes(data[8..12].try_into().ok()?);
    let focus_time_ms = u32::from_le_bytes(data[12..16].try_into().ok()?);
    let filetime = u64::from_le_bytes(data[60..68].try_into().ok()?);
    let last_executed_at = filetime_to_iso8601(filetime);
    Some(UserAssistEntry {
        decoded_path,
        run_count,
        focus_count,
        focus_time_ms,
        last_executed_at,
    })
}
