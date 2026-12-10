use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sky_protocol::{
    Direction, MouseButton, PasteFormat, PointF64, Win2Window, Win3Window, Win3WindowChangedEvent,
    WinScreenshot, WinWindowState,
};
use tokio::sync::Mutex;

use crate::display::{NodeReplHost, display_image, display_text, sky_execute};
use crate::error::CuaError;
use crate::validation::{positive_pixels, require_plain_text, screenshot_bytes};

/// Detected Windows window protocol version (Window2 vs Window3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowsProtocolVersion {
    Window2,
    Window3,
}

impl WindowsProtocolVersion {
    pub fn as_u32(self) -> u32 {
        match self {
            Self::Window2 => 2,
            Self::Window3 => 3,
        }
    }
}

/// Window identity normalized across Window2 (`u64` id) and Window3 (`String` id + optional `owner`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsWindowIdentity {
    pub protocol: WindowsProtocolVersion,
    pub app: String,
    pub id: String,
    pub owner: Option<String>,
}

/// Detect Window2 vs Window3 protocol from a raw Windows window descriptor JSON object.
pub fn detect_window_protocol(window: &Value) -> Result<WindowsProtocolVersion, CuaError> {
    if let Some(id) = window.get("id") {
        if id.is_string() {
            return Ok(WindowsProtocolVersion::Window3);
        }
        if id.is_u64() || id.is_i64() {
            return Ok(WindowsProtocolVersion::Window2);
        }
    }
    Err(CuaError::Validation(
        "Unable to detect Windows window protocol version from window descriptor.".to_string(),
    ))
}

/// Extract normalized window identity from a Window2 or Window3 JSON descriptor.
pub fn extract_window_identity(window: &Value) -> Result<WindowsWindowIdentity, CuaError> {
    let protocol = detect_window_protocol(window)?;
    match protocol {
        WindowsProtocolVersion::Window2 => {
            let win2: Win2Window = serde_json::from_value(window.clone())?;
            Ok(WindowsWindowIdentity {
                protocol,
                app: win2.app,
                id: win2.id.to_string(),
                owner: None,
            })
        }
        WindowsProtocolVersion::Window3 => {
            let win3: Win3Window = serde_json::from_value(window.clone())?;
            Ok(WindowsWindowIdentity {
                protocol,
                app: win3.app,
                id: win3.id,
                owner: win3.owner,
            })
        }
    }
}

