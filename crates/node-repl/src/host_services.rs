use std::collections::HashMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine as _;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use url::Url;
use uuid::Uuid;

use crate::config::{NodeReplConfig, RuntimeMode};
use crate::protocol::{ActiveExecRecord, ConfigBatchWriteEdit, FetchHeader};

// ---------------------------------------------------------------------------
// ConfigManager
// ---------------------------------------------------------------------------

/// Safe TOML configuration reader/writer scoped strictly inside `$CODEX_HOME`,
/// plus optional `codex app-server --listen stdio://` RPC fallback when `CODEX_CLI_PATH`
/// is configured for `read_config`, `read_config_requirements`, `write_config_value`,
/// and `batch_write_config`.
#[derive(Debug, Clone)]
pub struct ConfigManager {
    codex_home: PathBuf,
    codex_cli_path: Option<PathBuf>,
}

impl ConfigManager {
    pub fn new(codex_home: PathBuf) -> Self {
        Self {
            codex_home,
            codex_cli_path: None,
        }
    }

    pub fn with_codex_cli(codex_home: PathBuf, codex_cli_path: Option<PathBuf>) -> Self {
        Self {
            codex_home,
            codex_cli_path,
        }
    }

    pub fn codex_home(&self) -> &Path {
        &self.codex_home
    }

