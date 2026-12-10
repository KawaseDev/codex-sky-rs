use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;

use anyhow::Result;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::sync::Mutex;

use crate::config::{NodeReplConfig, RuntimeMode};
use crate::worker::{JsRuntimeManager, format_exec_error};

pub const STRICT_AUTO_REVIEW_MAX_BYTES: usize = 64_000;
const MAX_DEDUPED_TURNS: usize = 4096;
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";

pub const DEFAULT_SERVER_INSTRUCTIONS: &str = "Use `js` for `node_repl` execution with persistent, redeclarable top-level bindings, `js_reset` to clear bindings, and `js_add_node_module_dir` to add package directories.";

pub const DEFAULT_JS_TOOL_DESCRIPTION: &str = "Execute JavaScript in a persistent `node_repl` with top-level await. Top-level bindings persist until `js_reset` or an idle reset and can be redeclared. Use `const` for stable values and `let` for changing values. Use dynamic imports such as `await import(\"playwright\")`; top-level static imports and `node:process` are unavailable. Use `nodeRepl.write(value)` for output and `await nodeRepl.emitImage(image)` for images. Execution context is available through `nodeRepl.cwd`, `nodeRepl.homeDir`, `nodeRepl.tmpDir`, and `nodeRepl.requestMeta`. The default timeout is 30000 ms (30 seconds); increase `timeout_ms` for longer operations. Use `js_add_node_module_dir` when an additional package directory is required.";

pub const AUDIO_JS_TOOL_DESCRIPTION_SUFFIX: &str =
    " Use `await nodeRepl.emitAudio(audioDataUrl)` to return an `audio/*` data URL.";

pub const JS_RESET_RESULT_TEXT: &str = "js kernel reset";
pub const SANDBOX_CHANGED_RESET_TEXT: &str = "js sandbox changed; kernel reset, rerun your request";

struct McpState {
    initialized: bool,
    sandbox_state_meta: Option<Value>,
    thread_sandbox_states: HashMap<String, Value>,
    seen_turns: HashSet<(String, String)>,
    seen_turns_order: VecDeque<(String, String)>,
}

impl Default for McpState {
    fn default() -> Self {
        Self {
            initialized: false,
            sandbox_state_meta: None,
            thread_sandbox_states: HashMap::new(),
            seen_turns: HashSet::new(),
            seen_turns_order: VecDeque::new(),
        }
    }
}

impl McpState {
    /// Returns `true` if `(session_id, turn_id)` was already processed.
    fn check_and_record_turn(&mut self, session_id: String, turn_id: String) -> bool {
        let key = (session_id, turn_id);
        if self.seen_turns.contains(&key) {
            return true;
        }
        if self.seen_turns_order.len() >= MAX_DEDUPED_TURNS {
            if let Some(oldest) = self.seen_turns_order.pop_front() {
                self.seen_turns.remove(&oldest);
            }
        }
        self.seen_turns.insert(key.clone());
        self.seen_turns_order.push_back(key);
        false
    }

    /// Records the latest `codex/sandbox-state` for `thread_id`.
    /// Returns `true` if a previously known sandbox state changed.
    fn update_thread_sandbox_state(&mut self, thread_id: &str, new_state: Value) -> bool {
        if let Some(prev) = self.thread_sandbox_states.get(thread_id) {
            if *prev != new_state {
                self.thread_sandbox_states
                    .insert(thread_id.to_string(), new_state);
                return true;
            }
            return false;
        }
        if let Some(global_prev) = &self.sandbox_state_meta {
            let changed = *global_prev != new_state;
            self.thread_sandbox_states
                .insert(thread_id.to_string(), new_state);
            return changed;
        }
        self.thread_sandbox_states
            .insert(thread_id.to_string(), new_state);
        false
    }
}

/// Async JSON-RPC 2.0 MCP server for `node_repl`.
pub struct McpServer {
    runtime: Arc<JsRuntimeManager>,
    state: Arc<Mutex<McpState>>,
}

impl McpServer {
    pub fn new(config: NodeReplConfig) -> Result<Self, String> {
        let runtime = Arc::new(JsRuntimeManager::new(config)?);
        Ok(Self::with_runtime(runtime))
    }

    pub fn with_runtime(runtime: Arc<JsRuntimeManager>) -> Self {
        Self {
            runtime,
            state: Arc::new(Mutex::new(McpState::default())),
        }
    }

