use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedMedia {
    pub mime_type: String,
    pub base64_data: String,
}

fn parse_data_url(
    data_url: &str,
    fn_name: &str,
    expected_prefix: &str,
) -> Result<ParsedMedia, String> {
    let rest = data_url
        .strip_prefix("data:")
        .ok_or_else(|| format!("{fn_name} only accepts data URLs"))?;

    let (header, payload) = rest
        .split_once(',')
        .ok_or_else(|| format!("{fn_name} received a malformed data URL"))?;

    // Header must include `;base64` (case-insensitive) as a parameter.
    let mut parts = header.split(';');
    let mime_raw = parts.next().unwrap_or("").trim();
    let has_base64 = parts.any(|p| p.trim().eq_ignore_ascii_case("base64"));

    if mime_raw.is_empty() || !has_base64 {
        return Err(format!("{fn_name} received a malformed data URL"));
    }

    let mime_lower = mime_raw.to_ascii_lowercase();
    let subtype = mime_lower.strip_prefix(expected_prefix);
    if subtype.is_none_or(|s| s.is_empty() || s.contains('/')) {
        return Err(format!(
            "{fn_name} only accepts {expected_prefix}* data URLs"
        ));
    }

    let cleaned_payload = payload.trim();
    if cleaned_payload.is_empty() {
        return Err(format!("{fn_name} received an invalid base64 data URL"));
    }

    // Validate base64 strictly using standard base64 decoding.
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(cleaned_payload)
        .map_err(|_| format!("{fn_name} received an invalid base64 data URL"))?;
    if decoded.is_empty() {
        return Err(format!("{fn_name} received an invalid base64 data URL"));
    }

    Ok(ParsedMedia {
        mime_type: mime_lower,
        base64_data: cleaned_payload.to_string(),
    })
}

pub fn parse_emitted_image(data_url: &str) -> Result<ParsedMedia, String> {
    parse_data_url(data_url, "nodeRepl.emitImage", "image/")
}

pub fn parse_emitted_audio(data_url: &str) -> Result<ParsedMedia, String> {
    parse_data_url(data_url, "nodeRepl.emitAudio", "audio/")
}

/// Builds an MCP `ImageContent` JSON object with `_meta: { "codex/imageDetail": "original" }`.
pub fn build_image_content(media: &ParsedMedia) -> Value {
    json!({
        "type": "image",
        "data": media.base64_data,
        "mimeType": media.mime_type,
        "_meta": {
            "codex/imageDetail": "original"
        }
    })
}

/// Builds an MCP `AudioContent` JSON object.
pub fn build_audio_content(media: &ParsedMedia) -> Value {
    json!({
        "type": "audio",
        "data": media.base64_data,
        "mimeType": media.mime_type
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_emitted_image_valid_and_exact_errors() {
        let valid = parse_emitted_image("data:image/png;base64,iVBORw0KGgo=").unwrap();
        assert_eq!(valid.mime_type, "image/png");
        assert_eq!(valid.base64_data, "iVBORw0KGgo=");

        let content = build_image_content(&valid);
        assert_eq!(content["type"], "image");
        assert_eq!(content["mimeType"], "image/png");
        assert_eq!(content["data"], "iVBORw0KGgo=");
        assert_eq!(content["_meta"]["codex/imageDetail"], "original");

        assert_eq!(
            parse_emitted_image("https://example.com/a.png").unwrap_err(),
            "nodeRepl.emitImage only accepts data URLs"
        );
        assert_eq!(
            parse_emitted_image("data:image/png;base64").unwrap_err(),
            "nodeRepl.emitImage received a malformed data URL"
        );
        assert_eq!(
            parse_emitted_image("data:image/png,hello").unwrap_err(),
            "nodeRepl.emitImage received a malformed data URL"
        );
        assert_eq!(
            parse_emitted_image("data:text/plain;base64,aGVsbG8=").unwrap_err(),
            "nodeRepl.emitImage only accepts image/* data URLs"
        );
        assert_eq!(
            parse_emitted_image("data:image/png;base64,!!!not-base64!!!").unwrap_err(),
            "nodeRepl.emitImage received an invalid base64 data URL"
        );
        assert_eq!(
            parse_emitted_image("data:image/png;base64,").unwrap_err(),
            "nodeRepl.emitImage received an invalid base64 data URL"
        );
    }

    #[test]
    fn parse_emitted_audio_valid_and_exact_errors() {
        let valid = parse_emitted_audio("data:audio/wav;base64,UklGRg==").unwrap();
        assert_eq!(valid.mime_type, "audio/wav");
        assert_eq!(valid.base64_data, "UklGRg==");

        let content = build_audio_content(&valid);
        assert_eq!(content["type"], "audio");
        assert_eq!(content["mimeType"], "audio/wav");
        assert_eq!(content["data"], "UklGRg==");

        assert_eq!(
            parse_emitted_audio("file:///tmp/a.wav").unwrap_err(),
            "nodeRepl.emitAudio only accepts data URLs"
        );
        assert_eq!(
            parse_emitted_audio("data:audio/wav").unwrap_err(),
            "nodeRepl.emitAudio received a malformed data URL"
        );
        assert_eq!(
            parse_emitted_audio("data:image/png;base64,iVBORw0KGgo=").unwrap_err(),
            "nodeRepl.emitAudio only accepts audio/* data URLs"
        );
        assert_eq!(
            parse_emitted_audio("data:audio/mp3;base64,***").unwrap_err(),
            "nodeRepl.emitAudio received an invalid base64 data URL"
        );
    }
}
