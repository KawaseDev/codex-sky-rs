use std::collections::HashMap;
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Map, Value, json};
use sky_protocol::{
    ActivateWindowInput, ClickInput, ClipboardReadInput, ClipboardReleaseInput,
    ClipboardWriteInput, DesktopSessionInfo, DragInput, GetScreenshotInput, GetWindowStateInput,
    KeyDownInput, KeyUpInput, LaunchAppInput, LinuxOptions, MediaPayload, MouseButton, MoveInput,
    MoveRelativeInput, PerformSecondaryActionInput, Point, PressKeyInput, ScrollInput, SkyError,
    SkyOptions, SkyServiceConfiguration, SkyServiceRequest, SkyTarget, StartAudioRecordingInput,
    TypeCharactersInput, TypeTextInput, WindowState, WireLinuxWindowState, normalize_window_target,
};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

use crate::audio::{
    AUDIO_MODEL_ALLOWLIST_ENV, DEFAULT_MAX_DURATION_MS, MAX_MAX_DURATION_MS, MIN_MAX_DURATION_MS,
    require_audio_model_support,
};
use crate::linux_client::{AUDIO_METHODS, LinuxDragHandle, LinuxSkyClient, SKY_ENABLE_AUDIO_ENV};
use crate::load_options::load_options;
use crate::mac_protocol::MacNativePipeTransport;
use crate::windows_protocol::{
    WINDOWS_HELPER_DEFAULT_TIMEOUT_MS, WindowsHelperReply, WindowsHelperTransport,
    WindowsNativePipeTransport,
};

pub const MAC_WINDOW_METHODS: &[&str] = &[
    "list_apps",
    "get_app_state",
    "click",
    "drag",
    "press_key",
    "type_text",
    "scroll",
    "set_value",
    "select_text",
    "paste",
    "perform_secondary_action",
];

pub const MAC_IPC_LIST_APPS_REQUEST: &str = "ComputerUseIPCListAppsRequest";
pub const MAC_IPC_APP_GET_SKYSHOT_REQUEST: &str = "ComputerUseIPCAppGetSkyshotRequest";
pub const MAC_IPC_APP_PERFORM_ACTION_REQUEST: &str = "ComputerUseIPCAppPerformActionRequest";
pub const MAC_IPC_START_AUDIO_RECORDING_REQUEST: &str = "ComputerUseIPCStartAudioRecordingRequest";
pub const MAC_IPC_STOP_AUDIO_RECORDING_REQUEST: &str = "ComputerUseIPCStopAudioRecordingRequest";

pub const WINDOWS_WINDOW2_METHODS: &[&str] = &[
    "list_apps",
    "list_windows",
    "get_window",
    "get_window_state",
    "launch_app",
    "click",
    "drag",
    "press_key",
    "type_text",
    "scroll",
    "set_value",
    "perform_secondary_action",
    "activate_window",
];

pub const WINDOWS_WINDOW3_EXTRA_METHODS: &[&str] = &["paste", "select_text", "move"];

pub const WINDOWS_DESKTOP_METHODS: &[&str] = &[
    "get_screenshot",
    "click",
    "drag",
    "scroll",
    "move",
    "type_text",
    "press_key",
    "paste",
    "close",
    "drag_handle",
];

pub const SKY_CUA_NATIVE_PIPE_ENV: &str = "SKY_CUA_NATIVE_PIPE";
pub const SKY_CUA_NATIVE_PIPE_DIRECTORY_ENV: &str = "SKY_CUA_NATIVE_PIPE_DIRECTORY";
pub const OAI_SKY_WINDOWS_BIN_ENV: &str = "OAI_SKY_WINDOWS_BIN";
const DEFAULT_WINDOWS_NATIVE_PIPE_PATH: &str = r"\\.\pipe\codex-computer-use";

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Backend abstraction for interactive drag handles managed by [`SkyService`].
pub trait DragHandleBackend: Send + Sync {
    fn start(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>>;
    fn move_to(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>>;
    fn end(&self) -> BoxFuture<'_, Result<(), SkyError>>;
}

impl DragHandleBackend for LinuxDragHandle {
    fn start(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move { LinuxDragHandle::start(self, point.x, point.y).await })
    }

    fn move_to(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move { LinuxDragHandle::move_to(self, point.x, point.y).await })
    }

    fn end(&self) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move { LinuxDragHandle::end(self).await })
    }
}

/// Runtime backend executed by [`SkyService`].
pub trait SkyRuntimeBackend: Send + Sync {
    fn target(&self) -> SkyTarget;
    fn methods(&self) -> Vec<String>;
    fn methods_for_protocol(&self, _window_protocol_version: Option<u32>) -> Vec<String> {
        self.methods()
    }
    fn audio_enabled(&self) -> bool;
    fn execute(&self, method: &str, args: Vec<Value>) -> BoxFuture<'_, Result<Value, SkyError>>;
    fn execute_with_protocol(
        &self,
        method: &str,
        args: Vec<Value>,
        _window_protocol_version: Option<u32>,
    ) -> BoxFuture<'_, Result<Value, SkyError>> {
        self.execute(method, args)
    }
    fn create_drag_handle(&self) -> Result<Arc<dyn DragHandleBackend>, SkyError>;
}

fn parse_first_arg<T: serde::de::DeserializeOwned>(
    args: Vec<Value>,
    default_empty_object: bool,
) -> Result<T, SkyError> {
    let mut raw = args.into_iter().next().unwrap_or(Value::Null);
    if raw.is_null() && default_empty_object {
        raw = json!({});
    }
    normalize_window_target(&mut raw);
    serde_json::from_value(raw)
        .map_err(|err| SkyError::Validation(format!("Invalid Sky method arguments: {err}")))
}

impl SkyRuntimeBackend for LinuxSkyClient {
    fn target(&self) -> SkyTarget {
        SkyTarget::Linux
    }

    fn methods(&self) -> Vec<String> {
        LinuxSkyClient::methods(self)
    }

    fn audio_enabled(&self) -> bool {
        LinuxSkyClient::audio_enabled(self)
    }

    fn execute(&self, method: &str, args: Vec<Value>) -> BoxFuture<'_, Result<Value, SkyError>> {
        let method = method.to_string();
        Box::pin(async move {
            match method.as_str() {
                "list_apps" => Ok(serde_json::to_value(self.list_apps().await?)?),
                "launch_app" => {
                    let input: LaunchAppInput = parse_first_arg(args, false)?;
                    self.launch_app(input).await
                }
                "list_windows" => Ok(serde_json::to_value(self.list_windows().await?)?),
                "activate_window" => {
                    let input: ActivateWindowInput = parse_first_arg(args, false)?;
                    self.activate_window(input).await
                }
                "get_screenshot" => {
                    let input: GetScreenshotInput = parse_first_arg(args, true)?;
                    Ok(serde_json::to_value(self.get_screenshot(input).await?)?)
                }
                "get_window_state" => {
                    let input: GetWindowStateInput = parse_first_arg(args, true)?;
                    Ok(serde_json::to_value(self.get_window_state(input).await?)?)
                }
                "perform_secondary_action" => {
                    let input: PerformSecondaryActionInput = parse_first_arg(args, false)?;
                    self.perform_secondary_action(input).await
                }
                "click" => {
                    let input: ClickInput = parse_first_arg(args, true)?;
                    self.click(input).await
                }
                "move" => {
                    let input: MoveInput = parse_first_arg(args, false)?;
                    self.move_cursor(input).await
                }
                "move_relative" => {
                    let input: MoveRelativeInput = parse_first_arg(args, false)?;
                    self.move_relative(input).await
                }
                "drag" => {
                    let input: DragInput = parse_first_arg(args, false)?;
                    self.drag(input).await
                }
                "scroll" => {
                    let input: ScrollInput = parse_first_arg(args, false)?;
                    self.scroll(input).await
                }
                "press_key" => {
                    let input: PressKeyInput = parse_first_arg(args, false)?;
                    self.press_key(input).await
                }
                "key_down" => {
                    let input: KeyDownInput = parse_first_arg(args, false)?;
                    self.key_down(input).await
                }
                "key_up" => {
                    let input: KeyUpInput = parse_first_arg(args, false)?;
                    self.key_up(input).await
                }
                "type_characters" => {
                    let input: TypeCharactersInput = parse_first_arg(args, false)?;
                    self.type_characters(input).await
                }
                "type_text" => {
                    let input: TypeTextInput = parse_first_arg(args, false)?;
                    self.type_text(input).await
                }
                "clipboard_read" => {
                    let input: ClipboardReadInput = parse_first_arg(args, true)?;
                    self.clipboard_read(input).await
                }
                "clipboard_write" => {
                    let input: ClipboardWriteInput = parse_first_arg(args, false)?;
                    self.clipboard_write(input).await
                }
                "clipboard_release" => {
                    let input: ClipboardReleaseInput = parse_first_arg(args, false)?;
                    self.clipboard_release(input).await
                }
                "start_audio_recording" => {
                    let input: StartAudioRecordingInput = parse_first_arg(args, true)?;
                    self.start_audio_recording(input).await?;
                    Ok(Value::Null)
                }
                "stop_audio_recording" => {
                    Ok(serde_json::to_value(self.stop_audio_recording().await?)?)
                }
                other => Err(SkyError::Validation(format!(
                    "Sky runtime method is not available: {other}"
                ))),
            }
        })
    }

    fn create_drag_handle(&self) -> Result<Arc<dyn DragHandleBackend>, SkyError> {
        Ok(Arc::new(LinuxSkyClient::drag_handle(self)))
    }
}

