use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::common::{PointF64, WireMedia};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkyTarget {
    Linux,
    Mac,
    Windows,
    WindowsDesktop,
}

impl SkyTarget {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Mac => "mac",
            Self::Windows => "windows",
            Self::WindowsDesktop => "windows_desktop",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinuxOptions {
    #[serde(default = "default_post_action_sleep_ms")]
    pub post_action_sleep_ms: Option<u64>,
    #[serde(default)]
    pub mouse_size_px: Option<u32>,
}

fn default_post_action_sleep_ms() -> Option<u64> {
    Some(100)
}

impl Default for LinuxOptions {
    fn default() -> Self {
        Self {
            post_action_sleep_ms: Some(100),
            mouse_size_px: None,
        }
    }
}

/// Parsed configuration from `OAI_SKY_CONFIG_PATH` or `process.platform`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target", rename_all = "snake_case")]
pub enum SkyOptions {
    Linux {
        #[serde(default)]
        post_action_sleep_ms: Option<u64>,
        #[serde(default)]
        mouse_size_px: Option<u32>,
    },
    Mac {},
    Windows {
        #[serde(default)]
        api: Option<String>,
    },
}

impl SkyOptions {
    pub fn for_current_os() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac {}
        } else if cfg!(target_os = "windows") {
            Self::Windows { api: None }
        } else {
            Self::Linux {
                post_action_sleep_ms: Some(100),
                mouse_size_px: None,
            }
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if let Self::Windows { api: Some(api) } = self {
            if api != "desktop" {
                return Err(
                    "Sky api must be 'desktop' with target 'windows', or omitted".to_string(),
                );
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkyServiceConfiguration {
    pub target: SkyTarget,
    pub methods: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopSessionInfo {
    pub target: SkyTarget,
    pub client_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateDesktopOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    pub api: String,
}

/// Exact RPC request union handled by `@oai/sky/service` (`handleRpc`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SkyServiceRequest {
    Create {
        #[serde(default)]
        options: Option<CreateDesktopOptions>,
    },
    Setup {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_protocol_version: Option<u32>,
    },
    Execute {
        method: String,
        #[serde(default)]
        args: Vec<Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        window_protocol_version: Option<u32>,
    },
    DragStart {
        handle_id: String,
        point: PointF64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
    },
    DragMove {
        handle_id: String,
        point: PointF64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
    },
    DragEnd {
        handle_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        client_id: Option<String>,
    },
}

/// Wire form of Linux `WindowState` returned by `SkyService::handle_rpc` (binary bytes stripped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireLinuxWindowState {
    pub window: crate::full_desktop::Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_modal: Option<crate::full_desktop::Window>,
    pub ax_tree: crate::full_desktop::AccessibilityNode,
    pub ax_tree_source: crate::full_desktop::AxTreeSource,
    pub screenshots: Vec<WireMedia>,
}