    pub fn validate_relative_path(&self, rel: &str, for_write: bool) -> Result<PathBuf, String> {
        let trimmed = rel.trim();
        if trimmed.is_empty() {
            return Err("Config path must not be empty".to_string());
        }
        if trimmed.starts_with('/') || trimmed.starts_with('\\') {
            return Err(format!("Absolute config paths are not allowed: '{rel}'"));
        }

        let rel_path = Path::new(trimmed);
        if rel_path.is_absolute() {
            return Err(format!("Absolute config paths are not allowed: '{rel}'"));
        }

        let mut normalized = PathBuf::new();
        for comp in rel_path.components() {
            match comp {
                Component::Normal(part) => normalized.push(part),
                Component::CurDir => {}
                Component::ParentDir => {
                    return Err(format!(
                        "Parent directory traversal ('..') is not allowed in config path: '{rel}'"
                    ));
                }
                Component::RootDir | Component::Prefix(_) => {
                    return Err(format!("Absolute config paths are not allowed: '{rel}'"));
                }
            }
        }

        if normalized.as_os_str().is_empty() {
            return Err("Config path must refer to a file".to_string());
        }

        if for_write && normalized.to_string_lossy().eq_ignore_ascii_case("config.toml") {
            return Err("Direct writes to 'config.toml' are not allowed".to_string());
        }

        // Reject symlinks anywhere along codex_home -> target path.
        if let Ok(meta) = fs::symlink_metadata(&self.codex_home) {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "CODEX_HOME must not be a symlink: '{}'",
                    self.codex_home.display()
                ));
            }
        }

        let mut cursor = self.codex_home.clone();
        for comp in normalized.components() {
            cursor.push(comp);
            match fs::symlink_metadata(&cursor) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(format!(
                            "Symlinks are not allowed in config path: '{}'",
                            cursor.display()
                        ));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    break;
                }
                Err(e) => {
                    return Err(format!(
                        "Failed to inspect config path '{}': {e}",
                        cursor.display()
                    ));
                }
            }
        }

        let full = self.codex_home.join(&normalized);

        // Defense-in-depth canonical prefix check when root exists.
        if let Ok(canon_root) = fs::canonicalize(&self.codex_home) {
            let mut ancestor = full.as_path();
            while let Some(parent) = ancestor.parent() {
                if parent.exists() {
                    if let Ok(canon_parent) = fs::canonicalize(parent) {
                        if !canon_parent.starts_with(&canon_root) {
                            return Err(format!(
                                "Config path escapes CODEX_HOME: '{rel}'"
                            ));
                        }
                    }
                    break;
                }
                ancestor = parent;
            }
        }

        Ok(full)
    }

    pub fn read_toml(&self, rel: &str) -> Result<Value, String> {
        let full = self.validate_relative_path(rel, false)?;
        let raw = fs::read_to_string(&full)
            .map_err(|e| format!("Failed to read TOML config '{}': {e}", rel))?;
        let parsed: toml::Value = toml::from_str(&raw)
            .map_err(|e| format!("Failed to parse TOML config '{}': {e}", rel))?;
        serde_json::to_value(parsed)
            .map_err(|e| format!("Failed to convert TOML config '{}' to JSON: {e}", rel))
    }

    pub fn write_toml(&self, rel: &str, value: &Value) -> Result<(), String> {
        let full = self.validate_relative_path(rel, true)?;
        write_toml_atomic(&full, value, rel)?;
        Ok(())
    }

    /// Calls `codex app-server --listen stdio://` for a single config RPC if `CODEX_CLI_PATH` is set.
    async fn call_codex_app_server(&self, method: &str, params: Value) -> Option<Result<Value, String>> {
        let cli = self.codex_cli_path.as_ref()?;
        if !cli.is_file() {
            return None;
        }
        Some(self.call_codex_app_server_inner(cli, method, params).await)
    }

    async fn call_codex_app_server_inner(
        &self,
        cli: &Path,
        method: &str,
        params: Value,
    ) -> Result<Value, String> {
        let mut child = Command::new(cli)
            .args(["app-server", "--listen", "stdio://"])
            .env("CODEX_HOME", &self.codex_home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("Failed to spawn codex app-server '{}': {e}", cli.display()))?;

        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| "Failed to acquire codex app-server stdin".to_string())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "Failed to acquire codex app-server stdout".to_string())?;
        let mut lines = BufReader::new(stdout).lines();

        let init_req = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "clientInfo": { "name": "node_repl", "version": env!("CARGO_PKG_VERSION") }
            }
        });
        let init_notif = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
            "params": {}
        });
        let call_req = json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": method,
            "params": params
        });

        for msg in [&init_req, &init_notif, &call_req] {
            let mut line = serde_json::to_string(msg)
                .map_err(|e| format!("Failed serializing codex app-server request: {e}"))?;
            line.push('\n');
            stdin
                .write_all(line.as_bytes())
                .await
                .map_err(|e| format!("Failed writing to codex app-server stdin: {e}"))?;
        }
        stdin
            .flush()
            .await
            .map_err(|e| format!("Failed flushing codex app-server stdin: {e}"))?;
        drop(stdin);

        let result = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(line) = lines
                .next_line()
                .await
                .map_err(|e| format!("Failed reading codex app-server stdout: {e}"))?
            {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
                    continue;
                };
                if val.get("id") == Some(&json!(2)) {
                    if let Some(err) = val.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or("codex app-server error");
                        return Err(msg.to_string());
                    }
                    return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                }
            }
            Err("codex app-server exited before replying".to_string())
        })
        .await
        .map_err(|_| "Timed out waiting for codex app-server response".to_string())?;

        let _ = child.kill().await;
        result
    }

    pub async fn read_config(
        &self,
        cwd: Option<&str>,
        include_layers: bool,
    ) -> Result<Value, String> {
        if let Some(res) = self
            .call_codex_app_server(
                "config/read",
                json!({ "cwd": cwd, "includeLayers": include_layers }),
            )
            .await
        {
            return res;
        }
        let config = match self.read_toml("config.toml") {
            Ok(v) => v,
            Err(_) => json!({}),
        };
        Ok(json!({
            "config": config,
            "origins": {}
        }))
    }

    pub async fn read_config_requirements(&self) -> Result<Value, String> {
        if let Some(res) = self
            .call_codex_app_server("configRequirements/read", json!({}))
            .await
        {
            return res;
        }
        let requirements = self.read_toml("requirements.toml").ok();
        Ok(json!({
            "requirements": requirements
        }))
    }

    pub async fn write_config_value(
        &self,
        key_path: &str,
        merge_strategy: &str,
        value: &Value,
        expected_version: Option<&str>,
    ) -> Result<Value, String> {
        if let Some(res) = self
            .call_codex_app_server(
                "config/value/write",
                json!({
                    "keyPath": key_path,
                    "mergeStrategy": merge_strategy,
                    "value": value,
                    "expectedVersion": expected_version,
                }),
            )
            .await
        {
            return res;
        }
        let edit = ConfigBatchWriteEdit {
            key_path: key_path.to_string(),
            merge_strategy: merge_strategy.to_string(),
            value: value.clone(),
        };
        self.apply_local_config_edits(&[edit])
    }

    pub async fn batch_write_config(
        &self,
        edits: &[ConfigBatchWriteEdit],
        expected_version: Option<&str>,
        reload_user_config: bool,
    ) -> Result<Value, String> {
        if let Some(res) = self
            .call_codex_app_server(
                "config/batchWrite",
                json!({
                    "edits": edits.iter().map(|e| json!({
                        "keyPath": e.key_path,
                        "mergeStrategy": e.merge_strategy,
                        "value": e.value,
                    })).collect::<Vec<_>>(),
                    "expectedVersion": expected_version,
                    "reloadUserConfig": reload_user_config,
                }),
            )
            .await
        {
            return res;
        }
        self.apply_local_config_edits(edits)
    }

    fn apply_local_config_edits(&self, edits: &[ConfigBatchWriteEdit]) -> Result<Value, String> {
        let full = self.validate_relative_path("config.toml", false)?;
        let mut root = match self.read_toml("config.toml") {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        for edit in edits {
            apply_key_path_edit(
                &mut root,
                &edit.key_path,
                &edit.merge_strategy,
                &edit.value,
            )?;
        }
        write_toml_atomic(&full, &Value::Object(root), "config.toml")?;
        Ok(json!({
            "status": "ok",
            "filePath": full.to_string_lossy(),
        }))
    }
}