/// macOS Window v1 runtime backend backed by [`MacNativePipeTransport`].
#[derive(Debug)]
pub struct MacSkyBackend {
    transport: MacNativePipeTransport,
    audio_enabled: bool,
}

impl MacSkyBackend {
    pub fn new() -> Result<Self, SkyError> {
        let audio_enabled = std::env::var(SKY_ENABLE_AUDIO_ENV).ok().as_deref() == Some("1");
        let transport = MacNativePipeTransport::new()?;
        Ok(Self::with_transport(transport, audio_enabled))
    }

    pub fn with_transport(transport: MacNativePipeTransport, audio_enabled: bool) -> Self {
        Self {
            transport,
            audio_enabled,
        }
    }

    pub fn transport(&self) -> &MacNativePipeTransport {
        &self.transport
    }

    pub async fn close(&self) {
        self.transport.close().await;
    }
}

fn mac_first_arg_obj(args: Vec<Value>) -> Result<Map<String, Value>, SkyError> {
    match args.into_iter().next() {
        Some(Value::Object(map)) => Ok(map),
        _ => Err(SkyError::Validation(
            "Invalid Sky method arguments: expected a JSON object".to_string(),
        )),
    }
}

fn mac_require_app(obj: &Map<String, Value>) -> Result<String, SkyError> {
    match obj.get("app").and_then(Value::as_str) {
        Some(app) if !app.trim().is_empty() => Ok(app.to_string()),
        _ => Err(SkyError::Validation("app is required".to_string())),
    }
}

fn mac_parse_element_index(obj: &Map<String, Value>) -> Result<Option<String>, SkyError> {
    let raw = obj
        .get("element_index")
        .or_else(|| obj.get("elementIndex"));
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                Ok(Some(i.to_string()))
            } else if let Some(u) = n.as_u64() {
                Ok(Some(u.to_string()))
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() && f.fract() == 0.0 {
                    Ok(Some((f as i64).to_string()))
                } else {
                    Err(SkyError::Validation(
                        "element_index must be an integer".to_string(),
                    ))
                }
            } else {
                Err(SkyError::Validation(
                    "element_index must be an integer".to_string(),
                ))
            }
        }
        Some(Value::String(s)) => {
            let trimmed = s.trim();
            if trimmed.parse::<i64>().is_ok() {
                Ok(Some(trimmed.to_string()))
            } else {
                Err(SkyError::Validation(
                    "element_index must be an integer".to_string(),
                ))
            }
        }
        _ => Err(SkyError::Validation(
            "element_index must be an integer".to_string(),
        )),
    }
}

fn mac_require_element_index(obj: &Map<String, Value>) -> Result<String, SkyError> {
    mac_parse_element_index(obj)?
        .ok_or_else(|| SkyError::Validation("element_index must be an integer".to_string()))
}

fn mac_parse_finite_f64(val: Option<&Value>, label: &str) -> Result<f64, SkyError> {
    match val.and_then(Value::as_f64) {
        Some(n) if n.is_finite() => Ok(n),
        _ => Err(SkyError::Validation(format!(
            "{label} must be a finite number"
        ))),
    }
}

fn mac_parse_target_at(obj: &Map<String, Value>) -> Result<Value, SkyError> {
    if let Some(element_id) = mac_parse_element_index(obj)? {
        Ok(json!({ "elementID": { "_0": element_id } }))
    } else {
        let x = mac_parse_finite_f64(obj.get("x"), "coordinate.x")?;
        let y = mac_parse_finite_f64(obj.get("y"), "coordinate.y")?;
        Ok(json!({ "coordinate": { "_0": [x, y] } }))
    }
}

fn mac_parse_mouse_button(obj: &Map<String, Value>) -> Result<u8, SkyError> {
    let raw = obj.get("mouse_button").or_else(|| obj.get("mouseButton"));
    match raw {
        None | Some(Value::Null) => Ok(MouseButton::Left.mac_ipc_code()),
        Some(Value::Number(n)) => match n.as_u64() {
            Some(code @ 0..=2) => Ok(code as u8),
            _ => Err(SkyError::Validation(
                "mouse_button number must be 0, 1, or 2".to_string(),
            )),
        },
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "l" | "left" => Ok(MouseButton::Left.mac_ipc_code()),
            "r" | "right" => Ok(MouseButton::Right.mac_ipc_code()),
            "m" | "middle" => Ok(MouseButton::Middle.mac_ipc_code()),
            _ => Err(SkyError::Validation(
                "mouse_button must be left, right, middle, l, r, m, 0, 1, or 2".to_string(),
            )),
        },
        _ => Err(SkyError::Validation(
            "mouse_button must be left, right, middle, l, r, m, 0, 1, or 2".to_string(),
        )),
    }
}

fn mac_parse_direction(obj: &Map<String, Value>) -> Result<&'static str, SkyError> {
    match obj.get("direction").and_then(Value::as_str) {
        Some(s) => match s.trim().to_ascii_lowercase().as_str() {
            "u" | "up" => Ok("up"),
            "d" | "down" => Ok("down"),
            "l" | "left" => Ok("left"),
            "r" | "right" => Ok("right"),
            _ => Err(SkyError::Validation(
                "direction must be up, down, left, or right".to_string(),
            )),
        },
        None => Err(SkyError::Validation(
            "direction must be up, down, left, or right".to_string(),
        )),
    }
}

fn decode_file_url_path(url: &str) -> Result<String, SkyError> {
    let rest = url.strip_prefix("file://").ok_or_else(|| {
        SkyError::Protocol(format!("Expected a local file:// URL, got: {url}"))
    })?;
    let raw = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out)
        .map_err(|err| SkyError::Protocol(format!("Invalid UTF-8 in file:// URL path: {err}")))
}

async fn hydrate_audio_media_payload(value: Value) -> Result<Value, SkyError> {
    if value.get("filepath").and_then(Value::as_str).is_some()
        && value.get("data_url").and_then(Value::as_str).is_some()
    {
        return Ok(value);
    }
    if let Some(url) = value.get("url").and_then(Value::as_str) {
        let filepath = decode_file_url_path(url)?;
        let bytes = tokio::fs::read(&filepath).await?;
        return Ok(serde_json::to_value(MediaPayload::from_bytes(
            filepath,
            bytes,
            "audio/wav",
        ))?);
    }
    if let Some(filepath) = value.get("filepath").and_then(Value::as_str) {
        let bytes = tokio::fs::read(filepath).await?;
        return Ok(serde_json::to_value(MediaPayload::from_bytes(
            filepath.to_string(),
            bytes,
            "audio/wav",
        ))?);
    }
    Ok(value)
}

impl SkyRuntimeBackend for MacSkyBackend {
    fn target(&self) -> SkyTarget {
        SkyTarget::Mac
    }

