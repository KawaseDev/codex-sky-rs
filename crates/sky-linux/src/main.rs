use std::io::{self, IsTerminal, Read};
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};
use serde_json::Value;
use sky_linux::clipboard::run_clipboard_owner;
use sky_linux::server::{dispatch_command, format_error, run_ndjson_server};
use sky_linux::{ClientConfig, ClientMode, connect_client};

#[derive(Debug, Parser)]
#[command(name = "sky_linux", version, about = "Linux desktop automation daemon and CLI")]
struct Cli {
    /// Desktop backend client to use
    #[arg(
        long = "client",
        env = "OAI_SKY_LINUX_CLIENT",
        value_enum,
        default_value_t = ClientMode::X11FullDesktop
    )]
    client: ClientMode,

    /// Operation timeout in milliseconds
    #[arg(long = "timeout-ms", default_value_t = 30_000)]
    timeout_ms: u64,

    /// Optional cursor overlay size in pixels for screenshots (0 disables overlay)
    #[arg(long = "mouse-size-px", default_value_t = 0)]
    mouse_size_px: u32,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Default, Args)]
struct JsonInputArg {
    /// JSON input payload (or pipe via stdin; defaults to `{}`)
    #[arg(value_name = "JSON")]
    json: Option<String>,

    /// Explicit JSON input payload flag
    #[arg(long = "input", value_name = "JSON", conflicts_with = "json")]
    input_flag: Option<String>,
}

impl JsonInputArg {
    fn load_json(&self) -> Result<Value> {
        if let Some(raw) = self.input_flag.as_deref().or(self.json.as_deref()) {
            return serde_json::from_str(raw).context("failed to parse JSON input argument");
        }
        let stdin = io::stdin();
        if !stdin.is_terminal() {
            let mut buf = String::new();
            stdin.lock().read_to_string(&mut buf)?;
            let trimmed = buf.trim();
            if !trimmed.is_empty() {
                return serde_json::from_str(trimmed).context("failed to parse JSON from stdin");
            }
        }
        Ok(Value::Object(serde_json::Map::new()))
    }
}

#[derive(Debug, Subcommand)]
enum Commands {
    #[command(name = "perform_secondary_action")]
    PerformSecondaryAction(JsonInputArg),

    #[command(name = "click")]
    Click(JsonInputArg),

    #[command(name = "clipboard_read")]
    ClipboardRead(JsonInputArg),

    #[command(name = "clipboard_release")]
    ClipboardRelease(JsonInputArg),

    #[command(name = "clipboard_write")]
    ClipboardWrite(JsonInputArg),

    #[command(name = "drag")]
    Drag(JsonInputArg),

    #[command(name = "drag_handle")]
    DragHandle(JsonInputArg),

    #[command(name = "activate_window")]
    ActivateWindow(JsonInputArg),

    #[command(name = "get_screenshot")]
    GetScreenshot(JsonInputArg),

    #[command(name = "list_apps")]
    ListApps(JsonInputArg),

    #[command(name = "list_windows")]
    ListWindows(JsonInputArg),

    #[command(name = "move")]
    Move(JsonInputArg),

    #[command(name = "move_relative")]
    MoveRelative(JsonInputArg),

    #[command(name = "press_key")]
    PressKey(JsonInputArg),

    #[command(name = "key_down")]
    KeyDown(JsonInputArg),

    #[command(name = "key_up")]
    KeyUp(JsonInputArg),

    #[command(name = "scroll")]
    Scroll(JsonInputArg),

    #[command(name = "server")]
    Server,

    #[command(name = "type_characters")]
    TypeCharacters(JsonInputArg),

    #[command(name = "type_text")]
    TypeText(JsonInputArg),

    #[command(name = "launch_app")]
    LaunchApp(JsonInputArg),

    #[command(name = "get_window_state")]
    GetWindowState(JsonInputArg),

    #[command(name = "clipboard_owner", hide = true)]
    ClipboardOwner,
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if matches!(cli.command, Commands::ClipboardOwner) {
        return run_clipboard_owner();
    }

    // One-shot restrictions matching `sky_linux_x64`
    match &cli.command {
        Commands::KeyDown(_) | Commands::KeyUp(_) => {
            bail!("key_down and key_up require sky_linux server");
        }
        Commands::ClipboardRead(_)
        | Commands::ClipboardWrite(_)
        | Commands::ClipboardRelease(_) => {
            bail!("clipboard_read, clipboard_write, and clipboard_release require sky_linux server");
        }
        _ => {}
    }

    let config = ClientConfig {
        timeout: Duration::from_millis(cli.timeout_ms),
        mouse_size_px: cli.mouse_size_px,
    };

    if matches!(cli.command, Commands::Server) {
        let mut client = connect_client(cli.client, config)?;
        let stdin = io::stdin();
        let stdout = io::stdout();
        return run_ndjson_server(client.as_mut(), stdin.lock(), stdout.lock());
    }