fn write_toml_atomic(full: &Path, value: &Value, label: &str) -> Result<(), String> {
    let toml_val: toml::Value = serde_json::from_value(value.clone())
        .map_err(|e| format!("Invalid TOML value for '{label}': {e}"))?;
    let serialized = toml::to_string_pretty(&toml_val)
        .map_err(|e| format!("Failed to serialize TOML for '{label}': {e}"))?;

    let parent = full
        .parent()
        .ok_or_else(|| format!("Invalid config target path: '{label}'"))?;
    fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create config directory for '{label}': {e}"))?;

    let tmp_name = format!(".tmp-{}.toml", Uuid::new_v4());
    let tmp_path = parent.join(tmp_name);
    fs::write(&tmp_path, serialized.as_bytes())
        .map_err(|e| format!("Failed writing temp config file: {e}"))?;
    if let Err(e) = fs::rename(&tmp_path, full) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed committing config file '{label}': {e}"));
    }
    Ok(())
}

fn apply_key_path_edit(
    root: &mut Map<String, Value>,
    key_path: &str,
    merge_strategy: &str,
    value: &Value,
) -> Result<(), String> {
    let segments: Vec<&str> = key_path.split('.').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return Err("Config keyPath must not be empty".to_string());
    }
    let mut current = root;
    for seg in &segments[..segments.len() - 1] {
        let entry = current
            .entry((*seg).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !entry.is_object() {
            *entry = Value::Object(Map::new());
        }
        current = entry
            .as_object_mut()
            .ok_or_else(|| format!("Failed traversing config keyPath '{key_path}'"))?;
    }
    let leaf = segments[segments.len() - 1].to_string();
    if value.is_null() {
        current.remove(&leaf);
        return Ok(());
    }
    if merge_strategy == "upsert" {
        if let (Some(Value::Object(existing)), Value::Object(incoming)) =
            (current.get_mut(&leaf), value)
        {
            for (k, v) in incoming {
                existing.insert(k.clone(), v.clone());
            }
            return Ok(());
        }
    }
    current.insert(leaf, value.clone());
    Ok(())
}

// ---------------------------------------------------------------------------
// ComputerUseElicitationInterceptor
// ---------------------------------------------------------------------------

pub const COMPUTER_USE_CONFIG_REL_PATH: &str = "computer-use/config.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ElicitationDecision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ElicitationOutcome {
    Resolved(Value),
    NeedsClientElicitation,
}

#[derive(Debug, Clone)]
pub struct ComputerUseElicitationInterceptor {
    config: ConfigManager,
}

impl ComputerUseElicitationInterceptor {
    pub fn new(config: ConfigManager) -> Self {
        Self { config }
    }