    fn methods(&self) -> Vec<String> {
        let mut list: Vec<String> = MAC_WINDOW_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        if self.audio_enabled {
            list.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        list
    }

    fn audio_enabled(&self) -> bool {
        self.audio_enabled
    }

    fn execute(&self, method: &str, args: Vec<Value>) -> BoxFuture<'_, Result<Value, SkyError>> {
        let method = method.to_string();
        Box::pin(async move {
            match method.as_str() {
                "list_apps" => {
                    self.transport
                        .request(MAC_IPC_LIST_APPS_REQUEST, json!({}))
                        .await
                }
                "get_app_state" => {
                    let params = match args.into_iter().next() {
                        Some(Value::String(app)) => {
                            if app.trim().is_empty() {
                                return Err(SkyError::Validation("app is required".to_string()));
                            }
                            json!({ "app": app })
                        }
                        Some(Value::Object(obj)) => {
                            let app = mac_require_app(&obj)?;
                            let mut map = Map::new();
                            map.insert("app".to_string(), Value::String(app));
                            if let Some(diff) = obj
                                .get("disableDiff")
                                .or_else(|| obj.get("disable_diff"))
                                .and_then(Value::as_bool)
                            {
                                map.insert("disableDiff".to_string(), Value::Bool(diff));
                            }
                            Value::Object(map)
                        }
                        _ => {
                            return Err(SkyError::Validation(
                                "get_app_state requires an object with app".to_string(),
                            ));
                        }
                    };
                    self.transport
                        .request(MAC_IPC_APP_GET_SKYSHOT_REQUEST, params)
                        .await
                }
                "click" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let at = mac_parse_target_at(&obj)?;
                    let click_count = obj
                        .get("click_count")
                        .or_else(|| obj.get("clickCount"))
                        .and_then(Value::as_u64)
                        .unwrap_or(1);
                    let mouse_button = mac_parse_mouse_button(&obj)?;
                    let mut click_map = Map::new();
                    click_map.insert("at".to_string(), at);
                    click_map.insert("clickCount".to_string(), Value::from(click_count));
                    click_map.insert("mouseButton".to_string(), Value::from(mouse_button));
                    if let Some(key) = obj.get("key").and_then(Value::as_str) {
                        click_map.insert("key".to_string(), Value::String(key.to_string()));
                    }
                    if let Some(dur_val) = obj.get("duration").filter(|v| !v.is_null()) {
                        let dur = mac_parse_finite_f64(Some(dur_val), "duration")?;
                        click_map.insert("duration".to_string(), Value::from(dur));
                    }
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": { "click": Value::Object(click_map) }
                            }),
                        )
                        .await
                }
                "drag" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let from_x = mac_parse_finite_f64(
                        obj.get("from_x").or_else(|| obj.get("fromX")),
                        "from_x",
                    )?;
                    let from_y = mac_parse_finite_f64(
                        obj.get("from_y").or_else(|| obj.get("fromY")),
                        "from_y",
                    )?;
                    let to_x = mac_parse_finite_f64(
                        obj.get("to_x").or_else(|| obj.get("toX")),
                        "to_x",
                    )?;
                    let to_y = mac_parse_finite_f64(
                        obj.get("to_y").or_else(|| obj.get("toY")),
                        "to_y",
                    )?;
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": {
                                    "drag": {
                                        "from": [from_x, from_y],
                                        "to": [to_x, to_y]
                                    }
                                }
                            }),
                        )
                        .await
                }
                "press_key" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let key = match obj.get("key").and_then(Value::as_str) {
                        Some(k) if !k.trim().is_empty() => k.to_string(),
                        _ => return Err(SkyError::Validation("key is required".to_string())),
                    };
                    let mut press_map = Map::new();
                    press_map.insert("_0".to_string(), Value::String(key));
                    if let Some(dur_val) = obj.get("duration").filter(|v| !v.is_null()) {
                        let dur = mac_parse_finite_f64(Some(dur_val), "duration")?;
                        press_map.insert("duration".to_string(), Value::from(dur));
                    }
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": { "pressKey": Value::Object(press_map) }
                            }),
                        )
                        .await
                }
                "type_text" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let text = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| SkyError::Validation("text is required".to_string()))?;
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": { "type": { "_0": text } }
                            }),
                        )
                        .await
                }
                "scroll" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let at = mac_parse_target_at(&obj)?;
                    let direction = mac_parse_direction(&obj)?;
                    let pages = match obj.get("pages").filter(|v| !v.is_null()) {
                        None => 1.0,
                        Some(v) => {
                            let p = mac_parse_finite_f64(Some(v), "pages")?;
                            if p <= 0.0 {
                                return Err(SkyError::Validation(
                                    "pages must be a finite number > 0".to_string(),
                                ));
                            }
                            p
                        }
                    };
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": {
                                    "scroll": {
                                        "at": at,
                                        "direction": direction,
                                        "pages": pages
                                    }
                                }
                            }),
                        )
                        .await
                }
                "set_value" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let element_id = mac_require_element_index(&obj)?;
                    let value = obj
                        .get("value")
                        .and_then(Value::as_str)
                        .ok_or_else(|| SkyError::Validation("value is required".to_string()))?;
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": {
                                    "setValue": {
                                        "elementID": element_id,
                                        "value": value
                                    }
                                }
                            }),
                        )
                        .await
                }
                "select_text" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let element_id = mac_require_element_index(&obj)?;
                    let text = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| SkyError::Validation("text is required".to_string()))?;
                    let selection = obj
                        .get("selection_type")
                        .or_else(|| obj.get("selection"))
                        .and_then(Value::as_str)
                        .unwrap_or("text");
                    let mut sel_map = Map::new();
                    sel_map.insert("elementID".to_string(), Value::String(element_id));
                    sel_map.insert("text".to_string(), Value::String(text.to_string()));
                    sel_map.insert("selection".to_string(), Value::String(selection.to_string()));
                    if let Some(prefix) = obj.get("prefix").and_then(Value::as_str) {
                        sel_map.insert("prefix".to_string(), Value::String(prefix.to_string()));
                    }
                    if let Some(suffix) = obj.get("suffix").and_then(Value::as_str) {
                        sel_map.insert("suffix".to_string(), Value::String(suffix.to_string()));
                    }
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": { "selectText": Value::Object(sel_map) }
                            }),
                        )
                        .await
                }
                "paste" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let text = obj
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| SkyError::Validation("text is required".to_string()))?;
                    let format = obj.get("format").and_then(Value::as_str).unwrap_or("text");
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": {
                                    "paste": {
                                        "text": text,
                                        "format": format
                                    }
                                }
                            }),
                        )
                        .await
                }
                "perform_secondary_action" => {
                    let obj = mac_first_arg_obj(args)?;
                    let app = mac_require_app(&obj)?;
                    let element_id = mac_require_element_index(&obj)?;
                    let action = match obj.get("action").and_then(Value::as_str) {
                        Some(a) if !a.trim().is_empty() => a,
                        _ => return Err(SkyError::Validation("action is required".to_string())),
                    };
                    self.transport
                        .request(
                            MAC_IPC_APP_PERFORM_ACTION_REQUEST,
                            json!({
                                "app": app,
                                "action": {
                                    "performSecondaryAction": {
                                        "action": action,
                                        "elementID": element_id
                                    }
                                }
                            }),
                        )
                        .await
                }
                "start_audio_recording" => {
                    if !self.audio_enabled {
                        return Err(SkyError::Validation(
                            "Sky runtime method is not available: start_audio_recording"
                                .to_string(),
                        ));
                    }
                    let input: StartAudioRecordingInput = parse_first_arg(args, true)?;
                    let duration_ms = input.max_duration_ms.unwrap_or(DEFAULT_MAX_DURATION_MS);
                    if !(MIN_MAX_DURATION_MS..=MAX_MAX_DURATION_MS).contains(&duration_ms) {
                        return Err(SkyError::Validation(format!(
                            "max_duration_ms must be an integer between {MIN_MAX_DURATION_MS} and {MAX_MAX_DURATION_MS}"
                        )));
                    }
                    self.transport
                        .request(
                            MAC_IPC_START_AUDIO_RECORDING_REQUEST,
                            json!({ "maxDurationMilliseconds": duration_ms }),
                        )
                        .await
                }
                "stop_audio_recording" => {
                    if !self.audio_enabled {
                        return Err(SkyError::Validation(
                            "Sky runtime method is not available: stop_audio_recording".to_string(),
                        ));
                    }
                    let raw = self
                        .transport
                        .request(MAC_IPC_STOP_AUDIO_RECORDING_REQUEST, json!({}))
                        .await?;
                    hydrate_audio_media_payload(raw).await
                }
                other => Err(SkyError::Validation(format!(
                    "Sky runtime method is not available: {other}"
                ))),
            }
        })
    }

    fn create_drag_handle(&self) -> Result<Arc<dyn DragHandleBackend>, SkyError> {
        Err(SkyError::Validation(
            "Sky drag handles require a desktop runtime".to_string(),
        ))
    }
}

#[derive(Debug, Clone)]
enum WindowsBackendTransport {
    Helper(Arc<WindowsHelperTransport>),
    NativePipe {
        transport: Arc<WindowsNativePipeTransport>,
        next_id: Arc<AtomicU64>,
    },
}

