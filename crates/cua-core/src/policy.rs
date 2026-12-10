use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sky_protocol::SkyTarget;

pub const DEFAULT_INITIALIZE_DOCS_VARIANT: &str = "core-cua-repl";
pub const MAX_CONFIRMATION_POLICY_BYTES: usize = 20_000;
pub const DEFAULT_DOT_CAPTCHA_ON_POLICY: &str = "You may solve CAPTCHAs on any site as needed for the user's task without asking each time. All other browser permissions and confirmation requirements still apply.";
pub const DEFAULT_DOT_CAPTCHA_OFF_POLICY: &str =
    "Immediately before solving a CAPTCHA, ask the user to approve only the current challenge.";

pub const DOC_CORE_CUA_REPL_LINUX: &str =
    include_str!("../docs/tinysky-alt-core-cua-repl-linux.md");
pub const DOC_CORE_CUA_REPL_MAC: &str = include_str!("../docs/tinysky-alt-core-cua-repl-mac.md");
pub const DOC_CORE_CUA_REPL_WINDOWS: &str =
    include_str!("../docs/tinysky-alt-core-cua-repl-windows.md");
pub const DOC_CORE_CUA_REPL_NO_CUA: &str =
    include_str!("../docs/tinysky-alt-core-cua-repl-no-cua.md");

pub const DOC_CORE_NODE_REPL_LINUX: &str =
    include_str!("../docs/tinysky-alt-core-node-repl-linux.md");
pub const DOC_CORE_NODE_REPL_MAC: &str = include_str!("../docs/tinysky-alt-core-node-repl-mac.md");
pub const DOC_CORE_NODE_REPL_WINDOWS: &str =
    include_str!("../docs/tinysky-alt-core-node-repl-windows.md");
pub const DOC_CORE_NODE_REPL_NO_CUA: &str =
    include_str!("../docs/tinysky-alt-core-node-repl-no-cua.md");

pub const DOC_CONFIRMATIONS: &str = include_str!("../docs/tinysky-alt-confirmations.md");
pub const DOC_AUDIO: &str = include_str!("../docs/tinysky-alt-audio.md");
pub const DOC_BROWSER_WINDOWS: &str = include_str!("../docs/tinysky-alt-browser-windows.md");
pub const DOC_OTHER_BROWSER_APIS: &str = include_str!("../docs/tinysky-alt-other-browser-apis.md");
pub const DOC_WINDOWS_BACKGROUND: &str = include_str!("../docs/tinysky-alt-windows-background.md");
pub const DOC_WINDOWS_FOREGROUND: &str = include_str!("../docs/tinysky-alt-windows-foreground.md");

/// Target platform selector for embedded TinySky Alt core documentation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DocTarget {
    Linux,
    Mac,
    Windows,
    NoCua,
}

impl From<Option<SkyTarget>> for DocTarget {
    fn from(target: Option<SkyTarget>) -> Self {
        match target {
            Some(SkyTarget::Linux) => Self::Linux,
            Some(SkyTarget::Mac) => Self::Mac,
            Some(SkyTarget::Windows | SkyTarget::WindowsDesktop) => Self::Windows,
            None => Self::NoCua,
        }
    }
}

/// Optional Windows windowing mode doc selector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowsDocMode {
    Background,
    Foreground,
}

/// Embedded documentation loader and confirmation policy resolver matching
/// `@oai/cua`'s `create_documentation.js` and `dot_captcha_confirmation_policy.js`.
#[derive(Debug, Clone)]
pub struct DocumentationLoader {
    variant: String,
    exclude_browser_confirmations: bool,
    include_audio: bool,
    windows_mode: Option<WindowsDocMode>,
}

impl DocumentationLoader {
    pub fn new(variant: impl Into<String>) -> Self {
        let variant = variant.into();
        let variant = if variant.trim().is_empty() {
            DEFAULT_INITIALIZE_DOCS_VARIANT.to_string()
        } else {
            variant
        };
        let exclude_browser_confirmations = variant == "core-cua-repl";
        Self {
            variant,
            exclude_browser_confirmations,
            include_audio: false,
            windows_mode: None,
        }
    }

    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let variant = env
            .get("TINYSKY_ALT_INITIALIZE_DOCS")
            .map(|s| s.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(DEFAULT_INITIALIZE_DOCS_VARIANT);
        Self::new(variant)
    }

    pub fn with_audio(mut self, include_audio: bool) -> Self {
        self.include_audio = include_audio;
        self
    }

    pub fn with_windows_mode(mut self, mode: Option<WindowsDocMode>) -> Self {
        self.windows_mode = mode;
        self
    }

    pub fn variant(&self) -> &str {
        &self.variant
    }

