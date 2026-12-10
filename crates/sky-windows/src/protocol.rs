use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use sky_protocol::{
    Direction, MouseButton, PasteFormat, PointF64, Win2Window, Win3Window, Win3WindowChangedEvent,
    WinAccessibilityState, WinScreenshot, WindowsApprovalRequest,
};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};

use crate::input::{
    WindowsScreenshotSpace, build_cf_html, markdown_to_html, parse_key_chord, validate_click,
    validate_scroll_element_pages, validate_secondary_action,
};
use crate::overlay::OverlayConfig;
use crate::policy::{AppPolicyDecision, AppPolicyEngine};
use crate::uia::{
    AccessibilityTreeTransformation, UiaSnapshot, WindowsAccessibilityTreeRevision,
    traverse_uia_tree,
};
use crate::windows_native::{
    ClipboardPastePayload, DesktopGeometry, NativeWindowInfo, WindowsBackend,
};

/// Exact framing & protocol limits matching `codex-computer-use.exe` and `codex-computer-use-swift.exe`.
pub const MAX_STDIN_LINE_BYTES: usize = 1_048_576; // 1 MiB
pub const MAX_STDOUT_QUEUE_BYTES: usize = 16_777_216; // 16 MiB
pub const MAX_WINDOW_CHANGED_EVENT_BYTES: usize = 131_072; // 128 KiB
pub const NATIVE_PIPE_MAX_TX_BYTES: usize = 8_388_608; // 8 MiB
pub const NATIVE_PIPE_MAX_RX_BYTES: usize = 67_108_864; // 64 MiB

/// Exit code emitted when the user presses the physical Escape key.
pub const EXIT_CODE_ESCAPE_INTERRUPT: i32 = 130;

/// Canonical error message returned on physical Escape interruption.
pub const ESCAPE_INTERRUPT_ERROR_MESSAGE: &str = "Computer Use was stopped by the user with the physical Escape key. Stop your work, do not call further Computer Use tools in this turn, and send a final message noting that the user stopped Computer Use.";

/// Canonical Full Desktop screenshot-before-input guard error messages.
pub const DESKTOP_GEOMETRY_CHANGED_ERROR: &str = "Desktop geometry changed; take another screenshot";
pub const DESKTOP_SCREENSHOT_REQUIRED_ERROR: &str =
    "Take a new desktop screenshot before sending input";

/// Header/meta key carrying an approved Windows app name on retry.
pub const META_APPROVED_APP_KEY: &str = "x-oai-cua-approved-app";

/// Default per-page UIA character budget before pagination kicks in.
pub const DEFAULT_UIA_PAGE_MAX_CHARS: usize = 48_000;

/// Sanitize a path segment (`session_id` / `turn_id`) so it cannot escape the interrupts cache directory.
pub fn sanitize_path_segment(segment: &str) -> String {
    let cleaned: String = segment
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_matches('.');
    if cleaned.is_empty() {
        "default".to_string()
    } else {
        cleaned.to_string()
    }
}

/// Exact interrupt marker path:
/// `<CODEX_HOME>/cache/computer-use/interrupts/<sanitized_session>/<sanitized_turn>`.
pub fn interrupt_marker_path(codex_home: &Path, session_id: &str, turn_id: &str) -> PathBuf {
    codex_home
        .join("cache")
        .join("computer-use")
        .join("interrupts")
        .join(sanitize_path_segment(session_id))
        .join(sanitize_path_segment(turn_id))
}

/// Persist the Escape interrupt marker file for `(session_id, turn_id)`.
pub fn write_interrupt_marker(
    codex_home: &Path,
    session_id: &str,
    turn_id: &str,
) -> std::io::Result<PathBuf> {
    let path = interrupt_marker_path(codex_home, session_id, turn_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, ESCAPE_INTERRUPT_ERROR_MESSAGE)?;
    Ok(path)
}

/// Check whether an Escape interrupt marker file exists for `(session_id, turn_id)`.
pub fn has_interrupt_marker(codex_home: &Path, session_id: &str, turn_id: &str) -> bool {
    interrupt_marker_path(codex_home, session_id, turn_id).is_file()
}

/// Remove an Escape interrupt marker file if present.
pub fn clear_interrupt_marker(
    codex_home: &Path,
    session_id: &str,
    turn_id: &str,
) -> std::io::Result<()> {
    let path = interrupt_marker_path(codex_home, session_id, turn_id);
    if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Write a 4-byte little-endian length-prefixed native pipe frame enforcing the 8 MiB TX limit.
pub async fn write_native_pipe_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
) -> Result<(), String> {
    if payload.len() > NATIVE_PIPE_MAX_TX_BYTES {
        return Err(format!(
            "Native pipe outbound payload ({} bytes) exceeds max TX limit ({NATIVE_PIPE_MAX_TX_BYTES} bytes)",
            payload.len()
        ));
    }
    let len_u32 = u32::try_from(payload.len())
        .map_err(|_| "Native pipe payload exceeds u32 length".to_string())?;
    writer
        .write_all(&len_u32.to_le_bytes())
        .await
        .map_err(|e| format!("Failed writing native pipe frame header: {e}"))?;
    writer
        .write_all(payload)
        .await
        .map_err(|e| format!("Failed writing native pipe frame payload: {e}"))?;
    writer
        .flush()
        .await
        .map_err(|e| format!("Failed flushing native pipe frame: {e}"))
}

/// Read a 4-byte little-endian length-prefixed native pipe frame enforcing the 64 MiB RX limit.
pub async fn read_native_pipe_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Vec<u8>, String> {
    let mut header = [0u8; 4];
    reader
        .read_exact(&mut header)
        .await
        .map_err(|e| format!("Failed reading native pipe frame header: {e}"))?;
    let len = u32::from_le_bytes(header) as usize;
    if len > NATIVE_PIPE_MAX_RX_BYTES {
        return Err(format!(
            "Native pipe inbound frame ({len} bytes) exceeds max RX limit ({NATIVE_PIPE_MAX_RX_BYTES} bytes)"
        ));
    }
    let mut buf = vec![0u8; len];
    reader
        .read_exact(&mut buf)
        .await
        .map_err(|e| format!("Failed reading native pipe frame payload: {e}"))?;
    Ok(buf)
}

/// Bounded NDJSON stdout queue enforcing the 16 MiB (`MAX_STDOUT_QUEUE_BYTES`) cap.
#[derive(Debug, Default)]
pub struct BoundedStdoutQueue {
    lines: VecDeque<String>,
    queued_bytes: usize,
    max_bytes: usize,
}

impl BoundedStdoutQueue {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            lines: VecDeque::new(),
            queued_bytes: 0,
            max_bytes,
        }
    }

    pub fn standard() -> Self {
        Self::new(MAX_STDOUT_QUEUE_BYTES)
    }

    pub fn push_line(&mut self, line: String) -> Result<(), String> {
        let needed = line.len() + 1;
        if self.queued_bytes.saturating_add(needed) > self.max_bytes {
            return Err(format!(
                "Stdout queue capacity exceeded ({} + {} > {} bytes)",
                self.queued_bytes, needed, self.max_bytes
            ));
        }
        self.queued_bytes += needed;
        self.lines.push_back(line);
        Ok(())
    }

    pub fn pop_line(&mut self) -> Option<String> {
        let line = self.lines.pop_front()?;
        self.queued_bytes = self.queued_bytes.saturating_sub(line.len() + 1);
        Some(line)
    }

    pub fn queued_bytes(&self) -> usize {
        self.queued_bytes
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
}

