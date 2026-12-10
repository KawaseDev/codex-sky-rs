//! 1:1 `CodexComputerUseIPC-5` 4-byte-LE framed JSON-RPC 2.0 Unix socket server,
//! Swift `Codable` enum wire types, and `MacServerErrorCode` (`-10000..-10032`).

use std::fmt;
#[cfg(unix)]
use std::fs::OpenOptions;
use std::fs::{self, File};
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
#[cfg(unix)]
use std::sync::Arc;

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sky_protocol::{Direction, PasteFormat, ServerErrorCode};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
#[cfg(unix)]
use tokio::sync::watch;

/// Exact IPC protocol version negotiated during `"ping"`.
pub const IPC_PROTOCOL_VERSION: &str = "CodexComputerUseIPC-5";

/// Exact maximum frame payload size (`8 MiB` = `8_388_608` bytes).
pub const MAX_FRAME_BYTES: usize = 8_388_608;

/// Environment variable overriding the default Unix socket path.
pub const ENV_NATIVE_PIPE_PATH: &str = "SKY_CUA_SERVICE_NATIVE_PIPE_PATH";

/// Default macOS Group Container socket path relative to `$HOME`.
pub const DEFAULT_SOCKET_REL_PATH: &str =
    "Library/Group Containers/2DC432GLL2.com.openai.sky.CUAService/IPC/computeruse.sock";

/// Exact `requestType` names dispatched by `"request"`.
pub const REQ_LIST_APPS: &str = "ComputerUseIPCListAppsRequest";
pub const REQ_APP_POLICY: &str = "ComputerUseIPCAppPolicyRequest";
pub const REQ_APP_START: &str = "ComputerUseIPCAppStartRequest";
pub const REQ_APP_STOP: &str = "ComputerUseIPCAppStopRequest";
pub const REQ_APP_MODIFY: &str = "ComputerUseIPCAppModifyRequest";
pub const REQ_APP_GET_SKYSHOT: &str = "ComputerUseIPCAppGetSkyshotRequest";
pub const REQ_APP_PERFORM_ACTION: &str = "ComputerUseIPCAppPerformActionRequest";
pub const REQ_START_AUDIO_RECORDING: &str = "ComputerUseIPCStartAudioRecordingRequest";
pub const REQ_STOP_AUDIO_RECORDING: &str = "ComputerUseIPCStopAudioRecordingRequest";
pub const REQ_CODEX_TURN_ENDED: &str = "ComputerUseIPCCodexTurnEndedRequest";

/// Resolve the macOS CUA Unix socket path from `SKY_CUA_SERVICE_NATIVE_PIPE_PATH` or `$HOME`.
pub fn resolve_socket_path() -> io::Result<PathBuf> {
    let env_val = std::env::var(ENV_NATIVE_PIPE_PATH).ok();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    resolve_socket_path_with(env_val.as_deref(), home.as_deref())
}

pub fn resolve_socket_path_with(
    env_override: Option<&str>,
    home_dir: Option<&Path>,
) -> io::Result<PathBuf> {
    if let Some(p) = env_override.map(str::trim).filter(|s| !s.is_empty()) {
        return Ok(PathBuf::from(p));
    }
    let home = home_dir.ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::NotFound,
            "HOME is not set; cannot resolve default macOS Computer Use IPC socket path",
        )
    })?;
    Ok(home.join(DEFAULT_SOCKET_REL_PATH))
}

