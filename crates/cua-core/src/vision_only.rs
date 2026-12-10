use std::sync::Arc;

use sky_protocol::{
    ClickInput, Direction, DragInput, GetScreenshotInput, MouseButton, Point, PressKeyInput,
    ScrollInput, SkyServiceConfiguration, SkyServiceRequest, SkyTarget, WireMedia,
};

use crate::display::{NodeReplHost, display_image, sky_execute};
use crate::error::CuaError;
use crate::validation::{positive_pixels, screenshot_bytes};

/// Map a single printable ASCII character to a `TinySkyVisionOnly` `press_key` key spec:
/// - Printable ASCII check (`0x20..=0x7E`)
/// - `" "` -> `"space"`
/// - `"+"` -> `"plus"`
/// - `'A'..='Z'` -> `"shift+<ch>"`
/// - Other printable ASCII -> `"<ch>"`
pub fn map_vision_key(ch: char) -> Result<String, CuaError> {
    if !ch.is_ascii() || !(' '..='~').contains(&ch) {
        return Err(CuaError::Validation(format!(
            "typeText supports printable ASCII characters only; invalid character: {:?}",
            ch
        )));
    }
    let mapped = match ch {
        ' ' => "space".to_string(),
        '+' => "plus".to_string(),
        'A'..='Z' => format!("shift+{ch}"),
        other => other.to_string(),
    };
    Ok(mapped)
}

/// Convert an entire string into `TinySkyVisionOnly` key presses, validating printable ASCII up front.
pub fn encode_vision_type_text(text: &str) -> Result<Vec<String>, CuaError> {
    text.chars().map(map_vision_key).collect()
}

/// Vision-only Linux desktop controller matching `@oai/cua`'s `TinySkyVisionOnly`.
pub struct TinySkyVisionOnly {
    host: Arc<dyn NodeReplHost>,
    client_id: Option<String>,
}

impl TinySkyVisionOnly {
    /// Initialize `TinySkyVisionOnly`, requiring the `"sky"` service target to be `linux`.
    pub async fn init(host: Arc<dyn NodeReplHost>) -> Result<Self, CuaError> {
        let req = SkyServiceRequest::Setup {
            window_protocol_version: None,
        };
        let raw = host.rpc("sky", serde_json::to_value(req)?).await?;
        let cfg: SkyServiceConfiguration = serde_json::from_value(raw)?;
        if cfg.target != SkyTarget::Linux {
            return Err(CuaError::Unsupported(format!(
                "TinySkyVisionOnly requires linux target, got {}.",
                cfg.target.as_str()
            )));
        }
        Ok(Self {
            host,
            client_id: None,
        })
    }

    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = Some(client_id.into());
        self
    }

    pub async fn screenshot(&self, emit: Option<bool>) -> Result<Vec<u8>, CuaError> {
        let input = serde_json::to_value(GetScreenshotInput::default())?;
        let raw = sky_execute(
            &*self.host,
            "get_screenshot",
            vec![input],
            self.client_id.clone(),
            None,
        )
        .await?;
        let media: WireMedia = serde_json::from_value(raw)?;
        let bytes = screenshot_bytes(&media.data_url)?;
        display_image(&*self.host, bytes.clone(), emit).await?;
        Ok(bytes)
    }

    pub async fn click(
        &self,
        x: i16,
        y: i16,
        mouse_button: Option<MouseButton>,
        click_count: Option<u32>,
        key: Option<String>,
        duration: Option<u64>,
    ) -> Result<(), CuaError> {
        let input = ClickInput {
            element_id: None,
            x: Some(x),
            y: Some(y),
            mouse_button,
            click_count,
            key,
            duration,
            window: None,
        };
        sky_execute(
            &*self.host,
            "click",
            vec![serde_json::to_value(input)?],
            self.client_id.clone(),
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn drag(&self, path: Vec<Point>, key: Option<String>) -> Result<(), CuaError> {
        let input = DragInput {
            path,
            key,
            window: None,
        };
        sky_execute(
            &*self.host,
            "drag",
            vec![serde_json::to_value(input)?],
            self.client_id.clone(),
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn scroll(
        &self,
        direction: Direction,
        pixels: Option<f64>,
        x: Option<i16>,
        y: Option<i16>,
        key: Option<String>,
    ) -> Result<(), CuaError> {
        let pixels = match pixels {
            Some(px) => {
                let valid = positive_pixels(px)?;
                Some(valid.round().clamp(1.0, u16::MAX as f64) as u16)
            }
            None => None,
        };
        let input = ScrollInput {
            direction,
            pixels,
            x,
            y,
            element_id: None,
            key,
            window: None,
        };
        sky_execute(
            &*self.host,
            "scroll",
            vec![serde_json::to_value(input)?],
            self.client_id.clone(),
            None,
        )
        .await?;
        Ok(())
    }

    pub async fn press_key(&self, key: String, duration: Option<u64>) -> Result<(), CuaError> {
        let input = PressKeyInput {
            key,
            duration,
            window: None,
        };
        sky_execute(
            &*self.host,
            "press_key",
            vec![serde_json::to_value(input)?],
            self.client_id.clone(),
            None,
        )
        .await?;
        Ok(())
    }

    /// Type printable ASCII text by translating each character into a `press_key` call.
    pub async fn type_text(&self, text: &str) -> Result<(), CuaError> {
        let keys = encode_vision_type_text(text)?;
        for key in keys {
            self.press_key(key, None).await?;
        }
        Ok(())
    }
}