/// Serialize a Window3 `windowChanged` event enforcing `MAX_WINDOW_CHANGED_EVENT_BYTES` (128 KiB).
pub fn serialize_window_changed_event(event: &Win3WindowChangedEvent) -> Result<String, String> {
    let encoded =
        serde_json::to_string(event).map_err(|e| format!("Failed serializing windowChanged: {e}"))?;
    if encoded.len() > MAX_WINDOW_CHANGED_EVENT_BYTES {
        return Err(format!(
            "windowChanged event ({} bytes) exceeds 128 KiB limit ({MAX_WINDOW_CHANGED_EVENT_BYTES} bytes)",
            encoded.len()
        ));
    }
    Ok(encoded)
}

/// Incoming NDJSON or native-pipe RPC request (accepts both `method`/`params` and `command`/`input`).
#[derive(Debug, Clone, Deserialize)]
pub struct IncomingRequest {
    #[serde(default)]
    pub id: Value,
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub params: Option<Value>,
    #[serde(default)]
    pub input: Option<Value>,
    #[serde(default)]
    pub meta: Option<Value>,
    #[serde(default, alias = "windowProtocolVersion")]
    pub window_protocol_version: Option<u32>,
}

impl IncomingRequest {
    pub fn resolved_method(&self) -> Option<&str> {
        self.method.as_deref().or(self.command.as_deref())
    }

    pub fn resolved_params(&self) -> Value {
        self.params
            .clone()
            .or_else(|| self.input.clone())
            .unwrap_or_else(|| json!({}))
    }

    pub fn resolved_protocol_version(&self) -> u32 {
        if let Some(v) = self.window_protocol_version {
            return v;
        }
        let params = self.resolved_params();
        params
            .get("window_protocol_version")
            .or_else(|| params.get("windowProtocolVersion"))
            .and_then(Value::as_u64)
            .map(|v| v as u32)
            .unwrap_or(0)
    }

    pub fn is_window3(&self) -> bool {
        self.resolved_protocol_version() >= 1
    }

    pub fn approved_meta_app(&self) -> Option<&str> {
        self.meta
            .as_ref()
            .and_then(|m| m.get(META_APPROVED_APP_KEY))
            .and_then(Value::as_str)
    }
}

/// Outcome of handling a single NDJSON line or request.
#[derive(Debug, Clone)]
pub struct DispatchOutcome {
    pub response: Value,
    pub events: Vec<Win3WindowChangedEvent>,
    pub exit_code: Option<i32>,
    pub should_close: bool,
}

/// Server configuration controlling Full Desktop mode, paths, approval policy, and pagination.
#[derive(Debug, Clone)]
pub struct ProtocolConfig {
    pub full_desktop_enabled: bool,
    pub codex_home: PathBuf,
    pub session_id: String,
    pub turn_id: String,
    pub uia_page_max_chars: usize,
    pub require_approval: bool,
}

impl Default for ProtocolConfig {
    fn default() -> Self {
        let full_desktop_enabled = std::env::var("SKY_WINDOWS_FULL_DESKTOP")
            .ok()
            .is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"));
        let session_id = std::env::var("CODEX_SESSION_ID")
            .or_else(|_| std::env::var("SKY_SESSION_ID"))
            .unwrap_or_else(|_| "default".to_string());
        let turn_id = std::env::var("CODEX_TURN_ID")
            .or_else(|_| std::env::var("SKY_TURN_ID"))
            .unwrap_or_else(|_| "default".to_string());
        Self {
            full_desktop_enabled,
            codex_home: OverlayConfig::default_codex_home(),
            session_id,
            turn_id,
            uia_page_max_chars: DEFAULT_UIA_PAGE_MAX_CHARS,
            require_approval: false,
        }
    }
}

#[derive(Debug, Clone)]
struct ActiveDragState {
    drag_id: String,
    operation_id: String,
    button: MouseButton,
    last_phys_x: i32,
    last_phys_y: i32,
    last_norm_x: i32,
    last_norm_y: i32,
}

#[derive(Debug, Default)]
struct FullDesktopSession {
    has_screenshot: bool,
    last_geometry: Option<DesktopGeometry>,
    last_screenshot_id: Option<String>,
    active_operations: HashSet<String>,
    active_drags: HashMap<String, ActiveDragState>,
    next_op_seq: u64,
    next_drag_seq: u64,
}

impl FullDesktopSession {
    fn allocate_operation_id(&mut self, requested: Option<String>) -> String {
        let id = requested.unwrap_or_else(|| {
            self.next_op_seq += 1;
            format!("op-{}", self.next_op_seq)
        });
        self.active_operations.insert(id.clone());
        id
    }

    fn allocate_drag_id(&mut self, requested: Option<String>) -> String {
        requested.unwrap_or_else(|| {
            self.next_drag_seq += 1;
            format!("drag-{}", self.next_drag_seq)
        })
    }
}

/// Core 1:1 Windows Computer Use protocol server handling Window2, Window3, and Full Desktop.
pub struct WindowsProtocolServer {
    backend: Arc<dyn WindowsBackend>,
    policy: AppPolicyEngine,
    config: ProtocolConfig,
    overlay_config: OverlayConfig,
    revisions: HashMap<u64, WindowsAccessibilityTreeRevision>,
    screenshot_spaces: HashMap<String, WindowsScreenshotSpace>,
    desktop: FullDesktopSession,
    interrupted: bool,
    closed: bool,
    turn_count: u64,
}

impl WindowsProtocolServer {
    pub fn new(backend: Arc<dyn WindowsBackend>, config: ProtocolConfig) -> Self {
        let overlay_config =
            OverlayConfig::load_from_codex_home(&config.codex_home).unwrap_or_default();
        let policy = AppPolicyEngine::new(config.require_approval);
        Self {
            backend,
            policy,
            config,
            overlay_config,
            revisions: HashMap::new(),
            screenshot_spaces: HashMap::new(),
            desktop: FullDesktopSession::default(),
            interrupted: false,
            closed: false,
            turn_count: 0,
        }
    }

    pub fn policy_mut(&mut self) -> &mut AppPolicyEngine {
        &mut self.policy
    }

    pub fn config(&self) -> &ProtocolConfig {
        &self.config
    }

    pub fn overlay_config(&self) -> &OverlayConfig {
        &self.overlay_config
    }

    /// Parse and dispatch a single NDJSON line enforcing `MAX_STDIN_LINE_BYTES` (1 MiB).
    pub fn handle_ndjson_line(&mut self, line: &str) -> DispatchOutcome {
        if line.len() > MAX_STDIN_LINE_BYTES {
            return DispatchOutcome {
                response: err_response(
                    Value::Null,
                    format!(
                        "Input NDJSON line ({} bytes) exceeds 1 MiB limit ({MAX_STDIN_LINE_BYTES} bytes)",
                        line.len()
                    ),
                ),
                events: Vec::new(),
                exit_code: None,
                should_close: false,
            };
        }

        let req: IncomingRequest = match serde_json::from_str(line) {
            Ok(r) => r,
            Err(err) => {
                return DispatchOutcome {
                    response: err_response(Value::Null, format!("Invalid JSON request: {err}")),
                    events: Vec::new(),
                    exit_code: None,
                    should_close: false,
                };
            }
        };

        self.handle_request(req)
    }