/// Complete macOS `SkyComputerUseService` error codes (`-10000` .. `-10032`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(i32)]
pub enum MacServerErrorCode {
    SenderProcessNotAuthenticated = -10000,
    CouldNotGetRequestData = -10001,
    CouldNotGetRequestTypeName = -10002,
    CouldNotResolveRequestType = -10003,
    UnhandledEvent = -10004,
    UnknownError = -10005,
    AppNotAllowed = -10006,
    RunningApplicationNotFound = -10007,
    AccessibilityError = -10008,
    PermissionsNotGranted = -10009,
    InvalidApp = -10010,
    NoActiveSession = -10011,
    UserStoppedSession = -10012,
    IncompatibleClientVersion = -10013,
    PermissionsPending = -10014,
    BlockedUrl = -10015,
    UserIntervened = -10016,
    CouldNotGetSenderPid = -10017,
    AmbiguousApp = -10018,
    CouldNotGetBootstrapPort = -10019,
    ScreenLocked = -10020,
    AudioRecordingAlreadyActive = -10021,
    NoActiveAudioRecording = -10022,
    AudioRecordingOwnerMismatch = -10023,
    InvalidAudioRecordingDuration = -10024,
    AudioCaptureFailed = -10025,
    ScreenCaptureFailed = -10026,
    ElementNotFound = -10027,
    ActionFailed = -10028,
    InvalidActionParameters = -10029,
    InvalidKeyChord = -10030,
    PasteboardError = -10031,
    SessionAlreadyActive = -10032,
}

impl MacServerErrorCode {
    pub const fn code(self) -> i32 {
        self as i32
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::SenderProcessNotAuthenticated => "SenderProcessNotAuthenticated",
            Self::CouldNotGetRequestData => "CouldNotGetRequestData",
            Self::CouldNotGetRequestTypeName => "CouldNotGetRequestTypeName",
            Self::CouldNotResolveRequestType => "CouldNotResolveRequestType",
            Self::UnhandledEvent => "UnhandledEvent",
            Self::UnknownError => "UnknownError",
            Self::AppNotAllowed => "AppNotAllowed",
            Self::RunningApplicationNotFound => "RunningApplicationNotFound",
            Self::AccessibilityError => "AccessibilityError",
            Self::PermissionsNotGranted => "PermissionsNotGranted",
            Self::InvalidApp => "InvalidApp",
            Self::NoActiveSession => "NoActiveSession",
            Self::UserStoppedSession => "UserStoppedSession",
            Self::IncompatibleClientVersion => "IncompatibleClientVersion",
            Self::PermissionsPending => "PermissionsPending",
            Self::BlockedUrl => "BlockedUrl",
            Self::UserIntervened => "UserIntervened",
            Self::CouldNotGetSenderPid => "CouldNotGetSenderPid",
            Self::AmbiguousApp => "AmbiguousApp",
            Self::CouldNotGetBootstrapPort => "CouldNotGetBootstrapPort",
            Self::ScreenLocked => "ScreenLocked",
            Self::AudioRecordingAlreadyActive => "AudioRecordingAlreadyActive",
            Self::NoActiveAudioRecording => "NoActiveAudioRecording",
            Self::AudioRecordingOwnerMismatch => "AudioRecordingOwnerMismatch",
            Self::InvalidAudioRecordingDuration => "InvalidAudioRecordingDuration",
            Self::AudioCaptureFailed => "AudioCaptureFailed",
            Self::ScreenCaptureFailed => "ScreenCaptureFailed",
            Self::ElementNotFound => "ElementNotFound",
            Self::ActionFailed => "ActionFailed",
            Self::InvalidActionParameters => "InvalidActionParameters",
            Self::InvalidKeyChord => "InvalidKeyChord",
            Self::PasteboardError => "PasteboardError",
            Self::SessionAlreadyActive => "SessionAlreadyActive",
        }
    }

    pub const fn from_i32(code: i32) -> Option<Self> {
        match code {
            -10000 => Some(Self::SenderProcessNotAuthenticated),
            -10001 => Some(Self::CouldNotGetRequestData),
            -10002 => Some(Self::CouldNotGetRequestTypeName),
            -10003 => Some(Self::CouldNotResolveRequestType),
            -10004 => Some(Self::UnhandledEvent),
            -10005 => Some(Self::UnknownError),
            -10006 => Some(Self::AppNotAllowed),
            -10007 => Some(Self::RunningApplicationNotFound),
            -10008 => Some(Self::AccessibilityError),
            -10009 => Some(Self::PermissionsNotGranted),
            -10010 => Some(Self::InvalidApp),
            -10011 => Some(Self::NoActiveSession),
            -10012 => Some(Self::UserStoppedSession),
            -10013 => Some(Self::IncompatibleClientVersion),
            -10014 => Some(Self::PermissionsPending),
            -10015 => Some(Self::BlockedUrl),
            -10016 => Some(Self::UserIntervened),
            -10017 => Some(Self::CouldNotGetSenderPid),
            -10018 => Some(Self::AmbiguousApp),
            -10019 => Some(Self::CouldNotGetBootstrapPort),
            -10020 => Some(Self::ScreenLocked),
            -10021 => Some(Self::AudioRecordingAlreadyActive),
            -10022 => Some(Self::NoActiveAudioRecording),
            -10023 => Some(Self::AudioRecordingOwnerMismatch),
            -10024 => Some(Self::InvalidAudioRecordingDuration),
            -10025 => Some(Self::AudioCaptureFailed),
            -10026 => Some(Self::ScreenCaptureFailed),
            -10027 => Some(Self::ElementNotFound),
            -10028 => Some(Self::ActionFailed),
            -10029 => Some(Self::InvalidActionParameters),
            -10030 => Some(Self::InvalidKeyChord),
            -10031 => Some(Self::PasteboardError),
            -10032 => Some(Self::SessionAlreadyActive),
            _ => None,
        }
    }

    pub fn to_protocol_code(self) -> Option<ServerErrorCode> {
        ServerErrorCode::from_i32(self.code())
    }
}