    pub fn check_persisted_decision(&self, app: &str) -> Option<ElicitationDecision> {
        let doc = self.config.read_toml(COMPUTER_USE_CONFIG_REL_PATH).ok()?;
        let apps = doc.get("apps")?.as_object()?;
        let entry = apps.get(app)?;
        let decision_str = if let Some(s) = entry.as_str() {
            s
        } else {
            entry.get("decision")?.as_str()?
        };
        match decision_str {
            "allow" | "allowed" => Some(ElicitationDecision::Allow),
            "deny" | "denied" => Some(ElicitationDecision::Deny),
            _ => None,
        }
    }

    pub fn record_decision(
        &self,
        app: &str,
        decision: ElicitationDecision,
    ) -> Result<(), String> {
        let mut root = match self.config.read_toml(COMPUTER_USE_CONFIG_REL_PATH) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let apps_val = root
            .entry("apps".to_string())
            .or_insert_with(|| Value::Object(Map::new()));
        if !apps_val.is_object() {
            *apps_val = Value::Object(Map::new());
        }
        let decision_str = match decision {
            ElicitationDecision::Allow => "allow",
            ElicitationDecision::Deny => "deny",
        };
        if let Some(apps_map) = apps_val.as_object_mut() {
            apps_map.insert(app.to_string(), json!({ "decision": decision_str }));
        }
        self.config
            .write_toml(COMPUTER_USE_CONFIG_REL_PATH, &Value::Object(root))
    }

    /// Inspects an elicitation request; if it targets a computer-use app that already
    /// has a persisted decision in `$CODEX_HOME/computer-use/config.toml`, resolves it immediately.
    pub fn intercept(&self, params: &Value) -> ElicitationOutcome {
        let Some(app) = extract_computer_use_app(params) else {
            return ElicitationOutcome::NeedsClientElicitation;
        };
        match self.check_persisted_decision(app) {
            Some(ElicitationDecision::Allow) => ElicitationOutcome::Resolved(json!({
                "action": "accept",
                "content": {
                    "app": app,
                    "decision": "allow",
                    "persisted": true
                }
            })),
            Some(ElicitationDecision::Deny) => ElicitationOutcome::Resolved(json!({
                "action": "decline",
                "content": {
                    "app": app,
                    "decision": "deny",
                    "persisted": true
                }
            })),
            None => ElicitationOutcome::NeedsClientElicitation,
        }
    }

    /// Persists an allow/deny decision when the client response requests persistence.
    pub fn maybe_persist_client_response(
        &self,
        params: &Value,
        response: &Value,
    ) -> Result<(), String> {
        let Some(app) = extract_computer_use_app(params) else {
            return Ok(());
        };
        let persist = response
            .get("content")
            .and_then(|c| c.get("persist").or_else(|| c.get("remember")))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !persist {
            return Ok(());
        }
        let action = response
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or("");
        let decision = match action {
            "accept" => ElicitationDecision::Allow,
            "decline" | "cancel" => ElicitationDecision::Deny,
            _ => return Ok(()),
        };
        self.record_decision(app, decision)
    }
}