    /// Dispatch a parsed request.
    pub fn handle_request(&mut self, req: IncomingRequest) -> DispatchOutcome {
        let id = req.id.clone();
        let Some(method) = req.resolved_method().map(ToOwned::to_owned) else {
            return DispatchOutcome {
                response: err_response(id, "Missing required 'method' field"),
                events: Vec::new(),
                exit_code: None,
                should_close: false,
            };
        };

        // Check physical Escape interrupt before running any operational command.
        if method != "diagnostic_state" && method != "close" {
            if self.check_or_record_escape_interrupt() {
                return DispatchOutcome {
                    response: json!({
                        "id": id,
                        "ok": false,
                        "error": ESCAPE_INTERRUPT_ERROR_MESSAGE,
                        "exitCode": EXIT_CODE_ESCAPE_INTERRUPT,
                    }),
                    events: Vec::new(),
                    exit_code: Some(EXIT_CODE_ESCAPE_INTERRUPT),
                    should_close: true,
                };
            }
        }

        let params = req.resolved_params();
        let is_win3 = req.is_window3();
        let approved_meta = req.approved_meta_app().map(ToOwned::to_owned);
        let mut events = Vec::new();

        let result = match method.as_str() {
            "service_info" => Ok(self.handle_service_info()),
            "setup" => Ok(self.handle_service_info()),
            "list_windows" => self.handle_list_windows(is_win3),
            "list_apps" => self.handle_list_apps(is_win3),
            "launch_app" => self.handle_launch_app(&params, is_win3, approved_meta.as_deref()),
            "activate_window" => {
                self.handle_activate_window(&params, is_win3, approved_meta.as_deref(), &mut events)
            }
            "get_window_state" => {
                self.handle_get_window_state(&params, is_win3, approved_meta.as_deref())
            }
            "get_screenshot" => {
                self.handle_get_screenshot(&params, approved_meta.as_deref())
            }
            "click_element" => {
                self.handle_click_element(&params, approved_meta.as_deref())
            }
            "scroll_element" => {
                self.handle_scroll_element(&params, approved_meta.as_deref())
            }
            "click" => self.handle_click(&params, is_win3, approved_meta.as_deref()),
            "scroll" => self.handle_scroll(&params, is_win3, approved_meta.as_deref()),
            "move" => self.handle_move(&params, is_win3, approved_meta.as_deref()),
            "drag" => self.handle_drag(&params, approved_meta.as_deref()),
            "press_key" => self.handle_press_key(&params, approved_meta.as_deref()),
            "key_down" => self.handle_key_down(&params, approved_meta.as_deref()),
            "key_up" => self.handle_key_up(&params, approved_meta.as_deref()),
            "type_text" | "type_characters" => {
                self.handle_type_text(&params, approved_meta.as_deref())
            }
            "paste" => self.handle_paste(&params, is_win3, approved_meta.as_deref()),
            "select_text" => self.handle_select_text(&params, approved_meta.as_deref()),
            "perform_secondary_action" => {
                self.handle_perform_secondary_action(&params, approved_meta.as_deref())
            }
            "start_audio_recording" => self.handle_start_audio_recording(&params),
            "stop_audio_recording" => self.handle_stop_audio_recording(),
            "get_capture_border_access" => Ok(serde_json::to_value(
                self.backend.get_capture_border_access(),
            )
            .unwrap_or(Value::Null)),
            "request_capture_border_access" => self
                .backend
                .request_capture_border_access()
                .map(|s| serde_json::to_value(s).unwrap_or(Value::Null))
                .map_err(HandlerError::Message),

            // Full Desktop commands (`SKY_WINDOWS_FULL_DESKTOP=1`)
            "desktop_get_screenshot" => self.handle_desktop_get_screenshot(&params),
            "desktop_click" => self.handle_desktop_click(&params),
            "desktop_move" => self.handle_desktop_move(&params),
            "desktop_scroll" => self.handle_desktop_scroll(&params),
            "desktop_mouse_down" => self.handle_desktop_mouse_down(&params),
            "desktop_mouse_up" => self.handle_desktop_mouse_up(&params),
            "desktop_type_text" => self.handle_desktop_type_text(&params),
            "desktop_press_key" => self.handle_desktop_press_key(&params),
            "desktop_paste" => self.handle_desktop_paste(&params),
            "desktop_cancel" => self.handle_desktop_cancel(&params),
            "desktop_close" => self.handle_desktop_close(),

            // Lifecycle & Diagnostics
            "end_turn" => {
                self.turn_count += 1;
                let _ = self.backend.set_overlay_visible(false);
                Ok(json!({ "ok": true, "turnCount": self.turn_count }))
            }
            "close" => {
                self.closed = true;
                let _ = self.backend.set_overlay_visible(false);
                return DispatchOutcome {
                    response: ok_response(id, json!({ "closed": true })),
                    events,
                    exit_code: Some(0),
                    should_close: true,
                };
            }
            "diagnostic_state" => Ok(self.handle_diagnostic_state()),

            other => Err(HandlerError::Message(format!(
                "Unknown Windows Computer Use method: '{other}'"
            ))),
        };

        match result {
            Ok(val) => DispatchOutcome {
                response: ok_response(id, val),
                events,
                exit_code: None,
                should_close: false,
            },
            Err(HandlerError::ApprovalRequired(approval)) => DispatchOutcome {
                response: approval_response(id, approval),
                events,
                exit_code: None,
                should_close: false,
            },
            Err(HandlerError::Message(msg)) => DispatchOutcome {
                response: err_response(id, msg),
                events,
                exit_code: None,
                should_close: false,
            },
        }
    }

    fn check_or_record_escape_interrupt(&mut self) -> bool {
        if self.interrupted {
            return true;
        }
        let marker_present = has_interrupt_marker(
            &self.config.codex_home,
            &self.config.session_id,
            &self.config.turn_id,
        );
        if self.backend.poll_escape_pressed() || marker_present {
            self.interrupted = true;
            let _ = write_interrupt_marker(
                &self.config.codex_home,
                &self.config.session_id,
                &self.config.turn_id,
            );
            let _ = self.backend.set_overlay_visible(false);
            return true;
        }
        false
    }

    fn enforce_app_policy(
        &mut self,
        app: &str,
        approved_meta: Option<&str>,
    ) -> Result<(), HandlerError> {
        match self.policy.check_app(app, approved_meta) {
            AppPolicyDecision::Allowed => Ok(()),
            AppPolicyDecision::Blocked { reason, .. } => Err(HandlerError::Message(reason)),
            AppPolicyDecision::ApprovalRequired(req) => Err(HandlerError::ApprovalRequired(req)),
        }
    }

    fn handle_service_info(&self) -> Value {
        let mut capabilities = vec![
            "window3_v1",
            "windows_appshots_v1",
            "windows_appshots_v2",
            "windows_capture_border_access_v1",
        ];
        if self.backend.is_audio_supported() {
            capabilities.push("computer_audio_v1");
        }
        if self.config.full_desktop_enabled {
            capabilities.push("full_desktop_pointer_v1");
            capabilities.push("full_desktop_timing_v1");
            capabilities.push("full_desktop_timing_v2");
        }
        json!({
            "protocolVersion": 1,
            "capabilities": capabilities,
        })
    }

    fn handle_diagnostic_state(&self) -> Value {
        json!({
            "fullDesktopEnabled": self.config.full_desktop_enabled,
            "interrupted": self.interrupted,
            "closed": self.closed,
            "turnCount": self.turn_count,
            "trackedWindows": self.revisions.len(),
            "registeredScreenshots": self.screenshot_spaces.len(),
            "desktopHasScreenshot": self.desktop.has_screenshot,
            "activeDesktopOperations": self.desktop.active_operations.len(),
            "activeDesktopDrags": self.desktop.active_drags.len(),
            "captureBorderAccess": self.backend.get_capture_border_access(),
            "audioSupported": self.backend.is_audio_supported(),
        })
    }

    fn handle_list_windows(&self, is_win3: bool) -> Result<Value, HandlerError> {
        let wins = self
            .backend
            .list_windows()
            .map_err(HandlerError::Message)?;
        let out: Vec<Value> = wins
            .into_iter()
            .filter(|w| !crate::policy::is_blocked_app(&w.app))
            .map(|w| format_window_descriptor(&w, is_win3))
            .collect();
        Ok(Value::Array(out))
    }

