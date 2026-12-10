use std::fs;
use std::path::Path;

use serde_json::Value;
use sky_protocol::{SkyError, SkyOptions};

pub const OAI_SKY_CONFIG_PATH_ENV: &str = "OAI_SKY_CONFIG_PATH";

const INVALID_API_ERROR: &str = "Sky api must be 'desktop' with target 'windows', or omitted";

/// Load Sky configuration from `OAI_SKY_CONFIG_PATH` if set and non-empty,
/// otherwise fall back to defaults for the current OS.
pub fn load_options() -> Result<SkyOptions, SkyError> {
    let env_val = std::env::var(OAI_SKY_CONFIG_PATH_ENV).ok();
    load_options_from_env(env_val.as_deref())
}

/// Load Sky configuration given an explicit `OAI_SKY_CONFIG_PATH` value.
pub fn load_options_from_env(config_path: Option<&str>) -> Result<SkyOptions, SkyError> {
    let Some(path) = config_path.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(SkyOptions::for_current_os());
    };
    load_options_from_path(Path::new(path))
}

/// Load and validate Sky configuration from a JSON file path.
pub fn load_options_from_path(path: &Path) -> Result<SkyOptions, SkyError> {
    let raw = fs::read_to_string(path)?;
    load_options_from_str(&raw)
}

/// Parse and validate Sky configuration from a JSON string.
pub fn load_options_from_str(raw: &str) -> Result<SkyOptions, SkyError> {
    let value: Value = serde_json::from_str(raw)?;
    let obj = value
        .as_object()
        .ok_or_else(|| SkyError::Validation("Sky config must be a JSON object".to_string()))?;

    let target = obj
        .get("target")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            SkyError::Validation(
                "Sky config target must be 'linux', 'mac', or 'windows'".to_string(),
            )
        })?;

    if !matches!(target, "linux" | "mac" | "windows") {
        return Err(SkyError::Validation(format!(
            "Unsupported Sky target: {target}"
        )));
    }

    if let Some(api_val) = obj.get("api") {
        if !api_val.is_null() {
            let api_str = api_val.as_str();
            if target != "windows" || api_str != Some("desktop") {
                return Err(SkyError::Validation(INVALID_API_ERROR.to_string()));
            }
        }
    }

    let options: SkyOptions = serde_json::from_value(value)
        .map_err(|err| SkyError::Validation(format!("Invalid Sky config: {err}")))?;
    options.validate().map_err(SkyError::Validation)?;
    Ok(options)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn falls_back_to_current_os_when_env_missing_or_blank() {
        assert_eq!(
            load_options_from_env(None).unwrap(),
            SkyOptions::for_current_os()
        );
        assert_eq!(
            load_options_from_env(Some("   \t\n  ")).unwrap(),
            SkyOptions::for_current_os()
        );
    }

    #[test]
    fn parses_linux_options_from_file() {
        let mut tmp = tempfile::NamedTempFile::new().unwrap();
        write!(
            tmp,
            r#"{{"target":"linux","post_action_sleep_ms":25,"mouse_size_px":32}}"#
        )
        .unwrap();
        let path_str = format!("  {}  ", tmp.path().display());
        let opts = load_options_from_env(Some(&path_str)).unwrap();
        assert_eq!(
            opts,
            SkyOptions::Linux {
                post_action_sleep_ms: Some(25),
                mouse_size_px: Some(32),
            }
        );
    }

    #[test]
    fn parses_mac_and_windows_options() {
        assert_eq!(
            load_options_from_str(r#"{"target":"mac"}"#).unwrap(),
            SkyOptions::Mac {}
        );
        assert_eq!(
            load_options_from_str(r#"{"target":"windows"}"#).unwrap(),
            SkyOptions::Windows { api: None }
        );
        assert_eq!(
            load_options_from_str(r#"{"target":"windows","api":"desktop"}"#).unwrap(),
            SkyOptions::Windows {
                api: Some("desktop".to_string()),
            }
        );
        assert_eq!(
            load_options_from_str(r#"{"target":"windows","api":null}"#).unwrap(),
            SkyOptions::Windows { api: None }
        );
    }

    #[test]
    fn rejects_invalid_api_combinations_with_exact_message() {
        for bad in [
            r#"{"target":"windows","api":"window"}"#,
            r#"{"target":"windows","api":123}"#,
            r#"{"target":"linux","api":"desktop"}"#,
            r#"{"target":"mac","api":"desktop"}"#,
        ] {
            let err = load_options_from_str(bad).unwrap_err();
            assert_eq!(err.to_string(), INVALID_API_ERROR, "input: {bad}");
        }
    }

    #[test]
    fn rejects_invalid_target_or_non_object() {
        assert!(load_options_from_str(r#"[]"#).is_err());
        assert!(load_options_from_str(r#"{"target":"freebsd"}"#).is_err());
        assert!(load_options_from_str(r#"{}"#).is_err());
    }
}
