mod config;
mod console;
mod data;
mod entities;
mod extras;
mod http;
mod import;
mod inventory;
mod login;
mod mechanics;
mod net;
mod play;
mod players;
mod save;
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
        Command::Import { from, config } => import_world(from, config),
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
       kilocore import <folder> [--config <path>]
                                              copy a world of Minecraft 1.18 or newer into the
                                              folder that the config names
       kilocore --version
log level: KILOCORE_LOG=debug";

enum Command {
    Serve(PathBuf),
    Import { from: PathBuf, config: PathBuf },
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
    let mut from = None;
    if args.peek().map(String::as_str) == Some("import") {
        args.next();
        from = args.next_if(|a| !a.starts_with('-')).map(PathBuf::from);
        if from.is_none() {
            usage_error("import needs the folder of a world");
        }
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
    match from {
        Some(from) => Command::Import { from, config: path },
        None => Command::Serve(path),
    }
}

fn import_world(from: PathBuf, config: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let cfg = config::Config::load_or_create(&config)
        .map_err(|e| format!("config {}: {e}", config.display()))?;
    import::command(&from, &cfg.world.folder)
        .map_err(|e| format!("cannot import {}: {e}", from.display()).into())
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
        )?,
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
            () = asked_to_stop() => {}
            () = stop.notified() => {}
            () = autosave(&players, cfg.world.save_interval_minutes) => {}
        }
        tracing::info!("shutting down");
        players.shut_down().await;
        let saving = tokio::task::spawn_blocking(move || players.save());
        let saved = saving
            .await?
            .map_err(|e| format!("the world could not be saved: {e}"))?;
        tracing::info!("saved the world ({saved} changed chunks)");
        Ok::<(), Box<dyn std::error::Error>>(())
    })
}

/// Saves from time to time. Never returns.
async fn autosave(players: &Arc<players::Players>, minutes: u64) {
    let interval = Duration::from_secs(minutes.clamp(1, 24 * 60) * 60);
    loop {
        tokio::time::sleep(interval).await;
        let players = players.clone();
        match tokio::task::spawn_blocking(move || players.save()).await {
            Ok(Ok(0)) | Err(_) => {}
            Ok(Ok(n)) => tracing::info!("saved {n} changed chunks"),
            Ok(Err(e)) => tracing::error!("could not save the world, trying again later: {e}"),
        }
    }
}

/// Ctrl+C, or the system or a service manager wants the server to stop.
#[cfg(unix)]
async fn asked_to_stop() {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut hup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::hangup()),
    ) else {
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
        _ = hup.recv() => {}
    }
}

/// Ctrl+C, the window was closed, or the computer shuts down. Windows gives a few
/// seconds to finish.
#[cfg(windows)]
async fn asked_to_stop() {
    use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
    let (Ok(mut close), Ok(mut shutdown), Ok(mut stop)) =
        (ctrl_close(), ctrl_shutdown(), ctrl_break())
    else {
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = close.recv() => {}
        _ = shutdown.recv() => {}
        _ = stop.recv() => {}
    }
}