    fn handle_list_apps(&self, is_win3: bool) -> Result<Value, HandlerError> {
        let wins = self
            .backend
            .list_windows()
            .map_err(HandlerError::Message)?;
        let mut by_app: HashMap<String, Vec<Value>> = HashMap::new();
        for w in wins {
            if crate::policy::is_blocked_app(&w.app) {
                continue;
            }
            by_app
                .entry(w.app.clone())
                .or_default()
                .push(format_window_descriptor(&w, is_win3));
        }
        let mut apps: Vec<Value> = by_app
            .into_iter()
            .map(|(app, windows)| {
                json!({
                    "app": app,
                    "displayName": crate::policy::display_name_for_app(&app),
                    "windows": windows,
                })
            })
            .collect();
        apps.sort_by(|a, b| a["app"].as_str().cmp(&b["app"].as_str()));
        Ok(Value::Array(apps))
    }

    fn handle_launch_app(
        &mut self,
        params: &Value,
        is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let app = params
            .get("app")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("launch_app requires 'app' string".to_string()))?;
        self.enforce_app_policy(app, approved_meta)?;
        let win = self
            .backend
            .launch_app(app)
            .map_err(HandlerError::Message)?;
        Ok(format_window_descriptor(&win, is_win3))
    }

    fn handle_activate_window(
        &mut self,
        params: &Value,
        is_win3: bool,
        approved_meta: Option<&str>,
        events: &mut Vec<Win3WindowChangedEvent>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;
        let activated = self
            .backend
            .activate_window(hwnd)
            .map_err(HandlerError::Message)?;
        if is_win3 {
            events.push(build_window_changed_event(&activated, "activated"));
        }
        Ok(format_window_descriptor(&activated, is_win3))
    }

    fn handle_get_window_state(
        &mut self,
        params: &Value,
        is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let include_text = params
            .get("include_text")
            .or_else(|| params.get("includeText"))
            .or_else(|| params.get("include_accessibility"))
            .or_else(|| params.get("includeAccessibility"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let include_screenshot = params
            .get("include_screenshot")
            .or_else(|| params.get("includeScreenshot"))
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let disable_diff = params
            .get("disable_diff")
            .or_else(|| params.get("disableDiff"))
            .and_then(Value::as_bool)
            .unwrap_or(false);

        let accessibility = if include_text {
            let raw_snap = self
                .backend
                .capture_uia_tree(hwnd)
                .map_err(HandlerError::Message)?;
            let traversed = traverse_uia_tree(&raw_snap.root);
            let transformed_root = AccessibilityTreeTransformation::new().transform(traversed);
            let transformed_snap = UiaSnapshot {
                window_title: raw_snap.window_title,
                app: raw_snap.app,
                root: transformed_root,
                selected_text: raw_snap.selected_text,
                document_text: raw_snap.document_text,
            };
            let mut selected_elements = Vec::new();
            transformed_snap
                .root
                .collect_selected_labels(&mut selected_elements);

            let request_next_page = include_text && !include_screenshot;
            let revision = self.revisions.entry(hwnd).or_default();
            let rendered = revision.render(
                &transformed_snap,
                disable_diff,
                self.config.uia_page_max_chars,
                request_next_page,
            );

            Some(WinAccessibilityState {
                tree: Some(rendered.text),
                focused_element: rendered.focused_element,
                selected_text: rendered.selected_text,
                selected_elements: if selected_elements.is_empty() {
                    None
                } else {
                    Some(selected_elements)
                },
                document_text: rendered.document_text,
            })
        } else {
            None
        };

        let mut screenshots = Vec::new();
        if include_screenshot {
            let shot = self
                .backend
                .capture_window_screenshot(hwnd)
                .map_err(HandlerError::Message)?;
            let _ = self.backend.play_appshot_wave();
            self.screenshot_spaces
                .insert(shot.id.clone(), shot.space.clone());
            screenshots.push(WinScreenshot {
                id: shot.id,
                url: shot.url,
                width: Some(shot.width),
                height: Some(shot.height),
                extra: Map::new(),
            });
        }

        let win_val = format_window_descriptor(&info, is_win3);
        Ok(json!({
            "window": win_val,
            "accessibility": accessibility,
            "screenshots": screenshots,
        }))
    }

    fn handle_get_screenshot(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let shot = self
            .backend
            .capture_window_screenshot(hwnd)
            .map_err(HandlerError::Message)?;
        self.screenshot_spaces
            .insert(shot.id.clone(), shot.space.clone());
        Ok(serde_json::to_value(WinScreenshot {
            id: shot.id,
            url: shot.url,
            width: Some(shot.width),
            height: Some(shot.height),
            extra: Map::new(),
        })
        .unwrap_or(Value::Null))
    }

    fn handle_click_element(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let element_id = extract_element_id_required(params)?;
        let button = extract_mouse_button(params)?;
        let click_count = extract_click_count(params);
        validate_click(button, click_count).map_err(HandlerError::Message)?;

        self.backend
            .click_element(hwnd, element_id, button, click_count)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_scroll_element(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let element_id = extract_element_id_required(params)?;
        let direction = extract_direction_required(params)?;
        let pages = params
            .get("pages")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        let valid_pages = validate_scroll_element_pages(pages).map_err(HandlerError::Message)?;

        self.backend
            .scroll_element(hwnd, element_id, direction, valid_pages)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_click(
        &mut self,
        params: &Value,
        _is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let button = extract_mouse_button(params)?;
        let click_count = extract_click_count(params);
        validate_click(button, click_count).map_err(HandlerError::Message)?;

        if let Some(element_id) = extract_element_id_optional(params)? {
            self.backend
                .click_element(hwnd, element_id, button, click_count)
                .map_err(HandlerError::Message)?;
            return Ok(json!({ "ok": true }));
        }

        let (x, y) = extract_xy_required(params)?;
        let (phys_x, phys_y, norm_x, norm_y) = self.map_window_coords(params, hwnd, x, y)?;
        self.backend
            .click_point(Some(hwnd), phys_x, phys_y, norm_x, norm_y, button, click_count)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_scroll(
        &mut self,
        params: &Value,
        _is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        if let Some(element_id) = extract_element_id_optional(params)? {
            let direction = extract_direction_required(params)?;
            let pages = params.get("pages").and_then(Value::as_f64).unwrap_or(1.0);
            let valid_pages =
                validate_scroll_element_pages(pages).map_err(HandlerError::Message)?;
            self.backend
                .scroll_element(hwnd, element_id, direction, valid_pages)
                .map_err(HandlerError::Message)?;
            return Ok(json!({ "ok": true }));
        }

        let (scroll_x, scroll_y) = extract_scroll_deltas(params)?;
        let (phys_x, phys_y) = if let Some((x, y)) = extract_xy_optional(params)? {
            let (px, py, _, _) = self.map_window_coords(params, hwnd, x, y)?;
            (px, py)
        } else {
            (
                info.left + (info.width as i32 / 2),
                info.top + (info.height as i32 / 2),
            )
        };

        self.backend
            .scroll_point(Some(hwnd), phys_x, phys_y, scroll_x, scroll_y)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_move(
        &mut self,
        params: &Value,
        is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let (x, y) = extract_xy_required(params)?;
        if is_win3 && extract_screenshot_id(params).is_none() {
            return Err(HandlerError::Message(
                "Window3 'move' requires 'screenshot_id'".to_string(),
            ));
        }

        let (phys_x, phys_y, norm_x, norm_y) = self.map_window_coords(params, hwnd, x, y)?;
        self.backend
            .move_cursor(Some(hwnd), phys_x, phys_y, norm_x, norm_y)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true, "physicalX": phys_x, "physicalY": phys_y }))
    }

    fn handle_drag(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let button = extract_mouse_button(params)?;
        let raw_path = params
            .get("path")
            .ok_or_else(|| HandlerError::Message("drag requires 'path' array".to_string()))?;
        let points: Vec<PointF64> = serde_json::from_value(raw_path.clone())
            .map_err(|e| HandlerError::Message(format!("Invalid drag path: {e}")))?;
        if points.len() < 2 {
            return Err(HandlerError::Message(
                "drag requires at least 2 points in 'path'".to_string(),
            ));
        }

        let mut mapped = Vec::with_capacity(points.len());
        for pt in points {
            mapped.push(self.map_window_coords(params, hwnd, pt.x, pt.y)?);
        }

        self.backend
            .drag_path(Some(hwnd), &mapped, button)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_press_key(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_optional(params)?;
        if let Some(h) = hwnd {
            let info = self
                .backend
                .get_window_info(h)
                .map_err(HandlerError::Message)?;
            self.enforce_app_policy(&info.app, approved_meta)?;
        }
        let key_str = params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("press_key requires 'key' string".to_string()))?;
        let chord = parse_key_chord(key_str).map_err(HandlerError::Message)?;
        self.backend
            .press_key_chord(hwnd, &chord)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_key_down(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_optional(params)?;
        if let Some(h) = hwnd {
            let info = self
                .backend
                .get_window_info(h)
                .map_err(HandlerError::Message)?;
            self.enforce_app_policy(&info.app, approved_meta)?;
        }
        let key_str = params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("key_down requires 'key' string".to_string()))?;
        let chord = parse_key_chord(key_str).map_err(HandlerError::Message)?;
        self.backend
            .key_down(hwnd, &chord)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_key_up(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_optional(params)?;
        if let Some(h) = hwnd {
            let info = self
                .backend
                .get_window_info(h)
                .map_err(HandlerError::Message)?;
            self.enforce_app_policy(&info.app, approved_meta)?;
        }
        let key_str = params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("key_up requires 'key' string".to_string()))?;
        let chord = parse_key_chord(key_str).map_err(HandlerError::Message)?;
        self.backend
            .key_up(hwnd, &chord)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_type_text(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_optional(params)?;
        if let Some(h) = hwnd {
            let info = self
                .backend
                .get_window_info(h)
                .map_err(HandlerError::Message)?;
            self.enforce_app_policy(&info.app, approved_meta)?;
        }
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("type_text requires 'text' string".to_string()))?;
        self.backend
            .type_text(hwnd, text)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_paste(
        &mut self,
        params: &Value,
        is_win3: bool,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_optional(params)?;
        if let Some(h) = hwnd {
            let info = self
                .backend
                .get_window_info(h)
                .map_err(HandlerError::Message)?;
            self.enforce_app_policy(&info.app, approved_meta)?;
        }
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| HandlerError::Message("paste requires 'text' string".to_string()))?;
        let format = extract_paste_format(params)?;
        if !is_win3 && format != PasteFormat::Text {
            return Err(HandlerError::Message(
                "Rich paste formats ('md', 'html') require Window3 protocol".to_string(),
            ));
        }

        let payload = build_paste_payload(text, format);
        self.backend
            .paste_clipboard(hwnd, &payload)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_select_text(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let element_id = extract_element_id_optional(params)?;
        let start = params
            .get("start")
            .and_then(Value::as_u64)
            .map(|v| v as usize);
        let end = params
            .get("end")
            .and_then(Value::as_u64)
            .map(|v| v as usize);
        let text = params.get("text").and_then(Value::as_str);

        if let (Some(s), Some(e)) = (start, end) {
            if e < s {
                return Err(HandlerError::Message(
                    "select_text 'end' must be >= 'start'".to_string(),
                ));
            }
        }

        self.backend
            .select_text(hwnd, element_id, start, end, text)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true }))
    }

    fn handle_perform_secondary_action(
        &mut self,
        params: &Value,
        approved_meta: Option<&str>,
    ) -> Result<Value, HandlerError> {
        let hwnd = extract_hwnd_required(params)?;
        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        self.enforce_app_policy(&info.app, approved_meta)?;

        let element_id = extract_element_id_required(params)?;
        let action_raw = params
            .get("action")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HandlerError::Message("perform_secondary_action requires 'action' string".to_string())
            })?;
        let canonical = validate_secondary_action(action_raw).map_err(HandlerError::Message)?;

        self.backend
            .perform_secondary_action(hwnd, element_id, canonical)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "ok": true, "action": canonical }))
    }

    fn handle_start_audio_recording(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let max_duration_ms = params
            .get("max_duration_ms")
            .or_else(|| params.get("maxDurationMs"))
            .and_then(Value::as_u64)
            .unwrap_or(10_000);
        self.backend
            .start_audio_recording(max_duration_ms)
            .map_err(HandlerError::Message)?;
        Ok(json!({ "recording": true, "maxDurationMs": max_duration_ms }))
    }

    fn handle_stop_audio_recording(&mut self) -> Result<Value, HandlerError> {
        let res = self
            .backend
            .stop_audio_recording()
            .map_err(HandlerError::Message)?;
        Ok(json!({
            "data_url": res.data_url,
            "duration_ms": res.duration_ms,
            "sample_rate": res.sample_rate,
            "channels": res.channels,
            "bits_per_sample": res.bits_per_sample,
        }))
    }

    // -----------------------------------------------------------------------
    // Full Desktop handlers (`SKY_WINDOWS_FULL_DESKTOP=1`)
    // -----------------------------------------------------------------------

    fn ensure_full_desktop_enabled(&self) -> Result<(), HandlerError> {
        if !self.config.full_desktop_enabled {
            return Err(HandlerError::Message(
                "Full desktop mode is disabled; set SKY_WINDOWS_FULL_DESKTOP=1 to enable".to_string(),
            ));
        }
        Ok(())
    }

    fn ensure_desktop_screenshot_valid(&mut self) -> Result<DesktopGeometry, HandlerError> {
        self.ensure_full_desktop_enabled()?;
        if !self.desktop.has_screenshot {
            return Err(HandlerError::Message(
                DESKTOP_SCREENSHOT_REQUIRED_ERROR.to_string(),
            ));
        }
        let current = self
            .backend
            .desktop_geometry()
            .map_err(HandlerError::Message)?;
        if self.desktop.last_geometry != Some(current) {
            self.desktop.has_screenshot = false;
            self.desktop.last_screenshot_id = None;
            return Err(HandlerError::Message(
                DESKTOP_GEOMETRY_CHANGED_ERROR.to_string(),
            ));
        }
        Ok(current)
    }

    fn map_desktop_coords(
        &self,
        params: &Value,
        geom: DesktopGeometry,
        x: f64,
        y: f64,
    ) -> Result<(i32, i32, i32, i32), HandlerError> {
        let shot_id = extract_screenshot_id(params)
            .map(ToOwned::to_owned)
            .or_else(|| self.desktop.last_screenshot_id.clone())
            .ok_or_else(|| HandlerError::Message(DESKTOP_SCREENSHOT_REQUIRED_ERROR.to_string()))?;

        let space = self.screenshot_spaces.get(&shot_id).ok_or_else(|| {
            HandlerError::Message(format!(
                "Unknown desktop screenshot_id '{shot_id}'; take a new desktop screenshot"
            ))
        })?;
        let (phys_x, phys_y) = space
            .map_to_physical(x, y)
            .map_err(HandlerError::Message)?;
        let (norm_x, norm_y) = WindowsScreenshotSpace::normalize_to_virtual_desktop(
            phys_x,
            phys_y,
            geom.virtual_bounds,
        )
        .map_err(HandlerError::Message)?;
        Ok((phys_x, phys_y, norm_x, norm_y))
    }

    fn handle_desktop_get_screenshot(&mut self, params: &Value) -> Result<Value, HandlerError> {
        self.ensure_full_desktop_enabled()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let (shot, geom) = self
            .backend
            .capture_desktop_screenshot()
            .map_err(HandlerError::Message)?;
        self.screenshot_spaces
            .insert(shot.id.clone(), shot.space.clone());
        self.desktop.has_screenshot = true;
        self.desktop.last_geometry = Some(geom);
        self.desktop.last_screenshot_id = Some(shot.id.clone());
        self.desktop.active_operations.remove(&op_id);

        Ok(json!({
            "operation_id": op_id,
            "screenshot": {
                "id": shot.id,
                "url": shot.url,
                "width": shot.width,
                "height": shot.height,
            },
            "geometry": geom,
        }))
    }

    fn handle_desktop_click(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let button = extract_mouse_button(params)?;
        let click_count = extract_click_count(params);
        validate_click(button, click_count).map_err(HandlerError::Message)?;
        let (x, y) = extract_xy_required(params)?;
        let (px, py, nx, ny) = self.map_desktop_coords(params, geom, x, y)?;
        let res = self
            .backend
            .click_point(None, px, py, nx, ny, button, click_count)
            .map_err(HandlerError::Message);
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_move(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let (x, y) = extract_xy_required(params)?;
        let (px, py, nx, ny) = self.map_desktop_coords(params, geom, x, y)?;
        let res = self
            .backend
            .move_cursor(None, px, py, nx, ny)
            .map_err(HandlerError::Message);
        if let Some(drag_id) = extract_drag_id(params) {
            if let Some(drag) = self.desktop.active_drags.get_mut(&drag_id) {
                drag.last_phys_x = px;
                drag.last_phys_y = py;
                drag.last_norm_x = nx;
                drag.last_norm_y = ny;
            }
        }
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_scroll(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let (sx, sy) = extract_scroll_deltas(params)?;
        let (px, py) = if let Some((x, y)) = extract_xy_optional(params)? {
            let (px, py, _, _) = self.map_desktop_coords(params, geom, x, y)?;
            (px, py)
        } else {
            (
                geom.virtual_bounds.left + geom.virtual_bounds.width / 2,
                geom.virtual_bounds.top + geom.virtual_bounds.height / 2,
            )
        };
        let res = self
            .backend
            .scroll_point(None, px, py, sx, sy)
            .map_err(HandlerError::Message);
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_mouse_down(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let drag_id = self.desktop.allocate_drag_id(extract_drag_id(params));
        let button = extract_mouse_button(params)?;
        let (x, y) = extract_xy_required(params)?;
        let (px, py, nx, ny) = self.map_desktop_coords(params, geom, x, y)?;
        self.backend
            .mouse_down(px, py, nx, ny, button)
            .map_err(HandlerError::Message)?;
        self.desktop.active_drags.insert(
            drag_id.clone(),
            ActiveDragState {
                drag_id: drag_id.clone(),
                operation_id: op_id.clone(),
                button,
                last_phys_x: px,
                last_phys_y: py,
                last_norm_x: nx,
                last_norm_y: ny,
            },
        );
        Ok(json!({
            "ok": true,
            "operation_id": op_id,
            "drag_id": drag_id,
        }))
    }

    fn handle_desktop_mouse_up(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let requested_drag = extract_drag_id(params);

        let removed_drag = if let Some(ref did) = requested_drag {
            Some(self.desktop.active_drags.remove(did).ok_or_else(|| {
                HandlerError::Message(format!("Unknown active drag_id '{did}'"))
            })?)
        } else {
            None
        };

        let button = match &removed_drag {
            Some(d) => d.button,
            None => extract_mouse_button(params)?,
        };

        let (px, py, nx, ny) = if let Some((x, y)) = extract_xy_optional(params)? {
            self.map_desktop_coords(params, geom, x, y)?
        } else if let Some(ref d) = removed_drag {
            (d.last_phys_x, d.last_phys_y, d.last_norm_x, d.last_norm_y)
        } else {
            return Err(HandlerError::Message(
                "desktop_mouse_up requires (x, y) coordinates or an active drag_id".to_string(),
            ));
        };

        let res = self
            .backend
            .mouse_up(px, py, nx, ny, button)
            .map_err(HandlerError::Message);
        if let Some(d) = removed_drag {
            self.desktop.active_operations.remove(&d.operation_id);
        }
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({
            "ok": true,
            "operation_id": op_id,
            "drag_id": requested_drag,
        }))
    }

    fn handle_desktop_type_text(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let _geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HandlerError::Message("desktop_type_text requires 'text' string".to_string())
            })?;
        let res = self
            .backend
            .type_text(None, text)
            .map_err(HandlerError::Message);
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_press_key(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let _geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let key_str = params
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HandlerError::Message("desktop_press_key requires 'key' string".to_string())
            })?;
        let chord = parse_key_chord(key_str).map_err(HandlerError::Message)?;
        let res = self
            .backend
            .press_key_chord(None, &chord)
            .map_err(HandlerError::Message);
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_paste(&mut self, params: &Value) -> Result<Value, HandlerError> {
        let _geom = self.ensure_desktop_screenshot_valid()?;
        let op_id = self
            .desktop
            .allocate_operation_id(extract_operation_id(params));
        let text = params
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                HandlerError::Message("desktop_paste requires 'text' string".to_string())
            })?;
        let format = extract_paste_format(params)?;
        let payload = build_paste_payload(text, format);
        let res = self
            .backend
            .paste_clipboard(None, &payload)
            .map_err(HandlerError::Message);
        self.desktop.active_operations.remove(&op_id);
        res?;
        Ok(json!({ "ok": true, "operation_id": op_id }))
    }

    fn handle_desktop_cancel(&mut self, params: &Value) -> Result<Value, HandlerError> {
        self.ensure_full_desktop_enabled()?;
        let req_op = extract_operation_id(params);
        let req_drag = extract_drag_id(params);

        let mut cancelled_ops = Vec::new();
        let mut cancelled_drags = Vec::new();

        if let Some(ref did) = req_drag {
            if let Some(drag) = self.desktop.active_drags.remove(did) {
                let _ = self.backend.mouse_up(
                    drag.last_phys_x,
                    drag.last_phys_y,
                    drag.last_norm_x,
                    drag.last_norm_y,
                    drag.button,
                );
                self.desktop.active_operations.remove(&drag.operation_id);
                cancelled_ops.push(drag.operation_id);
                cancelled_drags.push(drag.drag_id);
            }
        }

        if let Some(ref oid) = req_op {
            if self.desktop.active_operations.remove(oid) && !cancelled_ops.contains(oid) {
                cancelled_ops.push(oid.clone());
            }
            let matching_drags: Vec<String> = self
                .desktop
                .active_drags
                .iter()
                .filter(|(_, d)| &d.operation_id == oid)
                .map(|(k, _)| k.clone())
                .collect();
            for did in matching_drags {
                if let Some(drag) = self.desktop.active_drags.remove(&did) {
                    let _ = self.backend.mouse_up(
                        drag.last_phys_x,
                        drag.last_phys_y,
                        drag.last_norm_x,
                        drag.last_norm_y,
                        drag.button,
                    );
                    cancelled_drags.push(drag.drag_id);
                }
            }
        }

        if req_op.is_none() && req_drag.is_none() {
            for (_, drag) in self.desktop.active_drags.drain() {
                let _ = self.backend.mouse_up(
                    drag.last_phys_x,
                    drag.last_phys_y,
                    drag.last_norm_x,
                    drag.last_norm_y,
                    drag.button,
                );
                cancelled_drags.push(drag.drag_id);
            }
            for oid in self.desktop.active_operations.drain() {
                cancelled_ops.push(oid);
            }
        }

        Ok(json!({
            "cancelled": true,
            "cancelled_operations": cancelled_ops,
            "cancelled_drags": cancelled_drags,
        }))
    }

    fn handle_desktop_close(&mut self) -> Result<Value, HandlerError> {
        self.ensure_full_desktop_enabled()?;
        let mut released_drags = 0usize;
        for (_, drag) in self.desktop.active_drags.drain() {
            let _ = self.backend.mouse_up(
                drag.last_phys_x,
                drag.last_phys_y,
                drag.last_norm_x,
                drag.last_norm_y,
                drag.button,
            );
            released_drags += 1;
        }
        self.desktop.active_operations.clear();
        self.desktop.has_screenshot = false;
        self.desktop.last_geometry = None;
        self.desktop.last_screenshot_id = None;
        let _ = self.backend.set_overlay_visible(false);
        Ok(json!({
            "closed": true,
            "released_drags": released_drags,
        }))
    }

    fn map_window_coords(
        &self,
        params: &Value,
        hwnd: u64,
        x: f64,
        y: f64,
    ) -> Result<(i32, i32, i32, i32), HandlerError> {
        let geom = self
            .backend
            .desktop_geometry()
            .map_err(HandlerError::Message)?;
        if let Some(shot_id) = extract_screenshot_id(params) {
            let space = self.screenshot_spaces.get(shot_id).ok_or_else(|| {
                HandlerError::Message(format!(
                    "Unknown screenshot_id '{shot_id}'; call get_window_state to capture a fresh screenshot"
                ))
            })?;
            let (px, py) = space
                .map_to_physical(x, y)
                .map_err(HandlerError::Message)?;
            let (nx, ny) = WindowsScreenshotSpace::normalize_to_virtual_desktop(
                px,
                py,
                geom.virtual_bounds,
            )
            .map_err(HandlerError::Message)?;
            return Ok((px, py, nx, ny));
        }

        let info = self
            .backend
            .get_window_info(hwnd)
            .map_err(HandlerError::Message)?;
        let fallback_space = WindowsScreenshotSpace::new(
            format!("window-{hwnd}"),
            info.width.max(1),
            info.height.max(1),
            info.left,
            info.top,
            info.width.max(1),
            info.height.max(1),
            info.dpi_scale(),
        );
        let (px, py) = fallback_space
            .map_to_physical(x, y)
            .map_err(HandlerError::Message)?;
        let (nx, ny) =
            WindowsScreenshotSpace::normalize_to_virtual_desktop(px, py, geom.virtual_bounds)
                .map_err(HandlerError::Message)?;
        Ok((px, py, nx, ny))
    }
}

