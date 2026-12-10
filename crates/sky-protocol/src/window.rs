use serde::{Deserialize, Serialize};
use serde_json::Value;

/// macOS Window v1 screenshot reference (`file://` or `data:` URL).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacScreenshot {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
}

/// macOS Window v1 `get_app_state` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacAppState {
    pub app: String,
    pub text: String,
    pub screenshot: Option<MacScreenshot>,
}

/// macOS app policy check status.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacAppPolicyStatus {
    Allowed,
    Denied,
    Forbidden,
}

/// Windows Window2 window descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Win2Window {
    pub app: String,
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Windows Window3 window descriptor (string `id`, optional `owner`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Win3Window {
    pub app: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Windows screenshot descriptor returned by Window2/Window3 `get_window_state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinScreenshot {
    pub id: String,
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// Windows accessibility snapshot payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinAccessibilityState {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tree: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_element: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_elements: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub document_text: Option<String>,
}

/// Windows Window2 / Window3 `get_window_state` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinWindowState {
    pub window: Value,
    pub accessibility: Option<WinAccessibilityState>,
    #[serde(default)]
    pub screenshots: Vec<WinScreenshot>,
}

/// Windows approval prompt emitted by helper transport.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsApprovalRequest {
    pub app: String,
    pub display_name: String,
    #[serde(default)]
    pub risk_level: Option<String>,
    #[serde(default)]
    pub allow_persistent_approval: bool,
}

/// Windows Window3 asynchronous `windowChanged` event notification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Win3WindowChangedEvent {
    pub event: String,
    pub window_protocol_version: u32,
    #[serde(flatten)]
    pub payload: serde_json::Map<String, Value>,
}

/// Paste format supported by macOS and Windows Window3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PasteFormat {
    Text,
    Md,
    Html,
}

impl Default for PasteFormat {
    fn default() -> Self {
        Self::Text
    }
}