    pub fn runtime(&self) -> &Arc<JsRuntimeManager> {
        &self.runtime
    }

    /// Runs the MCP server over process stdin/stdout.
    pub async fn run_stdio(&self) -> Result<()> {
        let _reaper = self.runtime.start_idle_reaper();
        let stdin = tokio::io::stdin();
        let stdout = tokio::io::stdout();
        let res = self.run_io(stdin, stdout).await;
        self.runtime.shutdown_all().await;
        res
    }

    /// Runs the MCP JSON-RPC loop over arbitrary async reader/writer streams.
    /// Reads both NDJSON and `Content-Length` framed messages; writes newline-delimited JSON.
    pub async fn run_io<R, W>(&self, reader: R, mut writer: W) -> Result<()>
    where
        R: AsyncRead + Unpin,
        W: AsyncWrite + Unpin,
    {
        let mut buf_reader = BufReader::new(reader);

        // Support NODE_REPL_PRIVATE_KEYS_STDIN=1 one-shot startup line before MCP traffic.
        if self.runtime.config().private_keys_stdin {
            let mut key_line = String::new();
            let n = buf_reader.read_line(&mut key_line).await?;
            if n > 0 {
                let trimmed = key_line.trim();
                if !trimmed.is_empty() {
                    if let Ok(keys) = serde_json::from_str::<HashMap<String, String>>(trimmed) {
                        self.runtime.set_private_keys_once(keys);
                    } else if let Ok(val) = serde_json::from_str::<Value>(trimmed) {
                        if let Some(obj) = val
                            .get("keys")
                            .and_then(Value::as_object)
                            .or_else(|| val.as_object())
                        {
                            let keys: HashMap<String, String> = obj
                                .iter()
                                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                                .collect();
                            self.runtime.set_private_keys_once(keys);
                        }
                    }
                }
            }
        }

        while let Some(raw_msg) = read_framed_json(&mut buf_reader).await? {
            let parsed: Value = match serde_json::from_str(&raw_msg) {
                Ok(v) => v,
                Err(e) => {
                    let err_resp = jsonrpc_error(Value::Null, -32700, format!("Parse error: {e}"));
                    write_ndjson(&mut writer, &err_resp).await?;
                    continue;
                }
            };

            if let Some(response) = self.handle_message(parsed).await {
                write_ndjson(&mut writer, &response).await?;
            }
        }

        Ok(())
    }

    /// Dispatches a single JSON-RPC 2.0 request or notification.
    /// Returns `None` for notifications (no `id` field).
    pub async fn handle_message(&self, msg: Value) -> Option<Value> {
        let Some(obj) = msg.as_object() else {
            return Some(jsonrpc_error(
                Value::Null,
                -32600,
                "Invalid Request: expected JSON object",
            ));
        };

        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            return id.map(|req_id| {
                jsonrpc_error(req_id, -32600, "Invalid Request: missing 'method'")
            });
        };
        let params = obj.get("params").cloned().unwrap_or(Value::Null);