enum HandlerError {
    Message(String),
    ApprovalRequired(WindowsApprovalRequest),
}

fn ok_response(id: Value, result: Value) -> Value {
    json!({
        "id": id,
        "ok": true,
        "result": result,
    })
}

fn err_response(id: Value, error: impl Into<String>) -> Value {
    json!({
        "id": id,
        "ok": false,
        "error": error.into(),
    })
}

fn approval_response(id: Value, approval: WindowsApprovalRequest) -> Value {
    let msg = format!(
        "User approval required for application '{}' ({})",
        approval.display_name, approval.app
    );
    json!({
        "id": id,
        "ok": false,
        "error": msg,
        "approvalRequest": approval,
    })
}

fn format_window_descriptor(info: &NativeWindowInfo, is_win3: bool) -> Value {
    if is_win3 {
        serde_json::to_value(Win3Window {
            app: info.app.clone(),
            id: info.hwnd.to_string(),
            owner: info.owner.clone(),
            title: info.title.clone(),
        })
        .unwrap_or(Value::Null)
    } else {
        serde_json::to_value(Win2Window {
            app: info.app.clone(),
            id: info.hwnd,
            title: info.title.clone(),
        })
        .unwrap_or(Value::Null)
    }
}

fn build_window_changed_event(info: &NativeWindowInfo, reason: &str) -> Win3WindowChangedEvent {
    let mut payload = Map::new();
    payload.insert("id".to_string(), Value::String(info.hwnd.to_string()));
    payload.insert("app".to_string(), Value::String(info.app.clone()));
    if let Some(ref owner) = info.owner {
        payload.insert("owner".to_string(), Value::String(owner.clone()));
    }
    if let Some(ref title) = info.title {
        payload.insert("title".to_string(), Value::String(title.clone()));
    }
    payload.insert("reason".to_string(), Value::String(reason.to_string()));
    payload.insert("focused".to_string(), Value::Bool(info.focused));
    Win3WindowChangedEvent {
        event: "windowChanged".to_string(),
        window_protocol_version: 1,
        payload,
    }
}