impl WindowsBackendTransport {
    async fn request(
        &self,
        method: &str,
        params: Value,
        window_protocol_version: Option<u32>,
    ) -> Result<Value, SkyError> {
        match self {
            Self::Helper(helper) => {
                match helper
                    .request(method, params, None, window_protocol_version, None)
                    .await?
                {
                    WindowsHelperReply::Result(val) => Ok(val),
                    WindowsHelperReply::ApprovalRequired(req) => Err(SkyError::Validation(
                        format!(
                            "Computer Use requires app approval for {} ({})",
                            req.display_name, req.app
                        ),
                    )),
                }
            }
            Self::NativePipe { transport, next_id } => {
                let id = next_id.fetch_add(1, Ordering::Relaxed) + 1;
                let mut req_params = Map::new();
                req_params.insert("method".to_string(), Value::String(method.to_string()));
                req_params.insert("params".to_string(), params);
                if let Some(ver) = window_protocol_version {
                    req_params.insert("window_protocol_version".to_string(), Value::from(ver));
                }
                let envelope = json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "request",
                    "params": Value::Object(req_params),
                });
                let resp = transport.send_json(&envelope).await?;
                if let Some(err_val) = resp.get("error").filter(|v| !v.is_null()) {
                    let msg = err_val
                        .get("message")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                        .or_else(|| err_val.as_str().map(ToOwned::to_owned))
                        .unwrap_or_else(|| err_val.to_string());
                    return Err(SkyError::Transport {
                        message: msg,
                        restart: false,
                    });
                }
                if let Some(res) = resp.get("result") {
                    Ok(res.clone())
                } else {
                    Ok(resp)
                }
            }
        }
    }

    async fn close(&self) {
        if let Self::Helper(helper) = self {
            helper.close().await;
        }
    }

    fn is_native_pipe(&self) -> bool {
        matches!(self, Self::NativePipe { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WindowsDragState {
    Idle,
    Dragging,
    Ended,
}

/// Interactive drag handle for [`SkyTarget::WindowsDesktop`], forwarding
/// `desktop_mouse_down` / `desktop_move` / `desktop_mouse_up`.
#[derive(Debug)]
pub struct WindowsDesktopDragHandle {
    transport: WindowsBackendTransport,
    drag_id: String,
    state: AsyncMutex<WindowsDragState>,
}

impl WindowsDesktopDragHandle {
    fn new(transport: WindowsBackendTransport) -> Self {
        Self {
            transport,
            drag_id: Uuid::new_v4().to_string(),
            state: AsyncMutex::new(WindowsDragState::Idle),
        }
    }
}

impl DragHandleBackend for WindowsDesktopDragHandle {
    fn start(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            if *state != WindowsDragState::Idle {
                return Err(SkyError::Validation(
                    "drag handle can only be started once".to_string(),
                ));
            }
            let params = json!({
                "x": point.x,
                "y": point.y,
                "drag_id": self.drag_id,
                "operation_id": Uuid::new_v4().to_string(),
            });
            match self
                .transport
                .request("desktop_mouse_down", params, None)
                .await
            {
                Ok(_) => {
                    *state = WindowsDragState::Dragging;
                    Ok(())
                }
                Err(err) => {
                    *state = WindowsDragState::Ended;
                    let _ = self
                        .transport
                        .request(
                            "desktop_mouse_up",
                            json!({
                                "drag_id": self.drag_id,
                                "operation_id": Uuid::new_v4().to_string(),
                            }),
                            None,
                        )
                        .await;
                    Err(err)
                }
            }
        })
    }

    fn move_to(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            if *state != WindowsDragState::Dragging {
                return Err(SkyError::Validation(
                    "drag handle must be started before moving".to_string(),
                ));
            }
            let params = json!({
                "x": point.x,
                "y": point.y,
                "drag_id": self.drag_id,
                "operation_id": Uuid::new_v4().to_string(),
            });
            if let Err(err) = self.transport.request("desktop_move", params, None).await {
                *state = WindowsDragState::Ended;
                return Err(err);
            }
            Ok(())
        })
    }

    fn end(&self) -> BoxFuture<'_, Result<(), SkyError>> {
        Box::pin(async move {
            let mut state = self.state.lock().await;
            match *state {
                WindowsDragState::Idle => {
                    return Err(SkyError::Validation(
                        "drag handle must be started before ending".to_string(),
                    ));
                }
                WindowsDragState::Ended => return Ok(()),
                WindowsDragState::Dragging => {}
            }
            *state = WindowsDragState::Ended;
            self.transport
                .request(
                    "desktop_mouse_up",
                    json!({
                        "drag_id": self.drag_id,
                        "operation_id": Uuid::new_v4().to_string(),
                    }),
                    None,
                )
                .await?;
            Ok(())
        })
    }
}

fn resolve_windows_helper_binary(desktop: bool, env_override: Option<&str>) -> PathBuf {
    if let Some(p) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    let default_name = if desktop {
        "codex-computer-use-swift.exe"
    } else if cfg!(target_arch = "aarch64") {
        "codex-computer-use-arm64.exe"
    } else {
        "codex-computer-use.exe"
    };
    if let Some(exe_dir) = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
    {
        let sibling = exe_dir.join(default_name);
        if sibling.is_file() {
            return sibling;
        }
    }
    PathBuf::from(default_name)
}