    let (cmd_name, arg) = match &cli.command {
        Commands::PerformSecondaryAction(a) => ("perform_secondary_action", a),
        Commands::Click(a) => ("click", a),
        Commands::Drag(a) => ("drag", a),
        Commands::DragHandle(a) => ("drag_handle", a),
        Commands::ActivateWindow(a) => ("activate_window", a),
        Commands::GetScreenshot(a) => ("get_screenshot", a),
        Commands::ListApps(a) => ("list_apps", a),
        Commands::ListWindows(a) => ("list_windows", a),
        Commands::Move(a) => ("move", a),
        Commands::MoveRelative(a) => ("move_relative", a),
        Commands::PressKey(a) => ("press_key", a),
        Commands::Scroll(a) => ("scroll", a),
        Commands::TypeCharacters(a) => ("type_characters", a),
        Commands::TypeText(a) => ("type_text", a),
        Commands::LaunchApp(a) => ("launch_app", a),
        Commands::GetWindowState(a) => ("get_window_state", a),
        Commands::Server
        | Commands::ClipboardOwner
        | Commands::KeyDown(_)
        | Commands::KeyUp(_)
        | Commands::ClipboardRead(_)
        | Commands::ClipboardWrite(_)
        | Commands::ClipboardRelease(_) => unreachable!(),
    };

    let input = arg.load_json()?;
    let mut client = connect_client(cli.client, config)?;
    let output = dispatch_command(client.as_mut(), cmd_name, input)?;
    println!("{}", serde_json::to_string(&output)?);
    Ok(())
}

/// Hydrates desktop session environment variables when spawned from a stripped GUI MCP host.
fn hydrate_desktop_env() {
    #[cfg(unix)]
    {
        let uid = std::fs::metadata("/proc/self")
            .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
            .unwrap_or(1000);
        let runtime_dir = std::env::var("XDG_RUNTIME_DIR")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .unwrap_or_else(|| {
                let candidate = format!("/run/user/{uid}");
                if std::path::Path::new(&candidate).is_dir() {
                    // SAFETY: Called once at the very start of main() before spawning any threads.
                    unsafe { std::env::set_var("XDG_RUNTIME_DIR", &candidate) };
                }
                candidate
            });

        if std::env::var("WAYLAND_DISPLAY")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
        {
            if let Ok(entries) = std::fs::read_dir(&runtime_dir) {
                let mut candidates: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if name.starts_with("wayland-") && !name.ends_with(".lock") {
                            Some(name)
                        } else {
                            None
                        }
                    })
                    .collect();
                candidates.sort();
                if let Some(first) = candidates.first() {
                    // SAFETY: Called once at start of main() before spawning any threads.
                    unsafe { std::env::set_var("WAYLAND_DISPLAY", first) };
                }
            }
        }

        if std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
        {
            let hypr_dir = std::path::Path::new(&runtime_dir).join("hypr");
            if let Ok(entries) = std::fs::read_dir(&hypr_dir) {
                let mut sigs: Vec<String> = entries
                    .flatten()
                    .filter(|e| e.path().join(".socket.sock").exists())
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                sigs.sort();
                if let Some(sig) = sigs.last() {
                    // SAFETY: Called once at start of main() before spawning any threads.
                    unsafe { std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", sig) };
                }
            }
        }

        if std::env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
        {
            let bus_path = std::path::Path::new(&runtime_dir).join("bus");
            if bus_path.exists() {
                let addr = format!("unix:path={}", bus_path.display());
                // SAFETY: Called once at start of main() before spawning any threads.
                unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", addr) };
            }
        }

        if std::env::var("DISPLAY")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .is_none()
        {
            if let Ok(entries) = std::fs::read_dir("/tmp/.X11-unix") {
                let mut displays: Vec<u32> = entries
                    .flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        name.strip_prefix('X').and_then(|n| n.parse::<u32>().ok())
                    })
                    .collect();
                displays.sort();
                if let Some(n) = displays.first() {
                    // SAFETY: Called once at start of main() before spawning any threads.
                    unsafe { std::env::set_var("DISPLAY", format!(":{n}")) };
                }
            }
        }
    }
}

fn main() -> ExitCode {
    hydrate_desktop_env();
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("Error {}", format_error(&err));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_parses_defaults_and_all_subcommands() {
        let parsed = Cli::try_parse_from(["sky_linux", "server"]).unwrap();
        assert_eq!(parsed.client, ClientMode::X11FullDesktop);
        assert_eq!(parsed.timeout_ms, 30_000);
        assert_eq!(parsed.mouse_size_px, 0);

        let all_cmds = [
            "perform_secondary_action",
            "click",
            "clipboard_read",
            "clipboard_release",
            "clipboard_write",
            "drag",
            "drag_handle",
            "activate_window",
            "get_screenshot",
            "list_apps",
            "list_windows",
            "move",
            "move_relative",
            "press_key",
            "key_down",
            "key_up",
            "scroll",
            "server",
            "type_characters",
            "type_text",
            "launch_app",
            "get_window_state",
            "clipboard_owner",
        ];
        for cmd in all_cmds {
            let res = Cli::try_parse_from([
                "sky_linux",
                "--client",
                "auto",
                "--timeout-ms",
                "5000",
                "--mouse-size-px",
                "24",
                cmd,
            ]);
            assert!(res.is_ok(), "failed to parse subcommand {cmd}: {res:?}");
        }
    }
}