fn build_paste_payload(text: &str, format: PasteFormat) -> ClipboardPastePayload {
    match format {
        PasteFormat::Text => ClipboardPastePayload {
            format,
            plain_text: text.to_string(),
            cf_html: None,
        },
        PasteFormat::Html => ClipboardPastePayload {
            format,
            plain_text: text.to_string(),
            cf_html: Some(build_cf_html(text)),
        },
        PasteFormat::Md => {
            let html = markdown_to_html(text);
            ClipboardPastePayload {
                format,
                plain_text: text.to_string(),
                cf_html: Some(build_cf_html(&html)),
            }
        }
    }
}

fn parse_hwnd_value(val: &Value) -> Result<u64, HandlerError> {
    if let Some(n) = val.as_u64() {
        return Ok(n);
    }
    if let Some(s) = val.as_str() {
        return s.trim().parse::<u64>().map_err(|_| {
            HandlerError::Message(format!("Invalid HWND string '{s}'; expected decimal integer"))
        });
    }
    if let Some(obj) = val.as_object() {
        if let Some(id) = obj.get("id") {
            return parse_hwnd_value(id);
        }
    }
    Err(HandlerError::Message(
        "Window target must provide an integer or decimal-string HWND 'id'".to_string(),
    ))
}

fn extract_hwnd_required(params: &Value) -> Result<u64, HandlerError> {
    if let Some(win) = params.get("window") {
        return parse_hwnd_value(win);
    }
    if let Some(hwnd) = params.get("hwnd").or_else(|| params.get("window_id")) {
        return parse_hwnd_value(hwnd);
    }
    Err(HandlerError::Message(
        "Missing required 'window' target".to_string(),
    ))
}

