use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Output event captured by `worker-runtime.js` (`console.*` -> `"line"`, `nodeRepl.write` -> `"write"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkerOutputEvent {
    pub kind: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
}

/// Backwards-compatible alias for `WorkerOutputEvent`.
pub type OutputEvent = WorkerOutputEvent;

/// Single HTTP header entry used by `authenticated_fetch` / `authenticated_fetch_result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FetchHeader {
    pub name: String,
    pub value: String,
}

/// Request payload nested inside `authenticated_fetch` from `privileged-node-repl.js`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatedFetchRequest {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<FetchHeader>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
}

/// Response payload nested inside `authenticated_fetch_result` to `privileged-node-repl.js`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthenticatedFetchResponse {
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(default)]
    pub headers: Vec<FetchHeader>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
}

/// Single OTel audit log record from `privileged-node-repl.js` (`otel_logs`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OtelLogRecord {
    pub name: String,
    #[serde(default)]
    pub attributes: Value,
}

/// Single edit item inside `batch_write_config`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigBatchWriteEdit {
    pub key_path: String,
    pub merge_strategy: String,
    pub value: Value,
}

/// Operations supported by `ConfigManager` (1:1 with `privileged-node-repl-config.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ConfigAction {
    ReadToml {
        path: String,
    },
    WriteToml {
        path: String,
        value: Value,
    },
    ReadConfig {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        #[serde(default)]
        include_layers: bool,
    },
    ReadConfigRequirements {},
    WriteConfigValue {
        key_path: String,
        merge_strategy: String,
        value: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_version: Option<String>,
    },
    BatchWriteConfig {
        edits: Vec<ConfigBatchWriteEdit>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_version: Option<String>,
        #[serde(default)]
        reload_user_config: bool,
    },
}

/// Operations supported by `NativePipeBroker` (1:1 with `privileged-node-repl.js`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum NativePipeRequestOp {
    Connect {
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
    Write {
        connection_id: String,
        data_base64: String,
    },
    Close {
        connection_id: String,
    },
}