/// Map a scroll direction and positive pixel amount into `(scrollX, scrollY)`.
pub fn windows_scroll_deltas(direction: Direction, pixels: f64) -> Result<(f64, f64), CuaError> {
    let amount = positive_pixels(pixels)?;
    let deltas = match direction {
        Direction::Up => (0.0, -amount),
        Direction::Down => (0.0, amount),
        Direction::Left => (-amount, 0.0),
        Direction::Right => (amount, 0.0),
    };
    Ok(deltas)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsObservation {
    pub sequence: u64,
    pub screenshot_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsObserveOptions {
    #[serde(default)]
    pub include_screenshot: Option<bool>,
    #[serde(default)]
    pub include_accessibility: Option<bool>,
    #[serde(default)]
    pub emit: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsClickOptions {
    #[serde(default)]
    pub element_id: Option<String>,
    #[serde(default)]
    pub screenshot_id: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub mouse_button: Option<MouseButton>,
    #[serde(default)]
    pub click_count: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowsScrollOptions {
    pub direction: Direction,
    pub pixels: f64,
    #[serde(default)]
    pub screenshot_id: Option<String>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
}

#[derive(Debug)]
struct WindowsBindingState {
    identity: WindowsWindowIdentity,
    raw_window: Value,
    sequence: u64,
    observations: HashMap<u64, WindowsObservation>,
    latest_sequence: Option<u64>,
    expired: bool,
    expired_reason: Option<String>,
}

/// Windows desktop application binding supporting both Window2 and Window3 protocols.
pub struct WindowsApp {
    host: Arc<dyn NodeReplHost>,
    client_id: Option<String>,
    state: Mutex<WindowsBindingState>,
}

impl WindowsApp {
    pub fn new(
        host: Arc<dyn NodeReplHost>,
        window: Value,
        client_id: Option<String>,
    ) -> Result<Self, CuaError> {
        let identity = extract_window_identity(&window)?;
        Ok(Self {
            host,
            client_id,
            state: Mutex::new(WindowsBindingState {
                identity,
                raw_window: window,
                sequence: 0,
                observations: HashMap::new(),
                latest_sequence: None,
                expired: false,
                expired_reason: None,
            }),
        })
    }

    pub async fn protocol_version(&self) -> WindowsProtocolVersion {
        self.state.lock().await.identity.protocol
    }

    pub async fn identity(&self) -> WindowsWindowIdentity {
        self.state.lock().await.identity.clone()
    }

    pub async fn is_expired(&self) -> bool {
        self.state.lock().await.expired
    }

    pub async fn mark_expired(&self, reason: Option<String>) {
        let mut st = self.state.lock().await;
        st.expired = true;
        st.expired_reason = reason;
    }

    /// Process a Window3 asynchronous `windowChanged` event and expire the binding if applicable.
    pub async fn handle_window_changed(&self, event: &Win3WindowChangedEvent) {
        let mut st = self.state.lock().await;
        if st.identity.protocol != WindowsProtocolVersion::Window3 {
            return;
        }
        let target_matches = event
            .payload
            .get("id")
            .and_then(Value::as_str)
            .map(|id| id == st.identity.id)
            .unwrap_or(true);

        if !target_matches {
            return;
        }

        let closed = event
            .payload
            .get("closed")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || event
                .payload
                .get("reason")
                .and_then(Value::as_str)
                .is_some_and(|r| r == "closed" || r == "destroyed" || r == "identity_changed");

        let owner_changed = event
            .payload
            .get("owner")
            .and_then(Value::as_str)
            .is_some_and(|new_owner| st.identity.owner.as_deref() != Some(new_owner));

        if closed || owner_changed {
            st.expired = true;
            st.expired_reason = Some(format!(
                "Window3 event '{}' invalidated bound window {}",
                event.event, st.identity.id
            ));
        }
    }

    fn ensure_active_locked(st: &WindowsBindingState) -> Result<(), CuaError> {
        if st.expired {
            let msg = match &st.expired_reason {
                Some(reason) => {
                    format!("Window binding has expired ({reason}); re-acquire the window.")
                }
                None => {
                    "Window binding has expired; re-acquire the window before continuing."
                        .to_string()
                }
            };
            return Err(CuaError::State(msg));
        }
        Ok(())
    }

    async fn execute(&self, method: &str, args: Vec<Value>) -> Result<Value, CuaError> {
        let protocol_ver = {
            let st = self.state.lock().await;
            Self::ensure_active_locked(&st)?;
            st.identity.protocol.as_u32()
        };
        sky_execute(
            &*self.host,
            method,
            args,
            self.client_id.clone(),
            Some(protocol_ver),
        )
        .await
    }

    /// Observe window state, verify identity stability, record observation screenshots, and emit outputs.
    pub async fn observe(
        &self,
        options: WindowsObserveOptions,
    ) -> Result<WinWindowState, CuaError> {
        let include_screenshot = options.include_screenshot.unwrap_or(true);
        if include_screenshot && options.emit == Some(false) {
            return Err(CuaError::Validation(
                "Windows screenshots do not support emit: false.".to_string(),
            ));
        }

        let window_arg = {
            let st = self.state.lock().await;
            Self::ensure_active_locked(&st)?;
            st.raw_window.clone()
        };

        let payload = json!({
            "window": window_arg,
            "includeScreenshot": include_screenshot,
            "includeAccessibility": options.include_accessibility.unwrap_or(true),
        });
        let raw = self.execute("get_window_state", vec![payload]).await?;
        let state: WinWindowState = serde_json::from_value(raw)?;

        let observed_identity = extract_window_identity(&state.window)?;

        {
            let mut st = self.state.lock().await;
            Self::ensure_active_locked(&st)?;

            let identity_changed = observed_identity.protocol != st.identity.protocol
                || observed_identity.id != st.identity.id
                || observed_identity.app != st.identity.app
                || (st.identity.protocol == WindowsProtocolVersion::Window3
                    && observed_identity.owner != st.identity.owner);

            if identity_changed {
                let reason = format!(
                    "Window identity changed (expected {}/{}, got {}/{})",
                    st.identity.app, st.identity.id, observed_identity.app, observed_identity.id
                );
                st.expired = true;
                st.expired_reason = Some(reason.clone());
                return Err(CuaError::State(format!(
                    "{reason}; window binding is now expired."
                )));
            }

            st.sequence += 1;
            let seq = st.sequence;
            let screenshot_ids: Vec<String> =
                state.screenshots.iter().map(|s| s.id.clone()).collect();
            st.observations.insert(
                seq,
                WindowsObservation {
                    sequence: seq,
                    screenshot_ids,
                },
            );
            st.latest_sequence = Some(seq);
            st.raw_window = state.window.clone();
        }

        if let Some(ref ax) = state.accessibility
            && let Some(ref tree) = ax.tree
        {
            display_text(&*self.host, tree, options.emit).await?;
        }

        emit_windows_screenshots(&*self.host, &state.screenshots).await?;

        Ok(state)
    }

    /// Resolve a screenshot ID from recorded observations.
    ///
    /// - When `screenshot_id` is `Some(id)`, verifies `id` exists in recorded `observations`.
    /// - When `screenshot_id` is `None`, requires the latest observation to have exactly one screenshot ID.
    pub async fn resolve_screenshot_id(
        &self,
        screenshot_id: Option<&str>,
    ) -> Result<String, CuaError> {
        let st = self.state.lock().await;
        Self::ensure_active_locked(&st)?;

        let latest_seq = st.latest_sequence.ok_or_else(|| {
            CuaError::Validation(
                "No Windows observation available; call observe() before coordinate actions."
                    .to_string(),
            )
        })?;

        if let Some(requested) = screenshot_id {
            let exists = st
                .observations
                .values()
                .any(|obs| obs.screenshot_ids.iter().any(|id| id == requested));
            if !exists {
                return Err(CuaError::Validation(format!(
                    "Unknown screenshotId '{requested}'; call observe() to refresh screenshots."
                )));
            }
            return Ok(requested.to_string());
        }

        let latest = st.observations.get(&latest_seq).ok_or_else(|| {
            CuaError::Validation(
                "No Windows observation available; call observe() before coordinate actions."
                    .to_string(),
            )
        })?;

        match latest.screenshot_ids.len() {
            0 => Err(CuaError::Validation(
                "No screenshot available in the latest observation.".to_string(),
            )),
            1 => Ok(latest.screenshot_ids[0].clone()),
            _ => Err(CuaError::Validation(
                "Multiple screenshots exist in the latest observation; specify screenshotId."
                    .to_string(),
            )),
        }
    }

    /// Snapshot of recorded observations (`sequence -> WindowsObservation`).
    pub async fn observations(&self) -> HashMap<u64, WindowsObservation> {
        self.state.lock().await.observations.clone()
    }

    pub async fn click(&self, options: WindowsClickOptions) -> Result<(), CuaError> {
        let resolved_screenshot_id = if options.x.is_some() || options.y.is_some() {
            if options.x.is_none() || options.y.is_none() {
                return Err(CuaError::Validation(
                    "Windows click requires both x and y coordinates.".to_string(),
                ));
            }
            Some(
                self.resolve_screenshot_id(options.screenshot_id.as_deref())
                    .await?,
            )
        } else {
            options.screenshot_id
        };

        let window_arg = self.state.lock().await.raw_window.clone();
        let payload = json!({
            "window": window_arg,
            "elementId": options.element_id,
            "screenshotId": resolved_screenshot_id,
            "x": options.x,
            "y": options.y,
            "mouseButton": options.mouse_button,
            "clickCount": options.click_count,
        });
        self.execute("click", vec![payload]).await?;
        Ok(())
    }

    pub async fn scroll(&self, options: WindowsScrollOptions) -> Result<(), CuaError> {
        let (scroll_x, scroll_y) = windows_scroll_deltas(options.direction, options.pixels)?;
        let resolved_screenshot_id = if options.x.is_some() || options.y.is_some() {
            Some(
                self.resolve_screenshot_id(options.screenshot_id.as_deref())
                    .await?,
            )
        } else {
            options.screenshot_id
        };

        let window_arg = self.state.lock().await.raw_window.clone();
        let payload = json!({
            "window": window_arg,
            "scrollX": scroll_x,
            "scrollY": scroll_y,
            "screenshotId": resolved_screenshot_id,
            "x": options.x,
            "y": options.y,
        });
        self.execute("scroll", vec![payload]).await?;
        Ok(())
    }

    pub async fn drag(
        &self,
        path: Vec<PointF64>,
        screenshot_id: Option<String>,
    ) -> Result<(), CuaError> {
        let resolved = self.resolve_screenshot_id(screenshot_id.as_deref()).await?;
        let window_arg = self.state.lock().await.raw_window.clone();
        let payload = json!({
            "window": window_arg,
            "path": path,
            "screenshotId": resolved,
        });
        self.execute("drag", vec![payload]).await?;
        Ok(())
    }

    pub async fn press_key(&self, key: String) -> Result<(), CuaError> {
        let window_arg = self.state.lock().await.raw_window.clone();
        self.execute("press_key", vec![json!({ "window": window_arg, "key": key })])
            .await?;
        Ok(())
    }

    pub async fn type_text(&self, text: String) -> Result<(), CuaError> {
        let window_arg = self.state.lock().await.raw_window.clone();
        self.execute(
            "type_text",
            vec![json!({ "window": window_arg, "text": text })],
        )
        .await?;
        Ok(())
    }

    pub async fn paste(&self, text: String, format: Option<PasteFormat>) -> Result<(), CuaError> {
        let protocol = self.protocol_version().await;
        if protocol == WindowsProtocolVersion::Window2 {
            require_plain_text(format, "Windows Window2")?;
        }
        let window_arg = self.state.lock().await.raw_window.clone();
        self.execute(
            "paste",
            vec![json!({
                "window": window_arg,
                "text": text,
                "format": format.unwrap_or_default(),
            })],
        )
        .await?;
        Ok(())
    }
}

/// Format a caption for a multi-screenshot Windows observation.
pub fn format_multi_screenshot_caption(
    shot: &WinScreenshot,
    index: usize,
    total: usize,
) -> String {
    match (shot.width, shot.height) {
        (Some(w), Some(h)) => {
            format!(
                "Screenshot {}/{} (screenshotId: {}, {}x{})",
                index + 1,
                total,
                shot.id,
                w,
                h
            )
        }
        _ => format!(
            "Screenshot {}/{} (screenshotId: {})",
            index + 1,
            total,
            shot.id
        ),
    }
}

async fn emit_windows_screenshots(
    host: &dyn NodeReplHost,
    screenshots: &[WinScreenshot],
) -> Result<(), CuaError> {
    let total = screenshots.len();
    for (idx, shot) in screenshots.iter().enumerate() {
        if total > 1 {
            let caption = format_multi_screenshot_caption(shot, idx, total);
            display_text(host, caption, Some(true)).await?;
        }
        let bytes = screenshot_bytes(&shot.url)?;
        display_image(host, bytes, Some(true)).await?;
    }
    Ok(())
}
