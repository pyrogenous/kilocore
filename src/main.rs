mod config;
mod console;
mod data;
mod entities;
mod http;
mod inventory;
mod login;
mod mechanics;
mod net;
mod play;
mod players;
mod server;
mod status;
mod text;
mod update;
mod world;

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

    update::cleanup_previous();
    let result = match parse_args() {
        Command::Serve(config_path) => start(config_path, started),
        Command::Update(opts) => update::run(opts).map_err(|e| e.to_string().into()),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e}");
            std::process::ExitCode::FAILURE
        }
    }
}

const USAGE: &str = "\
usage: kilocore [--config <path>]             run the server (default config: server.toml)
       kilocore update [--check] [--yes] [--pre]
                                              install the latest release after asking;
                                              --check only reports, --yes skips the question,
                                              --pre includes pre-releases
       kilocore --version
log level: KILOCORE_LOG=debug";

enum Command {
    Serve(PathBuf),
    Update(update::Options),
}

fn parse_args() -> Command {
    let mut args = std::env::args().skip(1).peekable();
    if args.peek().map(String::as_str) == Some("update") {
        args.next();
        let mut opts = update::Options {
            yes: false,
            check_only: false,
            prereleases: false,
        };
        for a in args {
            match a.as_str() {
                "--check" => opts.check_only = true,
                "-y" | "--yes" => opts.yes = true,
                "--pre" => opts.prereleases = true,
                other => usage_error(other),
            }
        }
        return Command::Update(opts);
    }
    let mut path = PathBuf::from("server.toml");
    while let Some(a) = args.next() {
        match a.as_str() {
            "-c" | "--config" => match args.next() {
                Some(p) => path = PathBuf::from(p),
                None => usage_error("--config needs a path"),
            },
            "-V" | "--version" => {
                println!("kilocore {} ({})", update::VERSION, update::TARGET);
                std::process::exit(0);
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            other => usage_error(other),
        }
    }
    Command::Serve(path)
}

fn usage_error(arg: &str) -> ! {
    eprintln!("unknown argument: {arg}\n{USAGE}");
    std::process::exit(2);
}

fn start(config_path: PathBuf, started: Instant) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = config::Config::load_or_create(&config_path)
        .map_err(|e| format!("config {}: {e}", config_path.display()))?;

    let status = status::StatusCache::build(&cfg.status)?;
    let shared = Arc::new(server::Shared {
        status,
        login: login::LoginSettings::new(
            &cfg.login,
            &cfg.world,
            play::PlaySettings::new(&cfg.world, cfg.status.max_players),
        ),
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

    if cfg.update.check {
        update::spawn_checker(
            Duration::from_secs(cfg.update.check_interval_hours * 3600),
            cfg.update.prereleases,
        );
    }

    runtime.block_on(async move {
        let listener = TcpListener::bind(&cfg.network.bind)
            .await
            .map_err(|e| format!("bind {}: {e}", cfg.network.bind))?;
        tracing::info!(
            "kilocore v{} listening on {} ({} mode, icon: {}) - ready in {:.1} ms",
            update::VERSION,
            listener.local_addr()?,
            if shared.login.online_mode {
                "online"
            } else {
                "offline"
            },
            if shared.status.has_icon { "yes" } else { "no" },
            started.elapsed().as_secs_f64() * 1000.0
        );
        let players = shared.login.players.clone();
        tokio::spawn(players.clone().run());
        let stop = Arc::new(tokio::sync::Notify::new());
        console::spawn(players.clone(), stop.clone(), started);
        tokio::select! {
            _ = server::run(listener, shared, cfg.network.max_connections) => {}
            _ = tokio::signal::ctrl_c() => {}
            () = stop.notified() => {}
        }
        tracing::info!("shutting down");
        players.shut_down().await;
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}