fn with_operation_id(val: Value) -> Value {
    let mut map = match val {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    map.insert(
        "operation_id".to_string(),
        Value::String(Uuid::new_v4().to_string()),
    );
    Value::Object(map)
}

/// Windows runtime backend supporting both [`SkyTarget::Windows`] (Window2 / Window3)
/// and [`SkyTarget::WindowsDesktop`] over [`WindowsHelperTransport`] or
/// [`WindowsNativePipeTransport`] (when `SKY_CUA_NATIVE_PIPE=1` and not desktop).
#[derive(Debug)]
pub struct WindowsSkyBackend {
    target: SkyTarget,
    transport: WindowsBackendTransport,
    audio_enabled: bool,
}

impl WindowsSkyBackend {
    pub fn new(desktop: bool) -> Self {
        let native_pipe = std::env::var(SKY_CUA_NATIVE_PIPE_ENV).ok();
        let native_pipe_dir = std::env::var(SKY_CUA_NATIVE_PIPE_DIRECTORY_ENV).ok();
        let windows_bin = std::env::var(OAI_SKY_WINDOWS_BIN_ENV).ok();
        let audio_enabled = std::env::var(SKY_ENABLE_AUDIO_ENV).ok().as_deref() == Some("1");
        Self::from_env_values(
            desktop,
            native_pipe.as_deref(),
            native_pipe_dir.as_deref(),
            windows_bin.as_deref(),
            audio_enabled,
        )
    }

    pub fn from_env_values(
        desktop: bool,
        native_pipe: Option<&str>,
        native_pipe_dir: Option<&str>,
        windows_bin: Option<&str>,
        audio_enabled: bool,
    ) -> Self {
        if !desktop && native_pipe == Some("1") {
            let pipe_path = native_pipe_dir
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(DEFAULT_WINDOWS_NATIVE_PIPE_PATH);
            let transport = WindowsNativePipeTransport::new(
                pipe_path,
                Duration::from_millis(WINDOWS_HELPER_DEFAULT_TIMEOUT_MS),
            );
            return Self::with_native_pipe(transport, audio_enabled);
        }

        let bin = resolve_windows_helper_binary(desktop, windows_bin);
        let args = vec!["--parent-pid".to_string(), std::process::id().to_string()];
        let transport = WindowsHelperTransport::new(bin, args);
        let target = if desktop {
            SkyTarget::WindowsDesktop
        } else {
            SkyTarget::Windows
        };
        Self::with_helper(transport, target, !desktop && audio_enabled)
    }

    pub fn with_helper(
        transport: WindowsHelperTransport,
        target: SkyTarget,
        audio_enabled: bool,
    ) -> Self {
        Self {
            target,
            transport: WindowsBackendTransport::Helper(Arc::new(transport)),
            audio_enabled: target == SkyTarget::Windows && audio_enabled,
        }
    }

    pub fn with_native_pipe(transport: WindowsNativePipeTransport, audio_enabled: bool) -> Self {
        Self {
            target: SkyTarget::Windows,
            transport: WindowsBackendTransport::NativePipe {
                transport: Arc::new(transport),
                next_id: Arc::new(AtomicU64::new(0)),
            },
            audio_enabled,
        }
    }

    pub fn uses_native_pipe(&self) -> bool {
        self.transport.is_native_pipe()
    }

    pub async fn close(&self) {
        self.transport.close().await;
    }

    async fn execute_window(
        &self,
        method: &str,
        args: Vec<Value>,
        window_protocol_version: Option<u32>,
    ) -> Result<Value, SkyError> {
        let mut raw = args.into_iter().next().unwrap_or_else(|| json!({}));
        if raw.is_null() {
            raw = json!({});
        }
        let is_window3 = window_protocol_version == Some(1);

        match method {
            "list_apps" | "list_windows" => {
                self.transport
                    .request(method, json!({}), window_protocol_version)
                    .await
            }
            "get_window"
            | "get_window_state"
            | "launch_app"
            | "drag"
            | "press_key"
            | "type_text"
            | "scroll"
            | "set_value"
            | "perform_secondary_action"
            | "activate_window" => {
                self.transport
                    .request(method, raw, window_protocol_version)
                    .await
            }
            "click" => {
                let has_element = raw.as_object().is_some_and(|o| {
                    o.get("element_index")
                        .or_else(|| o.get("elementIndex"))
                        .or_else(|| o.get("element"))
                        .is_some_and(|v| !v.is_null())
                });
                let helper_method = if !is_window3 && has_element {
                    "click_element"
                } else {
                    "click"
                };
                self.transport
                    .request(helper_method, raw, window_protocol_version)
                    .await
            }
            "paste" | "select_text" if is_window3 => {
                self.transport
                    .request(method, raw, window_protocol_version)
                    .await
            }
            "move" if is_window3 => {
                if let Some(obj) = raw.as_object_mut() {
                    if let Some(sid) = obj.remove("screenshotId") {
                        obj.entry("screenshot_id".to_string()).or_insert(sid);
                    }
                }
                self.transport
                    .request("move", raw, window_protocol_version)
                    .await
            }
            "start_audio_recording" => {
                if !self.audio_enabled {
                    return Err(SkyError::Validation(
                        "Sky runtime method is not available: start_audio_recording".to_string(),
                    ));
                }
                self.transport
                    .request("start_audio_recording", raw, window_protocol_version)
                    .await
            }
            "stop_audio_recording" => {
                if !self.audio_enabled {
                    return Err(SkyError::Validation(
                        "Sky runtime method is not available: stop_audio_recording".to_string(),
                    ));
                }
                let res = self
                    .transport
                    .request("stop_audio_recording", json!({}), window_protocol_version)
                    .await?;
                hydrate_audio_media_payload(res).await
            }
            "close" => {
                self.transport.close().await;
                Ok(Value::Null)
            }
            other => Err(SkyError::Validation(format!(
                "Sky runtime method is not available: {other}"
            ))),
        }
    }

    async fn execute_desktop(&self, method: &str, args: Vec<Value>) -> Result<Value, SkyError> {
        let mut raw = args.into_iter().next().unwrap_or_else(|| json!({}));
        if raw.is_null() {
            raw = json!({});
        }

        match method {
            "get_screenshot" => {
                let res = self
                    .transport
                    .request("desktop_get_screenshot", with_operation_id(json!({})), None)
                    .await?;
                if let Some(url) = res.get("url").and_then(Value::as_str) {
                    if let Some(b64) = url.strip_prefix("data:image/jpeg;base64,") {
                        let bytes = base64::engine::general_purpose::STANDARD
                            .decode(b64)
                            .map_err(|err| {
                                SkyError::Protocol(format!(
                                    "Invalid base64 screenshot from Windows desktop: {err}"
                                ))
                            })?;
                        let filepath = std::env::temp_dir()
                            .join(format!("sky-desktop-{}.jpg", Uuid::new_v4()));
                        tokio::fs::write(&filepath, &bytes).await?;
                        let payload = MediaPayload {
                            filepath: filepath.to_string_lossy().into_owned(),
                            bytes,
                            data_url: url.to_string(),
                        };
                        return Ok(serde_json::to_value(vec![payload])?);
                    }
                }
                Ok(res)
            }
            "click" => {
                self.transport
                    .request("desktop_click", with_operation_id(raw), None)
                    .await
            }
            "drag" => {
                let path = raw
                    .get("path")
                    .and_then(Value::as_array)
                    .filter(|p| p.len() >= 2)
                    .ok_or_else(|| {
                        SkyError::Validation("drag requires at least two points".to_string())
                    })?;
                let drag_id = Uuid::new_v4().to_string();
                let mut first = with_operation_id(path[0].clone());
                if let Some(obj) = first.as_object_mut() {
                    obj.insert("drag_id".to_string(), Value::String(drag_id.clone()));
                }
                self.transport
                    .request("desktop_mouse_down", first, None)
                    .await?;
                for point in &path[1..] {
                    let mut step = with_operation_id(point.clone());
                    if let Some(obj) = step.as_object_mut() {
                        obj.insert("drag_id".to_string(), Value::String(drag_id.clone()));
                    }
                    if let Err(err) = self.transport.request("desktop_move", step, None).await {
                        let _ = self
                            .transport
                            .request(
                                "desktop_mouse_up",
                                json!({
                                    "drag_id": drag_id,
                                    "operation_id": Uuid::new_v4().to_string(),
                                }),
                                None,
                            )
                            .await;
                        return Err(err);
                    }
                }
                self.transport
                    .request(
                        "desktop_mouse_up",
                        json!({
                            "drag_id": drag_id,
                            "operation_id": Uuid::new_v4().to_string(),
                        }),
                        None,
                    )
                    .await?;
                Ok(Value::Null)
            }
            "scroll" => {
                self.transport
                    .request("desktop_scroll", with_operation_id(raw), None)
                    .await
            }
            "move" => {
                self.transport
                    .request("desktop_move", with_operation_id(raw), None)
                    .await
            }
            "type_text" => {
                self.transport
                    .request("desktop_type_text", with_operation_id(raw), None)
                    .await
            }
            "press_key" => {
                self.transport
                    .request("desktop_press_key", with_operation_id(raw), None)
                    .await
            }
            "paste" => {
                self.transport
                    .request("desktop_paste", with_operation_id(raw), None)
                    .await
            }
            "close" => {
                let res = self
                    .transport
                    .request("desktop_close", with_operation_id(json!({})), None)
                    .await;
                self.transport.close().await;
                res.map(|_| Value::Null)
            }
            other => Err(SkyError::Validation(format!(
                "Sky runtime method is not available: {other}"
            ))),
        }
    }
}

impl SkyRuntimeBackend for WindowsSkyBackend {
    fn target(&self) -> SkyTarget {
        self.target
    }

    fn methods(&self) -> Vec<String> {
        self.methods_for_protocol(None)
    }

    fn methods_for_protocol(&self, window_protocol_version: Option<u32>) -> Vec<String> {
        if self.target == SkyTarget::WindowsDesktop {
            return WINDOWS_DESKTOP_METHODS
                .iter()
                .map(|m| (*m).to_string())
                .collect();
        }
        let mut list: Vec<String> = WINDOWS_WINDOW2_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        if window_protocol_version == Some(1) {
            list.extend(WINDOWS_WINDOW3_EXTRA_METHODS.iter().map(|m| (*m).to_string()));
        }
        if self.audio_enabled {
            list.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        list
    }

    fn audio_enabled(&self) -> bool {
        self.audio_enabled
    }

    fn execute(&self, method: &str, args: Vec<Value>) -> BoxFuture<'_, Result<Value, SkyError>> {
        self.execute_with_protocol(method, args, None)
    }

    fn execute_with_protocol(
        &self,
        method: &str,
        args: Vec<Value>,
        window_protocol_version: Option<u32>,
    ) -> BoxFuture<'_, Result<Value, SkyError>> {
        let method = method.to_string();
        Box::pin(async move {
            if self.target == SkyTarget::WindowsDesktop {
                self.execute_desktop(&method, args).await
            } else {
                self.execute_window(&method, args, window_protocol_version)
                    .await
            }
        })
    }

    fn create_drag_handle(&self) -> Result<Arc<dyn DragHandleBackend>, SkyError> {
        if self.target != SkyTarget::WindowsDesktop {
            return Err(SkyError::Validation(
                "Sky drag handles require a desktop runtime".to_string(),
            ));
        }
        Ok(Arc::new(WindowsDesktopDragHandle::new(
            self.transport.clone(),
        )))
    }
}

struct DragHandleEntry {
    handle: Arc<dyn DragHandleBackend>,
    starting: bool,
}

#[derive(Default)]
struct ServiceState {
    default_drag_handles: HashMap<String, DragHandleEntry>,
    sessions: HashMap<String, HashMap<String, DragHandleEntry>>,
}

/// RPC service layer matching `@oai/sky/service` (`handleRpc`).
pub struct SkyService {
    backend: Arc<dyn SkyRuntimeBackend>,
    audio_model_allowlist: Option<String>,
    state: StdMutex<ServiceState>,
}

impl SkyService {
    /// Construct a `SkyService` using `OAI_SKY_CONFIG_PATH` / current OS defaults
    /// and `SKY_AUDIO_MODEL_ALLOWLIST`.
    pub fn from_env() -> Result<Self, SkyError> {
        let options = load_options()?;
        let allowlist = std::env::var(AUDIO_MODEL_ALLOWLIST_ENV).ok();
        Self::from_options(options, allowlist)
    }

    pub fn from_options(
        options: SkyOptions,
        audio_model_allowlist: Option<String>,
    ) -> Result<Self, SkyError> {
        options.validate().map_err(SkyError::Validation)?;
        let backend: Arc<dyn SkyRuntimeBackend> = match options {
            SkyOptions::Linux {
                post_action_sleep_ms,
                mouse_size_px,
            } => Arc::new(LinuxSkyClient::new(LinuxOptions {
                post_action_sleep_ms,
                mouse_size_px,
            })),
            SkyOptions::Mac {} => Arc::new(MacSkyBackend::new()?),
            SkyOptions::Windows { api } => {
                let desktop = api.as_deref() == Some("desktop");
                Arc::new(WindowsSkyBackend::new(desktop))
            }
        };
        Ok(Self::with_backend(backend, audio_model_allowlist))
    }

    pub fn with_backend(
        backend: Arc<dyn SkyRuntimeBackend>,
        audio_model_allowlist: Option<String>,
    ) -> Self {
        Self {
            backend,
            audio_model_allowlist,
            state: StdMutex::new(ServiceState::default()),
        }
    }

    pub fn target(&self) -> SkyTarget {
        self.backend.target()
    }