        match method {
            "initialize" => {
                let result = self.handle_initialize(&params).await;
                id.map(|req_id| jsonrpc_ok(req_id, result))
            }

            "ping" => id.map(|req_id| jsonrpc_ok(req_id, json!({}))),

            "notifications/initialized" => {
                self.state.lock().await.initialized = true;
                None
            }

            "notifications/private_keys" => {
                self.handle_private_keys(&params);
                None
            }

            "codex/sandbox-state/update" => {
                let new_state = params
                    .get("sandboxState")
                    .or_else(|| params.get("codex/sandbox-state"))
                    .cloned()
                    .unwrap_or(params);
                let changed = {
                    let mut st = self.state.lock().await;
                    let changed = st
                        .sandbox_state_meta
                        .as_ref()
                        .is_some_and(|prev| *prev != new_state);
                    st.sandbox_state_meta = Some(new_state);
                    st.thread_sandbox_states.clear();
                    changed
                };
                if changed {
                    self.runtime.reset_all_kernels().await;
                }
                id.map(|req_id| jsonrpc_ok(req_id, json!({})))
            }

            "codex/connection/open" => {
                let thread_id = params
                    .get("thread_id")
                    .or_else(|| params.get("threadId"))
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                let (lease_id, tid) = self.runtime.open_lease(thread_id).await;
                id.map(|req_id| {
                    jsonrpc_ok(
                        req_id,
                        json!({
                            "lease_id": lease_id,
                            "thread_id": tid
                        }),
                    )
                })
            }

            "codex/connection/release" => {
                let lease_id = params
                    .get("lease_id")
                    .or_else(|| params.get("leaseId"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let released = self.runtime.release_lease(lease_id).await;
                id.map(|req_id| jsonrpc_ok(req_id, json!({ "released": released })))
            }

            "tools/list" => {
                let tools = self.build_tools_list();
                id.map(|req_id| jsonrpc_ok(req_id, json!({ "tools": tools })))
            }

            "tools/call" => {
                let resp = self.handle_tools_call(&params).await;
                id.map(|req_id| match resp {
                    Ok(result) => jsonrpc_ok(req_id, result),
                    Err((code, message)) => jsonrpc_error(req_id, code, message),
                })
            }

            other => id.map(|req_id| {
                jsonrpc_error(req_id, -32601, format!("Method not found: {other}"))
            }),
        }
    }

    async fn handle_initialize(&self, params: &Value) -> Value {
        let protocol_version = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_PROTOCOL_VERSION);

        if let Some(meta) = params
            .get("_meta")
            .and_then(|m| {
                m.get("codex/sandbox-state")
                    .or_else(|| m.get("codex/sandbox-state-meta"))
            })
            .or_else(|| {
                params
                    .get("capabilities")
                    .and_then(|c| c.get("experimental"))
                    .and_then(|e| e.get("codex/sandbox-state-meta"))
                    .filter(|v| !v.as_object().is_some_and(Map::is_empty))
            })
        {
            self.state.lock().await.sandbox_state_meta = Some(meta.clone());
        }

        let cfg = self.runtime.config();
        let mut experimental = Map::new();
        experimental.insert("codex/sandbox-state-meta".to_string(), json!({}));
        experimental.insert("openai/private-keys".to_string(), json!({}));
        if cfg.runtime_mode == RuntimeMode::GaasBrowser {
            experimental.insert("openai/cloud-browser-auth-relay".to_string(), json!({}));
        }

        let server_name = cfg
            .tool_overrides
            .server_name
            .as_deref()
            .unwrap_or("node_repl");

        let mut result = json!({
            "protocolVersion": protocol_version,
            "capabilities": {
                "tools": {
                    "listChanged": false
                },
                "experimental": experimental
            },
            "serverInfo": {
                "name": server_name,
                "version": env!("CARGO_PKG_VERSION")
            }
        });

        let instructions = cfg
            .tool_overrides
            .instructions
            .clone()
            .unwrap_or_else(|| DEFAULT_SERVER_INSTRUCTIONS.to_string());
        result["instructions"] = Value::String(instructions);

        result
    }

    fn handle_private_keys(&self, params: &Value) {
        let map_obj = params
            .get("keys")
            .and_then(Value::as_object)
            .or_else(|| params.as_object());
        if let Some(obj) = map_obj {
            let keys: HashMap<String, String> = obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            self.runtime.set_private_keys_once(keys);
        }
    }

