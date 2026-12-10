use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const ENV_ENABLED_SURFACES: &str = "CUA_REPL_ENABLED_SURFACES";
pub const ENV_BROWSER_ENV: &str = "CUA_REPL_BROWSER_ENV";
pub const ENV_NODE_REPL_PATH: &str = "CUA_REPL_NODE_REPL_PATH";
pub const ENV_SKY_ENABLE_AUDIO: &str = "SKY_ENABLE_AUDIO";
pub const ENV_NODE_REPL_ENABLE_AUDIO: &str = "NODE_REPL_ENABLE_AUDIO";
pub const ENV_UNTRUSTED_ENV_ALLOWLIST: &str = "NODE_REPL_UNTRUSTED_ENV_ALLOWLIST";
pub const ENV_TRUSTED_SERVICES: &str = "NODE_REPL_TRUSTED_SERVICES";
pub const ENV_JS_BANNER: &str = "NODE_REPL_JS_BANNER";
pub const ENV_TOOL_OVERRIDES: &str = "NODE_REPL_TOOL_OVERRIDES";

pub const BROWSER_SERVICE_SPEC: &str = "@oai/browser-desktop/service";
pub const SKY_SERVICE_SPEC: &str = "@oai/sky/service";
pub const UNTRUSTED_ENV_ALLOWLIST_APPEND: &str =
    "CUA_REPL_ENABLED_SURFACES,CUA_REPL_BROWSER_ENV";

pub mod instructions {
    pub const BANNER_JS: &str = include_str!("../instructions/banner.js");
    pub const SERVER_MD: &str = include_str!("../instructions/server.md");
    pub const CODE_MD: &str = include_str!("../instructions/code.md");
    pub const TITLE_MD: &str = include_str!("../instructions/title.md");
    pub const RESET_MD: &str = include_str!("../instructions/reset.md");
    pub const AUDIO_MD: &str = include_str!("../instructions/audio.md");
    pub const BROWSER_CLOUD_PREFERENCE_MD: &str =
        include_str!("../instructions/browser-cloud-preference.md");
    pub const BROWSER_ORBIT_PREFERENCE_MD: &str =
        include_str!("../instructions/browser-orbit-preference.md");
    pub const BROWSER_DISABLED_MD: &str = include_str!("../instructions/browser-disabled.md");
    pub const COMPUTER_DISABLED_MD: &str = include_str!("../instructions/computer-disabled.md");
    pub const TAB_CLEANUP_CLOUD_MD: &str = include_str!("../instructions/tab-cleanup-cloud.md");
    pub const TASK_COMPLETION_MD: &str = include_str!("../instructions/task-completion.md");

    pub mod linux {
        pub const DESCRIPTION_MD: &str = include_str!("../instructions/linux/description.md");
        pub const BROWSER_MD: &str = include_str!("../instructions/linux/browser.md");
        pub const BROWSER_CLOUD_MD: &str = include_str!("../instructions/linux/browser-cloud.md");
        pub const BROWSER_CLOUD_GUIDANCE_MD: &str =
            include_str!("../instructions/linux/browser-cloud-guidance.md");
        pub const COMPUTER_MD: &str = include_str!("../instructions/linux/computer.md");
        pub const OUTPUT_MD: &str = include_str!("../instructions/linux/output.md");
    }

    pub mod macos {
        pub const DESCRIPTION_MD: &str = include_str!("../instructions/macos/description.md");
        pub const BROWSER_MD: &str = include_str!("../instructions/macos/browser.md");
        pub const BROWSER_CLOUD_MD: &str = include_str!("../instructions/macos/browser-cloud.md");
        pub const BROWSER_CLOUD_GUIDANCE_MD: &str =
            include_str!("../instructions/macos/browser-cloud-guidance.md");
        pub const COMPUTER_MD: &str = include_str!("../instructions/macos/computer.md");
        pub const OUTPUT_MD: &str = include_str!("../instructions/macos/output.md");
    }

    pub mod windows {
        pub const DESCRIPTION_MD: &str = include_str!("../instructions/windows/description.md");
        pub const BROWSER_MD: &str = include_str!("../instructions/windows/browser.md");
        pub const BROWSER_CLOUD_MD: &str = include_str!("../instructions/windows/browser-cloud.md");
        pub const BROWSER_CLOUD_GUIDANCE_MD: &str =
            include_str!("../instructions/windows/browser-cloud-guidance.md");
        pub const COMPUTER_MD: &str = include_str!("../instructions/windows/computer.md");
        pub const OUTPUT_MD: &str = include_str!("../instructions/windows/output.md");
    }
}

