use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::common::{ClipboardHandle, Direction, MediaPayload, MouseButton, Point};

/// Target X11 / Wayland window reference (`#[serde(deny_unknown_fields)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub id: u32,
}

/// Window metadata returned by `list_windows`, `list_apps`, and `get_window_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub id: u32,
    pub app: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub x: i16,
    pub y: i16,
    pub width: u16,
    pub height: u16,
    pub focused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_type: Option<String>,
    pub modal: bool,
}

impl Window {
    pub fn target(&self) -> Target {
        Target { id: self.id }
    }
}

/// App entry returned by `list_apps`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListAppsApp {
    pub id: String,
    pub name: String,
    pub windows: Vec<Window>,
}

/// Wire screenshot reference returned by `sky_linux_x64`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotRef {
    pub filepath: String,
}

/// Exact 13 AT-SPI2 accessibility states decoded by `sky_linux_x64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessibilityState {
    Checked,
    Defunct,
    Editable,
    Enabled,
    Expanded,
    Focusable,
    Focused,
    Selected,
    Sensitive,
    Showing,
    Visible,
    Indeterminate,
    Checkable,
}

impl AccessibilityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Checked => "checked",
            Self::Defunct => "defunct",
            Self::Editable => "editable",
            Self::Enabled => "enabled",
            Self::Expanded => "expanded",
            Self::Focusable => "focusable",
            Self::Focused => "focused",
            Self::Selected => "selected",
            Self::Sensitive => "sensitive",
            Self::Showing => "showing",
            Self::Visible => "visible",
            Self::Indeterminate => "indeterminate",
            Self::Checkable => "checkable",
        }
    }
}

/// Accessibility tree node matching both `sky_linux_x64` output and `@oai/sky` `ElementIds` enrichment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccessibilityNode {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub native_id: Option<String>,
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub states: Option<Vec<AccessibilityState>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    #[serde(default)]
    pub children: Vec<AccessibilityNode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AxTreeSource {
    #[serde(rename = "at_spi")]
    AtSpi,
    #[serde(rename = "x11")]
    X11,
}

impl AxTreeSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AtSpi => "at_spi",
            Self::X11 => "x11",
        }
    }
}

/// Raw `get_window_state` response from `sky_linux_x64`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowStateRaw {
    pub window: Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_modal: Option<Window>,
    pub ax_tree: AccessibilityNode,
    pub ax_tree_source: AxTreeSource,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub screenshots: Vec<ScreenshotRef>,
}

/// Hydrated `get_window_state` response from `@oai/sky`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub window: Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_modal: Option<Window>,
    pub ax_tree: AccessibilityNode,
    pub ax_tree_source: AxTreeSource,
    #[serde(default)]
    pub screenshots: Vec<MediaPayload>,
}

// ---------------------------------------------------------------------------
// Command Inputs (strict `deny_unknown_fields` matching `sky_linux_x64`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchAppInput {
    pub app: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateWindowInput {
    pub window: Target,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetScreenshotInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GetWindowStateInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_screenshot: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_focused_modal: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerformSecondaryActionInput {
    pub element_id: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClickInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse_button: Option<MouseButton>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub click_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveInput {
    pub x: i16,
    pub y: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MoveRelativeInput {
    pub dx: i16,
    pub dy: i16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DragInput {
    pub path: Vec<Point>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DragHandleInput {
    Start { x: i16, y: i16 },
    MoveTo { x: i16, y: i16 },
    End,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScrollInput {
    pub direction: Direction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pixels: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<i16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PressKeyInput {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyDownInput {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyUpInput {
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeCharactersInput {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeTextInput {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub element_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardReadInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardWriteInput {
    pub handle: ClipboardHandle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<Target>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardReleaseInput {
    pub handle: ClipboardHandle,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartAudioRecordingInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_duration_ms: Option<u64>,
}

// ---------------------------------------------------------------------------
// NDJSON Server Framing (`sky_linux_x64 server`)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerRequest {
    pub id: Value,
    pub command: String,
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerResponse {
    pub id: Value,
    pub ok: bool,
    pub output: Value,
    pub error: Option<String>,
    pub restart: bool,
}

impl ServerResponse {
    pub fn ok(id: Value, output: Value) -> Self {
        Self {
            id,
            ok: true,
            output,
            error: None,
            restart: false,
        }
    }

    pub fn err(id: Value, error: impl Into<String>, restart: bool) -> Self {
        Self {
            id,
            ok: false,
            output: Value::Null,
            error: Some(error.into()),
            restart,
        }
    }
}

/// Helper to accept either `{ "id": 123 }` (`Target`) or a full `Window` JSON object (since `@oai/sky` passes `Window` objects).
pub fn normalize_window_target(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        if let Some(win) = obj.get("window") {
            if let Some(id) = win.get("id").and_then(Value::as_u64) {
                obj.insert("window".to_string(), serde_json::json!({ "id": id }));
            }
        }
    }
}
