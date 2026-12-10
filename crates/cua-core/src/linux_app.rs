use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sky_protocol::{
    AccessibilityNode, ActivateWindowInput, AxTreeSource, ClickInput, Direction, DragInput,
    GetWindowStateInput, KeyDownInput, KeyUpInput, MouseButton, MoveInput, MoveRelativeInput,
    PasteFormat, PerformSecondaryActionInput, Point, PressKeyInput, ScrollInput, Target,
    TypeCharactersInput, TypeTextInput, Window, WireLinuxWindowState, WireMedia,
};
use tokio::sync::Mutex;

use crate::display::{NodeReplHost, display_image, display_text, sky_execute};
use crate::error::CuaError;
use crate::validation::{one_screenshot, positive_pixels, require_plain_text, screenshot_bytes};

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxObserveOptions {
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub include_screenshot: Option<bool>,
    #[serde(default)]
    pub emit: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxObserveResult {
    pub window: Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focused_modal: Option<Window>,
    pub ax_tree: AccessibilityNode,
    pub ax_tree_source: AxTreeSource,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<WireMedia>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxClickOptions {
    #[serde(default)]
    pub element_id: Option<String>,
    #[serde(default)]
    pub x: Option<i16>,
    #[serde(default)]
    pub y: Option<i16>,
    #[serde(default)]
    pub mouse_button: Option<MouseButton>,
    #[serde(default)]
    pub click_count: Option<u32>,
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub duration: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxScrollOptions {
    pub direction: Direction,
    #[serde(default)]
    pub pixels: Option<f64>,
    #[serde(default)]
    pub pages: Option<f64>,
    #[serde(default)]
    pub x: Option<i16>,
    #[serde(default)]
    pub y: Option<i16>,
    #[serde(default)]
    pub element_id: Option<String>,
    #[serde(default)]
    pub key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeCharactersResult {
    pub characters_sent: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxSelectTextOptions {
    #[serde(default)]
    pub element_id: Option<String>,
    #[serde(default)]
    pub start: Option<usize>,
    #[serde(default)]
    pub end: Option<usize>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinuxSetValueOptions {
    #[serde(default)]
    pub element_id: Option<String>,
    pub value: String,
}

/// Linux desktop application binding matching `@oai/cua`'s `bind_linux_app.js`.
pub struct LinuxApp {
    host: Arc<dyn NodeReplHost>,
    app_id: String,
    client_id: Option<String>,
    initial_window: Option<Window>,
    current_window: Mutex<Option<Window>>,
}

impl LinuxApp {
    pub fn new(
        host: Arc<dyn NodeReplHost>,
        app_id: impl Into<String>,
        initial_window: Option<Window>,
        client_id: Option<String>,
    ) -> Self {
        Self {
            host,
            app_id: app_id.into(),
            client_id,
            initial_window: initial_window.clone(),
            current_window: Mutex::new(initial_window),
        }
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    pub fn initial_window(&self) -> Option<&Window> {
        self.initial_window.as_ref()
    }

    pub async fn current_window(&self) -> Option<Window> {
        self.current_window.lock().await.clone()
    }

    pub async fn set_current_window(&self, window: Option<Window>) {
        *self.current_window.lock().await = window;
    }

    async fn initial_target(&self) -> Option<Target> {
        match &self.initial_window {
            Some(win) => Some(win.target()),
            None => self.current_target().await,
        }
    }

    async fn current_target(&self) -> Option<Target> {
        self.current_window.lock().await.as_ref().map(Window::target)
    }

    async fn execute(&self, method: &str, input: impl Serialize) -> Result<Value, CuaError> {
        let arg = serde_json::to_value(input)?;
        sky_execute(&*self.host, method, vec![arg], self.client_id.clone(), None).await
    }

    async fn fetch_window_state(
        &self,
        query: Option<String>,
        include_screenshot: bool,
    ) -> Result<WireLinuxWindowState, CuaError> {
        let input = GetWindowStateInput {
            window: self.initial_target().await,
            query,
            include_screenshot: Some(include_screenshot),
            follow_focused_modal: Some(true),
        };

        let raw = self.execute("get_window_state", input).await?;
        let state: WireLinuxWindowState = serde_json::from_value(raw)?;

        let active_window = state
            .focused_modal
            .clone()
            .unwrap_or_else(|| state.window.clone());
        *self.current_window.lock().await = Some(active_window);

        Ok(state)
    }

    /// Observe the bound window with `follow_focused_modal: true`, updating `current_window`.
    pub async fn observe(
        &self,
        options: LinuxObserveOptions,
    ) -> Result<LinuxObserveResult, CuaError> {
        let include_screenshot = options.include_screenshot.unwrap_or(true);
        let state = self
            .fetch_window_state(options.query, include_screenshot)
            .await?;

        let formatted_tree = format_ax_tree(&state.ax_tree);
        let text = format!(
            "Accessibility source: {}\n{}",
            state.ax_tree_source.as_str(),
            formatted_tree
        );

        display_text(&*self.host, &text, options.emit).await?;

        let screenshot = one_screenshot(state.screenshots, state.window.id)?;
        if let Some(ref shot) = screenshot
            && options.emit != Some(false)
        {
            let bytes = screenshot_bytes(&shot.data_url)?;
            display_image(&*self.host, bytes, options.emit).await?;
        }

        Ok(LinuxObserveResult {
            window: state.window,
            focused_modal: state.focused_modal,
            ax_tree: state.ax_tree,
            ax_tree_source: state.ax_tree_source,
            text,
            screenshot,
        })
    }

    /// `getAXState(options)` matching `bind_linux_app.js`.
    pub async fn get_ax_state(&self, emit: Option<bool>) -> Result<String, CuaError> {
        let state = self.fetch_window_state(None, false).await?;
        let formatted_tree = format_ax_tree(&state.ax_tree);
        let text = format!(
            "Accessibility source: {}\n{}",
            state.ax_tree_source.as_str(),
            formatted_tree
        );
        display_text(&*self.host, &text, emit).await?;
        Ok(text)
    }

    /// `getScreenshot(options)` matching `bind_linux_app.js`.
    pub async fn get_screenshot(&self, emit: Option<bool>) -> Result<Vec<u8>, CuaError> {
        let state = self.fetch_window_state(None, true).await?;
        let shot = one_screenshot(state.screenshots, state.window.id)?.ok_or_else(|| {
            CuaError::State(format!(
                "Screenshot unavailable for window {}.",
                state.window.id
            ))
        })?;
        let bytes = screenshot_bytes(&shot.data_url)?;
        display_image(&*self.host, bytes.clone(), emit).await?;
        Ok(bytes)
    }

    /// `getAXStateAndScreenshot(options)` matching `bind_linux_app.js`.
    pub async fn get_ax_state_and_screenshot(
        &self,
        emit: Option<bool>,
    ) -> Result<(String, Option<Vec<u8>>), CuaError> {
        let state = self.fetch_window_state(None, true).await?;
        let formatted_tree = format_ax_tree(&state.ax_tree);
        let text = format!(
            "Accessibility source: {}\n{}",
            state.ax_tree_source.as_str(),
            formatted_tree
        );
        display_text(&*self.host, &text, emit).await?;
        let Some(shot) = one_screenshot(state.screenshots, state.window.id)? else {
            return Ok((text, None));
        };
        let bytes = screenshot_bytes(&shot.data_url)?;
        display_image(&*self.host, bytes.clone(), emit).await?;
        Ok((text, Some(bytes)))
    }

    /// Alias for [`Self::get_screenshot`].
    pub async fn screenshot(&self, emit: Option<bool>) -> Result<Vec<u8>, CuaError> {
        self.get_screenshot(emit).await
    }

    pub async fn activate(&self) -> Result<(), CuaError> {
        let target = self.current_target().await.ok_or_else(|| {
            CuaError::State("No current Linux window bound for activate().".to_string())
        })?;
        self.execute("activate_window", ActivateWindowInput { window: target })
            .await?;
        Ok(())
    }

    pub async fn click(&self, options: LinuxClickOptions) -> Result<(), CuaError> {
        let has_coords = options.x.is_some() && options.y.is_some();
        if options.x.is_some() != options.y.is_some() {
            return Err(CuaError::Validation(
                "Linux click requires both x and y coordinates when specifying coordinates."
                    .to_string(),
            ));
        }

        if let Some(duration) = options.duration {
            if !has_coords {
                return Err(CuaError::Validation(
                    "Linux timed clicks require window-relative coordinates.".to_string(),
                ));
            }
            if duration > MAX_SAFE_INTEGER {
                return Err(CuaError::Validation(
                    "durationMs must be a non-negative safe integer.".to_string(),
                ));
            }
        }

        if options.key.is_some() && !has_coords {
            return Err(CuaError::Validation(
                "Linux clicks with key require window-relative coordinates.".to_string(),
            ));
        }

        if !has_coords && options.element_id.is_none() {
            return Err(CuaError::Validation(
                "Linux click requires either elementId or x and y coordinates.".to_string(),
            ));
        }

        let input = ClickInput {
            element_id: if has_coords { None } else { options.element_id },
            x: options.x,
            y: options.y,
            mouse_button: options.mouse_button,
            click_count: options.click_count,
            key: options.key,
            duration: options.duration,
            window: self.current_target().await,
        };
        self.execute("click", input).await?;
        Ok(())
    }

    pub async fn move_cursor(&self, x: i16, y: i16, key: Option<String>) -> Result<(), CuaError> {
        let input = MoveInput {
            x,
            y,
            key,
            window: self.current_target().await,
        };
        self.execute("move", input).await?;
        Ok(())
    }

    pub async fn move_relative(
        &self,
        dx: i16,
        dy: i16,
        key: Option<String>,
    ) -> Result<(), CuaError> {
        let input = MoveRelativeInput {
            dx,
            dy,
            key,
            window: self.current_target().await,
        };
        self.execute("move_relative", input).await?;
        Ok(())
    }

    pub async fn drag(&self, path: Vec<Point>, key: Option<String>) -> Result<(), CuaError> {
        let input = DragInput {
            path,
            key,
            window: self.current_target().await,
        };
        self.execute("drag", input).await?;
        Ok(())
    }

    pub async fn scroll(&self, options: LinuxScrollOptions) -> Result<(), CuaError> {
        if options.pages.is_some() {
            return Err(CuaError::Validation(
                "Linux scroll accepts { pixels }, not pages.".to_string(),
            ));
        }

        let pixels = match options.pixels {
            Some(px) => {
                let valid = positive_pixels(px)?;
                Some(valid.round().clamp(1.0, u16::MAX as f64) as u16)
            }
            None => None,
        };

        let input = ScrollInput {
            direction: options.direction,
            pixels,
            x: options.x,
            y: options.y,
            element_id: options.element_id,
            key: options.key,
            window: self.current_target().await,
        };
        self.execute("scroll", input).await?;
        Ok(())
    }

    pub async fn press_key(&self, key: String, duration: Option<u64>) -> Result<(), CuaError> {
        if let Some(d) = duration
            && d > MAX_SAFE_INTEGER
        {
            return Err(CuaError::Validation(
                "durationMs must be a non-negative safe integer.".to_string(),
            ));
        }
        let input = PressKeyInput {
            key,
            duration,
            window: self.current_target().await,
        };
        self.execute("press_key", input).await?;
        Ok(())
    }

    pub async fn key_down(&self, key: String) -> Result<(), CuaError> {
        let input = KeyDownInput {
            key,
            window: self.current_target().await,
        };
        self.execute("key_down", input).await?;
        Ok(())
    }

    pub async fn key_up(&self, key: String) -> Result<(), CuaError> {
        let input = KeyUpInput {
            key,
            window: self.current_target().await,
        };
        self.execute("key_up", input).await?;
        Ok(())
    }

    pub async fn type_text(
        &self,
        text: String,
        element_id: Option<String>,
    ) -> Result<(), CuaError> {
        let input = TypeTextInput {
            text,
            element_id,
            window: self.current_target().await,
        };
        self.execute("type_text", input).await?;
        Ok(())
    }

    pub async fn type_characters(&self, text: String) -> Result<TypeCharactersResult, CuaError> {
        let fallback_count = text.chars().count();
        let input = TypeCharactersInput {
            text,
            window: self.current_target().await,
        };
        let raw = self.execute("type_characters", input).await?;
        let characters_sent = raw
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .unwrap_or(fallback_count);
        Ok(TypeCharactersResult { characters_sent })
    }

    pub async fn perform_secondary_action(
        &self,
        element_id: String,
        action: String,
    ) -> Result<(), CuaError> {
        let input = PerformSecondaryActionInput {
            element_id,
            action,
            window: self.current_target().await.ok_or_else(|| {
                CuaError::Validation("perform_secondary_action requires a bound window.".to_string())
            })?,
        };
        self.execute("perform_secondary_action", input).await?;
        Ok(())
    }

    pub async fn select_text(&self, _options: LinuxSelectTextOptions) -> Result<(), CuaError> {
        Err(CuaError::Unsupported(
            "selectText is unavailable on Linux.".to_string(),
        ))
    }

    pub async fn set_value(&self, _options: LinuxSetValueOptions) -> Result<(), CuaError> {
        Err(CuaError::Unsupported(
            "setValue is unavailable on Linux; use click, pressKey, and typeText.".to_string(),
        ))
    }

    pub async fn paste(
        &self,
        text: String,
        format: Option<PasteFormat>,
        element_id: Option<String>,
    ) -> Result<(), CuaError> {
        require_plain_text(format, "Linux")?;
        self.type_text(text, element_id).await
    }
}

/// Format an AT-SPI2 / X11 accessibility tree into an indented textual representation.
pub fn format_ax_tree(root: &AccessibilityNode) -> String {
    let mut lines = Vec::new();
    format_ax_node(root, 0, &mut lines);
    lines.join("\n")
}

fn format_ax_node(node: &AccessibilityNode, depth: usize, out: &mut Vec<String>) {
    let indent = "  ".repeat(depth);
    let mut line = format!("{indent}[{}] {}", node.id, node.role);

    if let Some(ref name) = node.name
        && !name.is_empty()
    {
        line.push_str(&format!(" \"{name}\""));
    }

    if let Some(ref value) = node.value
        && !value.is_empty()
    {
        line.push_str(&format!(" value=\"{value}\""));
    }

    if let Some(ref description) = node.description
        && !description.is_empty()
    {
        line.push_str(&format!(" desc=\"{description}\""));
    }

    if let Some(ref states) = node.states
        && !states.is_empty()
    {
        let joined: Vec<&str> = states.iter().map(|s| s.as_str()).collect();
        line.push_str(&format!(" states=[{}]", joined.join(",")));
    }

    if let Some(ref actions) = node.actions
        && !actions.is_empty()
    {
        line.push_str(&format!(" actions=[{}]", actions.join(",")));
    }

    out.push(line);
    for child in &node.children {
        format_ax_node(child, depth + 1, out);
    }
}