fn extract_hwnd_optional(params: &Value) -> Result<Option<u64>, HandlerError> {
    if let Some(win) = params.get("window").filter(|v| !v.is_null()) {
        return Ok(Some(parse_hwnd_value(win)?));
    }
    if let Some(hwnd) = params
        .get("hwnd")
        .or_else(|| params.get("window_id"))
        .filter(|v| !v.is_null())
    {
        return Ok(Some(parse_hwnd_value(hwnd)?));
    }
    Ok(None)
}

fn extract_element_id_optional(params: &Value) -> Result<Option<u64>, HandlerError> {
    let Some(val) = params
        .get("element_id")
        .or_else(|| params.get("elementId"))
        .filter(|v| !v.is_null())
    else {
        return Ok(None);
    };
    if let Some(n) = val.as_u64() {
        return Ok(Some(n));
    }
    if let Some(s) = val.as_str() {
        return s
            .trim()
            .parse::<u64>()
            .map(Some)
            .map_err(|_| HandlerError::Message(format!("Invalid element_id '{s}'")));
    }
    Err(HandlerError::Message(
        "element_id must be a positive integer or decimal string".to_string(),
    ))
}

fn extract_element_id_required(params: &Value) -> Result<u64, HandlerError> {
    extract_element_id_optional(params)?
        .ok_or_else(|| HandlerError::Message("Missing required 'element_id'".to_string()))
}

