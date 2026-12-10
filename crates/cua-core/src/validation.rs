use base64::Engine as _;
use sky_protocol::PasteFormat;
use url::Url;

use crate::error::CuaError;

/// Validate that `pixels` is a finite number strictly greater than zero.
pub fn positive_pixels(pixels: f64) -> Result<f64, CuaError> {
    if !pixels.is_finite() || pixels <= 0.0 {
        return Err(CuaError::Validation(
            "pixels must be a positive finite number.".to_string(),
        ));
    }
    Ok(pixels)
}

/// Convert an integer duration in `[0, 30000]` milliseconds into seconds.
pub fn duration_seconds(ms: i64) -> Result<f64, CuaError> {
    if !(0..=30_000).contains(&ms) {
        return Err(CuaError::Validation(
            "durationMs must be an integer from 0 to 30000 milliseconds.".to_string(),
        ));
    }
    Ok(ms as f64 / 1000.0)
}

/// Validate a floating-point duration value is an integer in `[0, 30000]` milliseconds and convert to seconds.
pub fn duration_seconds_f64(ms: f64) -> Result<f64, CuaError> {
    if !ms.is_finite() || ms.fract() != 0.0 || !(0.0..=30_000.0).contains(&ms) {
        return Err(CuaError::Validation(
            "durationMs must be an integer from 0 to 30000 milliseconds.".to_string(),
        ));
    }
    duration_seconds(ms as i64)
}

/// Return the single screenshot from `screenshots`, `None` if empty, or an error if multiple regions exist.
pub fn one_screenshot<T>(screenshots: Vec<T>, window_id: u32) -> Result<Option<T>, CuaError> {
    match screenshots.len() {
        0 => Ok(None),
        1 => Ok(screenshots.into_iter().next()),
        _ => Err(CuaError::Validation(format!(
            "Window {window_id} has multiple screenshot regions; a single screenshot is unavailable."
        ))),
    }
}

/// Ensure that a paste format is plain text (or omitted) for platforms that do not support rich formats.
pub fn require_plain_text(format: Option<PasteFormat>, platform: &str) -> Result<(), CuaError> {
    match format {
        None | Some(PasteFormat::Text) => Ok(()),
        Some(PasteFormat::Md | PasteFormat::Html) => Err(CuaError::Validation(format!(
            "{platform} paste supports only text format."
        ))),
    }
}

/// Decode raw image bytes from a `data:` URL (base64 or percent-encoded) or a `file://` URL.
pub fn screenshot_bytes(url: &str) -> Result<Vec<u8>, CuaError> {
    if let Some(rest) = url.strip_prefix("data:") {
        let (meta, payload) = rest.split_once(',').ok_or_else(|| {
            CuaError::Validation("Invalid data URL: missing comma separator.".to_string())
        })?;
        let is_base64 = meta
            .split(';')
            .any(|part| part.trim().eq_ignore_ascii_case("base64"));
        if is_base64 {
            let cleaned: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
            return base64::engine::general_purpose::STANDARD
                .decode(cleaned)
                .map_err(|err| CuaError::Validation(format!("Invalid base64 data URL: {err}")));
        }
        return Ok(percent_decode(payload));
    }

    if url.starts_with("file://") {
        let parsed = Url::parse(url)?;
        let path = parsed.to_file_path().map_err(|()| {
            CuaError::Validation(format!("Invalid file URL path for screenshot: {url}"))
        })?;
        return Ok(std::fs::read(path)?);
    }

    Err(CuaError::Validation(format!(
        "Unsupported screenshot URL scheme: {url}"
    )))
}

fn percent_decode(input: &str) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