fn extract_computer_use_app(params: &Value) -> Option<&str> {
    let obj = params.as_object()?;
    if let Some(app) = obj.get("app").and_then(Value::as_str) {
        if !app.trim().is_empty() {
            return Some(app);
        }
    }
    for meta_key in ["_meta", "meta"] {
        if let Some(meta) = obj.get(meta_key).and_then(Value::as_object) {
            if let Some(app) = meta
                .get("computer_use_app")
                .or_else(|| meta.get("app"))
                .and_then(Value::as_str)
            {
                if !app.trim().is_empty() {
                    return Some(app);
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// ActiveExecRegistry
// ---------------------------------------------------------------------------

/// Tracks active JS executions via atomic temp-file + rename JSON records under
/// `$CODEX_HOME/node_repl/active_execs` (cleaned up automatically when dropped).
#[derive(Debug, Clone)]
pub struct ActiveExecRegistry {
    dir: PathBuf,
}

impl ActiveExecRegistry {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn register(&self, record: ActiveExecRecord) -> io::Result<ActiveExecGuard> {
        fs::create_dir_all(&self.dir)?;
        let safe_id: String = record
            .exec_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let target_path = self.dir.join(format!("{safe_id}.json"));
        write_json_atomic(&self.dir, &target_path, &record)?;
        Ok(ActiveExecGuard {
            dir: self.dir.clone(),
            target_path,
            record: Mutex::new(record),
        })
    }
}

pub struct ActiveExecGuard {
    dir: PathBuf,
    target_path: PathBuf,
    record: Mutex<ActiveExecRecord>,
}

impl ActiveExecGuard {
    pub fn path(&self) -> &Path {
        &self.target_path
    }

    pub fn update_source(&self, redacted_source: String) -> io::Result<()> {
        let mut rec = self.record.lock().unwrap_or_else(|e| e.into_inner());
        rec.source = Some(redacted_source);
        write_json_atomic(&self.dir, &self.target_path, &*rec)
    }
}

impl Drop for ActiveExecGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.target_path);
    }
}

fn write_json_atomic(dir: &Path, target: &Path, record: &ActiveExecRecord) -> io::Result<()> {
    let payload = serde_json::to_vec_pretty(record)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let tmp = dir.join(format!(".tmp-{}.json", Uuid::new_v4()));
    fs::write(&tmp, payload)?;
    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// AuthenticatedFetch
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct FetchOutput {
    pub status: u16,
    pub status_text: String,
    pub headers: Vec<FetchHeader>,
    pub body_base64: String,
}

#[derive(Debug, Clone)]
pub struct AuthenticatedFetch {
    client: reqwest::Client,
    runtime_mode: RuntimeMode,
    gaas_allowlisted_hosts: Vec<String>,
}

impl AuthenticatedFetch {
    pub fn new(runtime_mode: RuntimeMode) -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(|e| format!("Failed to construct HTTP client: {e}"))?;
        Ok(Self {
            client,
            runtime_mode,
            gaas_allowlisted_hosts: vec![
                "api.openai.com".to_string(),
                "chatgpt.com".to_string(),
                "chat.openai.com".to_string(),
                "browser.openai.com".to_string(),
            ],
        })
    }

    pub fn validate_url(&self, raw_url: &str) -> Result<Url, String> {
        let url = Url::parse(raw_url).map_err(|e| format!("Invalid fetch URL '{raw_url}': {e}"))?;
        let scheme = url.scheme();
        if scheme != "https" && scheme != "http" {
            return Err(format!("Unsupported fetch URL scheme '{scheme}'"));
        }

        if self.runtime_mode == RuntimeMode::GaasBrowser {
            if scheme != "https" {
                return Err(
                    "Only HTTPS URLs are permitted in gaas-browser runtime mode".to_string()
                );
            }
            let host = url
                .host_str()
                .ok_or_else(|| "Fetch URL missing host".to_string())?
                .to_ascii_lowercase();
            let allowed = self.gaas_allowlisted_hosts.iter().any(|allowed_host| {
                host == *allowed_host || host.ends_with(&format!(".{allowed_host}"))
            });
            if !allowed {
                return Err(format!(
                    "Host '{host}' is not on the gaas-browser fetch allowlist"
                ));
            }
        }

        Ok(url)
    }

    pub async fn execute(
        &self,
        raw_url: &str,
        method: Option<&str>,
        headers: &[FetchHeader],
        body_base64: Option<&str>,
        private_keys: &HashMap<String, String>,
    ) -> Result<FetchOutput, String> {
        let url = self.validate_url(raw_url)?;
        let http_method = Method::from_bytes(method.unwrap_or("GET").as_bytes())
            .map_err(|e| format!("Invalid HTTP method: {e}"))?;

        let mut req = self.client.request(http_method, url);
        let mut has_auth_header = false;
        for h in headers {
            if h.name.eq_ignore_ascii_case("authorization") {
                has_auth_header = true;
            }
            req = req.header(h.name.as_str(), h.value.as_str());
        }

        // Inject bearer token from private keys if in gaas-browser mode and caller did not specify one.
        if !has_auth_header && self.runtime_mode == RuntimeMode::GaasBrowser {
            if let Some(token) = private_keys
                .get("cloud_browser_auth_token")
                .or_else(|| private_keys.get("OPENAI_API_KEY"))
            {
                req = req.bearer_auth(token);
            }
        }

        if let Some(b64) = body_base64 {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .map_err(|e| format!("Invalid base64 fetch request body: {e}"))?;
            req = req.body(bytes);
        }

        let resp = req
            .send()
            .await
            .map_err(|e| format!("Authenticated fetch failed: {e}"))?;

        let status = resp.status();
        let status_code = status.as_u16();
        let status_text = status.canonical_reason().unwrap_or("").to_string();

        let mut resp_headers = Vec::new();
        for (k, v) in resp.headers() {
            if let Ok(val_str) = v.to_str() {
                resp_headers.push(FetchHeader {
                    name: k.as_str().to_string(),
                    value: val_str.to_string(),
                });
            }
        }

        let body_bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed reading fetch response body: {e}"))?;
        let body_base64 = base64::engine::general_purpose::STANDARD.encode(&body_bytes);

        Ok(FetchOutput {
            status: status_code,
            status_text,
            headers: resp_headers,
            body_base64,
        })
    }
}

// ---------------------------------------------------------------------------
// SandboxConfig
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SandboxConfig {
    pub disable_sandbox: bool,
    pub worker_wrapper: Option<Vec<String>>,
    pub codex_cli_path: Option<PathBuf>,
    pub denied_paths: Vec<PathBuf>,
}

impl SandboxConfig {
    pub fn from_config(config: &NodeReplConfig) -> Self {
        Self {
            disable_sandbox: config.disable_sandbox,
            worker_wrapper: config.worker_wrapper.clone(),
            codex_cli_path: config.codex_cli_path.clone(),
            denied_paths: config.denied_paths.clone(),
        }
    }

    /// Constructs the `(program, args)` used to spawn `kernel.js`.
    /// When enabled, wraps with `NODE_REPL_WORKER_WRAPPER` or `codex sandbox` if configured.
    pub fn build_command_argv(
        &self,
        node_path: &Path,
        node_args: &[String],
    ) -> (OsString, Vec<OsString>) {
        if !self.disable_sandbox {
            if let Some(wrapper) = &self.worker_wrapper {
                if let Some((first, rest)) = wrapper.split_first() {
                    let mut args: Vec<OsString> = rest.iter().map(OsString::from).collect();
                    args.push(OsString::from("--"));
                    args.push(node_path.as_os_str().to_os_string());
                    args.extend(node_args.iter().map(OsString::from));
                    return (OsString::from(first), args);
                }
            }

            if let Some(cli) = &self.codex_cli_path {
                if cli.is_file() {
                    let mut args: Vec<OsString> = vec![
                        OsString::from("sandbox"),
                        OsString::from(if cfg!(target_os = "macos") {
                            "macos"
                        } else if cfg!(target_os = "windows") {
                            "windows"
                        } else {
                            "linux"
                        }),
                    ];
                    for denied in &self.denied_paths {
                        args.push(OsString::from("--deny-path"));
                        args.push(denied.as_os_str().to_os_string());
                    }
                    args.push(OsString::from("--"));
                    args.push(node_path.as_os_str().to_os_string());
                    args.extend(node_args.iter().map(OsString::from));
                    return (cli.as_os_str().to_os_string(), args);
                }
            }
        }

        (
            node_path.as_os_str().to_os_string(),
            node_args.iter().map(OsString::from).collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_manager_guards_paths_symlinks_and_config_toml() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = ConfigManager::new(dir.path().to_path_buf());

        // Reject absolute path
        assert!(mgr.validate_relative_path("/etc/passwd", false).is_err());
        // Reject parent dir traversal
        assert!(mgr.validate_relative_path("../escape.toml", false).is_err());
        assert!(mgr.validate_relative_path("a/../../escape.toml", true).is_err());
        // Reject direct config.toml writes (including ./config.toml)
        assert!(mgr.validate_relative_path("config.toml", true).is_err());
        assert!(mgr.validate_relative_path("./config.toml", true).is_err());
        // Reading config.toml path validation is allowed
        assert!(mgr.validate_relative_path("config.toml", false).is_ok());

        // Round-trip nested write & read
        mgr.write_toml("computer-use/config.toml", &json!({ "ok": true }))
            .unwrap();
        let read_back = mgr.read_toml("computer-use/config.toml").unwrap();
        assert_eq!(read_back["ok"], true);

        // Symlink guard (Unix)
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let outside_file = outside.path().join("secret.toml");
            fs::write(&outside_file, "secret = 1\n").unwrap();
            let link_path = dir.path().join("linked.toml");
            std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();

            let err_read = mgr.read_toml("linked.toml").unwrap_err();
            assert!(err_read.contains("Symlinks are not allowed"));
            let err_write = mgr
                .write_toml("linked.toml", &json!({ "x": 1 }))
                .unwrap_err();
            assert!(err_write.contains("Symlinks are not allowed"));

            let dir_link = dir.path().join("linked_dir");
            std::os::unix::fs::symlink(outside.path(), &dir_link).unwrap();
            let err_nested = mgr
                .write_toml("linked_dir/nested.toml", &json!({ "x": 1 }))
                .unwrap_err();
            assert!(err_nested.contains("Symlinks are not allowed"));
        }
    }

    #[tokio::test]
    async fn config_manager_local_read_write_value_and_batch_write() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = ConfigManager::new(dir.path().to_path_buf());

        let initial = mgr.read_config(None, false).await.unwrap();
        assert_eq!(initial["config"], json!({}));

        mgr.write_config_value("model", "upsert", &json!("gpt-5"), None)
            .await
            .unwrap();
        mgr.batch_write_config(
            &[
                ConfigBatchWriteEdit {
                    key_path: "features.audio".to_string(),
                    merge_strategy: "upsert".to_string(),
                    value: json!(true),
                },
                ConfigBatchWriteEdit {
                    key_path: "features.max_retries".to_string(),
                    merge_strategy: "replace".to_string(),
                    value: json!(3),
                },
            ],
            None,
            false,
        )
        .await
        .unwrap();

        let after = mgr.read_config(None, false).await.unwrap();
        assert_eq!(after["config"]["model"], "gpt-5");
        assert_eq!(after["config"]["features"]["audio"], true);
        assert_eq!(after["config"]["features"]["max_retries"], 3);
    }

    #[test]
    fn computer_use_elicitation_persists_allow_and_deny() {
        let dir = tempfile::tempdir().unwrap();
        let mgr = ConfigManager::new(dir.path().to_path_buf());
        let interceptor = ComputerUseElicitationInterceptor::new(mgr);

        let params = json!({ "app": "firefox" });
        assert_eq!(
            interceptor.intercept(&params),
            ElicitationOutcome::NeedsClientElicitation
        );

        interceptor
            .record_decision("firefox", ElicitationDecision::Allow)
            .unwrap();
        match interceptor.intercept(&params) {
            ElicitationOutcome::Resolved(v) => {
                assert_eq!(v["action"], "accept");
                assert_eq!(v["content"]["decision"], "allow");
            }
            _ => panic!("expected persisted allow resolution"),
        }

        interceptor
            .record_decision("firefox", ElicitationDecision::Deny)
            .unwrap();
        match interceptor.intercept(&params) {
            ElicitationOutcome::Resolved(v) => {
                assert_eq!(v["action"], "decline");
                assert_eq!(v["content"]["decision"], "deny");
            }
            _ => panic!("expected persisted deny resolution"),
        }
    }

    #[test]
    fn active_exec_registry_writes_and_cleans_up() {
        let dir = tempfile::tempdir().unwrap();
        let registry = ActiveExecRegistry::new(dir.path().join("active_execs"));
        let record_path;
        {
            let guard = registry
                .register(ActiveExecRecord {
                    exec_id: "exec-123".to_string(),
                    pid: 42,
                    thread_id: "default".to_string(),
                    started_at_ms: 1000,
                    source: None,
                    request_meta: None,
                })
                .unwrap();
            record_path = guard.path().to_path_buf();
            assert!(record_path.is_file());
            guard.update_source("console.log(1)".to_string()).unwrap();
            let raw = fs::read_to_string(&record_path).unwrap();
            assert!(raw.contains("console.log(1)"));
        }
        assert!(!record_path.exists());
    }

    #[test]
    fn authenticated_fetch_gaas_allowlist() {
        let fetcher = AuthenticatedFetch::new(RuntimeMode::GaasBrowser).unwrap();
        assert!(fetcher.validate_url("https://api.openai.com/v1/test").is_ok());
        assert!(fetcher.validate_url("http://api.openai.com/v1/test").is_err());
        assert!(fetcher.validate_url("https://evil.example.com/exfil").is_err());
        assert!(fetcher.validate_url("http://127.0.0.1:8080/admin").is_err());
    }
}
