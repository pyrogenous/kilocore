mod config;
mod net;
mod server;
mod status;
mod text;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tracing_subscriber::EnvFilter;

fn main() -> std::process::ExitCode {
    let started = Instant::now();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_env("KILOCORE_LOG").unwrap_or_else(|_| "info".into()))
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let config_path = parse_args();
    match start(config_path, started) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `kilocore [--config <path>]` (default `server.toml` in the working directory).
fn parse_args() -> PathBuf {
    let mut args = std::env::args().skip(1);
    let mut path = PathBuf::from("server.toml");
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--config" => {
                if let Some(p) = args.next() {
                    path = PathBuf::from(p);
                }
            }
            "-h" | "--help" => {
                println!("usage: kilocore [--config <path>]   (log level: KILOCORE_LOG=debug)");
                std::process::exit(0);
            }
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    path
}

fn start(config_path: PathBuf, started: Instant) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = config::Config::load_or_create(&config_path)
        .map_err(|e| format!("config {}: {e}", config_path.display()))?;

    let status = status::StatusCache::build(&cfg.status)?;
    let reason = text::to_component(&cfg.login.disconnect_message).to_string();
    let shared = Arc::new(server::Shared {
        status,
        login_disconnect: net::packets::login_disconnect(&reason),
        timeout: Duration::from_millis(cfg.network.handshake_timeout_ms),
    });

    let runtime = match cfg.network.worker_threads {
        1 => tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?,
        n => {
            let mut b = tokio::runtime::Builder::new_multi_thread();
            if n > 0 {
                b.worker_threads(n);
            }
            b.enable_all().build()?
        }
    };

    runtime.block_on(async move {
        let listener = TcpListener::bind(&cfg.network.bind)
            .await
            .map_err(|e| format!("bind {}: {e}", cfg.network.bind))?;
        tracing::info!(
            "listening on {} (icon: {}) - ready in {:.1} ms",
            listener.local_addr()?,
            if shared.status.has_icon { "yes" } else { "no" },
            started.elapsed().as_secs_f64() * 1000.0
        );
        tokio::select! {
            _ = server::run(listener, shared, cfg.network.max_connections) => {}
            _ = tokio::signal::ctrl_c() => tracing::info!("shutting down"),
        }
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}
