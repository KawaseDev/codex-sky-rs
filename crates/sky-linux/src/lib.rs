pub mod accessibility;
pub mod apps;
pub mod clipboard;
pub mod dbus;
pub mod keys;
pub mod move_path;
pub mod screenshot;
pub mod server;
pub mod virtual_cursor;
pub mod wayland_client;
pub mod wayland_cursor;
pub mod x11_client;

use std::time::Duration;

use anyhow::Result;
use clap::ValueEnum;
use sky_protocol::{
    ActivateWindowInput, ClickInput, ClipboardHandle, ClipboardReadInput, ClipboardReleaseInput,
    ClipboardWriteInput, DragHandleInput, DragInput, GetScreenshotInput, GetWindowStateInput,
    KeyDownInput, KeyUpInput, LaunchAppInput, ListAppsApp, MoveInput, MoveRelativeInput,
    PerformSecondaryActionInput, PressKeyInput, ScreenshotRef, ScrollInput, TypeCharactersInput,
    TypeTextInput, Window, WindowStateRaw,
};

/// Backend client selection for `--client`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ClientMode {
    #[value(name = "x11-full-desktop")]
    X11FullDesktop,
    #[value(name = "wayland")]
    Wayland,
    #[value(name = "auto")]
    Auto,
}

/// Shared configuration passed to desktop backends.
#[derive(Debug, Clone, Copy)]
pub struct ClientConfig {
    pub timeout: Duration,
    pub mouse_size_px: u32,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(30_000),
            mouse_size_px: 0,
        }
    }
}

/// Unified desktop backend trait implemented by both `X11FullDesktopClient` and `WaylandClient`.
pub trait DesktopClient {
    fn list_windows(&mut self) -> Result<Vec<Window>>;
    fn list_apps(&mut self) -> Result<Vec<ListAppsApp>>;
    fn launch_app(&mut self, input: LaunchAppInput) -> Result<()>;
    fn activate_window(&mut self, input: ActivateWindowInput) -> Result<()>;
    fn get_screenshot(&mut self, input: GetScreenshotInput) -> Result<ScreenshotRef>;
    fn get_window_state(&mut self, input: GetWindowStateInput) -> Result<WindowStateRaw>;
    fn perform_secondary_action(
        &mut self,
        input: PerformSecondaryActionInput,
    ) -> Result<()>;
    fn click(&mut self, input: ClickInput) -> Result<()>;
    fn move_cursor(&mut self, input: MoveInput) -> Result<()>;
    fn move_relative(&mut self, input: MoveRelativeInput) -> Result<()>;
    fn drag(&mut self, input: DragInput) -> Result<()>;
    fn drag_handle(&mut self, input: DragHandleInput) -> Result<()>;
    fn scroll(&mut self, input: ScrollInput) -> Result<()>;
    fn press_key(&mut self, input: PressKeyInput) -> Result<()>;
    fn key_down(&mut self, input: KeyDownInput) -> Result<()>;
    fn key_up(&mut self, input: KeyUpInput) -> Result<()>;
    fn type_characters(&mut self, input: TypeCharactersInput) -> Result<usize>;
    fn type_text(&mut self, input: TypeTextInput) -> Result<()>;
    fn clipboard_read(&mut self, input: ClipboardReadInput) -> Result<ClipboardHandle>;
    fn clipboard_write(&mut self, input: ClipboardWriteInput) -> Result<()>;
    fn clipboard_release(&mut self, input: ClipboardReleaseInput) -> Result<()>;

    /// Returns `true` if `err` indicates a fatal display connection/IO error requiring restart.
    fn is_connection_error(&self, err: &anyhow::Error) -> bool {
        x11_client::is_x11_connection_error(err)
    }
}

/// Construct the requested desktop client backend.
pub fn connect_client(mode: ClientMode, config: ClientConfig) -> Result<Box<dyn DesktopClient>> {
    match mode {
        ClientMode::X11FullDesktop => {
            let client = x11_client::X11FullDesktopClient::connect(config)?;
            Ok(Box::new(client))
        }
        ClientMode::Wayland => {
            let client = wayland_client::WaylandClient::connect(config)?;
            Ok(Box::new(client))
        }
        ClientMode::Auto => {
            let has_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
            let has_hyprland = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some();
            let has_display = std::env::var_os("DISPLAY").is_some();

            if has_wayland && has_hyprland {
                if let Ok(client) = wayland_client::WaylandClient::connect(config) {
                    return Ok(Box::new(client));
                }
            }
            if has_display {
                if let Ok(client) = x11_client::X11FullDesktopClient::connect(config) {
                    return Ok(Box::new(client));
                }
            }
            if has_wayland {
                let client = wayland_client::WaylandClient::connect(config)?;
                return Ok(Box::new(client));
            }
            let client = x11_client::X11FullDesktopClient::connect(config)?;
            Ok(Box::new(client))
        }
    }
}