/// Structured IPC server error carrying an exact `MacServerErrorCode`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacIpcError {
    pub code: MacServerErrorCode,
    pub message: String,
    pub request_type: Option<String>,
}

impl fmt::Display for MacIpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "MacIpcError({:?}, {}): {}",
            self.code,
            self.code.code(),
            self.message
        )
    }
}

impl std::error::Error for MacIpcError {}

impl MacIpcError {
    pub fn new(code: MacServerErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            request_type: None,
        }
    }

    pub fn with_request_type(mut self, request_type: impl Into<String>) -> Self {
        self.request_type = Some(request_type.into());
        self
    }

    pub fn to_json_rpc_error(&self) -> JsonRpcErrorObject {
        let mut data = Map::new();
        data.insert(
            "errorName".to_string(),
            Value::String(self.code.name().to_string()),
        );
        if let Some(ref req_type) = self.request_type {
            data.insert("requestType".to_string(), Value::String(req_type.clone()));
        }
        JsonRpcErrorObject {
            code: self.code.code(),
            message: self.message.clone(),
            data: Some(Value::Object(data)),
        }
    }
}

// ---------------------------------------------------------------------------
// Framing: `[len: u32 LE][utf8 json]`, max 8 MiB
// ---------------------------------------------------------------------------

/// Write a 4-byte little-endian length-prefixed frame, enforcing `max_bytes`.
pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    payload: &[u8],
    max_bytes: usize,
) -> io::Result<()> {
    if payload.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Response exceeds maximum frame size",
        ));
    }
    let len = u32::try_from(payload.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            "Response exceeds maximum frame size",
        )
    })?;
    writer.write_all(&len.to_le_bytes()).await?;
    writer.write_all(payload).await?;
    writer.flush().await?;
    Ok(())
}

/// Read a 4-byte little-endian length-prefixed frame, enforcing `max_bytes`.
pub async fn read_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<Vec<u8>> {
    let mut header = [0u8; 4];
    reader.read_exact(&mut header).await?;
    let len = u32::from_le_bytes(header) as usize;
    if len == 0 || len > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Frame exceeds maximum size",
        ));
    }
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf).await?;
    Ok(buf)
}