/// Host -> `kernel.js` JSONL messages (1:1 with `kernel.js` & `worker-runtime.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostToKernel {
    Exec {
        id: String,
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_meta: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        form_elicitation_supported: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cloud_browser_auth_relay_version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gaas_browser_config: Option<Value>,
    },
    AddNodeModuleDir {
        path: String,
    },
    EmitImageResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    EmitAudioResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    ElicitationResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Value>,
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AuthenticatedFetchResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<AuthenticatedFetchResponse>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    PrivilegedResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    TrustedServiceResponse {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error_kind: Option<String>,
        #[serde(default)]
        output: Vec<WorkerOutputEvent>,
        #[serde(default)]
        content_items: Vec<String>,
    },
    NativePipeResponse {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    NativePipeData {
        connection_id: String,
        data_base64: String,
    },
    NativePipeClosed {
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// `kernel.js` -> Host JSONL messages (1:1 with `kernel.js` & `worker-runtime.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum KernelToHost {
    ExecRedactedSource {
        id: String,
        source: String,
    },
    SubmittedCodeComplete {
        exec_id: String,
        #[serde(default)]
        execution_duration_ms: Option<u64>,
    },
    EmitImage {
        id: String,
        exec_id: String,
        image_url: String,
    },
    EmitAudio {
        id: String,
        exec_id: String,
        audio_url: String,
    },
    TrustedServiceRequest {
        id: String,
        exec_id: String,
        service: String,
        request: Value,
    },
    TrustedServiceHooks {
        id: String,
        exec_id: String,
    },
    ExecResult {
        id: String,
        ok: bool,
        #[serde(default)]
        output: String,
        #[serde(default)]
        named_outputs: Vec<String>,
        #[serde(default)]
        content_items: Vec<String>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        error_kind: Option<String>,
    },
}

/// Host -> `trusted-worker.js` JSONL messages (1:1 with `trusted-worker.js`, `worker-runtime.js`,
/// and `privileged-node-repl.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TrustedWorkerRequest {
    PrivateKeys {
        keys: HashMap<String, String>,
    },
    Service {
        id: String,
        exec_id: String,
        service: String,
        request: Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_meta: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        form_elicitation_supported: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cloud_browser_auth_relay_version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gaas_browser_config: Option<Value>,
    },
    RunHooks {
        id: String,
        exec_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_meta: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        form_elicitation_supported: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cloud_browser_auth_relay_version: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gaas_browser_config: Option<Value>,
    },
    TurnEnded {
        id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        exec_id: Option<String>,
        event: Value,
    },
    EmitImageResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    EmitAudioResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    ElicitationResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        action: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content: Option<Value>,
        #[serde(rename = "_meta", default, skip_serializing_if = "Option::is_none")]
        meta: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    AuthenticatedFetchResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        response: Option<AuthenticatedFetchResponse>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    PrivilegedResult {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    NativePipeResponse {
        id: String,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    NativePipeData {
        connection_id: String,
        data_base64: String,
    },
    NativePipeClosed {
        connection_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// `trusted-worker.js` -> Host JSONL messages (1:1 with `trusted-worker.js`, `worker-runtime.js`,
/// `privileged-node-repl.js`, and `privileged-node-repl-config.js`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TrustedWorkerToHost {
    TrustedServiceResponse {
        id: String,
        ok: bool,
        #[serde(default)]
        value: Option<Value>,
        #[serde(default)]
        error: Option<String>,
        #[serde(default)]
        error_kind: Option<String>,
        #[serde(default)]
        output: Vec<WorkerOutputEvent>,
        #[serde(default)]
        content_items: Vec<String>,
    },
    TurnEndedResult {
        id: String,
    },
    ResponseMeta {
        id: String,
        response_meta: Value,
    },
    ResponseMetaTrace {
        id: String,
        trace: Value,
    },
    EmitImage {
        id: String,
        exec_id: String,
        image_url: String,
    },
    EmitAudio {
        id: String,
        exec_id: String,
        audio_url: String,
    },
    Elicit {
        id: String,
        exec_id: String,
        message: String,
        requested_schema: Value,
        #[serde(default)]
        meta: Option<Value>,
    },
    AuthenticatedFetch {
        id: String,
        exec_id: String,
        request: AuthenticatedFetchRequest,
    },
    AuthenticatedFetchCancel {
        id: String,
    },
    ConfigAction {
        id: String,
        exec_id: String,
        #[serde(flatten)]
        action: ConfigAction,
    },
    LaunchServicesAction {
        id: String,
        exec_id: String,
        action: String,
        #[serde(default)]
        application_path: Option<String>,
        #[serde(default)]
        bundle_identifier: Option<String>,
    },
    OtelLogs {
        exec_id: String,
        #[serde(default)]
        records: Vec<OtelLogRecord>,
    },
    SuspendTimeout {
        #[serde(default)]
        exec_id: Option<String>,
    },
    ResumeTimeout {
        #[serde(default)]
        exec_id: Option<String>,
    },
    NativePipeRequest {
        id: String,
        #[serde(flatten)]
        op: NativePipeRequestOp,
    },
}

/// JSON record written atomically into `$CODEX_HOME/node_repl/active_execs/<exec_id>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActiveExecRecord {
    pub exec_id: String,
    pub pid: u32,
    pub thread_id: String,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_meta: Option<Value>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn kernel_wire_messages_match_exact_js_schema() {
        let add_dir = HostToKernel::AddNodeModuleDir {
            path: "/opt/app/node_modules".to_string(),
        };
        let v = serde_json::to_value(&add_dir).unwrap();
        assert_eq!(
            v,
            json!({ "type": "add_node_module_dir", "path": "/opt/app/node_modules" })
        );

        let resp = HostToKernel::TrustedServiceResponse {
            id: "e1-trusted-rpc-0".to_string(),
            ok: true,
            value: Some(json!({ "target": "linux" })),
            error: None,
            error_kind: None,
            output: vec![],
            content_items: vec![],
        };
        let rv = serde_json::to_value(&resp).unwrap();
        assert_eq!(rv["type"], "trusted_service_response");
        assert_eq!(rv["value"]["target"], "linux");
        assert_eq!(rv["output"], json!([]));
        assert_eq!(rv["content_items"], json!([]));

        let exec_res: KernelToHost = serde_json::from_str(
            r#"{"type":"exec_result","content_items":["x"],"id":"e1","ok":true,"output":"hi","named_outputs":["slot"],"error":null}"#,
        )
        .unwrap();
        match exec_res {
            KernelToHost::ExecResult {
                id,
                ok,
                output,
                named_outputs,
                content_items,
                error,
                error_kind,
            } => {
                assert_eq!(id, "e1");
                assert!(ok);
                assert_eq!(output, "hi");
                assert_eq!(named_outputs, vec!["slot"]);
                assert_eq!(content_items, vec!["x"]);
                assert!(error.is_none());
                assert!(error_kind.is_none());
            }
            other => panic!("unexpected: {other:?}"),
        }

        let complete: KernelToHost = serde_json::from_str(
            r#"{"type":"submitted_code_complete","exec_id":"e1","execution_duration_ms":42}"#,
        )
        .unwrap();
        assert_eq!(
            complete,
            KernelToHost::SubmittedCodeComplete {
                exec_id: "e1".to_string(),
                execution_duration_ms: Some(42),
            }
        );

        let hooks: KernelToHost = serde_json::from_str(
            r#"{"type":"trusted_service_hooks","id":"e1-trusted-rpc-1","exec_id":"e1"}"#,
        )
        .unwrap();
        assert_eq!(
            hooks,
            KernelToHost::TrustedServiceHooks {
                id: "e1-trusted-rpc-1".to_string(),
                exec_id: "e1".to_string(),
            }
        );
    }

    #[test]
    fn trusted_worker_flattened_config_and_native_pipe_messages_deserialize() {
        let cfg_read: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"config_action","action":"read_toml","path":"computer-use/config.toml","id":"e1-privileged-0","exec_id":"e1"}"#,
        )
        .unwrap();
        assert!(matches!(
            cfg_read,
            TrustedWorkerToHost::ConfigAction {
                action: ConfigAction::ReadToml { .. },
                ..
            }
        ));

        let cfg_reqs: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"config_action","action":"read_config_requirements","id":"e1-privileged-1","exec_id":"e1"}"#,
        )
        .unwrap();
        assert!(matches!(
            cfg_reqs,
            TrustedWorkerToHost::ConfigAction {
                action: ConfigAction::ReadConfigRequirements {},
                ..
            }
        ));

        let cfg_batch: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"config_action","action":"batch_write_config","edits":[{"key_path":"a.b","merge_strategy":"upsert","value":1}],"expected_version":null,"reload_user_config":true,"id":"e1-privileged-2","exec_id":"e1"}"#,
        )
        .unwrap();
        assert!(matches!(
            cfg_batch,
            TrustedWorkerToHost::ConfigAction {
                action: ConfigAction::BatchWriteConfig {
                    reload_user_config: true,
                    ..
                },
                ..
            }
        ));

        let pipe_connect: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"native_pipe_request","id":"native-pipe-0","op":"connect","path":"/tmp/x.sock"}"#,
        )
        .unwrap();
        assert_eq!(
            pipe_connect,
            TrustedWorkerToHost::NativePipeRequest {
                id: "native-pipe-0".to_string(),
                op: NativePipeRequestOp::Connect {
                    path: "/tmp/x.sock".to_string(),
                    timeout_ms: None,
                },
            }
        );

        let pipe_write: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"native_pipe_request","id":"native-pipe-1","op":"write","connection_id":"c1","data_base64":"aGk="}"#,
        )
        .unwrap();
        assert_eq!(
            pipe_write,
            TrustedWorkerToHost::NativePipeRequest {
                id: "native-pipe-1".to_string(),
                op: NativePipeRequestOp::Write {
                    connection_id: "c1".to_string(),
                    data_base64: "aGk=".to_string(),
                },
            }
        );

        let fetch_msg: TrustedWorkerToHost = serde_json::from_str(
            r#"{"type":"authenticated_fetch","id":"f0","exec_id":"e1","request":{"method":"POST","url":"https://api.openai.com/v1","headers":[{"name":"x-test","value":"1"}],"body_base64":"AA=="}}"#,
        )
        .unwrap();
        assert!(matches!(
            fetch_msg,
            TrustedWorkerToHost::AuthenticatedFetch { .. }
        ));

        let elicit_res = TrustedWorkerRequest::ElicitationResult {
            id: "el0".to_string(),
            ok: true,
            action: Some("accept".to_string()),
            content: Some(json!({ "ok": true })),
            meta: Some(json!({ "source": "test" })),
            error: None,
        };
        let ev = serde_json::to_value(&elicit_res).unwrap();
        assert_eq!(ev["type"], "elicitation_result");
        assert_eq!(ev["action"], "accept");
        assert_eq!(ev["_meta"]["source"], "test");
    }
}