#[derive(Debug, Error)]
pub enum CuaReplError {
    #[error("unsupported cua_repl platform={0}")]
    UnsupportedPlatform(String),

    #[error("CUA_REPL_ENABLED_SURFACES is required")]
    MissingEnabledSurfaces,

    #[error("unknown CUA_REPL_ENABLED_SURFACES surface={0}")]
    UnknownSurface(String),

    #[error("CUA_REPL_NODE_REPL_PATH must name an absolute executable")]
    InvalidNodeReplPath,

    #[error("failed to serialize cua_repl configuration: {0}")]
    Serialization(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Platform {
    Linux,
    Macos,
    Windows,
}

impl Platform {
    pub fn current() -> Result<Self, CuaReplError> {
        Self::from_str(std::env::consts::OS)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Linux => "linux",
            Self::Macos => "macos",
            Self::Windows => "windows",
        }
    }

    pub const fn description_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::DESCRIPTION_MD,
            Self::Macos => instructions::macos::DESCRIPTION_MD,
            Self::Windows => instructions::windows::DESCRIPTION_MD,
        }
    }

    pub const fn browser_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::BROWSER_MD,
            Self::Macos => instructions::macos::BROWSER_MD,
            Self::Windows => instructions::windows::BROWSER_MD,
        }
    }

    pub const fn browser_cloud_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::BROWSER_CLOUD_MD,
            Self::Macos => instructions::macos::BROWSER_CLOUD_MD,
            Self::Windows => instructions::windows::BROWSER_CLOUD_MD,
        }
    }

    pub const fn browser_cloud_guidance_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::BROWSER_CLOUD_GUIDANCE_MD,
            Self::Macos => instructions::macos::BROWSER_CLOUD_GUIDANCE_MD,
            Self::Windows => instructions::windows::BROWSER_CLOUD_GUIDANCE_MD,
        }
    }

    pub const fn computer_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::COMPUTER_MD,
            Self::Macos => instructions::macos::COMPUTER_MD,
            Self::Windows => instructions::windows::COMPUTER_MD,
        }
    }

    pub const fn output_md(self) -> &'static str {
        match self {
            Self::Linux => instructions::linux::OUTPUT_MD,
            Self::Macos => instructions::macos::OUTPUT_MD,
            Self::Windows => instructions::windows::OUTPUT_MD,
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Platform {
    type Err = CuaReplError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "linux" => Ok(Self::Linux),
            "darwin" | "macos" => Ok(Self::Macos),
            "win32" | "windows" => Ok(Self::Windows),
            other => Err(CuaReplError::UnsupportedPlatform(other.to_string())),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Surface {
    Browser,
    Computer,
}

impl Surface {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Browser => "browser",
            Self::Computer => "computer",
        }
    }
}