    pub async fn handle_rpc(
        &self,
        request: SkyServiceRequest,
        request_meta: Option<&Value>,
    ) -> Result<Value, SkyError> {
        match request {
            SkyServiceRequest::Create { options } => {
                let target = self.backend.target();
                if let Some(opts) = options {
                    if let Some(req_target) = opts.target.as_deref() {
                        let expected = match (req_target, opts.api.as_str()) {
                            ("windows", "desktop") => Some(SkyTarget::WindowsDesktop),
                            ("windows", _) => Some(SkyTarget::Windows),
                            ("linux", _) => Some(SkyTarget::Linux),
                            ("mac", _) => Some(SkyTarget::Mac),
                            _ => None,
                        };
                        if expected != Some(target) {
                            return Err(SkyError::Validation(format!(
                                "Requested target '{req_target}' (api '{}') does not match active target '{}'",
                                opts.api,
                                target.as_str()
                            )));
                        }
                    }
                }

                let client_id = Uuid::new_v4().to_string();
                {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    state.sessions.insert(client_id.clone(), HashMap::new());
                }

                Ok(serde_json::to_value(DesktopSessionInfo {
                    target,
                    client_id,
                })?)
            }

            SkyServiceRequest::Setup {
                window_protocol_version,
            } => {
                let config = SkyServiceConfiguration {
                    target: self.backend.target(),
                    methods: self.backend.methods_for_protocol(window_protocol_version),
                };
                Ok(serde_json::to_value(config)?)
            }

            SkyServiceRequest::Execute {
                method,
                args,
                client_id,
                window_protocol_version,
            } => {
                if method == "drag_handle" {
                    return Err(SkyError::Validation(
                        "Sky runtime method is not available: drag_handle".to_string(),
                    ));
                }

                if let Some(cid) = client_id.as_deref() {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if !state.sessions.contains_key(cid) {
                        return Err(SkyError::Validation(format!(
                            "Unknown Sky client session: {cid}"
                        )));
                    }
                }

                if method == "start_audio_recording" {
                    if !self.backend.audio_enabled() {
                        return Err(SkyError::Validation(
                            "Sky runtime method is not available: start_audio_recording"
                                .to_string(),
                        ));
                    }
                    require_audio_model_support(
                        self.audio_model_allowlist.as_deref(),
                        request_meta,
                    )?;
                } else if method == "stop_audio_recording" && !self.backend.audio_enabled() {
                    return Err(SkyError::Validation(
                        "Sky runtime method is not available: stop_audio_recording".to_string(),
                    ));
                }

                let result = self
                    .backend
                    .execute_with_protocol(&method, args, window_protocol_version)
                    .await?;
                if method == "close" {
                    if let Some(cid) = client_id.as_deref() {
                        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                        state.sessions.remove(cid);
                    }
                }
                self.strip_wire_media(&method, result)
            }

            SkyServiceRequest::DragStart {
                handle_id,
                point,
                client_id,
            } => {
                let handle = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let map = Self::drag_handles_mut(&mut state, client_id.as_deref())?;
                    if map.contains_key(&handle_id) {
                        return Err(SkyError::Validation(
                            "drag handle can only be started once".to_string(),
                        ));
                    }
                    let handle = self.backend.create_drag_handle()?;
                    map.insert(
                        handle_id.clone(),
                        DragHandleEntry {
                            handle: Arc::clone(&handle),
                            starting: true,
                        },
                    );
                    handle
                };

                let start_res = handle.start(point.to_i16_clamped()).await;

                {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Ok(map) = Self::drag_handles_mut(&mut state, client_id.as_deref()) {
                        match &start_res {
                            Ok(()) => {
                                if let Some(entry) = map.get_mut(&handle_id) {
                                    entry.starting = false;
                                }
                            }
                            Err(_) => {
                                map.remove(&handle_id);
                            }
                        }
                    }
                }

                start_res?;
                Ok(Value::Null)
            }

            SkyServiceRequest::DragMove {
                handle_id,
                point,
                client_id,
            } => {
                let handle = {
                    let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let map = Self::drag_handles(&state, client_id.as_deref())?;
                    match map.get(&handle_id) {
                        None => {
                            return Err(SkyError::Validation(
                                "Sky drag handle has not been started".to_string(),
                            ));
                        }
                        Some(entry) if entry.starting => {
                            return Err(SkyError::Validation(
                                "Sky drag handle is still starting".to_string(),
                            ));
                        }
                        Some(entry) => Arc::clone(&entry.handle),
                    }
                };

                handle.move_to(point.to_i16_clamped()).await?;
                Ok(Value::Null)
            }

            SkyServiceRequest::DragEnd {
                handle_id,
                client_id,
            } => {
                let handle = {
                    let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                    let map = Self::drag_handles_mut(&mut state, client_id.as_deref())?;
                    match map.get(&handle_id) {
                        None => {
                            return Err(SkyError::Validation(
                                "Sky drag handle has not been started".to_string(),
                            ));
                        }
                        Some(entry) if entry.starting => {
                            return Err(SkyError::Validation(
                                "Sky drag handle is still starting".to_string(),
                            ));
                        }
                        Some(_) => {}
                    }
                    map.remove(&handle_id).expect("checked present").handle
                };

                handle.end().await?;
                Ok(Value::Null)
            }
        }
    }

    fn drag_handles<'a>(
        state: &'a ServiceState,
        client_id: Option<&str>,
    ) -> Result<&'a HashMap<String, DragHandleEntry>, SkyError> {
        match client_id {
            None => Ok(&state.default_drag_handles),
            Some(cid) => state
                .sessions
                .get(cid)
                .ok_or_else(|| SkyError::Validation(format!("Unknown Sky client session: {cid}"))),
        }
    }

    fn drag_handles_mut<'a>(
        state: &'a mut ServiceState,
        client_id: Option<&str>,
    ) -> Result<&'a mut HashMap<String, DragHandleEntry>, SkyError> {
        match client_id {
            None => Ok(&mut state.default_drag_handles),
            Some(cid) => state
                .sessions
                .get_mut(cid)
                .ok_or_else(|| SkyError::Validation(format!("Unknown Sky client session: {cid}"))),
        }
    }

    fn strip_wire_media(&self, method: &str, value: Value) -> Result<Value, SkyError> {
        match method {
            "get_screenshot" => {
                if value.is_array() {
                    let payloads: Vec<MediaPayload> = serde_json::from_value(value)?;
                    let wire: Vec<_> = payloads.iter().map(MediaPayload::to_wire).collect();
                    Ok(serde_json::to_value(wire)?)
                } else {
                    let payload: MediaPayload = serde_json::from_value(value)?;
                    Ok(serde_json::to_value(payload.to_wire())?)
                }
            }
            "stop_audio_recording" => {
                let payload: MediaPayload = serde_json::from_value(value)?;
                Ok(serde_json::to_value(payload.to_wire())?)
            }
            "get_window_state" if self.backend.target() == SkyTarget::Linux => {
                let state: WindowState = serde_json::from_value(value)?;
                let wire = WireLinuxWindowState {
                    window: state.window,
                    focused_modal: state.focused_modal,
                    ax_tree: state.ax_tree,
                    ax_tree_source: state.ax_tree_source,
                    screenshots: state.screenshots.iter().map(MediaPayload::to_wire).collect(),
                };
                Ok(serde_json::to_value(wire)?)
            }
            _ => Ok(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sky_protocol::{AccessibilityNode, AxTreeSource, PointF64, Window};
    use tokio::sync::Notify;

    struct MockDragHandle {
        gate: Option<Arc<Notify>>,
        entered: Option<Arc<Notify>>,
        moves: StdMutex<Vec<Point>>,
        ended: StdMutex<bool>,
    }

    impl DragHandleBackend for MockDragHandle {
        fn start(&self, _point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
            Box::pin(async move {
                if let Some(entered) = &self.entered {
                    entered.notify_one();
                }
                if let Some(gate) = &self.gate {
                    gate.notified().await;
                }
                Ok(())
            })
        }

        fn move_to(&self, point: Point) -> BoxFuture<'_, Result<(), SkyError>> {
            Box::pin(async move {
                self.moves.lock().unwrap().push(point);
                Ok(())
            })
        }

        fn end(&self) -> BoxFuture<'_, Result<(), SkyError>> {
            Box::pin(async move {
                *self.ended.lock().unwrap() = true;
                Ok(())
            })
        }
    }

    struct MockBackend {
        audio_enabled: bool,
        drag_gate: Option<Arc<Notify>>,
        drag_entered: Option<Arc<Notify>>,
    }

    impl SkyRuntimeBackend for MockBackend {
        fn target(&self) -> SkyTarget {
            SkyTarget::Linux
        }

        fn methods(&self) -> Vec<String> {
            let mut m = vec![
                "get_screenshot".to_string(),
                "get_window_state".to_string(),
                "drag_handle".to_string(),
            ];
            if self.audio_enabled {
                m.push("start_audio_recording".to_string());
                m.push("stop_audio_recording".to_string());
            }
            m
        }

        fn audio_enabled(&self) -> bool {
            self.audio_enabled
        }

        fn execute(&self, method: &str, _args: Vec<Value>) -> BoxFuture<'_, Result<Value, SkyError>> {
            let method = method.to_string();
            Box::pin(async move {
                match method.as_str() {
                    "get_screenshot" => Ok(serde_json::to_value(MediaPayload::from_bytes(
                        "/tmp/s.jpg".to_string(),
                        vec![1, 2, 3, 4],
                        "image/jpeg",
                    ))?),
                    "stop_audio_recording" => Ok(serde_json::to_value(MediaPayload::from_bytes(
                        "/tmp/a.wav".to_string(),
                        vec![5, 6, 7, 8],
                        "audio/wav",
                    ))?),
                    "start_audio_recording" => Ok(Value::Null),
                    "get_window_state" => Ok(serde_json::to_value(WindowState {
                        window: Window {
                            id: 1,
                            app: "app".to_string(),
                            title: Some("Title".to_string()),
                            x: 0,
                            y: 0,
                            width: 100,
                            height: 100,
                            focused: true,
                            window_type: None,
                            modal: false,
                        },
                        focused_modal: None,
                        ax_tree: AccessibilityNode {
                            id: "1".to_string(),
                            native_id: Some("atspi:1".to_string()),
                            role: "frame".to_string(),
                            name: Some("Title".to_string()),
                            description: None,
                            value: None,
                            states: None,
                            actions: None,
                            children: vec![],
                        },
                        ax_tree_source: AxTreeSource::AtSpi,
                        screenshots: vec![MediaPayload::from_bytes(
                            "/tmp/w.jpg".to_string(),
                            vec![9, 10, 11],
                            "image/jpeg",
                        )],
                    })?),
                    other => Err(SkyError::Validation(format!(
                        "Sky runtime method is not available: {other}"
                    ))),
                }
            })
        }

        fn create_drag_handle(&self) -> Result<Arc<dyn DragHandleBackend>, SkyError> {
            Ok(Arc::new(MockDragHandle {
                gate: self.drag_gate.clone(),
                entered: self.drag_entered.clone(),
                moves: StdMutex::new(Vec::new()),
                ended: StdMutex::new(false),
            }))
        }
    }

    #[tokio::test]
    async fn rejects_drag_handle_via_execute_and_strips_media_bytes() {
        let svc = SkyService::with_backend(
            Arc::new(MockBackend {
                audio_enabled: true,
                drag_gate: None,
                drag_entered: None,
            }),
            Some(r#"["gpt-5-audio"]"#.to_string()),
        );

        // Setup
        let setup = svc
            .handle_rpc(
                SkyServiceRequest::Setup {
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(setup["target"], "linux");

        // Create session
        let created = svc
            .handle_rpc(SkyServiceRequest::Create { options: None }, None)
            .await
            .unwrap();
        assert_eq!(created["target"], "linux");
        assert!(created["client_id"].as_str().is_some_and(|s| !s.is_empty()));

        // Reject drag_handle via execute
        let err = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "drag_handle".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "Sky runtime method is not available: drag_handle"
        );

        // Strip bytes from get_screenshot
        let shot = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "get_screenshot".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(shot.get("bytes").is_none());
        assert_eq!(shot["filepath"], "/tmp/s.jpg");
        assert!(shot["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:image/jpeg;base64,"));

        // Strip bytes from get_window_state.screenshots
        let ws = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "get_window_state".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(ws["screenshots"][0].get("bytes").is_none());
        assert_eq!(ws["screenshots"][0]["filepath"], "/tmp/w.jpg");

        // Audio model allowlist enforced on start_audio_recording
        let denied = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "start_audio_recording".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                Some(&json!({"x-codex-turn-metadata": r#"{"model":"gpt-4o-mini"}"#})),
            )
            .await
            .unwrap_err();
        assert_eq!(
            denied.to_string(),
            "Computer audio recording requires a model that supports audio input"
        );

        svc.handle_rpc(
            SkyServiceRequest::Execute {
                method: "start_audio_recording".to_string(),
                args: vec![],
                client_id: None,
                window_protocol_version: None,
            },
            Some(&json!({"x-codex-turn-metadata": r#"{"model":"gpt-5-audio"}"#})),
        )
        .await
        .unwrap();

        // Strip bytes from stop_audio_recording
        let audio = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "stop_audio_recording".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(audio.get("bytes").is_none());
        assert_eq!(audio["filepath"], "/tmp/a.wav");
        assert!(audio["data_url"]
            .as_str()
            .unwrap()
            .starts_with("data:audio/wav;base64,"));
    }

    #[tokio::test]
    async fn drag_handle_lifecycle_and_starting_flag_errors() {
        let gate = Arc::new(Notify::new());
        let entered = Arc::new(Notify::new());
        let svc = Arc::new(SkyService::with_backend(
            Arc::new(MockBackend {
                audio_enabled: false,
                drag_gate: Some(Arc::clone(&gate)),
                drag_entered: Some(Arc::clone(&entered)),
            }),
            None,
        ));

        // Move / end before start
        let err_move = svc
            .handle_rpc(
                SkyServiceRequest::DragMove {
                    handle_id: "h1".to_string(),
                    point: PointF64 { x: 1.0, y: 2.0 },
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err_move.to_string(), "Sky drag handle has not been started");

        let err_end = svc
            .handle_rpc(
                SkyServiceRequest::DragEnd {
                    handle_id: "h1".to_string(),
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err_end.to_string(), "Sky drag handle has not been started");

        // Start in background, paused inside backend.start() so `starting == true`
        let svc_bg = Arc::clone(&svc);
        let start_task = tokio::spawn(async move {
            svc_bg
                .handle_rpc(
                    SkyServiceRequest::DragStart {
                        handle_id: "h1".to_string(),
                        point: PointF64 { x: 10.0, y: 20.0 },
                        client_id: None,
                    },
                    None,
                )
                .await
        });

        entered.notified().await;

        // While starting: second DragStart -> "drag handle can only be started once"
        let err_dup = svc
            .handle_rpc(
                SkyServiceRequest::DragStart {
                    handle_id: "h1".to_string(),
                    point: PointF64 { x: 10.0, y: 20.0 },
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err_dup.to_string(), "drag handle can only be started once");

        // While starting: DragMove / DragEnd -> "Sky drag handle is still starting"
        let err_starting_move = svc
            .handle_rpc(
                SkyServiceRequest::DragMove {
                    handle_id: "h1".to_string(),
                    point: PointF64 { x: 15.0, y: 25.0 },
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err_starting_move.to_string(),
            "Sky drag handle is still starting"
        );

        let err_starting_end = svc
            .handle_rpc(
                SkyServiceRequest::DragEnd {
                    handle_id: "h1".to_string(),
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err_starting_end.to_string(),
            "Sky drag handle is still starting"
        );

        // Release start gate -> DragStart completes
        gate.notify_one();
        start_task.await.unwrap().unwrap();

        // After started: DragStart again still rejected
        let err_dup2 = svc
            .handle_rpc(
                SkyServiceRequest::DragStart {
                    handle_id: "h1".to_string(),
                    point: PointF64 { x: 10.0, y: 20.0 },
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(err_dup2.to_string(), "drag handle can only be started once");

        // Move and end succeed
        svc.handle_rpc(
            SkyServiceRequest::DragMove {
                handle_id: "h1".to_string(),
                point: PointF64 { x: 30.0, y: 40.0 },
                client_id: None,
            },
            None,
        )
        .await
        .unwrap();

        svc.handle_rpc(
            SkyServiceRequest::DragEnd {
                handle_id: "h1".to_string(),
                client_id: None,
            },
            None,
        )
        .await
        .unwrap();

        // After end: removed from active map
        let err_after_end = svc
            .handle_rpc(
                SkyServiceRequest::DragEnd {
                    handle_id: "h1".to_string(),
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            err_after_end.to_string(),
            "Sky drag handle has not been started"
        );
    }

    #[tokio::test]
    async fn from_options_constructs_real_mac_and_windows_backends_and_advertises_setup_methods() {
        let env_audio = std::env::var(SKY_ENABLE_AUDIO_ENV).ok().as_deref() == Some("1");

        // 1. Mac backend via SkyService::from_options
        let mac_svc = SkyService::from_options(SkyOptions::Mac {}, None).unwrap();
        assert_eq!(mac_svc.target(), SkyTarget::Mac);
        let mac_setup: SkyServiceConfiguration = serde_json::from_value(
            mac_svc
                .handle_rpc(
                    SkyServiceRequest::Setup {
                        window_protocol_version: None,
                    },
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(mac_setup.target, SkyTarget::Mac);
        let mut expected_mac: Vec<String> = MAC_WINDOW_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        if env_audio {
            expected_mac.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        assert_eq!(mac_setup.methods, expected_mac);
        // Drag handles are rejected on non-desktop Mac target
        let mac_drag_err = mac_svc
            .handle_rpc(
                SkyServiceRequest::DragStart {
                    handle_id: "m1".to_string(),
                    point: PointF64 { x: 1.0, y: 2.0 },
                    client_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(
            mac_drag_err.to_string(),
            "Sky drag handles require a desktop runtime"
        );

        // 2. Windows Window2/Window3 backend via SkyService::from_options
        let win_svc = SkyService::from_options(SkyOptions::Windows { api: None }, None).unwrap();
        assert_eq!(win_svc.target(), SkyTarget::Windows);
        let win2_setup: SkyServiceConfiguration = serde_json::from_value(
            win_svc
                .handle_rpc(
                    SkyServiceRequest::Setup {
                        window_protocol_version: None,
                    },
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(win2_setup.target, SkyTarget::Windows);
        let mut expected_win2: Vec<String> = WINDOWS_WINDOW2_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        if env_audio {
            expected_win2.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        assert_eq!(win2_setup.methods, expected_win2);

        let win3_setup: SkyServiceConfiguration = serde_json::from_value(
            win_svc
                .handle_rpc(
                    SkyServiceRequest::Setup {
                        window_protocol_version: Some(1),
                    },
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(win3_setup.target, SkyTarget::Windows);
        let mut expected_win3: Vec<String> = WINDOWS_WINDOW2_METHODS
            .iter()
            .chain(WINDOWS_WINDOW3_EXTRA_METHODS.iter())
            .map(|m| (*m).to_string())
            .collect();
        if env_audio {
            expected_win3.extend(AUDIO_METHODS.iter().map(|m| (*m).to_string()));
        }
        assert_eq!(win3_setup.methods, expected_win3);

        // 3. Windows Desktop backend via SkyService::from_options
        let win_desktop_svc = SkyService::from_options(
            SkyOptions::Windows {
                api: Some("desktop".to_string()),
            },
            None,
        )
        .unwrap();
        assert_eq!(win_desktop_svc.target(), SkyTarget::WindowsDesktop);
        let desktop_setup: SkyServiceConfiguration = serde_json::from_value(
            win_desktop_svc
                .handle_rpc(
                    SkyServiceRequest::Setup {
                        window_protocol_version: None,
                    },
                    None,
                )
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(desktop_setup.target, SkyTarget::WindowsDesktop);
        let expected_desktop: Vec<String> = WINDOWS_DESKTOP_METHODS
            .iter()
            .map(|m| (*m).to_string())
            .collect();
        assert_eq!(desktop_setup.methods, expected_desktop);

        // 4. Verify SKY_CUA_NATIVE_PIPE selection (enabled for window, ignored for desktop)
        let pipe_win = WindowsSkyBackend::from_env_values(
            false,
            Some("1"),
            Some("/tmp/test.pipe"),
            None,
            true,
        );
        assert!(pipe_win.uses_native_pipe());
        assert_eq!(pipe_win.target(), SkyTarget::Windows);
        assert!(pipe_win.audio_enabled());

        let desktop_ignores_pipe = WindowsSkyBackend::from_env_values(
            true,
            Some("1"),
            Some("/tmp/test.pipe"),
            None,
            true,
        );
        assert!(!desktop_ignores_pipe.uses_native_pipe());
        assert_eq!(desktop_ignores_pipe.target(), SkyTarget::WindowsDesktop);
        assert!(!desktop_ignores_pipe.audio_enabled());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn mac_backend_maps_methods_to_computer_use_ipc_requests() {
        use crate::mac_protocol::{
            MAC_IPC_PROTOCOL_VERSION, MAC_MAX_FRAME_BYTES, read_frame, write_frame,
        };

        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("mac_cua.sock");
        let audio_file = dir.path().join("clip.wav");
        std::fs::write(&audio_file, b"RIFFmockwav").unwrap();
        let audio_url = format!("file://{}", audio_file.display());

        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Handshake ping
            let ping_raw = read_frame(&mut stream, MAC_MAX_FRAME_BYTES).await.unwrap();
            let ping: Value = serde_json::from_slice(&ping_raw).unwrap();
            assert_eq!(ping["method"], "ping");
            let ping_resp = serde_json::to_vec(&json!({
                "jsonrpc": "2.0",
                "id": ping["id"],
                "result": { "protocolVersion": MAC_IPC_PROTOCOL_VERSION }
            }))
            .unwrap();
            write_frame(&mut stream, &ping_resp, MAC_MAX_FRAME_BYTES)
                .await
                .unwrap();

            // Serve 5 requests and echo method + params back (except stop_audio_recording)
            for _ in 0..5 {
                let raw = read_frame(&mut stream, MAC_MAX_FRAME_BYTES).await.unwrap();
                let req: Value = serde_json::from_slice(&raw).unwrap();
                let result = if req["method"] == MAC_IPC_STOP_AUDIO_RECORDING_REQUEST {
                    json!({ "url": audio_url })
                } else {
                    json!({
                        "ipc_method": req["method"],
                        "ipc_params": req["params"]
                    })
                };
                let resp = serde_json::to_vec(&json!({
                    "jsonrpc": "2.0",
                    "id": req["id"],
                    "result": result
                }))
                .unwrap();
                write_frame(&mut stream, &resp, MAC_MAX_FRAME_BYTES)
                    .await
                    .unwrap();
            }
        });

        let transport = MacNativePipeTransport::with_path_and_timeout(sock, Duration::from_secs(5));
        let backend = Arc::new(MacSkyBackend::with_transport(transport, true));
        let svc = SkyService::with_backend(Arc::clone(&backend) as Arc<dyn SkyRuntimeBackend>, None);

        let setup: SkyServiceConfiguration = serde_json::from_value(
            svc.handle_rpc(
                SkyServiceRequest::Setup {
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(setup.methods.len(), MAC_WINDOW_METHODS.len() + AUDIO_METHODS.len());

        let r1 = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "list_apps".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(r1["ipc_method"], MAC_IPC_LIST_APPS_REQUEST);

        let r2 = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "get_app_state".to_string(),
                    args: vec![json!({ "app": "Safari", "disableDiff": true })],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(r2["ipc_method"], MAC_IPC_APP_GET_SKYSHOT_REQUEST);
        assert_eq!(r2["ipc_params"]["app"], "Safari");
        assert_eq!(r2["ipc_params"]["disableDiff"], true);

        let r3 = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "click".to_string(),
                    args: vec![json!({
                        "app": "Safari",
                        "element_index": 3,
                        "mouse_button": "right"
                    })],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(r3["ipc_method"], MAC_IPC_APP_PERFORM_ACTION_REQUEST);
        assert_eq!(r3["ipc_params"]["action"]["click"]["at"]["elementID"]["_0"], "3");
        assert_eq!(r3["ipc_params"]["action"]["click"]["mouseButton"], 1);

        let r4 = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "start_audio_recording".to_string(),
                    args: vec![json!({ "max_duration_ms": 5000 })],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(r4["ipc_method"], MAC_IPC_START_AUDIO_RECORDING_REQUEST);
        assert_eq!(r4["ipc_params"]["maxDurationMilliseconds"], 5000);

        let r5 = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "stop_audio_recording".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        assert!(r5.get("bytes").is_none());
        assert_eq!(r5["filepath"], audio_file.to_string_lossy().as_ref());
        assert!(
            r5["data_url"]
                .as_str()
                .unwrap()
                .starts_with("data:audio/wav;base64,")
        );

        backend.close().await;
        server.await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn windows_desktop_backend_forwards_actions_and_drag_handle() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("win_desktop.log");
        let script = dir.path().join("mock_win_desktop.sh");
        let body = format!(
            r#"#!/usr/bin/env sh
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{}"
  id=$(printf '%s\n' "$line" | sed -n 's/.*"id":\([0-9]*\).*/\1/p')
  case "$line" in
    *'"method":"desktop_get_screenshot"'*)
      printf '{{"id":%s,"result":{{"url":"data:image/jpeg;base64,/9j/4A=="}}}}\n' "$id"
      ;;
    *)
      printf '{{"id":%s,"result":{{"ok":true}}}}\n' "$id"
      ;;
  esac
done
"#,
            log_file.display()
        );
        std::fs::write(&script, body).unwrap();
        let mut perms = std::fs::metadata(&script).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&script, perms).unwrap();

        let helper = WindowsHelperTransport::new(script, vec![]);
        let backend = Arc::new(WindowsSkyBackend::with_helper(
            helper,
            SkyTarget::WindowsDesktop,
            false,
        ));
        let svc = SkyService::with_backend(Arc::clone(&backend) as Arc<dyn SkyRuntimeBackend>, None);

        // Screenshot returns wire array with bytes stripped
        let shot = svc
            .handle_rpc(
                SkyServiceRequest::Execute {
                    method: "get_screenshot".to_string(),
                    args: vec![],
                    client_id: None,
                    window_protocol_version: None,
                },
                None,
            )
            .await
            .unwrap();
        let arr = shot.as_array().unwrap();
        assert_eq!(arr.len(), 1);
        assert!(arr[0].get("bytes").is_none());
        assert_eq!(arr[0]["data_url"], "data:image/jpeg;base64,/9j/4A==");
        if let Some(fp) = arr[0]["filepath"].as_str() {
            let _ = std::fs::remove_file(fp);
        }

        // Interactive drag handle forwards desktop_mouse_down / desktop_move / desktop_mouse_up
        svc.handle_rpc(
            SkyServiceRequest::DragStart {
                handle_id: "wd1".to_string(),
                point: PointF64 { x: 10.0, y: 20.0 },
                client_id: None,
            },
            None,
        )
        .await
        .unwrap();
        svc.handle_rpc(
            SkyServiceRequest::DragMove {
                handle_id: "wd1".to_string(),
                point: PointF64 { x: 30.0, y: 40.0 },
                client_id: None,
            },
            None,
        )
        .await
        .unwrap();
        svc.handle_rpc(
            SkyServiceRequest::DragEnd {
                handle_id: "wd1".to_string(),
                client_id: None,
            },
            None,
        )
        .await
        .unwrap();

        let log = std::fs::read_to_string(&log_file).unwrap();
        assert!(log.contains(r#""method":"desktop_get_screenshot""#));
        assert!(log.contains(r#""method":"desktop_mouse_down""#));
        assert!(log.contains(r#""method":"desktop_move""#));
        assert!(log.contains(r#""method":"desktop_mouse_up""#));

        backend.close().await;
    }
}
