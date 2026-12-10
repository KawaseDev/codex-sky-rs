pub mod bootstrap;
pub mod browser;
pub mod display;
pub mod error;
pub mod linux_app;
pub mod mac_app;
pub mod policy;
pub mod state;
pub mod tinysky_alt;
pub mod validation;
pub mod vision_only;
pub mod windows_app;

#[cfg(test)]
mod tests;

pub use bootstrap::BootstrapEmitter;
pub use browser::{
    BoundTab, BrowserApi, CreateBrowserTabOptions, TabMention, TabMentionSource, TabSelector,
    normalize_browser_url, parse_tab_mention,
};
pub use display::{
    BoxFuture, NodeReplHost, display_audio, display_image, display_text, display_value,
};
pub use error::CuaError;
pub use linux_app::{
    LinuxApp, LinuxClickOptions, LinuxObserveOptions, LinuxObserveResult, LinuxScrollOptions,
    LinuxSelectTextOptions, LinuxSetValueOptions, TypeCharactersResult, format_ax_tree,
};
pub use mac_app::{
    MacApp, MacClickOptions, MacObserveOptions, MacScrollOptions, MacSelectTextOptions,
    MacSetValueOptions,
};
pub use policy::{
    DEFAULT_DOT_CAPTCHA_OFF_POLICY, DEFAULT_DOT_CAPTCHA_ON_POLICY, DocTarget, DocumentationLoader,
    WindowsDocMode, dot_captcha_confirmation_policy,
};
pub use state::{
    AppStateInfo, BrowserStateInfo, BrowserTabInfo, CuaState, get_apps, get_browser_tabs,
    get_browsers, get_state, linux_apps_to_state, merge_browser_tabs,
};
pub use tinysky_alt::{EnabledSurfaces, TargetApp, TinySkyAlt, parse_enabled_surfaces};
pub use validation::{
    duration_seconds, duration_seconds_f64, one_screenshot, positive_pixels, require_plain_text,
    screenshot_bytes,
};
pub use vision_only::{TinySkyVisionOnly, encode_vision_type_text, map_vision_key};
pub use windows_app::{
    WindowsApp, WindowsClickOptions, WindowsObservation, WindowsObserveOptions,
    WindowsProtocolVersion, WindowsScrollOptions, WindowsWindowIdentity, detect_window_protocol,
    extract_window_identity, format_multi_screenshot_caption, windows_scroll_deltas,
};
