use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sky_protocol::{Direction, MacAppState, MouseButton, PasteFormat, PointF64};

use crate::display::{NodeReplHost, display_image, display_text, sky_execute};
use crate::error::CuaError;
use crate::validation::{duration_seconds, screenshot_bytes};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacObserveOptions {
    #[serde(default)]
    pub include_screenshot: Option<bool>,
    #[serde(default)]
    pub emit: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacClickOptions {
    #[serde(default)]
    pub element_index: Option<u32>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub mouse_button: Option<MouseButton>,
    #[serde(default)]
    pub click_count: Option<u32>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacScrollOptions {
    pub direction: Direction,
    #[serde(default)]
    pub pages: Option<f64>,
    #[serde(default)]
    pub pixels: Option<f64>,
    #[serde(default)]
    pub element_index: Option<u32>,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSelectTextOptions {
    #[serde(default)]
    pub element_index: Option<u32>,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MacSetValueOptions {
    pub element_index: u32,
    pub value: String,
}

/// macOS desktop application binding matching `@oai/cua`'s macOS target app.
pub struct MacApp {
    host: Arc<dyn NodeReplHost>,
    app_id: String,
    client_id: Option<String>,
}

impl MacApp {
    pub fn new(
        host: Arc<dyn NodeReplHost>,
        app_id: impl Into<String>,
        client_id: Option<String>,
    ) -> Self {
        Self {
            host,
            app_id: app_id.into(),
            client_id,
        }
    }

    pub fn app_id(&self) -> &str {
        &self.app_id
    }

    async fn execute(&self, method: &str, args: Vec<Value>) -> Result<Value, CuaError> {
        sky_execute(&*self.host, method, args, self.client_id.clone(), None).await
    }

    pub async fn observe(&self, options: MacObserveOptions) -> Result<MacAppState, CuaError> {
        let payload = json!({
            "app": self.app_id,
            "includeScreenshot": options.include_screenshot.unwrap_or(true),
        });
        let raw = self.execute("get_app_state", vec![payload]).await?;
        let state: MacAppState = serde_json::from_value(raw)?;

        display_text(&*self.host, &state.text, options.emit).await?;
        if let Some(ref shot) = state.screenshot
            && options.emit != Some(false)
        {
            let bytes = screenshot_bytes(&shot.url)?;
            display_image(&*self.host, bytes, options.emit).await?;
        }

        Ok(state)
    }

    pub async fn click(&self, options: MacClickOptions) -> Result<(), CuaError> {
        let duration_sec = options.duration_ms.map(duration_seconds).transpose()?;
        let payload = json!({
            "app": self.app_id,
            "elementIndex": options.element_index,
            "x": options.x,
            "y": options.y,
            "mouseButton": options.mouse_button,
            "clickCount": options.click_count,
            "duration": duration_sec,
        });
        self.execute("click", vec![payload]).await?;
        Ok(())
    }

    pub async fn press_key(&self, key: String, duration_ms: Option<i64>) -> Result<(), CuaError> {
        let duration_sec = duration_ms.map(duration_seconds).transpose()?;
        let payload = json!({
            "app": self.app_id,
            "key": key,
            "duration": duration_sec,
        });
        self.execute("press_key", vec![payload]).await?;
        Ok(())
    }

    pub async fn drag(&self, path: Vec<PointF64>, duration_ms: Option<i64>) -> Result<(), CuaError> {
        let duration_sec = duration_ms.map(duration_seconds).transpose()?;
        let payload = json!({
            "app": self.app_id,
            "path": path,
            "duration": duration_sec,
        });
        self.execute("drag", vec![payload]).await?;
        Ok(())
    }

    pub async fn scroll(&self, options: MacScrollOptions) -> Result<(), CuaError> {
        if options.pixels.is_some() {
            return Err(CuaError::Validation(
                "macOS scroll does not support pixels; use pages instead.".to_string(),
            ));
        }
        let payload = json!({
            "app": self.app_id,
            "direction": options.direction,
            "pages": options.pages,
            "elementIndex": options.element_index,
            "x": options.x,
            "y": options.y,
        });
        self.execute("scroll", vec![payload]).await?;
        Ok(())
    }

    pub async fn type_text(
        &self,
        text: String,
        element_index: Option<u32>,
    ) -> Result<(), CuaError> {
        if element_index.is_some() {
            return Err(CuaError::Validation(
                "macOS typeText does not support elementIndex.".to_string(),
            ));
        }
        let payload = json!({
            "app": self.app_id,
            "text": text,
        });
        self.execute("type_text", vec![payload]).await?;
        Ok(())
    }

    pub async fn select_text(&self, options: MacSelectTextOptions) -> Result<(), CuaError> {
        let payload = json!({
            "app": self.app_id,
            "elementIndex": options.element_index,
            "start": options.start,
            "end": options.end,
        });
        self.execute("select_text", vec![payload]).await?;
        Ok(())
    }

    pub async fn set_value(&self, options: MacSetValueOptions) -> Result<(), CuaError> {
        let payload = json!({
            "app": self.app_id,
            "elementIndex": options.element_index,
            "value": options.value,
        });
        self.execute("set_value", vec![payload]).await?;
        Ok(())
    }

    pub async fn paste(&self, text: String, format: Option<PasteFormat>) -> Result<(), CuaError> {
        let payload = json!({
            "app": self.app_id,
            "text": text,
            "format": format.unwrap_or_default(),
        });
        self.execute("paste", vec![payload]).await?;
        Ok(())
    }
}
