use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use serde_json::Value;
use sky_core::SkyService;
use sky_protocol::SkyServiceRequest;
use tracing_subscriber::EnvFilter;

use node_repl::{
    CliArgs, McpServer, NodeReplConfig, ServiceFuture, TrustedServiceHandler,
};

struct NativeSkyServiceHandler {
    service: SkyService,
}

impl TrustedServiceHandler for NativeSkyServiceHandler {
    fn handle_rpc<'a>(
        &'a self,
        _service: &'a str,
        request: Value,
        request_meta: Option<&'a Value>,
    ) -> ServiceFuture<'a> {
        Box::pin(async move {
            let parsed: SkyServiceRequest = serde_json::from_value(request)
                .map_err(|e| format!("Invalid Sky service RPC request: {e}"))?;
            self.service
                .handle_rpc(parsed, request_meta)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    // Log exclusively to stderr so stdout remains clean for stdio JSON-RPC MCP framing.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn")),
        )
        .with_ansi(false)
        .init();

    let cli = CliArgs::parse();
    let config =
        NodeReplConfig::from_cli_and_env(cli).context("Failed to parse node_repl configuration")?;

    let use_node_sky = std::env::var("NODE_REPL_USE_NODE_SKY")
        .map(|v| v.trim() == "1")
        .unwrap_or(false);
    let wants_sky = config.trusted_services.contains_key("sky");

    let server =
        McpServer::new(config).map_err(|e| anyhow::anyhow!("Failed to initialize MCP server: {e}"))?;

    if wants_sky && !use_node_sky {
        match SkyService::from_env() {
            Ok(service) => {
                server
                    .runtime()
                    .register_trusted_service("sky", Arc::new(NativeSkyServiceHandler { service }));
            }
            Err(err) => {
                tracing::warn!(
                    "Could not initialize built-in Rust SkyService ({err}); falling back to Node trusted-worker"
                );
            }
        }
    }

    server.run_stdio().await
}
