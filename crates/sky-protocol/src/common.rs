use base64::Engine as _;
use serde::{Deserialize, Serialize};

/// 2D integer screen/window coordinate matching `sky_linux_x64` (`i16`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: i16,
    pub y: i16,
}

/// 2D floating-point coordinate used across `@oai/sky` JS/Mac/Windows RPC boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct PointF64 {
    pub x: f64,
    pub y: f64,
}

impl PointF64 {
    pub fn to_i16_clamped(self) -> Point {
        Point {
            x: self.x.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16,
            y: self.y.round().clamp(i16::MIN as f64, i16::MAX as f64) as i16,
        }
    }
}

/// Mouse button enum matching both `sky_linux_x64` and `@oai/sky`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    #[serde(rename = "left", alias = "l")]
    Left,
    #[serde(rename = "right", alias = "r")]
    Right,
    #[serde(rename = "middle", alias = "m")]
    Middle,
}

impl Default for MouseButton {
    fn default() -> Self {
        Self::Left
    }
}

impl MouseButton {
    /// X11 button number (1 = left, 2 = middle, 3 = right).
    pub fn x11_button(self) -> u8 {
        match self {
            Self::Left => 1,
            Self::Middle => 2,
            Self::Right => 3,
        }
    }

    /// macOS IPC button code (0 = left, 1 = right, 2 = middle).
    pub fn mac_ipc_code(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Right => 1,
            Self::Middle => 2,
        }
    }
}

/// Scroll direction enum matching both `sky_linux_x64` and `@oai/sky`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Direction {
    #[serde(rename = "up", alias = "u")]
    Up,
    #[serde(rename = "down", alias = "d")]
    Down,
    #[serde(rename = "left", alias = "l")]
    Left,
    #[serde(rename = "right", alias = "r")]
    Right,
}

impl Direction {
    /// X11 scroll wheel button (4=up, 5=down, 6=left, 7=right).
    pub fn x11_button(self) -> u8 {
        match self {
            Self::Up => 4,
            Self::Down => 5,
            Self::Left => 6,
            Self::Right => 7,
        }
    }
}

pub type AppIdentifier = String;
pub type ClipboardHandle = String;

/// Wire representation of media sent across `nodeRepl.rpc("sky", ...)` (`Uint8Array` stripped).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireMedia {
    pub filepath: String,
    pub data_url: String,
}

/// Hydrated media returned by `@oai/sky` (`Screenshot` / `Audio`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaPayload {
    pub filepath: String,
    #[serde(skip_serializing_if = "Vec::is_empty", default)]
    pub bytes: Vec<u8>,
    pub data_url: String,
}

impl MediaPayload {
    pub fn from_bytes(filepath: String, bytes: Vec<u8>, mime: &str) -> Self {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
        let data_url = format!("data:{mime};base64,{b64}");
        Self {
            filepath,
            bytes,
            data_url,
        }
    }

    pub fn to_wire(&self) -> WireMedia {
        WireMedia {
            filepath: self.filepath.clone(),
            data_url: self.data_url.clone(),
        }
    }

    pub fn from_wire(wire: WireMedia) -> Self {
        let b64 = wire.data_url.split_once(',').map(|(_, d)| d).unwrap_or("");
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .unwrap_or_default();
        Self {
            filepath: wire.filepath,
            bytes,
            data_url: wire.data_url,
        }
    }
}