    pub fn build_tools_list(&self) -> Vec<Value> {
        let cfg = self.runtime.config();

        let js_desc = if cfg.enable_audio {
            format!("{DEFAULT_JS_TOOL_DESCRIPTION}{AUDIO_JS_TOOL_DESCRIPTION_SUFFIX}")
        } else {
            DEFAULT_JS_TOOL_DESCRIPTION.to_string()
        };

        let mut tools = vec![
            json!({
                "name": "js",
                "title": "Run JavaScript",
                "description": js_desc,
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "code": {
                            "type": "string",
                            "description": "JavaScript code to execute with top-level await."
                        },
                        "title": {
                            "type": "string",
                            "description": "Short user-facing description of what the code does."
                        },
                        "timeout_ms": {
                            "type": "integer",
                            "minimum": 1,
                            "description": "Optional execution timeout in milliseconds. Defaults to 30000 (30 seconds) when omitted."
                        },
                        "thread_id": {
                            "type": "string",
                            "description": "Optional isolated kernel thread identifier."
                        }
                    },
                    "required": ["code"],
                    "additionalProperties": false
                },
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": false,
                    "openWorldHint": true
                }
            }),
            json!({
                "name": "js_add_node_module_dir",
                "title": "Add Node Module Directory",
                "description": "Add an absolute `node_modules` directory for package imports. The directory remains available after `js_reset`.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": {
                            "type": "string",
                            "description": "Absolute path to a node_modules directory to add to Node package resolution."
                        },
                        "thread_id": {
                            "type": "string",
                            "description": "Optional isolated kernel thread identifier."
                        }
                    },
                    "required": ["path"],
                    "additionalProperties": false
                },
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                }
            }),
            json!({
                "name": "js_reset",
                "title": "Reset JavaScript Kernel",
                "description": "Reset the JavaScript kernel and clear all bindings.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "thread_id": {
                            "type": "string",
                            "description": "Optional isolated kernel thread identifier."
                        }
                    },
                    "additionalProperties": false
                },
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": true,
                    "idempotentHint": true,
                    "openWorldHint": false
                }
            }),
            json!({
                "name": "turn_ended",
                "title": "Turn Ended",
                "description": "Notify trusted libraries that a Codex turn ended. Repeated notifications for the same session and turn are ignored.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "event": {
                            "type": "string",
                            "description": "Lifecycle event name."
                        },
                        "session_id": {
                            "type": "string",
                            "description": "Conversation session identifier."
                        },
                        "turn_id": {
                            "type": "string",
                            "description": "Completed turn identifier."
                        },
                        "thread_id": {
                            "type": "string",
                            "description": "Optional isolated kernel thread identifier."
                        }
                    },
                    "required": ["session_id", "turn_id"],
                    "additionalProperties": false
                },
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": true,
                    "openWorldHint": false
                },
                "_meta": {
                    "ui": {
                        "visibility": []
                    }
                }
            }),
        ];

        // Apply configured NODE_REPL_TOOL_OVERRIDES.
        for tool in &mut tools {
            if let Some(name) = tool
                .get("name")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
            {
                if let Some(ov) = cfg.tool_overrides.tools.get(&name) {
                    if let Some(title) = &ov.title {
                        tool["title"] = Value::String(title.clone());
                    }
                    if let Some(desc) = &ov.description {
                        tool["description"] = Value::String(desc.clone());
                    }
                    if let Some(ann) = &ov.annotations {
                        tool["annotations"] = ann.clone();
                    }
                }
            }
        }

        tools
    }

    async fn handle_tools_call(&self, params: &Value) -> Result<Value, (i32, String)> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Missing required parameter 'name'".to_string()))?;
        let arguments = params
            .get("arguments")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let request_meta = params.get("_meta").cloned();

        match name {
            "js" => self.call_js(&arguments, request_meta).await,
            "js_add_node_module_dir" => self.call_add_node_module_dir(&arguments).await,
            "js_reset" => self.call_js_reset(&arguments).await,
            "turn_ended" => self.call_turn_ended(&arguments).await,
            other => Err((-32602, format!("Unknown tool: '{other}'"))),
        }
    }

    async fn call_js(
        &self,
        args: &Map<String, Value>,
        request_meta: Option<Value>,
    ) -> Result<Value, (i32, String)> {
        let code = args
            .get("code")
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Missing required string argument 'code'".to_string()))?;
        let timeout_ms = args.get("timeout_ms").and_then(Value::as_u64);
        let thread_id = args
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("default");

        // Detect `codex/sandbox-state` changes in `_meta` and reset the kernel if changed.
        if let Some(sandbox_state) = request_meta
            .as_ref()
            .and_then(|m| m.get("codex/sandbox-state"))
            .cloned()
        {
            let changed = self
                .state
                .lock()
                .await
                .update_thread_sandbox_state(thread_id, sandbox_state);
            if changed {
                let _ = self.runtime.reset(thread_id).await;
                return Ok(tool_error(SANDBOX_CHANGED_RESET_TEXT.to_string(), None));
            }
        }

        let cfg = self.runtime.config();
        if cfg.is_strict_auto_review_active() && code.len() > STRICT_AUTO_REVIEW_MAX_BYTES {
            return Ok(tool_error(
                format!(
                    "Code exceeds maximum allowed length of {STRICT_AUTO_REVIEW_MAX_BYTES} bytes under strict auto-review"
                ),
                None,
            ));
        }

        let traceparent = request_meta
            .as_ref()
            .and_then(|m| m.get("traceparent"))
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);

        let effective_meta = request_meta.or_else(|| cfg.request_meta.clone());

        match self
            .runtime
            .exec(thread_id, code, timeout_ms, effective_meta, traceparent)
            .await
        {
            Ok(out) => {
                let mut content: Vec<Value> = Vec::new();

                if !out.output.is_empty() {
                    content.push(json!({ "type": "text", "text": out.output }));
                }
                for named in out.named_outputs {
                    if !named.is_empty() {
                        content.push(json!({ "type": "text", "text": named }));
                    }
                }
                for item in out.content_items {
                    if !item.is_empty() {
                        content.push(json!({ "type": "text", "text": item }));
                    }
                }
                content.extend(out.emitted_media);

                let mut meta = out.response_meta;
                meta.insert(
                    "codex/nodeReplExecutionDurationMs".to_string(),
                    json!(out.duration_ms),
                );
                if let Some(trace) = out.trace {
                    meta.insert("codex/nodeReplTrace".to_string(), trace);
                }

                if !out.ok {
                    let err_text = format_exec_error(out.error.as_deref(), None);
                    content.push(json!({ "type": "text", "text": err_text }));
                    return Ok(json!({
                        "content": content,
                        "isError": true,
                        "_meta": meta
                    }));
                }

                if content.is_empty() {
                    content.push(json!({ "type": "text", "text": "" }));
                }

                Ok(json!({
                    "content": content,
                    "isError": false,
                    "_meta": meta
                }))
            }
            Err(err) => Ok(tool_error(err, None)),
        }
    }

    async fn call_add_node_module_dir(
        &self,
        args: &Map<String, Value>,
    ) -> Result<Value, (i32, String)> {
        let dir = args
            .get("path")
            .or_else(|| args.get("dir"))
            .and_then(Value::as_str)
            .ok_or_else(|| (-32602, "Missing required string argument 'path'".to_string()))?;
        let thread_id = args
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("default");

        match self.runtime.add_node_module_dir(thread_id, dir).await {
            Ok(canonical) => Ok(json!({
                "content": [{
                    "type": "text",
                    "text": format!("Added Node module directory: {}", canonical.display())
                }],
                "isError": false
            })),
            Err(err) => Ok(tool_error(err, None)),
        }
    }

    async fn call_js_reset(&self, args: &Map<String, Value>) -> Result<Value, (i32, String)> {
        let thread_id = args
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("default");

        match self.runtime.reset(thread_id).await {
            Ok(()) => Ok(json!({
                "content": [{
                    "type": "text",
                    "text": JS_RESET_RESULT_TEXT
                }],
                "isError": false
            })),
            Err(err) => Ok(tool_error(err, None)),
        }
    }

    async fn call_turn_ended(&self, args: &Map<String, Value>) -> Result<Value, (i32, String)> {
        let session_id = args
            .get("session_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                (
                    -32602,
                    "Missing required string argument 'session_id'".to_string(),
                )
            })?;
        let turn_id = args
            .get("turn_id")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                (
                    -32602,
                    "Missing required string argument 'turn_id'".to_string(),
                )
            })?;
        let thread_id = args
            .get("thread_id")
            .and_then(Value::as_str)
            .unwrap_or("default");

        let is_duplicate = self
            .state
            .lock()
            .await
            .check_and_record_turn(session_id.to_string(), turn_id.to_string());

        if is_duplicate {
            return Ok(json!({
                "content": [{
                    "type": "text",
                    "text": "turn_ended already processed (duplicate ignored)"
                }],
                "isError": false,
                "_meta": {
                    "deduplicated": true
                }
            }));
        }

        match self.runtime.turn_ended(thread_id, session_id, turn_id).await {
            Ok(()) => Ok(json!({
                "content": [{
                    "type": "text",
                    "text": "turn_ended processed"
                }],
                "isError": false,
                "_meta": {
                    "deduplicated": false
                }
            })),
            Err(err) => Ok(tool_error(err, None)),
        }
    }
}

