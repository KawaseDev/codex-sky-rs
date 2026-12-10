use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use sky_windows::{
    OverlayConfig, ProtocolConfig, WindowsBackend, WindowsProtocolServer, clear_interrupt_marker,
    run_ndjson_loop,
};

/// 1:1 Rust port of Windows `codex-computer-use.exe` (Window2) + `codex-computer-use-swift.exe` (Window3 & Full Desktop).
#[derive(Debug, Parser)]
#[command(name = "sky_windows", version, about)]
struct Cli {
    /// Optional parent process PID to watch so the helper exits when its parent terminates.
    #[arg(long = "parent-pid")]
    parent_pid: Option<u32>,

    /// Run in system cursor manager mode.
    #[arg(long = "system-cursor-manager", default_value_t = false)]
    system_cursor_manager: bool,

    /// Enable Full Desktop mode (also controlled by `SKY_WINDOWS_FULL_DESKTOP=1`).
    #[arg(long = "full-desktop", env = "SKY_WINDOWS_FULL_DESKTOP", default_value_t = false)]
    full_desktop: bool,

    /// Override `CODEX_HOME` directory for overlay config and interrupt markers.
    #[arg(long = "codex-home", env = "CODEX_HOME")]
    codex_home: Option<PathBuf>,

    /// Require explicit app approval unless passed via `meta["x-oai-cua-approved-app"]`.
    #[arg(long = "require-approval", default_value_t = false)]
    require_approval: bool,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Signal that the current Computer Use turn has ended and clean up turn state.
    #[command(name = "turn-ended")]
    TurnEnded {
        #[arg(long = "session-id", env = "CODEX_SESSION_ID", default_value = "default")]
        session_id: String,
        #[arg(long = "turn-id", env = "CODEX_TURN_ID", default_value = "default")]
        turn_id: String,
    },
}

fn build_backend() -> Arc<dyn WindowsBackend> {
    #[cfg(target_os = "windows")]
    {
        let native = sky_windows::windows_native::win32::Win32NativeBackend::new();
        let _ = native.install_escape_hook();
        Arc::new(native)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Arc::new(sky_windows::MockWindowsBackend::new())
    }
}

fn spawn_parent_watchdog(parent_pid: u32) {
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if !is_pid_alive(parent_pid) {
                std::process::exit(0);
            }
        }
    });
}

fn is_pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        true
    }
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    let codex_home = cli
        .codex_home
        .unwrap_or_else(OverlayConfig::default_codex_home);

    if let Some(Commands::TurnEnded {
        session_id,
        turn_id,
    }) = cli.command
    {
        let _ = clear_interrupt_marker(&codex_home, &session_id, &turn_id);
        let payload = serde_json::json!({
            "ok": true,
            "event": "turn-ended",
            "sessionId": session_id,
            "turnId": turn_id,
        });
        println!("{payload}");
        return ExitCode::SUCCESS;
    }

    if let Some(ppid) = cli.parent_pid {
        spawn_parent_watchdog(ppid);
    }

    if cli.system_cursor_manager {
        // System cursor manager stays alive until stdin closes or parent exits.
        let mut stdin = tokio::io::stdin();
        let mut sink = Vec::new();
        let _ = tokio::io::AsyncReadExt::read_to_end(&mut stdin, &mut sink).await;
        return ExitCode::SUCCESS;
    }

    let mut config = ProtocolConfig::default();
    config.codex_home = codex_home;
    if cli.full_desktop {
        config.full_desktop_enabled = true;
    }
    config.require_approval = cli.require_approval;

    let backend = build_backend();
    let mut server = WindowsProtocolServer::new(backend, config);

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    match run_ndjson_loop(&mut server, stdin, stdout).await {
        Ok(code) => ExitCode::from(code.clamp(0, 255) as u8),
        Err(err) => {
            eprintln!("sky_windows server error: {err}");
            ExitCode::FAILURE
        }
    }
}