impl fmt::Display for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOverrides {
    pub server_instructions: String,
    pub tools: ToolsOverrides,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolsOverrides {
    pub js: JsToolOverride,
    pub js_reset: JsResetToolOverride,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsToolOverride {
    pub description: String,
    pub field_descriptions: JsFieldDescriptions,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsFieldDescriptions {
    pub code: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsResetToolOverride {
    pub description: String,
}

pub fn parse_enabled_surfaces(
    env: &HashMap<String, String>,
) -> Result<Vec<Surface>, CuaReplError> {
    let raw = env
        .get(ENV_ENABLED_SURFACES)
        .ok_or(CuaReplError::MissingEnabledSurfaces)?;

    let mut surfaces = Vec::new();
    for entry in raw.split(',') {
        let trimmed = entry.trim();
        if trimmed.is_empty() {
            continue;
        }
        let surface = match trimmed {
            "browser" => Surface::Browser,
            "computer" => Surface::Computer,
            other => return Err(CuaReplError::UnknownSurface(other.to_string())),
        };
        if !surfaces.contains(&surface) {
            surfaces.push(surface);
        }
    }

    Ok(surfaces)
}

pub fn create_launch_environment(
    env: &HashMap<String, String>,
    platform: Platform,
) -> Result<HashMap<String, String>, CuaReplError> {
    let enabled_surfaces = parse_enabled_surfaces(env)?;
    let has_browser = enabled_surfaces.contains(&Surface::Browser);
    let has_computer = enabled_surfaces.contains(&Surface::Computer);

    let mut description_parts = Vec::with_capacity(6);
    description_parts.push(platform.description_md().trim_end().to_string());

    let browser_section = if has_browser {
        match env.get(ENV_BROWSER_ENV).map(String::as_str) {
            Some("cloud") => [
                instructions::BROWSER_CLOUD_PREFERENCE_MD.trim_end(),
                platform.browser_cloud_guidance_md().trim_end(),
                instructions::TAB_CLEANUP_CLOUD_MD.trim_end(),
            ]
            .join("\n\n"),
            Some("orbit") => [
                instructions::BROWSER_ORBIT_PREFERENCE_MD.trim_end(),
                platform.browser_cloud_guidance_md().trim_end(),
                instructions::TAB_CLEANUP_CLOUD_MD.trim_end(),
            ]
            .join("\n\n"),
            _ => platform.browser_md().trim_end().to_string(),
        }
    } else {
        instructions::BROWSER_DISABLED_MD.trim_end().to_string()
    };
    description_parts.push(browser_section);

    let computer_section = if has_computer {
        platform.computer_md().trim_end().to_string()
    } else {
        instructions::COMPUTER_DISABLED_MD.trim_end().to_string()
    };
    description_parts.push(computer_section);

    description_parts.push(platform.output_md().trim_end().to_string());

    let audio_enabled = has_computer
        && env.get(ENV_SKY_ENABLE_AUDIO).map(String::as_str) == Some("1")
        && env.get(ENV_NODE_REPL_ENABLE_AUDIO).map(String::as_str) == Some("1");
    if audio_enabled {
        description_parts.push(instructions::AUDIO_MD.trim_end().to_string());
    }

    if !enabled_surfaces.is_empty() {
        description_parts.push(instructions::TASK_COMPLETION_MD.trim_end().to_string());
    }

    let tool_overrides = ToolOverrides {
        server_instructions: instructions::SERVER_MD.trim_end().to_string(),
        tools: ToolsOverrides {
            js: JsToolOverride {
                description: description_parts.join("\n\n"),
                field_descriptions: JsFieldDescriptions {
                    code: instructions::CODE_MD.trim_end().to_string(),
                    title: instructions::TITLE_MD.trim_end().to_string(),
                },
            },
            js_reset: JsResetToolOverride {
                description: instructions::RESET_MD.trim_end().to_string(),
            },
        },
    };

    let mut launch_env = env.clone();

    let normalized_surfaces = enabled_surfaces
        .iter()
        .map(|surface| surface.as_str())
        .collect::<Vec<_>>()
        .join(",");
    launch_env.insert(ENV_ENABLED_SURFACES.to_string(), normalized_surfaces);

    let untrusted_allowlist = match env
        .get(ENV_UNTRUSTED_ENV_ALLOWLIST)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
    {
        Some(existing) => format!("{existing},{UNTRUSTED_ENV_ALLOWLIST_APPEND}"),
        None => UNTRUSTED_ENV_ALLOWLIST_APPEND.to_string(),
    };
    launch_env.insert(ENV_UNTRUSTED_ENV_ALLOWLIST.to_string(), untrusted_allowlist);

    if !env.contains_key(ENV_TRUSTED_SERVICES) {
        let mut trusted_services = serde_json::Map::new();
        if has_browser {
            trusted_services.insert(
                "browser".to_string(),
                serde_json::Value::String(BROWSER_SERVICE_SPEC.to_string()),
            );
        }
        if has_computer {
            trusted_services.insert(
                "sky".to_string(),
                serde_json::Value::String(SKY_SERVICE_SPEC.to_string()),
            );
        }
        let serialized_services =
            serde_json::to_string(&serde_json::Value::Object(trusted_services))?;
        launch_env.insert(ENV_TRUSTED_SERVICES.to_string(), serialized_services);
    }

    if !env.contains_key(ENV_JS_BANNER) {
        launch_env.insert(
            ENV_JS_BANNER.to_string(),
            instructions::BANNER_JS.to_string(),
        );
    }

    launch_env.insert(
        ENV_TOOL_OVERRIDES.to_string(),
        serde_json::to_string(&tool_overrides)?,
    );

    Ok(launch_env)
}

pub fn resolve_node_repl_path(env: &HashMap<String, String>) -> Result<PathBuf, CuaReplError> {
    let current_exe = std::env::current_exe().ok();
    resolve_node_repl_path_with_exe(env, current_exe.as_deref())
}

pub fn resolve_node_repl_path_with_exe(
    env: &HashMap<String, String>,
    current_exe: Option<&Path>,
) -> Result<PathBuf, CuaReplError> {
    if let Some(raw_path) = env.get(ENV_NODE_REPL_PATH) {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return Err(CuaReplError::InvalidNodeReplPath);
        }
        let path = PathBuf::from(trimmed);
        if path.is_absolute() {
            return Ok(path);
        }
        return Err(CuaReplError::InvalidNodeReplPath);
    }

    if let Some(dir) = current_exe.and_then(Path::parent) {
        let candidate = dir.join(sibling_node_repl_name());
        if candidate.is_absolute() && is_executable_file(&candidate) {
            return Ok(candidate);
        }
    }

    Err(CuaReplError::InvalidNodeReplPath)
}

const fn sibling_node_repl_name() -> &'static str {
    if cfg!(windows) {
        "node_repl.exe"
    } else {
        "node_repl"
    }
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    fn parse_overrides(launch_env: &HashMap<String, String>) -> ToolOverrides {
        let raw = launch_env
            .get(ENV_TOOL_OVERRIDES)
            .expect("NODE_REPL_TOOL_OVERRIDES should be present");
        serde_json::from_str(raw).expect("NODE_REPL_TOOL_OVERRIDES should be valid JSON")
    }

    #[test]
    fn platform_from_str_maps_known_values_and_rejects_unknown() {
        assert_eq!(Platform::from_str("linux").unwrap(), Platform::Linux);
        assert_eq!(Platform::from_str("darwin").unwrap(), Platform::Macos);
        assert_eq!(Platform::from_str("macos").unwrap(), Platform::Macos);
        assert_eq!(Platform::from_str("win32").unwrap(), Platform::Windows);
        assert_eq!(Platform::from_str("windows").unwrap(), Platform::Windows);

        let err = Platform::from_str("freebsd").unwrap_err();
        assert_eq!(err.to_string(), "unsupported cua_repl platform=freebsd");

        let empty_err = Platform::from_str("").unwrap_err();
        assert_eq!(empty_err.to_string(), "unsupported cua_repl platform=");
    }

    #[test]
    fn missing_enabled_surfaces_returns_exact_error() {
        let env = HashMap::new();
        let err = create_launch_environment(&env, Platform::Linux).unwrap_err();
        assert_eq!(err.to_string(), "CUA_REPL_ENABLED_SURFACES is required");
    }

    #[test]
    fn unknown_surface_returns_exact_error() {
        let env = env_with(&[(ENV_ENABLED_SURFACES, "browser, mobile")]);
        let err = create_launch_environment(&env, Platform::Linux).unwrap_err();
        assert_eq!(
            err.to_string(),
            "unknown CUA_REPL_ENABLED_SURFACES surface=mobile"
        );
    }

    #[test]
    fn enabled_surfaces_are_trimmed_deduplicated_and_ordered() {
        let env = env_with(&[(
            ENV_ENABLED_SURFACES,
            " computer , , browser , computer , browser ",
        )]);
        let launch_env = create_launch_environment(&env, Platform::Linux).unwrap();
        assert_eq!(
            launch_env.get(ENV_ENABLED_SURFACES).map(String::as_str),
            Some("computer,browser")
        );
    }

    #[test]
    fn empty_enabled_surfaces_disables_both_and_omits_audio_and_task_completion() {
        let env = env_with(&[
            (ENV_ENABLED_SURFACES, " , "),
            (ENV_SKY_ENABLE_AUDIO, "1"),
            (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
        ]);
        let launch_env = create_launch_environment(&env, Platform::Linux).unwrap();

        assert_eq!(
            launch_env.get(ENV_ENABLED_SURFACES).map(String::as_str),
            Some("")
        );
        assert_eq!(
            launch_env.get(ENV_TRUSTED_SERVICES).map(String::as_str),
            Some("{}")
        );

        let overrides = parse_overrides(&launch_env);
        let expected_description = [
            instructions::linux::DESCRIPTION_MD.trim_end(),
            instructions::BROWSER_DISABLED_MD.trim_end(),
            instructions::COMPUTER_DISABLED_MD.trim_end(),
            instructions::linux::OUTPUT_MD.trim_end(),
        ]
        .join("\n\n");
        assert_eq!(overrides.tools.js.description, expected_description);
        assert!(!overrides
            .tools
            .js
            .description
            .contains(instructions::AUDIO_MD.trim_end()));
        assert!(!overrides
            .tools
            .js
            .description
            .contains(instructions::TASK_COMPLETION_MD.trim_end()));
    }

    #[test]
    fn all_30_embedded_instruction_assets_are_present() {
        let all_assets = [
            instructions::BANNER_JS,
            instructions::SERVER_MD,
            instructions::CODE_MD,
            instructions::TITLE_MD,
            instructions::RESET_MD,
            instructions::AUDIO_MD,
            instructions::BROWSER_CLOUD_PREFERENCE_MD,
            instructions::BROWSER_ORBIT_PREFERENCE_MD,
            instructions::BROWSER_DISABLED_MD,
            instructions::COMPUTER_DISABLED_MD,
            instructions::TAB_CLEANUP_CLOUD_MD,
            instructions::TASK_COMPLETION_MD,
            instructions::linux::DESCRIPTION_MD,
            instructions::linux::BROWSER_MD,
            instructions::linux::BROWSER_CLOUD_MD,
            instructions::linux::BROWSER_CLOUD_GUIDANCE_MD,
            instructions::linux::COMPUTER_MD,
            instructions::linux::OUTPUT_MD,
            instructions::macos::DESCRIPTION_MD,
            instructions::macos::BROWSER_MD,
            instructions::macos::BROWSER_CLOUD_MD,
            instructions::macos::BROWSER_CLOUD_GUIDANCE_MD,
            instructions::macos::COMPUTER_MD,
            instructions::macos::OUTPUT_MD,
            instructions::windows::DESCRIPTION_MD,
            instructions::windows::BROWSER_MD,
            instructions::windows::BROWSER_CLOUD_MD,
            instructions::windows::BROWSER_CLOUD_GUIDANCE_MD,
            instructions::windows::COMPUTER_MD,
            instructions::windows::OUTPUT_MD,
        ];
        assert_eq!(all_assets.len(), 30);
        for asset in all_assets {
            assert!(!asset.trim().is_empty());
        }
        assert_eq!(
            Platform::Linux.browser_cloud_md(),
            instructions::linux::BROWSER_CLOUD_MD
        );
        assert_eq!(
            Platform::Macos.browser_cloud_md(),
            instructions::macos::BROWSER_CLOUD_MD
        );
        assert_eq!(
            Platform::Windows.browser_cloud_md(),
            instructions::windows::BROWSER_CLOUD_MD
        );
    }

    #[test]
    fn browser_only_supports_default_cloud_and_orbit_modes() {
        let default_env = env_with(&[(ENV_ENABLED_SURFACES, "browser")]);
        let default_launch = create_launch_environment(&default_env, Platform::Macos).unwrap();
        let default_overrides = parse_overrides(&default_launch);
        let expected_default = [
            instructions::macos::DESCRIPTION_MD.trim_end(),
            instructions::macos::BROWSER_MD.trim_end(),
            instructions::COMPUTER_DISABLED_MD.trim_end(),
            instructions::macos::OUTPUT_MD.trim_end(),
            instructions::TASK_COMPLETION_MD.trim_end(),
        ]
        .join("\n\n");
        assert_eq!(default_overrides.tools.js.description, expected_default);
        assert_eq!(
            default_launch
                .get(ENV_TRUSTED_SERVICES)
                .map(String::as_str),
            Some(r#"{"browser":"@oai/browser-desktop/service"}"#)
        );

        let cloud_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_BROWSER_ENV, "cloud"),
        ]);
        let cloud_launch = create_launch_environment(&cloud_env, Platform::Macos).unwrap();
        let cloud_overrides = parse_overrides(&cloud_launch);
        let expected_cloud = [
            instructions::macos::DESCRIPTION_MD.trim_end(),
            instructions::BROWSER_CLOUD_PREFERENCE_MD.trim_end(),
            instructions::macos::BROWSER_CLOUD_GUIDANCE_MD.trim_end(),
            instructions::TAB_CLEANUP_CLOUD_MD.trim_end(),
            instructions::COMPUTER_DISABLED_MD.trim_end(),
            instructions::macos::OUTPUT_MD.trim_end(),
            instructions::TASK_COMPLETION_MD.trim_end(),
        ]
        .join("\n\n");
        assert_eq!(cloud_overrides.tools.js.description, expected_cloud);
        // browser-cloud-guidance.md (not bare browser-cloud.md) is assembled for cloud/orbit modes
        assert!(cloud_overrides
            .tools
            .js
            .description
            .contains("Use Browser ONLY for direct interaction"));
        assert!(!instructions::macos::BROWSER_CLOUD_MD
            .contains("Use Browser ONLY for direct interaction"));

        let orbit_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_BROWSER_ENV, "orbit"),
        ]);
        let orbit_launch = create_launch_environment(&orbit_env, Platform::Macos).unwrap();
        let orbit_overrides = parse_overrides(&orbit_launch);
        let expected_orbit = [
            instructions::macos::DESCRIPTION_MD.trim_end(),
            instructions::BROWSER_ORBIT_PREFERENCE_MD.trim_end(),
            instructions::macos::BROWSER_CLOUD_GUIDANCE_MD.trim_end(),
            instructions::TAB_CLEANUP_CLOUD_MD.trim_end(),
            instructions::COMPUTER_DISABLED_MD.trim_end(),
            instructions::macos::OUTPUT_MD.trim_end(),
            instructions::TASK_COMPLETION_MD.trim_end(),
        ]
        .join("\n\n");
        assert_eq!(orbit_overrides.tools.js.description, expected_orbit);

        let local_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_BROWSER_ENV, "local"),
        ]);
        let local_launch = create_launch_environment(&local_env, Platform::Macos).unwrap();
        let local_overrides = parse_overrides(&local_launch);
        assert_eq!(local_overrides.tools.js.description, expected_default);

        // Exact string match (no trimming), matching JS `"cloud" === i || "orbit" === i`
        let padded_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_BROWSER_ENV, " cloud "),
        ]);
        let padded_launch = create_launch_environment(&padded_env, Platform::Macos).unwrap();
        let padded_overrides = parse_overrides(&padded_launch);
        assert_eq!(padded_overrides.tools.js.description, expected_default);
    }

    #[test]
    fn computer_only_uses_platform_specific_idioms() {
        let env = env_with(&[(ENV_ENABLED_SURFACES, "computer")]);

        for platform in [Platform::Linux, Platform::Macos, Platform::Windows] {
            let launch = create_launch_environment(&env, platform).unwrap();
            assert_eq!(
                launch.get(ENV_TRUSTED_SERVICES).map(String::as_str),
                Some(r#"{"sky":"@oai/sky/service"}"#)
            );

            let overrides = parse_overrides(&launch);
            let expected = [
                platform.description_md().trim_end(),
                instructions::BROWSER_DISABLED_MD.trim_end(),
                platform.computer_md().trim_end(),
                platform.output_md().trim_end(),
                instructions::TASK_COMPLETION_MD.trim_end(),
            ]
            .join("\n\n");
            assert_eq!(overrides.tools.js.description, expected);
        }

        let windows_launch = create_launch_environment(&env, Platform::Windows).unwrap();
        let windows_overrides = parse_overrides(&windows_launch);
        assert!(
            windows_overrides
                .tools
                .js
                .description
                .contains("cua.getApp({ windowId: selected.id })")
        );

        let macos_launch = create_launch_environment(&env, Platform::Macos).unwrap();
        let macos_overrides = parse_overrides(&macos_launch);
        assert!(
            macos_overrides
                .tools
                .js
                .description
                .contains(r#"cua.getApp("Example App")"#)
        );
        assert!(
            macos_overrides
                .tools
                .js
                .description
                .contains("name, bundle ID, or path")
        );
    }

    #[test]
    fn audio_is_gated_on_computer_surface_and_both_enable_flags() {
        let cases = [
            (
                env_with(&[
                    (ENV_ENABLED_SURFACES, "computer"),
                    (ENV_SKY_ENABLE_AUDIO, "1"),
                ]),
                false,
            ),
            (
                env_with(&[
                    (ENV_ENABLED_SURFACES, "computer"),
                    (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
                ]),
                false,
            ),
            (
                env_with(&[
                    (ENV_ENABLED_SURFACES, "browser"),
                    (ENV_SKY_ENABLE_AUDIO, "1"),
                    (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
                ]),
                false,
            ),
            (
                env_with(&[
                    (ENV_ENABLED_SURFACES, "computer"),
                    (ENV_SKY_ENABLE_AUDIO, "true"),
                    (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
                ]),
                false,
            ),
            (
                env_with(&[
                    (ENV_ENABLED_SURFACES, "computer"),
                    (ENV_SKY_ENABLE_AUDIO, "1"),
                    (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
                ]),
                true,
            ),
        ];

        for (env, should_include_audio) in cases {
            let launch = create_launch_environment(&env, Platform::Linux).unwrap();
            let overrides = parse_overrides(&launch);
            assert_eq!(
                overrides
                    .tools
                    .js
                    .description
                    .contains(instructions::AUDIO_MD.trim_end()),
                should_include_audio
            );
        }

        let enabled_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser,computer"),
            (ENV_SKY_ENABLE_AUDIO, "1"),
            (ENV_NODE_REPL_ENABLE_AUDIO, "1"),
        ]);
        let launch = create_launch_environment(&enabled_env, Platform::Linux).unwrap();
        let overrides = parse_overrides(&launch);
        let expected = [
            instructions::linux::DESCRIPTION_MD.trim_end(),
            instructions::linux::BROWSER_MD.trim_end(),
            instructions::linux::COMPUTER_MD.trim_end(),
            instructions::linux::OUTPUT_MD.trim_end(),
            instructions::AUDIO_MD.trim_end(),
            instructions::TASK_COMPLETION_MD.trim_end(),
        ]
        .join("\n\n");
        assert_eq!(overrides.tools.js.description, expected);
    }

    #[test]
    fn preserves_existing_overrides_and_synthesizes_defaults() {
        let default_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser,computer"),
            ("PATH", "/usr/bin"),
        ]);
        let default_launch = create_launch_environment(&default_env, Platform::Linux).unwrap();
        assert_eq!(default_launch.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(
            default_launch
                .get(ENV_UNTRUSTED_ENV_ALLOWLIST)
                .map(String::as_str),
            Some("CUA_REPL_ENABLED_SURFACES,CUA_REPL_BROWSER_ENV")
        );
        assert_eq!(
            default_launch
                .get(ENV_TRUSTED_SERVICES)
                .map(String::as_str),
            Some(r#"{"browser":"@oai/browser-desktop/service","sky":"@oai/sky/service"}"#)
        );
        assert_eq!(
            default_launch.get(ENV_JS_BANNER).map(String::as_str),
            Some("await import(\"@oai/cua/tinyskyAlt\");\n")
        );

        let custom_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser,computer"),
            (ENV_UNTRUSTED_ENV_ALLOWLIST, "FOO,BAR"),
            (ENV_TRUSTED_SERVICES, r#"{"custom":"@acme/custom"}"#),
            (ENV_JS_BANNER, ""),
        ]);
        let custom_launch = create_launch_environment(&custom_env, Platform::Linux).unwrap();
        assert_eq!(
            custom_launch
                .get(ENV_UNTRUSTED_ENV_ALLOWLIST)
                .map(String::as_str),
            Some("FOO,BAR,CUA_REPL_ENABLED_SURFACES,CUA_REPL_BROWSER_ENV")
        );
        assert_eq!(
            custom_launch
                .get(ENV_TRUSTED_SERVICES)
                .map(String::as_str),
            Some(r#"{"custom":"@acme/custom"}"#)
        );
        assert_eq!(custom_launch.get(ENV_JS_BANNER).map(String::as_str), Some(""));

        let empty_allowlist_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_UNTRUSTED_ENV_ALLOWLIST, ""),
            (ENV_JS_BANNER, "console.log('custom');\n"),
        ]);
        let empty_allowlist_launch =
            create_launch_environment(&empty_allowlist_env, Platform::Linux).unwrap();
        assert_eq!(
            empty_allowlist_launch
                .get(ENV_UNTRUSTED_ENV_ALLOWLIST)
                .map(String::as_str),
            Some("CUA_REPL_ENABLED_SURFACES,CUA_REPL_BROWSER_ENV")
        );
        assert_eq!(
            empty_allowlist_launch.get(ENV_JS_BANNER).map(String::as_str),
            Some("console.log('custom');\n")
        );

        // Whitespace-only allowlist is truthy in JS `.filter(Boolean).join(",")`
        let whitespace_allowlist_env = env_with(&[
            (ENV_ENABLED_SURFACES, "browser"),
            (ENV_UNTRUSTED_ENV_ALLOWLIST, "   "),
        ]);
        let whitespace_allowlist_launch =
            create_launch_environment(&whitespace_allowlist_env, Platform::Linux).unwrap();
        assert_eq!(
            whitespace_allowlist_launch
                .get(ENV_UNTRUSTED_ENV_ALLOWLIST)
                .map(String::as_str),
            Some("   ,CUA_REPL_ENABLED_SURFACES,CUA_REPL_BROWSER_ENV")
        );
    }

    #[test]
    fn tool_overrides_json_matches_expected_schema() {
        let env = env_with(&[(ENV_ENABLED_SURFACES, "browser")]);
        let launch = create_launch_environment(&env, Platform::Windows).unwrap();
        let raw = launch.get(ENV_TOOL_OVERRIDES).unwrap();
        let value: serde_json::Value = serde_json::from_str(raw).unwrap();

        assert_eq!(
            value["server_instructions"].as_str(),
            Some(instructions::SERVER_MD.trim_end())
        );
        assert_eq!(
            value["tools"]["js"]["field_descriptions"]["code"].as_str(),
            Some(instructions::CODE_MD.trim_end())
        );
        assert_eq!(
            value["tools"]["js"]["field_descriptions"]["title"].as_str(),
            Some(instructions::TITLE_MD.trim_end())
        );
        assert_eq!(
            value["tools"]["js_reset"]["description"].as_str(),
            Some(instructions::RESET_MD.trim_end())
        );
        assert!(value["tools"]["js"]["description"].is_string());
    }

    #[test]
    fn resolve_node_repl_path_validates_explicit_and_sibling_paths() {
        let explicit_abs = if cfg!(windows) {
            r" C:\tools\node_repl.exe "
        } else {
            " /usr/local/bin/node_repl "
        };
        let expected_abs = PathBuf::from(explicit_abs.trim());
        let env = env_with(&[(ENV_NODE_REPL_PATH, explicit_abs)]);
        assert_eq!(
            resolve_node_repl_path_with_exe(&env, None).unwrap(),
            expected_abs
        );

        for invalid in ["", "   ", "node_repl", "./node_repl"] {
            let env = env_with(&[(ENV_NODE_REPL_PATH, invalid)]);
            let err = resolve_node_repl_path_with_exe(&env, None).unwrap_err();
            assert_eq!(
                err.to_string(),
                "CUA_REPL_NODE_REPL_PATH must name an absolute executable"
            );
        }

        let unique_dir = std::env::temp_dir().join(format!(
            "cua_repl_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&unique_dir).unwrap();

        let fake_exe = unique_dir.join("cua_repl");
        let empty_env = HashMap::new();
        let missing_err =
            resolve_node_repl_path_with_exe(&empty_env, Some(&fake_exe)).unwrap_err();
        assert_eq!(
            missing_err.to_string(),
            "CUA_REPL_NODE_REPL_PATH must name an absolute executable"
        );

        let sibling = unique_dir.join(sibling_node_repl_name());
        std::fs::write(&sibling, b"#!/bin/sh\n").unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o644)).unwrap();
            let non_exec_err =
                resolve_node_repl_path_with_exe(&empty_env, Some(&fake_exe)).unwrap_err();
            assert_eq!(
                non_exec_err.to_string(),
                "CUA_REPL_NODE_REPL_PATH must name an absolute executable"
            );
            std::fs::set_permissions(&sibling, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        let resolved = resolve_node_repl_path_with_exe(&empty_env, Some(&fake_exe)).unwrap();
        assert_eq!(resolved, sibling);

        let _ = std::fs::remove_dir_all(&unique_dir);
    }
}