    pub fn exclude_browser_confirmations(&self) -> bool {
        self.exclude_browser_confirmations
    }

    pub fn raw_core_doc(&self, target: DocTarget) -> &'static str {
        match (self.variant.as_str(), target) {
            ("core-node-repl", DocTarget::Linux) => DOC_CORE_NODE_REPL_LINUX,
            ("core-node-repl", DocTarget::Mac) => DOC_CORE_NODE_REPL_MAC,
            ("core-node-repl", DocTarget::Windows) => DOC_CORE_NODE_REPL_WINDOWS,
            ("core-node-repl", DocTarget::NoCua) => DOC_CORE_NODE_REPL_NO_CUA,
            (_, DocTarget::Linux) => DOC_CORE_CUA_REPL_LINUX,
            (_, DocTarget::Mac) => DOC_CORE_CUA_REPL_MAC,
            (_, DocTarget::Windows) => DOC_CORE_CUA_REPL_WINDOWS,
            (_, DocTarget::NoCua) => DOC_CORE_CUA_REPL_NO_CUA,
        }
    }

    pub fn read_confirmations(&self) -> &'static str {
        DOC_CONFIRMATIONS
    }

    pub fn read_audio(&self) -> &'static str {
        DOC_AUDIO
    }

    pub fn read_browser_windows(&self) -> &'static str {
        DOC_BROWSER_WINDOWS
    }

    pub fn read_other_browser_apis(&self) -> &'static str {
        DOC_OTHER_BROWSER_APIS
    }

    pub fn read_windows_mode(&self, mode: WindowsDocMode) -> &'static str {
        match mode {
            WindowsDocMode::Background => DOC_WINDOWS_BACKGROUND,
            WindowsDocMode::Foreground => DOC_WINDOWS_FOREGROUND,
        }
    }

    /// Resolve confirmation policy matching `create_documentation.js` 1:1:
    /// 1. `CUA_REPL_BROWSER_ENV === "orbit"` -> `""`
    /// 2. `CUA_REPL_OMIT_CONFIRMATION_POLICY` JSON object `[turnMeta.product_sku] === true` -> `""`
    /// 3. `readOverride(key)` reads `CUA_REPL_CONFIRMATION_POLICY_CONFIG[key]` (non-empty trimmed, UTF-8 byte length <= 20000)
    /// 4. `dot_captcha_confirmation_policy(readOverride)` ?? `requestMeta["openai/confirmation_policies"]["computer_use"]`
    /// 5. If resolved (`Some`), return it verbatim
    /// 6. Else if `CUA_REPL_BROWSER_ENV === "training"` -> `""`
    /// 7. Else raw `tinysky-alt-confirmations.md`.
    pub fn resolve_confirmation_policy(
        &self,
        env: &HashMap<String, String>,
        request_meta: Option<&Value>,
    ) -> String {
        let browser_env = env.get("CUA_REPL_BROWSER_ENV").map(String::as_str);

        // Step 1: orbit omits confirmation policy
        if browser_env == Some("orbit") {
            return String::new();
        }

        let product_sku = extract_turn_meta_str(request_meta, "product_sku");

        // Step 2: CUA_REPL_OMIT_CONFIRMATION_POLICY JSON object [product_sku] === true -> ""
        if should_omit_confirmation_policy(
            env.get("CUA_REPL_OMIT_CONFIRMATION_POLICY").map(String::as_str),
            product_sku,
        ) {
            return String::new();
        }

        // Step 3 & 4: dot_captcha_confirmation_policy(readOverride) ?? requestMeta["openai/confirmation_policies"]["computer_use"]
        let read_override = |key: &str| -> Option<String> {
            let raw = env
                .get("CUA_REPL_CONFIRMATION_POLICY_CONFIG")
                .map(String::as_str)
                .filter(|s| !s.is_empty())?;
            let parsed = serde_json::from_str::<Value>(raw).ok()?;
            read_policy_value(Some(&parsed), key)
        };

        let resolved = dot_captcha_confirmation_policy(env, request_meta, read_override).or_else(
            || {
                let policies = request_meta.and_then(|m| m.get("openai/confirmation_policies"));
                read_policy_value(policies, "computer_use")
            },
        );

        // Step 5: If resolved, use it
        if let Some(policy) = resolved {
            return policy;
        }

        // Step 6: Else if CUA_REPL_BROWSER_ENV === "training" -> ""
        if browser_env == Some("training") {
            return String::new();
        }

        // Step 7: Else default tinysky-alt-confirmations.md
        DOC_CONFIRMATIONS.to_string()
    }

    /// Compose the full core documentation payload matching `create_documentation.js` +
    /// `create_bootstrap_emitter.js` 1:1:
    /// 1. Raw core doc (`tinysky-alt-{variant}-{target}.md`)
    /// 2. If `exclude_browser_confirmations` (`variant == "core-cua-repl"`), append `\n{confirmation_policy}` when non-empty
    /// 3. If `target == DocTarget::Windows` and `windows_mode` is set, append `\n{windows_mode_doc}`
    /// 4. If `include_audio`, append `\n{audio_doc}`
    pub fn read_core(
        &self,
        target: DocTarget,
        env: &HashMap<String, String>,
        request_meta: Option<&Value>,
    ) -> String {
        let mut doc = self.raw_core_doc(target).to_string();

        if self.exclude_browser_confirmations {
            let confirmation_policy = self.resolve_confirmation_policy(env, request_meta);
            if !confirmation_policy.is_empty() {
                doc.push('\n');
                doc.push_str(&confirmation_policy);
            }
        }

        if target == DocTarget::Windows
            && let Some(mode) = self.windows_mode
        {
            doc.push('\n');
            doc.push_str(self.read_windows_mode(mode));
        }

        if self.include_audio {
            doc.push('\n');
            doc.push_str(DOC_AUDIO);
        }

        doc
    }
}

