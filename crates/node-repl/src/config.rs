use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::Parser;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

pub const KNOWN_TOOL_NAMES: &[&str] = &[
    "js",
    "js_add_node_module_dir",
    "js_reset",
    "turn_ended",
];

pub const MIN_NODE_VERSION: (u32, u32, u32) = (22, 22, 0);

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("{0}")]
    Invalid(String),
    #[error("Failed to locate a compatible Node.js binary (>= 22.22.0): {0}")]
    NodeResolution(String),
}

#[derive(Debug, Clone, Parser, Default)]
#[command(name = "node_repl", about = "Persistent Node.js ESM REPL MCP server")]
pub struct CliArgs {
    /// Disable sandboxing around the untrusted JS kernel process.
    #[arg(long, default_value_t = false)]
    pub disable_sandbox: bool,

    /// Require browser access permissions for runtime operations.
    #[arg(long, default_value_t = false)]
    pub require_browser_access: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    #[default]
    Default,
    GaasBrowser,
}

impl RuntimeMode {
    pub fn parse_env(raw: Option<&str>) -> Result<Self, ConfigError> {
        match raw.map(str::trim) {
            None | Some("") => Ok(Self::Default),
            Some("gaas-browser") => Ok(Self::GaasBrowser),
            Some(other) => Err(ConfigError::Invalid(format!(
                "Invalid NODE_REPL_RUNTIME_MODE '{other}': expected empty or 'gaas-browser'"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ToolInfoOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ServerAndToolInfoOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default)]
    pub tools: HashMap<String, ToolInfoOverride>,
}

impl ServerAndToolInfoOverrides {
    pub fn parse_json(raw: &str) -> Result<Self, ConfigError> {
        let overrides: Self = serde_json::from_str(raw).map_err(|e| {
            ConfigError::Invalid(format!("Invalid NODE_REPL_TOOL_OVERRIDES JSON: {e}"))
        })?;
        overrides.validate()?;
        Ok(overrides)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        for tool_name in self.tools.keys() {
            if !KNOWN_TOOL_NAMES.contains(&tool_name.as_str()) {
                return Err(ConfigError::Invalid(format!(
                    "Unknown tool '{tool_name}' in NODE_REPL_TOOL_OVERRIDES; expected one of: {}",
                    KNOWN_TOOL_NAMES.join(", ")
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct NodeReplConfig {
    pub disable_sandbox: bool,
    pub require_browser_access: bool,
    pub runtime_mode: RuntimeMode,
    pub tool_overrides: ServerAndToolInfoOverrides,
    pub trusted_services: HashMap<String, PathBuf>,
    pub trusted_code_paths: Vec<PathBuf>,
    pub node_module_dirs: Vec<PathBuf>,
    pub untrusted_env_allowlist: Vec<String>,
    pub js_banner: Option<String>,
    pub enable_audio: bool,
    pub lazy_trusted_worker: bool,
    pub trace_meta: Option<Value>,
    pub native_pipe_connect_timeout_ms: Option<u64>,
    pub private_keys_stdin: bool,
    pub active_exec_registry_dir: PathBuf,
    pub force_strict_auto_review: bool,
    pub disable_strict_auto_review: bool,
    pub request_meta: Option<Value>,
    pub denied_paths: Vec<PathBuf>,
    pub worker_wrapper: Option<Vec<String>>,
    pub node_path_override: Option<PathBuf>,
    pub codex_home: PathBuf,
    pub codex_cli_path: Option<PathBuf>,
    pub browser_use_socket_folder: Option<PathBuf>,
    pub default_exec_timeout_ms: u64,
    pub idle_timeout_secs: u64,
}

impl Default for NodeReplConfig {
    fn default() -> Self {
        let codex_home = default_codex_home(None);
        let active_exec_registry_dir = codex_home.join("node_repl").join("active_execs");
        Self {
            disable_sandbox: false,
            require_browser_access: false,
            runtime_mode: RuntimeMode::Default,
            tool_overrides: ServerAndToolInfoOverrides::default(),
            trusted_services: HashMap::new(),
            trusted_code_paths: Vec::new(),
            node_module_dirs: Vec::new(),
            untrusted_env_allowlist: Vec::new(),
            js_banner: None,
            enable_audio: false,
            lazy_trusted_worker: false,
            trace_meta: None,
            native_pipe_connect_timeout_ms: None,
            private_keys_stdin: false,
            active_exec_registry_dir,
            force_strict_auto_review: false,
            disable_strict_auto_review: false,
            request_meta: None,
            denied_paths: Vec::new(),
            worker_wrapper: None,
            node_path_override: None,
            codex_home,
            codex_cli_path: None,
            browser_use_socket_folder: None,
            default_exec_timeout_ms: 30_000,
            idle_timeout_secs: 600,
        }
    }
}

impl NodeReplConfig {
    pub fn from_cli_and_env(cli: CliArgs) -> Result<Self, ConfigError> {
        let env: HashMap<String, String> = std::env::vars().collect();
        Self::from_parts(cli, &env)
    }

    pub fn from_parts(
        cli: CliArgs,
        env: &HashMap<String, String>,
    ) -> Result<Self, ConfigError> {
        let get = |k: &str| env.get(k).map(String::as_str);

        let runtime_mode = RuntimeMode::parse_env(get("NODE_REPL_RUNTIME_MODE"))?;
        let denied_paths = parse_path_list(get("NODE_REPL_DENIED_PATHS"));

        if cli.disable_sandbox {
            if !denied_paths.is_empty() {
                return Err(ConfigError::Invalid(
                    "--disable-sandbox cannot be used when NODE_REPL_DENIED_PATHS is set"
                        .to_string(),
                ));
            }
            if runtime_mode == RuntimeMode::GaasBrowser {
                return Err(ConfigError::Invalid(
                    "--disable-sandbox cannot be used when NODE_REPL_RUNTIME_MODE=gaas-browser"
                        .to_string(),
                ));
            }
        }

        let tool_overrides = match get("NODE_REPL_TOOL_OVERRIDES").map(str::trim) {
            None | Some("") => ServerAndToolInfoOverrides::default(),
            Some(raw) => ServerAndToolInfoOverrides::parse_json(raw)?,
        };

        let trusted_services = parse_trusted_services(get("NODE_REPL_TRUSTED_SERVICES"))?;
        let trusted_code_paths = parse_path_list(get("NODE_REPL_TRUSTED_CODE_PATHS"));
        let node_module_dirs = parse_path_list(get("NODE_REPL_NODE_MODULE_DIRS"));
        let untrusted_env_allowlist =
            parse_string_list(get("NODE_REPL_UNTRUSTED_ENV_ALLOWLIST"));
        let js_banner = get("NODE_REPL_JS_BANNER")
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let enable_audio = parse_bool(get("NODE_REPL_ENABLE_AUDIO"));
        let lazy_trusted_worker = parse_bool(get("NODE_REPL_LAZY_TRUSTED_WORKER"));
        let private_keys_stdin = parse_bool(get("NODE_REPL_PRIVATE_KEYS_STDIN"));
        let force_strict_auto_review = parse_bool(get("NODE_REPL_FORCE_STRICT_AUTO_REVIEW"));
        let disable_strict_auto_review =
            parse_bool(get("NODE_REPL_DISABLE_STRICT_AUTO_REVIEW"));

        let trace_meta = match get("NODE_REPL_TRACE_META").map(str::trim) {
            None | Some("") => None,
            Some(raw) => Some(
                serde_json::from_str::<Value>(raw)
                    .unwrap_or_else(|_| Value::String(raw.to_string())),
            ),
        };

        let request_meta = match get("NODE_REPL_REQUEST_META").map(str::trim) {
            None | Some("") => None,
            Some(raw) => Some(serde_json::from_str::<Value>(raw).map_err(|e| {
                ConfigError::Invalid(format!("Invalid NODE_REPL_REQUEST_META JSON: {e}"))
            })?),
        };

        let native_pipe_connect_timeout_ms =
            match get("NODE_REPL_NATIVE_PIPE_CONNECT_TIMEOUT_MS").map(str::trim) {
                None | Some("") => None,
                Some(raw) => Some(raw.parse::<u64>().map_err(|e| {
                    ConfigError::Invalid(format!(
                        "Invalid NODE_REPL_NATIVE_PIPE_CONNECT_TIMEOUT_MS '{raw}': {e}"
                    ))
                })?),
            };

        let codex_home = match get("CODEX_HOME").map(str::trim) {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => default_codex_home(get("HOME")),
        };

        let active_exec_registry_dir = match get("NODE_REPL_ACTIVE_EXEC_REGISTRY_DIR")
            .map(str::trim)
        {
            Some(p) if !p.is_empty() => PathBuf::from(p),
            _ => codex_home.join("node_repl").join("active_execs"),
        };

        let codex_cli_path = get("CODEX_CLI_PATH")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let browser_use_socket_folder = get("BROWSER_USE_SOCKET_FOLDER")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let node_path_override = get("NODE_REPL_NODE_PATH")
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);

        let worker_wrapper = parse_worker_wrapper(get("NODE_REPL_WORKER_WRAPPER"))?;

        Ok(Self {
            disable_sandbox: cli.disable_sandbox,
            require_browser_access: cli.require_browser_access,
            runtime_mode,
            tool_overrides,
            trusted_services,
            trusted_code_paths,
            node_module_dirs,
            untrusted_env_allowlist,
            js_banner,
            enable_audio,
            lazy_trusted_worker,
            trace_meta,
            native_pipe_connect_timeout_ms,
            private_keys_stdin,
            active_exec_registry_dir,
            force_strict_auto_review,
            disable_strict_auto_review,
            request_meta,
            denied_paths,
            worker_wrapper,
            node_path_override,
            codex_home,
            codex_cli_path,
            browser_use_socket_folder,
            default_exec_timeout_ms: 30_000,
            idle_timeout_secs: 600,
        })
    }

    pub fn is_strict_auto_review_active(&self) -> bool {
        if self.force_strict_auto_review {
            return true;
        }
        if self.disable_strict_auto_review {
            return false;
        }
        !self.disable_sandbox
            || self.runtime_mode == RuntimeMode::GaasBrowser
            || self.require_browser_access
    }

    pub fn trace_meta_enabled(&self) -> bool {
        match &self.trace_meta {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(Value::Number(n)) => n.as_i64().unwrap_or(1) != 0,
            Some(Value::String(s)) => {
                let t = s.trim();
                !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
            }
            Some(Value::Null) => false,
            Some(_) => true,
        }
    }

    pub fn resolve_node(&self) -> Result<PathBuf, ConfigError> {
        resolve_node(self.node_path_override.as_deref())
    }
}

fn default_codex_home(home_override: Option<&str>) -> PathBuf {
    if let Some(h) = home_override.filter(|s| !s.is_empty()) {
        return PathBuf::from(h).join(".codex");
    }
    if let Ok(h) = std::env::var("HOME") {
        if !h.is_empty() {
            return PathBuf::from(h).join(".codex");
        }
    }
    std::env::temp_dir().join("codex-home")
}

fn parse_bool(raw: Option<&str>) -> bool {
    matches!(
        raw.map(|s| s.trim().to_ascii_lowercase()).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

fn parse_path_list(raw: Option<&str>) -> Vec<PathBuf> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if raw.starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(raw) {
            return arr
                .into_iter()
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .collect();
        }
    }
    std::env::split_paths(raw)
        .filter(|p| !p.as_os_str().is_empty())
        .collect()
}

fn parse_string_list(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    if raw.starts_with('[') {
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(raw) {
            return arr.into_iter().filter(|s| !s.trim().is_empty()).collect();
        }
    }
    raw.split([',', ';', ':'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect()
}

fn parse_trusted_services(raw: Option<&str>) -> Result<HashMap<String, PathBuf>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(HashMap::new());
    };
    if raw.starts_with('{') {
        let map: HashMap<String, String> = serde_json::from_str(raw).map_err(|e| {
            ConfigError::Invalid(format!("Invalid NODE_REPL_TRUSTED_SERVICES JSON: {e}"))
        })?;
        return Ok(map
            .into_iter()
            .filter(|(k, v)| !k.trim().is_empty() && !v.trim().is_empty())
            .map(|(k, v)| (k, PathBuf::from(v)))
            .collect());
    }
    let mut out = HashMap::new();
    for entry in raw.split([',', ';']) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let Some((name, path)) = entry.split_once('=') else {
            return Err(ConfigError::Invalid(format!(
                "Invalid NODE_REPL_TRUSTED_SERVICES entry '{entry}': expected JSON object or name=path"
            )));
        };
        let name = name.trim();
        let path = path.trim();
        if name.is_empty() || path.is_empty() {
            return Err(ConfigError::Invalid(format!(
                "Invalid NODE_REPL_TRUSTED_SERVICES entry '{entry}'"
            )));
        }
        out.insert(name.to_string(), PathBuf::from(path));
    }
    Ok(out)
}

fn parse_worker_wrapper(raw: Option<&str>) -> Result<Option<Vec<String>>, ConfigError> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if raw.starts_with('[') {
        let argv: Vec<String> = serde_json::from_str(raw).map_err(|e| {
            ConfigError::Invalid(format!("Invalid NODE_REPL_WORKER_WRAPPER JSON: {e}"))
        })?;
        if argv.is_empty() {
            return Ok(None);
        }
        return Ok(Some(argv));
    }
    let argv: Vec<String> = raw.split_whitespace().map(ToOwned::to_owned).collect();
    if argv.is_empty() {
        Ok(None)
    } else {
        Ok(Some(argv))
    }
}

pub fn parse_node_version(raw: &str) -> Result<(u32, u32, u32), ConfigError> {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('v').unwrap_or(trimmed);
    let core = stripped.split(['-', '+']).next().unwrap_or(stripped);
    let mut parts = core.split('.');
    let major = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .ok_or_else(|| ConfigError::NodeResolution(format!("Unparseable node version '{trimmed}'")))?;
    let minor = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .ok_or_else(|| ConfigError::NodeResolution(format!("Unparseable node version '{trimmed}'")))?;
    let patch = parts
        .next()
        .and_then(|p| p.parse::<u32>().ok())
        .unwrap_or(0);
    Ok((major, minor, patch))
}

pub fn check_node_binary(path: &Path) -> Result<(u32, u32, u32), ConfigError> {
    let output = Command::new(path).arg("--version").output().map_err(|e| {
        ConfigError::NodeResolution(format!("Failed to execute '{}': {e}", path.display()))
    })?;
    if !output.status.success() {
        return Err(ConfigError::NodeResolution(format!(
            "'{}' --version exited with status {}",
            path.display(),
            output.status
        )));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let ver = parse_node_version(&stdout)?;
    if ver < MIN_NODE_VERSION {
        return Err(ConfigError::NodeResolution(format!(
            "Node.js at '{}' is version {}.{}.{}, but >= {}.{}.{} is required",
            path.display(),
            ver.0,
            ver.1,
            ver.2,
            MIN_NODE_VERSION.0,
            MIN_NODE_VERSION.1,
            MIN_NODE_VERSION.2
        )));
    }
    Ok(ver)
}

/// Resolves a Node.js executable (`>= 22.22.0`) checking:
/// 1. `NODE_REPL_NODE_PATH` (explicit override)
/// 2. Sibling `bin/node` relative to the current executable
/// 3. `node` in `PATH`
pub fn resolve_node(override_path: Option<&Path>) -> Result<PathBuf, ConfigError> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    let mut errors: Vec<String> = Vec::new();

    if let Some(p) = override_path {
        candidates.push(p.to_path_buf());
    } else if let Ok(env_p) = std::env::var("NODE_REPL_NODE_PATH") {
        if !env_p.trim().is_empty() {
            candidates.push(PathBuf::from(env_p.trim()));
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join(if cfg!(windows) { "node.exe" } else { "node" });
            if sibling.is_file() {
                candidates.push(sibling);
            }
            if let Some(parent) = dir.parent() {
                let bin_node = parent
                    .join("bin")
                    .join(if cfg!(windows) { "node.exe" } else { "node" });
                if bin_node.is_file() && !candidates.contains(&bin_node) {
                    candidates.push(bin_node);
                }
            }
        }
    }

    if let Ok(path_node) = which::which("node") {
        if !candidates.contains(&path_node) {
            candidates.push(path_node);
        }
    }

    for candidate in candidates {
        match check_node_binary(&candidate) {
            Ok(_) => return Ok(candidate),
            Err(e) => errors.push(e.to_string()),
        }
    }

    Err(ConfigError::NodeResolution(if errors.is_empty() {
        "No node binary found in NODE_REPL_NODE_PATH, sibling bin/node, or PATH".to_string()
    } else {
        errors.join("; ")
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_overrides_accepts_known_and_rejects_unknown_tools() {
        let ok = ServerAndToolInfoOverrides::parse_json(
            r#"{"instructions":"custom","tools":{"js":{"title":"Run JS","description":"desc"}}}"#,
        )
        .expect("known tool override should parse");
        assert_eq!(ok.instructions.as_deref(), Some("custom"));
        assert_eq!(ok.tools["js"].title.as_deref(), Some("Run JS"));

        let err = ServerAndToolInfoOverrides::parse_json(
            r#"{"tools":{"unknown_tool":{"description":"bad"}}}"#,
        )
        .unwrap_err();
        assert!(err.to_string().contains("Unknown tool 'unknown_tool'"));
    }

    #[test]
    fn disable_sandbox_rejected_with_denied_paths_or_gaas_browser() {
        let mut env = HashMap::new();
        env.insert("NODE_REPL_DENIED_PATHS".to_string(), "/etc/secret".to_string());
        let cli = CliArgs {
            disable_sandbox: true,
            require_browser_access: false,
        };
        let err = NodeReplConfig::from_parts(cli.clone(), &env).unwrap_err();
        assert!(err.to_string().contains("NODE_REPL_DENIED_PATHS"));

        let mut env2 = HashMap::new();
        env2.insert("NODE_REPL_RUNTIME_MODE".to_string(), "gaas-browser".to_string());
        let err2 = NodeReplConfig::from_parts(cli, &env2).unwrap_err();
        assert!(err2.to_string().contains("gaas-browser"));
    }

    #[test]
    fn parse_node_version_checks_semver() {
        assert_eq!(parse_node_version("v22.22.0\n").unwrap(), (22, 22, 0));
        assert_eq!(parse_node_version("v26.13.1-nightly").unwrap(), (26, 13, 1));
        assert!(parse_node_version("v22.21.9").unwrap() < MIN_NODE_VERSION);
        assert!(parse_node_version("not-a-version").is_err());
    }

    #[test]
    fn runtime_mode_rejects_invalid_values() {
        assert_eq!(RuntimeMode::parse_env(None).unwrap(), RuntimeMode::Default);
        assert_eq!(RuntimeMode::parse_env(Some("")).unwrap(), RuntimeMode::Default);
        assert_eq!(
            RuntimeMode::parse_env(Some("gaas-browser")).unwrap(),
            RuntimeMode::GaasBrowser
        );
        assert!(RuntimeMode::parse_env(Some("invalid-mode")).is_err());
    }
}