fn extract_screenshot_id(params: &Value) -> Option<&str> {
    params
        .get("screenshot_id")
        .or_else(|| params.get("screenshotId"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

fn extract_operation_id(params: &Value) -> Option<String> {
    params
        .get("operation_id")
        .or_else(|| params.get("operationId"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn extract_drag_id(params: &Value) -> Option<String> {
    params
        .get("drag_id")
        .or_else(|| params.get("dragId"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

fn extract_mouse_button(params: &Value) -> Result<MouseButton, HandlerError> {
    let Some(raw) = params
        .get("mouse_button")
        .or_else(|| params.get("mouseButton"))
        .or_else(|| params.get("button"))
        .filter(|v| !v.is_null())
    else {
        return Ok(MouseButton::Left);
    };
    serde_json::from_value::<MouseButton>(raw.clone())
        .map_err(|e| HandlerError::Message(format!("Invalid mouse_button: {e}")))
}

fn extract_click_count(params: &Value) -> u32 {
    params
        .get("click_count")
        .or_else(|| params.get("clickCount"))
        .and_then(Value::as_u64)
        .map(|v| v as u32)
        .unwrap_or(1)
}

fn extract_xy_optional(params: &Value) -> Result<Option<(f64, f64)>, HandlerError> {
    let x = params.get("x").filter(|v| !v.is_null());
    let y = params.get("y").filter(|v| !v.is_null());
    match (x, y) {
        (None, None) => Ok(None),
        (Some(xv), Some(yv)) => {
            let xf = xv
                .as_f64()
                .ok_or_else(|| HandlerError::Message("Coordinate 'x' must be numeric".to_string()))?;
            let yf = yv
                .as_f64()
                .ok_or_else(|| HandlerError::Message("Coordinate 'y' must be numeric".to_string()))?;
            Ok(Some((xf, yf)))
        }
        _ => Err(HandlerError::Message(
            "Both 'x' and 'y' coordinates must be provided together".to_string(),
        )),
    }
}

fn extract_xy_required(params: &Value) -> Result<(f64, f64), HandlerError> {
    extract_xy_optional(params)?
        .ok_or_else(|| HandlerError::Message("Missing required 'x' and 'y' coordinates".to_string()))
}

fn extract_direction_required(params: &Value) -> Result<Direction, HandlerError> {
    let raw = params
        .get("direction")
        .ok_or_else(|| HandlerError::Message("Missing required 'direction'".to_string()))?;
    serde_json::from_value::<Direction>(raw.clone())
        .map_err(|e| HandlerError::Message(format!("Invalid direction: {e}")))
}

fn extract_scroll_deltas(params: &Value) -> Result<(f64, f64), HandlerError> {
    let sx = params
        .get("scroll_x")
        .or_else(|| params.get("scrollX"))
        .and_then(Value::as_f64);
    let sy = params
        .get("scroll_y")
        .or_else(|| params.get("scrollY"))
        .and_then(Value::as_f64);
    if sx.is_some() || sy.is_some() {
        return Ok((sx.unwrap_or(0.0), sy.unwrap_or(0.0)));
    }
    let dir = extract_direction_required(params)?;
    let pixels = params
        .get("pixels")
        .and_then(Value::as_f64)
        .unwrap_or(120.0);
    if !pixels.is_finite() || pixels <= 0.0 {
        return Err(HandlerError::Message(
            "scroll 'pixels' must be a positive finite number".to_string(),
        ));
    }
    Ok(match dir {
        Direction::Up => (0.0, -pixels),
        Direction::Down => (0.0, pixels),
        Direction::Left => (-pixels, 0.0),
        Direction::Right => (pixels, 0.0),
    })
}

fn extract_paste_format(params: &Value) -> Result<PasteFormat, HandlerError> {
    let Some(raw) = params.get("format").filter(|v| !v.is_null()) else {
        return Ok(PasteFormat::Text);
    };
    serde_json::from_value::<PasteFormat>(raw.clone())
        .map_err(|e| HandlerError::Message(format!("Invalid paste format: {e}")))
}

/// Run the NDJSON server loop over any async reader/writer pair (stdin/stdout or in-memory duplex).
///
/// Returns the exit code (`0` for clean EOF/`close`, `130` for physical Escape interrupt).
pub async fn run_ndjson_loop<R, W>(
    server: &mut WindowsProtocolServer,
    reader: R,
    mut writer: W,
) -> Result<i32, String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buf_reader = BufReader::new(reader);
    let mut raw_line = Vec::new();
    let mut out_queue = BoundedStdoutQueue::standard();

    loop {
        raw_line.clear();
        let n = buf_reader
            .read_until(b'\n', &mut raw_line)
            .await
            .map_err(|e| format!("NDJSON stdin read error: {e}"))?;
        if n == 0 {
            return Ok(0);
        }
        while raw_line.last().is_some_and(|&b| b == b'\n' || b == b'\r') {
            raw_line.pop();
        }
        if raw_line.is_empty() {
            continue;
        }

        let outcome = if raw_line.len() > MAX_STDIN_LINE_BYTES {
            DispatchOutcome {
                response: err_response(
                    Value::Null,
                    format!(
                        "Input NDJSON line ({} bytes) exceeds 1 MiB limit ({MAX_STDIN_LINE_BYTES} bytes)",
                        raw_line.len()
                    ),
                ),
                events: Vec::new(),
                exit_code: None,
                should_close: false,
            }
        } else {
            let line_str = String::from_utf8_lossy(&raw_line);
            server.handle_ndjson_line(&line_str)
        };

        for evt in &outcome.events {
            if let Ok(encoded) = serialize_window_changed_event(evt) {
                out_queue.push_line(encoded)?;
            }
        }
        let resp_str = serde_json::to_string(&outcome.response)
            .map_err(|e| format!("Failed serializing response JSON: {e}"))?;
        out_queue.push_line(resp_str)?;

        while let Some(mut line) = out_queue.pop_line() {
            line.push('\n');
            writer
                .write_all(line.as_bytes())
                .await
                .map_err(|e| format!("NDJSON stdout write error: {e}"))?;
        }
        writer
            .flush()
            .await
            .map_err(|e| format!("NDJSON stdout flush error: {e}"))?;

        if outcome.should_close {
            return Ok(outcome.exit_code.unwrap_or(0));
        }
    }
}

/// Handle a single 4-byte LE framed JSON request/response exchange on a native pipe connection.
pub async fn handle_native_pipe_exchange<S>(
    server: &mut WindowsProtocolServer,
    stream: &mut S,
) -> Result<Option<i32>, String>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let frame = read_native_pipe_frame(stream).await?;
    let req: IncomingRequest = serde_json::from_slice(&frame)
        .map_err(|e| format!("Invalid JSON in native pipe frame: {e}"))?;
    let outcome = server.handle_request(req);
    let reply_bytes = serde_json::to_vec(&outcome.response)
        .map_err(|e| format!("Failed serializing native pipe response: {e}"))?;
    write_native_pipe_frame(stream, &reply_bytes).await?;
    if outcome.should_close {
        Ok(Some(outcome.exit_code.unwrap_or(0)))
    } else {
        Ok(None)
    }
}