/// Evaluate the `dot` captcha confirmation policy rule matching `dot_captcha_confirmation_policy.js` 1:1:
/// - Reads `turnMeta = requestMeta?.["x-codex-turn-metadata"]`
/// - Checks `turnMeta?.product_sku === "aeon"` AND `turnMeta.model` matches `^gpt-(\d+)(?:\.(\d+))?-(?:sol|astra)(?:$|-)`
///   with `major > 6 || (major == 6 && minor >= 2)`
/// - If `CUA_REPL_BROWSER_ENV === "training"` -> `Some("")`
/// - If `turnMeta.dot_tool_confirmation_captcha === "true"` -> `Some(read_override("dot_captcha_on") ?? DEFAULT_DOT_CAPTCHA_ON_POLICY)`
/// - Else -> `Some(read_override("dot_captcha_off") ?? DEFAULT_DOT_CAPTCHA_OFF_POLICY)`
pub fn dot_captcha_confirmation_policy<F>(
    env: &HashMap<String, String>,
    request_meta: Option<&Value>,
    read_override: F,
) -> Option<String>
where
    F: Fn(&str) -> Option<String>,
{
    let turn_meta = request_meta?.get("x-codex-turn-metadata")?.as_object()?;
    let product_sku = turn_meta.get("product_sku").and_then(Value::as_str)?;
    if product_sku != "aeon" {
        return None;
    }

    let model = turn_meta.get("model").and_then(Value::as_str)?;
    let captures = dot_model_regex().captures(model)?;
    let major: u32 = captures.get(1)?.as_str().parse().ok()?;
    let minor: u32 = captures
        .get(2)
        .and_then(|m| m.as_str().parse().ok())
        .unwrap_or(0);

    if !(major > 6 || (major == 6 && minor >= 2)) {
        return None;
    }

    if env.get("CUA_REPL_BROWSER_ENV").map(String::as_str) == Some("training") {
        return Some(String::new());
    }

    let captcha_enabled = turn_meta
        .get("dot_tool_confirmation_captcha")
        .and_then(Value::as_str)
        == Some("true");
    if captcha_enabled {
        Some(
            read_override("dot_captcha_on")
                .unwrap_or_else(|| DEFAULT_DOT_CAPTCHA_ON_POLICY.to_string()),
        )
    } else {
        Some(
            read_override("dot_captcha_off")
                .unwrap_or_else(|| DEFAULT_DOT_CAPTCHA_OFF_POLICY.to_string()),
        )
    }
}

fn dot_model_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^gpt-(\d+)(?:\.(\d+))?-(?:sol|astra)(?:$|-)").expect("valid regex")
    })
}

fn should_omit_confirmation_policy(raw_omit: Option<&str>, product_sku: Option<&str>) -> bool {
    let (Some(raw), Some(sku)) = (raw_omit, product_sku) else {
        return false;
    };
    if raw.is_empty() || sku.is_empty() {
        return false;
    }
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        return false;
    };
    map.get(sku).and_then(Value::as_bool) == Some(true)
}

fn read_policy_value(obj: Option<&Value>, key: &str) -> Option<String> {
    let map = obj?.as_object()?;
    let val = map.get(key)?.as_str()?;
    if val.trim().is_empty() || val.len() > MAX_CONFIRMATION_POLICY_BYTES {
        return None;
    }
    Some(val.to_string())
}

fn extract_turn_meta_str<'a>(meta: Option<&'a Value>, key: &str) -> Option<&'a str> {
    meta?
        .get("x-codex-turn-metadata")?
        .as_object()?
        .get(key)?
        .as_str()
}
