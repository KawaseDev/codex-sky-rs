//! `sky_mac` CLI launching the `CodexComputerUseIPC-5` Unix domain socket server.

use std::path::PathBuf;
#[cfg(unix)]
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use sky_mac::{ENV_NATIVE_PIPE_PATH, SkyMacDaemonConfig, resolve_socket_path};
#[cfg(unix)]
use sky_mac::{IPC_PROTOCOL_VERSION, MockMacBackend, NativeMacBackend, SkyMacDaemon};
#[cfg(unix)]
use tokio::sync::watch;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(
    name = "sky_mac",
    version,
    about = "1:1 Rust port of macOS Codex Computer Use (SkyComputerUseService)"
)]
struct Cli {
    /// Unix socket path to listen on (defaults to SKY_CUA_SERVICE_NATIVE_PIPE_PATH or macOS Group Container path).
    #[arg(long, env = ENV_NATIVE_PIPE_PATH)]
    socket: Option<PathBuf>,

    /// Allow automating normally forbidden targets (e.g. password managers, Screen Continuity).
    #[arg(long, default_value_t = false)]
    allow_forbidden_targets: bool,

    /// Run using the cross-platform in-memory mock backend (useful for testing on Linux).
    #[arg(long, default_value_t = false)]
    mock: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();

    let socket_path = match cli.socket {
        Some(path) => path,
        None => resolve_socket_path().context("Failed resolving default macOS IPC socket path")?,
    };

    let config = SkyMacDaemonConfig {
        allow_forbidden_targets: cli.allow_forbidden_targets,
        ..SkyMacDaemonConfig::default()
    };

    #[cfg(not(unix))]
    {
        let _ = (socket_path, config, cli.mock);
        anyhow::bail!("sky_mac Unix domain socket server requires a Unix platform");
    }

    #[cfg(unix)]
    {
        let server = sky_mac::IpcServer::bind(&socket_path).with_context(|| {
            format!(
                "Failed binding {IPC_PROTOCOL_VERSION} Unix socket at '{}'",
                socket_path.display()
            )
        })?;

        tracing::info!(
            protocol = IPC_PROTOCOL_VERSION,
            socket = %server.socket_path().display(),
            allow_forbidden_targets = cli.allow_forbidden_targets,
            mock = cli.mock,
            "sky_mac daemon listening"
        );

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        tokio::spawn(async move {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("Received shutdown signal; stopping sky_mac daemon");
            let _ = shutdown_tx.send(true);
        });

        if cli.mock {
            let daemon = Arc::new(SkyMacDaemon::new(
                Arc::new(MockMacBackend::with_default_apps()),
                config,
            ));
            server.serve(daemon, shutdown_rx).await?;
        } else {
            let daemon = Arc::new(SkyMacDaemon::new(
                Arc::new(NativeMacBackend::new()),
                config,
            ));
            server.serve(daemon, shutdown_rx).await?;
        }

        Ok(())
    }
}