// ---------------------------------------------------------------------------
// JSON-RPC 2.0 Envelope
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcRequest {
    #[serde(default = "default_jsonrpc")]
    pub jsonrpc: String,
    #[serde(default)]
    pub id: Value,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

fn default_jsonrpc() -> String {
    "2.0".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcErrorObject {
    pub code: i32,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JsonRpcResponse {
    pub jsonrpc: String,
    pub id: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<JsonRpcErrorObject>,
}

impl JsonRpcResponse {
    pub fn ok(id: Value, result: Value) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn err(id: Value, error: JsonRpcErrorObject) -> Self {
        Self {
            jsonrpc: "2.0".to_string(),
            id,
            result: None,
            error: Some(error),
        }
    }
}

// ---------------------------------------------------------------------------
// Exact Swift `Codable` enum wire types for `ComputerUseIPCAction`
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ElementIdPayload {
    #[serde(rename = "_0")]
    pub element_id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoordinatePayload {
    #[serde(rename = "_0")]
    pub coordinate: [f64; 2],
}

/// Target location for click/scroll actions matching Swift `Codable` associated-value JSON:
/// `{"elementID": {"_0": "42"}}` or `{"coordinate": {"_0": [x, y]}}`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ActionTarget {
    #[serde(rename = "elementID")]
    ElementId(ElementIdPayload),
    #[serde(rename = "coordinate")]
    Coordinate(CoordinatePayload),
}

impl ActionTarget {
    pub fn element_id(id: impl Into<String>) -> Self {
        Self::ElementId(ElementIdPayload {
            element_id: id.into(),
        })
    }

    pub fn coordinate(x: f64, y: f64) -> Self {
        Self::Coordinate(CoordinatePayload { coordinate: [x, y] })
    }
}

fn default_click_count() -> u32 {
    1
}

fn default_scroll_pages() -> f64 {
    1.0
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClickAction {
    pub at: ActionTarget,
    #[serde(default)]
    pub mouse_button: u8,
    #[serde(default = "default_click_count")]
    pub click_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerformSecondaryAction {
    #[serde(rename = "elementID")]
    pub element_id: String,
    pub action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetValueAction {
    #[serde(rename = "elementID")]
    pub element_id: String,
    pub value: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextSelectionMode {
    #[default]
    Text,
    CursorBefore,
    CursorAfter,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectTextAction {
    #[serde(rename = "elementID")]
    pub element_id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub suffix: Option<String>,
    #[serde(default)]
    pub selection: TextSelectionMode,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScrollAction {
    pub at: ActionTarget,
    pub direction: Direction,
    #[serde(default = "default_scroll_pages")]
    pub pages: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DragAction {
    pub from: [f64; 2],
    pub to: [f64; 2],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PressKeyAction {
    #[serde(rename = "_0")]
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TypeAction {
    #[serde(rename = "_0")]
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PasteAction {
    pub text: String,
    #[serde(default)]
    pub format: PasteFormat,
}

/// Exact Swift `Codable` enum for `ComputerUseIPCAction` (all 9 variants).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ComputerUseIPCAction {
    #[serde(rename = "click")]
    Click(ClickAction),
    #[serde(rename = "performSecondaryAction")]
    PerformSecondaryAction(PerformSecondaryAction),
    #[serde(rename = "setValue")]
    SetValue(SetValueAction),
    #[serde(rename = "selectText")]
    SelectText(SelectTextAction),
    #[serde(rename = "scroll")]
    Scroll(ScrollAction),
    #[serde(rename = "drag")]
    Drag(DragAction),
    #[serde(rename = "pressKey")]
    PressKey(PressKeyAction),
    #[serde(rename = "type")]
    Type(TypeAction),
    #[serde(rename = "paste")]
    Paste(PasteAction),
}

impl ComputerUseIPCAction {
    pub const fn variant_name(&self) -> &'static str {
        match self {
            Self::Click(_) => "click",
            Self::PerformSecondaryAction(_) => "performSecondaryAction",
            Self::SetValue(_) => "setValue",
            Self::SelectText(_) => "selectText",
            Self::Scroll(_) => "scroll",
            Self::Drag(_) => "drag",
            Self::PressKey(_) => "pressKey",
            Self::Type(_) => "type",
            Self::Paste(_) => "paste",
        }
    }
}

// ---------------------------------------------------------------------------
// 10 IPC Request Payload Structs
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListAppsRequest {
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPolicyRequest {
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default, rename = "bundleID", alias = "bundleId", alias = "bundle_id")]
    pub bundle_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStartRequest {
    pub app: String,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStopRequest {
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppModifyOperation {
    Activate,
    Focus,
    BringToFront,
    Minimize,
    Hide,
    Close,
    Resize { width: f64, height: f64 },
    Move { x: f64, y: f64 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppModifyRequest {
    pub app: String,
    pub operation: AppModifyOperation,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppGetSkyshotRequest {
    pub app: String,
    #[serde(default, alias = "disable_diff")]
    pub disable_diff: bool,
    #[serde(default, alias = "include_screenshot")]
    pub include_screenshot: Option<bool>,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppPerformActionRequest {
    pub app: String,
    pub action: ComputerUseIPCAction,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StartAudioRecordingRequest {
    #[serde(default, alias = "max_duration_ms")]
    pub max_duration_ms: Option<u64>,
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
    #[serde(default, rename = "turnID", alias = "turnId", alias = "turn_id")]
    pub turn_id: Option<String>,
    #[serde(default, rename = "senderPID", alias = "senderPid", alias = "sender_pid")]
    pub sender_pid: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StopAudioRecordingRequest {
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
    #[serde(default, rename = "turnID", alias = "turnId", alias = "turn_id")]
    pub turn_id: Option<String>,
    #[serde(default, rename = "senderPID", alias = "senderPid", alias = "sender_pid")]
    pub sender_pid: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexTurnEndedRequest {
    #[serde(default, rename = "sessionID", alias = "sessionId", alias = "session_id")]
    pub session_id: Option<String>,
    #[serde(default, rename = "turnID", alias = "turnId", alias = "turn_id")]
    pub turn_id: Option<String>,
}

// ---------------------------------------------------------------------------
// Socket Hygiene: 0o700 dir, 0o600 socket, advisory flock, stale-socket probe
// ---------------------------------------------------------------------------

#[cfg(unix)]
mod unix_flock {
    use std::ffi::c_int;
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    // Identical on Linux and macOS (<sys/file.h>).
    const LOCK_EX: c_int = 2;
    const LOCK_NB: c_int = 4;

    unsafe extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }

    pub fn try_lock_exclusive(file: &File) -> io::Result<()> {
        let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

/// RAII guard owning the Unix socket path and its advisory lockfile.
#[derive(Debug)]
pub struct SocketGuard {
    socket_path: PathBuf,
    lock_path: PathBuf,
    _lock_file: File,
}

impl SocketGuard {
    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn lock_path(&self) -> &Path {
        &self.lock_path
    }
}

impl Drop for SocketGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket_path);
        let _ = fs::remove_file(&self.lock_path);
    }
}

#[cfg(unix)]
fn prepare_unix_socket(path: &Path) -> io::Result<(tokio::net::UnixListener, SocketGuard)> {
    use std::os::unix::fs::PermissionsExt;

    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))?;
        }
    }

    let lock_path = {
        let mut os = path.as_os_str().to_os_string();
        os.push(".lock");
        PathBuf::from(os)
    };
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(&lock_path)?;
    fs::set_permissions(&lock_path, fs::Permissions::from_mode(0o600))?;

    unix_flock::try_lock_exclusive(&lock_file).map_err(|err| {
        io::Error::new(
            io::ErrorKind::AddrInUse,
            format!(
                "Could not acquire advisory lock on '{}': {err}",
                lock_path.display()
            ),
        )
    })?;

    // Probe any existing socket file before unlinking so we never clobber a live daemon.
    if fs::symlink_metadata(path).is_ok() {
        match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!(
                        "Active server is already listening on '{}'",
                        path.display()
                    ),
                ));
            }
            Err(_) => {
                fs::remove_file(path)?;
            }
        }
    }

    let listener = tokio::net::UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;

    let guard = SocketGuard {
        socket_path: path.to_path_buf(),
        lock_path,
        _lock_file: lock_file,
    };

    Ok((listener, guard))
}

// ---------------------------------------------------------------------------
// Request Handler Trait & Unix Socket JSON-RPC 2.0 Server
// ---------------------------------------------------------------------------

pub type BoxIpcFuture<'a> = Pin<Box<dyn Future<Output = Result<Value, MacIpcError>> + Send + 'a>>;

/// Dispatches decoded `CodexComputerUseIPC-5` requests.
pub trait IpcRequestHandler: Send + Sync + 'static {
    fn handle_request<'a>(&'a self, request_type: &'a str, data: Value) -> BoxIpcFuture<'a>;
}

/// Extract `(request_type, data_value)` from a JSON-RPC `"request"` call.
pub fn extract_request_envelope(params: Value) -> Result<(String, Value), MacIpcError> {
    let Value::Object(mut obj) = params else {
        return Err(MacIpcError::new(
            MacServerErrorCode::CouldNotGetRequestData,
            "Request params must be a JSON object",
        ));
    };

    let request_type = obj
        .remove("requestType")
        .or_else(|| obj.remove("request_type"))
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            MacIpcError::new(
                MacServerErrorCode::CouldNotGetRequestTypeName,
                "Missing required 'requestType' string in request params",
            )
        })?;

    let raw_data = obj
        .remove("requestData")
        .or_else(|| obj.remove("data"))
        .or_else(|| obj.remove("request"))
        .or_else(|| obj.remove("payload"));

    let data = match raw_data {
        Some(Value::String(encoded)) => {
            if let Ok(parsed) = serde_json::from_str::<Value>(&encoded) {
                parsed
            } else {
                let decoded = base64::engine::general_purpose::STANDARD
                    .decode(encoded.as_bytes())
                    .map_err(|err| {
                        MacIpcError::new(
                            MacServerErrorCode::CouldNotGetRequestData,
                            format!("Failed decoding base64 requestData: {err}"),
                        )
                        .with_request_type(&request_type)
                    })?;
                serde_json::from_slice::<Value>(&decoded).map_err(|err| {
                    MacIpcError::new(
                        MacServerErrorCode::CouldNotGetRequestData,
                        format!("Failed parsing JSON requestData: {err}"),
                    )
                    .with_request_type(&request_type)
                })?
            }
        }
        Some(other) => other,
        None => Value::Object(obj),
    };

    Ok((request_type, data))
}

fn is_direct_request_type(method: &str) -> bool {
    matches!(
        method,
        REQ_LIST_APPS
            | REQ_APP_POLICY
            | REQ_APP_START
            | REQ_APP_STOP
            | REQ_APP_MODIFY
            | REQ_APP_GET_SKYSHOT
            | REQ_APP_PERFORM_ACTION
            | REQ_START_AUDIO_RECORDING
            | REQ_STOP_AUDIO_RECORDING
            | REQ_CODEX_TURN_ENDED
    )
}

/// Process a single JSON-RPC 2.0 request frame; returns `(response, should_close)`.
pub async fn dispatch_json_rpc<H: IpcRequestHandler>(
    handler: &H,
    req: JsonRpcRequest,
) -> (JsonRpcResponse, bool) {
    match req.method.as_str() {
        "ping" => {
            let client_version = req
                .params
                .get("clientApiVersion")
                .or_else(|| req.params.get("protocolVersion"))
                .and_then(Value::as_str);

            if client_version == Some(IPC_PROTOCOL_VERSION) {
                (
                    JsonRpcResponse::ok(
                        req.id,
                        json!({ "serverApiVersion": IPC_PROTOCOL_VERSION }),
                    ),
                    false,
                )
            } else {
                let got = client_version.unwrap_or("<missing>");
                let err = MacIpcError::new(
                    MacServerErrorCode::IncompatibleClientVersion,
                    format!(
                        "Incompatible clientApiVersion '{got}'; expected '{IPC_PROTOCOL_VERSION}'"
                    ),
                )
                .with_request_type("ping");
                (JsonRpcResponse::err(req.id, err.to_json_rpc_error()), false)
            }
        }
        "close" => (JsonRpcResponse::ok(req.id, json!({ "closed": true })), true),
        "request" => match extract_request_envelope(req.params) {
            Ok((request_type, data)) => match handler.handle_request(&request_type, data).await {
                Ok(val) => (JsonRpcResponse::ok(req.id, val), false),
                Err(err) => {
                    let err = if err.request_type.is_none() {
                        err.with_request_type(request_type)
                    } else {
                        err
                    };
                    (JsonRpcResponse::err(req.id, err.to_json_rpc_error()), false)
                }
            },
            Err(err) => (JsonRpcResponse::err(req.id, err.to_json_rpc_error()), false),
        },
        direct if is_direct_request_type(direct) => {
            match handler.handle_request(direct, req.params).await {
                Ok(val) => (JsonRpcResponse::ok(req.id, val), false),
                Err(err) => {
                    let err = if err.request_type.is_none() {
                        err.with_request_type(direct)
                    } else {
                        err
                    };
                    (JsonRpcResponse::err(req.id, err.to_json_rpc_error()), false)
                }
            }
        }
        other => {
            let err = MacIpcError::new(
                MacServerErrorCode::UnhandledEvent,
                format!("Unhandled JSON-RPC method '{other}'"),
            );
            (JsonRpcResponse::err(req.id, err.to_json_rpc_error()), false)
        }
    }
}

/// Concurrent `CodexComputerUseIPC-5` Unix domain socket server.
#[cfg(unix)]
pub struct IpcServer {
    listener: tokio::net::UnixListener,
    guard: SocketGuard,
}

#[cfg(unix)]
impl IpcServer {
    /// Prepare socket directory (`0o700`), acquire advisory lock, probe stale socket,
    /// bind Unix listener, and set socket permissions (`0o600`).
    pub fn bind(socket_path: impl AsRef<Path>) -> io::Result<Self> {
        let (listener, guard) = prepare_unix_socket(socket_path.as_ref())?;
        Ok(Self { listener, guard })
    }

    pub fn socket_path(&self) -> &Path {
        self.guard.socket_path()
    }

    /// Run the accept loop until `shutdown` signals `true`.
    pub async fn serve<H: IpcRequestHandler>(
        self,
        handler: Arc<H>,
        mut shutdown: watch::Receiver<bool>,
    ) -> io::Result<()> {
        let _guard = self.guard;
        loop {
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                accepted = self.listener.accept() => {
                    let (stream, _) = accepted?;
                    let h = Arc::clone(&handler);
                    tokio::spawn(async move {
                        if let Err(err) = handle_connection(stream, h).await {
                            tracing::debug!("IPC connection ended: {err}");
                        }
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(unix)]
async fn handle_connection<H: IpcRequestHandler>(
    mut stream: tokio::net::UnixStream,
    handler: Arc<H>,
) -> io::Result<()> {
    loop {
        let raw = match read_frame(&mut stream, MAX_FRAME_BYTES).await {
            Ok(frame) => frame,
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(err) => {
                let rpc_err = MacIpcError::new(
                    MacServerErrorCode::CouldNotGetRequestData,
                    err.to_string(),
                );
                let resp = JsonRpcResponse::err(Value::Null, rpc_err.to_json_rpc_error());
                if let Ok(bytes) = serde_json::to_vec(&resp) {
                    let _ = write_frame(&mut stream, &bytes, MAX_FRAME_BYTES).await;
                }
                return Err(err);
            }
        };

        let req: JsonRpcRequest = match serde_json::from_slice(&raw) {
            Ok(req) => req,
            Err(err) => {
                let rpc_err = MacIpcError::new(
                    MacServerErrorCode::CouldNotGetRequestData,
                    format!("Invalid JSON-RPC request: {err}"),
                );
                let resp = JsonRpcResponse::err(Value::Null, rpc_err.to_json_rpc_error());
                let bytes = serde_json::to_vec(&resp).map_err(io::Error::other)?;
                write_frame(&mut stream, &bytes, MAX_FRAME_BYTES).await?;
                continue;
            }
        };

        let (resp, should_close) = dispatch_json_rpc(handler.as_ref(), req).await;
        let bytes = serde_json::to_vec(&resp).map_err(io::Error::other)?;
        if let Err(err) = write_frame(&mut stream, &bytes, MAX_FRAME_BYTES).await {
            if err.to_string() == "Response exceeds maximum frame size" {
                let fallback = JsonRpcResponse::err(
                    resp.id,
                    MacIpcError::new(
                        MacServerErrorCode::UnknownError,
                        "Response exceeds maximum frame size",
                    )
                    .to_json_rpc_error(),
                );
                if let Ok(fb_bytes) = serde_json::to_vec(&fallback) {
                    let _ = write_frame(&mut stream, &fb_bytes, MAX_FRAME_BYTES).await;
                }
            }
            return Err(err);
        }

        if should_close {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_33_mac_server_error_codes() {
        for raw in -10032..=-10000 {
            let code = MacServerErrorCode::from_i32(raw).expect("valid error code");
            assert_eq!(code.code(), raw);
            assert!(!code.name().is_empty());
        }
        assert!(MacServerErrorCode::from_i32(-9999).is_none());
        assert!(MacServerErrorCode::from_i32(-10033).is_none());
    }

    #[test]
    fn roundtrips_all_9_swift_codable_action_variants() {
        let samples = vec![
            json!({
                "click": {
                    "at": { "elementID": { "_0": "42" } },
                    "mouseButton": 0,
                    "clickCount": 1,
                    "duration": 0.1,
                    "key": "Super"
                }
            }),
            json!({
                "click": {
                    "at": { "coordinate": { "_0": [120.5, 340.25] } },
                    "mouseButton": 1,
                    "clickCount": 2
                }
            }),
            json!({
                "performSecondaryAction": {
                    "elementID": "42",
                    "action": "AXShowMenu"
                }
            }),
            json!({
                "setValue": {
                    "elementID": "42",
                    "value": "hello world"
                }
            }),
            json!({
                "selectText": {
                    "elementID": "42",
                    "text": "world",
                    "prefix": "hello ",
                    "suffix": "!",
                    "selection": "cursor_after"
                }
            }),
            json!({
                "scroll": {
                    "at": { "elementID": { "_0": "9" } },
                    "direction": "down",
                    "pages": 1.5
                }
            }),
            json!({
                "drag": {
                    "from": [10.0, 20.0],
                    "to": [200.0, 300.0]
                }
            }),
            json!({
                "pressKey": {
                    "_0": "Super+Shift+f",
                    "duration": 0.25
                }
            }),
            json!({
                "type": {
                    "_0": "Hello Codex"
                }
            }),
            json!({
                "paste": {
                    "text": "**bold**",
                    "format": "md"
                }
            }),
        ];

        for expected in samples {
            let parsed: ComputerUseIPCAction =
                serde_json::from_value(expected.clone()).expect("deserialize Swift Codable action");
            let reencoded = serde_json::to_value(&parsed).expect("reserialize action");
            assert_eq!(reencoded, expected);
        }
    }

    #[tokio::test]
    async fn enforces_8_mib_frame_limit_error_messages() {
        let mut sink = Vec::new();
        let oversized = vec![b'a'; MAX_FRAME_BYTES + 1];
        let write_err = write_frame(&mut sink, &oversized, MAX_FRAME_BYTES)
            .await
            .unwrap_err();
        assert_eq!(write_err.to_string(), "Response exceeds maximum frame size");

        let bad_header = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes();
        let mut reader = std::io::Cursor::new(bad_header.to_vec());
        let read_err = read_frame(&mut reader, MAX_FRAME_BYTES).await.unwrap_err();
        assert_eq!(read_err.to_string(), "Frame exceeds maximum size");
    }

    #[test]
    fn resolves_default_group_container_socket_path() {
        let p = resolve_socket_path_with(None, Some(Path::new("/Users/kawase"))).unwrap();
        assert_eq!(
            p,
            PathBuf::from(
                "/Users/kawase/Library/Group Containers/2DC432GLL2.com.openai.sky.CUAService/IPC/computeruse.sock"
            )
        );
        let overridden = resolve_socket_path_with(Some("/tmp/custom.sock"), None).unwrap();
        assert_eq!(overridden, PathBuf::from("/tmp/custom.sock"));
    }
}