fn jsonrpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn jsonrpc_error(id: Value, code: i32, message: impl Into<String>) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message.into()
        }
    })
}

fn tool_error(message: String, meta: Option<Map<String, Value>>) -> Value {
    let mut obj = json!({
        "content": [{
            "type": "text",
            "text": message
        }],
        "isError": true
    });
    if let Some(m) = meta {
        obj["_meta"] = Value::Object(m);
    }
    obj
}

async fn write_ndjson<W: AsyncWrite + Unpin>(writer: &mut W, msg: &Value) -> Result<()> {
    let mut line = serde_json::to_string(msg)?;
    line.push('\n');
    writer.write_all(line.as_bytes()).await?;
    writer.flush().await?;
    Ok(())
}

/// Reads either a newline-delimited JSON line OR a `Content-Length: N\r\n\r\n<body...>` frame.
async fn read_framed_json<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
) -> Result<Option<String>> {
    loop {
        let mut line = String::new();
        let n = reader.read_line(&mut line).await?;
        if n == 0 {
            return Ok(None);
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        // NDJSON message directly on line
        if trimmed.starts_with('{') || trimmed.starts_with('[') {
            return Ok(Some(trimmed.to_string()));
        }

        // LSP / MCP Content-Length header framing
        let mut content_length: Option<usize> = parse_content_length_header(trimmed);
        loop {
            let mut header_line = String::new();
            let h = reader.read_line(&mut header_line).await?;
            if h == 0 {
                return Ok(None);
            }
            let h_trimmed = header_line.trim();
            if h_trimmed.is_empty() {
                break;
            }
            if let Some(len) = parse_content_length_header(h_trimmed) {
                content_length = Some(len);
            }
        }

        if let Some(len) = content_length {
            let mut body = vec![0u8; len];
            reader.read_exact(&mut body).await?;
            let text = String::from_utf8(body)?;
            return Ok(Some(text));
        }
    }
}

fn parse_content_length_header(line: &str) -> Option<usize> {
    let (name, val) = line.split_once(':')?;
    if name.trim().eq_ignore_ascii_case("content-length") {
        val.trim().parse::<usize>().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServerAndToolInfoOverrides;
    use crate::worker::{ServiceFuture, TrustedServiceHandler};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingHandler {
        turn_ended_calls: Arc<AtomicUsize>,
    }

    impl TrustedServiceHandler for CountingHandler {
        fn handle_rpc<'a>(
            &'a self,
            _service: &'a str,
            request: Value,
            _request_meta: Option<&'a Value>,
        ) -> ServiceFuture<'a> {
            Box::pin(async move { Ok(json!({ "echo": request })) })
        }

        fn on_turn_ended<'a>(
            &'a self,
            _session_id: &'a str,
            _turn_id: &'a str,
        ) -> ServiceFuture<'a> {
            let counter = Arc::clone(&self.turn_ended_calls);
            Box::pin(async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Ok(Value::Null)
            })
        }
    }

    #[tokio::test]
    async fn mcp_initialize_and_tools_list() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");
        cfg.runtime_mode = RuntimeMode::GaasBrowser;
        cfg.enable_audio = true;
        cfg.tool_overrides = ServerAndToolInfoOverrides::parse_json(
            r#"{"instructions":"custom instructions","tools":{"js":{"title":"Custom JS"}}}"#,
        )
        .unwrap();

        let server = McpServer::new(cfg).unwrap();

        let init_resp = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "test", "version": "0.1" }
                }
            }))
            .await
            .unwrap();

        let exp = &init_resp["result"]["capabilities"]["experimental"];
        assert!(exp.get("codex/sandbox-state-meta").is_some());
        assert!(exp.get("openai/private-keys").is_some());
        assert!(exp.get("openai/cloud-browser-auth-relay").is_some());
        assert_eq!(init_resp["result"]["instructions"], "custom instructions");

        let list_resp = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/list",
                "params": {}
            }))
            .await
            .unwrap();

        let tools = list_resp["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 4);
        let names: Vec<&str> = tools
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["js", "js_add_node_module_dir", "js_reset", "turn_ended"]
        );
        assert_eq!(tools[0]["title"], "Custom JS");
        assert!(tools[0]["description"]
            .as_str()
            .unwrap()
            .ends_with(AUDIO_JS_TOOL_DESCRIPTION_SUFFIX));
        assert_eq!(tools[1]["inputSchema"]["required"], json!(["path"]));
        assert_eq!(tools[3]["_meta"]["ui"]["visibility"], json!([]));
    }

    #[tokio::test]
    async fn js_reset_and_sandbox_state_change_return_exact_strings() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.disable_sandbox = true;
        cfg.codex_home = tmp.path().join("codex");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");

        let server = McpServer::new(cfg).unwrap();

        let reset_resp = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": { "name": "js_reset", "arguments": {} }
            }))
            .await
            .unwrap();
        assert_eq!(reset_resp["result"]["isError"], false);
        assert_eq!(
            reset_resp["result"]["content"][0]["text"],
            JS_RESET_RESULT_TEXT
        );

        // First call establishes sandbox state
        let call1 = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "js",
                    "arguments": { "code": "const x = 1; console.log(x);" },
                    "_meta": { "codex/sandbox-state": { "mode": "read-only" } }
                }
            }))
            .await
            .unwrap();
        assert_eq!(call1["result"]["isError"], false);
        assert_eq!(call1["result"]["content"][0]["text"], "1");

        // Second call with changed sandbox state resets kernel with exact message
        let call2 = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {
                    "name": "js",
                    "arguments": { "code": "console.log(x);" },
                    "_meta": { "codex/sandbox-state": { "mode": "workspace-write" } }
                }
            }))
            .await
            .unwrap();
        assert_eq!(call2["result"]["isError"], true);
        assert_eq!(
            call2["result"]["content"][0]["text"],
            SANDBOX_CHANGED_RESET_TEXT
        );

        server.runtime().shutdown_all().await;
    }

    #[tokio::test]
    async fn turn_ended_deduplicates_session_and_turn_id() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");

        let server = McpServer::new(cfg).unwrap();
        let counter = Arc::new(AtomicUsize::new(0));
        server.runtime().register_trusted_service(
            "sky",
            Arc::new(CountingHandler {
                turn_ended_calls: Arc::clone(&counter),
            }),
        );

        let call_req = |id: i64, session_id: &str, turn_id: &str| {
            json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/call",
                "params": {
                    "name": "turn_ended",
                    "arguments": {
                        "session_id": session_id,
                        "turn_id": turn_id
                    }
                }
            })
        };

        let r1 = server
            .handle_message(call_req(1, "sess-1", "turn-1"))
            .await
            .unwrap();
        assert_eq!(r1["result"]["_meta"]["deduplicated"], false);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        let r2 = server
            .handle_message(call_req(2, "sess-1", "turn-1"))
            .await
            .unwrap();
        assert_eq!(r2["result"]["_meta"]["deduplicated"], true);
        assert_eq!(counter.load(Ordering::SeqCst), 1);

        let r3 = server
            .handle_message(call_req(3, "sess-1", "turn-2"))
            .await
            .unwrap();
        assert_eq!(r3["result"]["_meta"]["deduplicated"], false);
        assert_eq!(counter.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn strict_auto_review_rejects_oversized_js_code() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");
        cfg.force_strict_auto_review = true;

        let server = McpServer::new(cfg).unwrap();
        let huge_code = "a".repeat(STRICT_AUTO_REVIEW_MAX_BYTES + 1);
        let resp = server
            .handle_message(json!({
                "jsonrpc": "2.0",
                "id": 10,
                "method": "tools/call",
                "params": {
                    "name": "js",
                    "arguments": { "code": huge_code }
                }
            }))
            .await
            .unwrap();
        assert_eq!(resp["result"]["isError"], true);
        assert!(resp["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("64000"));
    }

    #[tokio::test]
    async fn framing_handles_both_content_length_and_ndjson() {
        let tmp = tempfile::tempdir().unwrap();
        let mut cfg = NodeReplConfig::default();
        cfg.codex_home = tmp.path().join("codex");
        cfg.active_exec_registry_dir = cfg.codex_home.join("active_execs");
        let server = McpServer::new(cfg).unwrap();

        let msg1 = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let msg2 = r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#;
        let input = format!("Content-Length: {}\r\n\r\n{}{}\n", msg1.len(), msg1, msg2);

        let mut output = Vec::new();
        server
            .run_io(input.as_bytes(), &mut output)
            .await
            .unwrap();

        let out_str = String::from_utf8(output).unwrap();
        let lines: Vec<Value> = out_str
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["id"], 1);
        assert_eq!(lines[1]["id"], 2);
    }
}
