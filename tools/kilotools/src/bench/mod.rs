//! Benchmarks: startup time and memory, and behaviour under load, written to a PDF
//! report with the raw numbers next to it as JSON.

pub mod client;
mod load;
mod pdf;
mod players;
mod server;
mod startup;
mod stats;

use crate::builder;
use crate::sys;
use crate::task::Ctx;
use anyhow::{Context as _, Result, bail};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum What {
    /// Startup, load and players
    All,
    Startup,
    /// Server-list pings
    Load,
    /// Simulated players in the world
    Players,
}

impl What {
    pub fn name(self) -> &'static str {
        match self {
            What::All => "full",
            What::Startup => "startup",
            What::Load => "load",
            What::Players => "players",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum Mode {
    /// Full server-list ping on a fresh connection each time, as clients do
    Ping,
    /// TCP connect and close only: the raw network cost
    Tcp,
    /// Ping/pong in a loop on one connection per client: the cost without TCP setup
    Persistent,
    /// tcp, ping and persistent one after another, with a comparison page
    Compare,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Ping, Mode::Tcp, Mode::Persistent, Mode::Compare];

    pub fn name(self) -> &'static str {
        match self {
            Mode::Ping => "ping",
            Mode::Tcp => "tcp",
            Mode::Persistent => "persistent",
            Mode::Compare => "compare",
        }
    }
}

/// The world the server under test makes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum World {
    /// Whatever the server does without being told; the only choice in older releases
    Default,
    /// Natural terrain, always the same
    Noise,
    /// Flat, comparable with releases that had no other world
    Flat,
}

#[derive(Debug, Clone, clap::Args)]
pub struct Options {
    /// What to measure
    #[arg(value_enum, default_value = "all")]
    pub what: What,
    /// Measure the existing binary instead of building a release first
    #[arg(long)]
    pub no_build: bool,

    /// Number of cold starts
    #[arg(long, default_value_t = 10)]
    pub runs: usize,
    /// Seconds to wait after the first reply before sampling memory
    #[arg(long, default_value_t = 1.0)]
    pub settle: f64,

    /// Load phase in seconds
    #[arg(long, default_value_t = 30.0)]
    pub duration: f64,
    /// Simultaneous client connections
    #[arg(long, default_value_t = 64)]
    pub concurrency: usize,
    /// Idle phase before the load, in seconds
    #[arg(long, default_value_t = 5.0)]
    pub idle: f64,
    /// Phase after the load, in seconds
    #[arg(long, default_value_t = 3.0)]
    pub cooldown: f64,
    /// Load generator threads (default: half the CPUs, at most 4)
    #[arg(long, default_value_t = default_threads())]
    pub threads: usize,
    /// What each request is
    #[arg(long, value_enum, default_value = "ping")]
    pub mode: Mode,
    /// Close with FIN instead of RST (as real clients do; leaves TIME_WAIT behind)
    #[arg(long)]
    pub graceful_close: bool,
    /// Milliseconds between probe pings; 0 turns the probe off
    #[arg(long, default_value_t = 20.0)]
    pub probe_interval: f64,
    /// Protocol number sent in the handshake
    #[arg(long, default_value_t = 777)]
    pub protocol: i32,

    /// Player counts to measure, one after another
    #[arg(long, value_delimiter = ',', default_value = "50,100,200")]
    pub players: Vec<usize>,
    /// Seconds between chat messages of each player
    #[arg(long, default_value_t = 10.0)]
    pub chat_interval: f64,
    /// Extra clients that join and then stop reading
    #[arg(long, default_value_t = 0)]
    pub stalled: usize,

    /// Kilocore binary to measure (implies --no-build)
    #[arg(long)]
    pub binary: Option<PathBuf>,
    /// World to make: old releases only know their own
    #[arg(long, value_enum, default_value = "default")]
    pub world: World,
    /// Kilocore worker_threads (1 = single-threaded)
    #[arg(long, default_value_t = 1)]
    pub workers: usize,
    /// Another server to measure, such as "java -jar paper.jar nogui"
    #[arg(long)]
    pub cmd: Option<String>,
    /// Working directory for --cmd
    #[arg(long)]
    pub cwd: Option<PathBuf>,
    /// Pin the server: auto (a fast core; the load generator avoids it), none, or 2,3 or 0-5
    #[arg(long, default_value = "auto")]
    pub server_cpus: String,
    #[arg(long, default_value = "127.0.0.1")]
    pub host: String,
    #[arg(long, default_value_t = 25599)]
    pub port: u16,
    /// Load-test the server already running on --host and --port, which has this process ID
    #[arg(long)]
    pub pid: Option<u32>,
    /// Report path (default: bench/reports/<timestamp>-<kind>.pdf)
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Also add the report to the benchmarks page: the folder of the website's source
    #[arg(long)]
    pub publish: Option<PathBuf>,
}

fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
}

impl Default for Options {
    /// The command line's defaults.
    fn default() -> Self {
        use clap::{Args as _, FromArgMatches as _};
        let command = Self::augment_args(clap::Command::new("bench"));
        Self::from_arg_matches(&command.get_matches_from(["bench"])).expect("defaults are valid")
    }
}

impl Options {
    fn target(&self) -> client::Target {
        client::Target {
            host: self.host.clone(),
            port: self.port,
            protocol: self.protocol,
            graceful: self.graceful_close,
        }
    }
}

pub fn reports_dir(root: &Path) -> PathBuf {
    root.join("bench").join("reports")
}

/// Runs the benchmarks and returns the path of the PDF report.
pub fn run(root: &Path, o: &Options, ctx: &Ctx) -> Result<PathBuf> {
    for (name, v) in [
        ("settle", o.settle),
        ("duration", o.duration),
        ("idle", o.idle),
        ("cooldown", o.cooldown),
        ("probe interval", o.probe_interval),
        ("chat interval", o.chat_interval),
    ] {
        if !(0.0..=86400.0).contains(&v) {
            bail!("{name} must be between 0 and 86400");
        }
    }
    if o.duration < 1.0 {
        bail!("the load phase must last at least 1 second");
    }
    if o.pid.is_some() && o.what != What::Load {
        bail!("a running server can only be load-tested");
    }
    let mut o = o.clone();
    let custom = o.cmd.as_deref().is_some_and(|c| !c.trim().is_empty());
    if let Some(site) = &o.publish {
        if o.what != What::All || o.mode == Mode::Compare || custom {
            bail!("only a full benchmark of Kilocore can be published");
        }
        if !site.join("vite.config.js").exists() {
            bail!("{} is not the source of the website", site.display());
        }
    }
    if !o.no_build && !custom && o.pid.is_none() && o.binary.is_none() {
        o.binary = Some(builder::run(root, &builder::Options::default(), ctx)?);
    }

    let mut startup_results = None;
    let mut load_results = Vec::new();
    let mut player_results = Vec::new();
    if matches!(o.what, What::All | What::Startup) {
        startup_results = Some(startup::run(root, &o, ctx)?);
    }
    if matches!(o.what, What::All | What::Load) {
        load_results = load::run_all(root, &o, ctx)?;
    }
    if matches!(o.what, What::All | What::Players) {
        player_results = players::run_all(root, &o, ctx)?;
    }

    let path = o.out.clone().unwrap_or_else(|| {
        let now = chrono::Local::now().format("%Y%m%d-%H%M%S");
        reports_dir(root).join(format!("{now}-{}.pdf", o.what.name()))
    });
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let (server, command) = match (
        &startup_results,
        load_results.first(),
        player_results.first(),
    ) {
        (Some(s), ..) => (&s.server, &s.command),
        (None, Some(l), _) => (&l.server, &l.command),
        (None, None, Some(p)) => (&p.server, &p.command),
        (None, None, None) => bail!("nothing to measure"),
    };
    let version = (!custom && o.pid.is_none())
        .then(|| {
            let program = o.binary.clone().unwrap_or_else(|| {
                root.join("target/release")
                    .join(format!("kilocore{}", std::env::consts::EXE_SUFFIX))
            });
            server::Spec::version(&program)
        })
        .flatten();
    let revision = git_revision(root);
    let machine = sys::machine_info()?;
    let info = [
        ("Server", server.clone()),
        (
            "KC version",
            match &version {
                Some(v) => format!("{v} (commit {revision})"),
                None => "-".into(),
            },
        ),
        ("Startup command", command.clone()),
        ("OS", machine.os.clone()),
        (
            "CPU (and cores)",
            format!("{}, {}", machine.cpu, machine.cores),
        ),
        ("RAM", machine.ram.clone()),
    ];
    let mut pdf = pdf::Pdf::default();
    pdf::title_page(&mut pdf, &info);
    if let Some(s) = &startup_results {
        startup::render(s, &mut pdf);
    }
    load::render(&load_results, &mut pdf);
    players::render(&player_results, &mut pdf);
    pdf.save(&path)?;
    let by_mode: serde_json::Map<String, serde_json::Value> = load_results
        .iter()
        .map(|r| Ok((r.mode().to_owned(), serde_json::to_value(r)?)))
        .collect::<Result<_>>()?;
    let json = serde_json::json!({
        "startup": startup_results,
        "load": by_mode,
        "players": player_results,
    });
    std::fs::write(
        path.with_extension("json"),
        serde_json::to_string_pretty(&json)?,
    )?;
    ctx.log(format!("report: {}", path.display()));
    if let Some(site) = &o.publish {
        let now = chrono::Local::now().format("%Y-%m-%d").to_string();
        let version = version.context("the server did not say its version")?;
        let dir = site.join("benchmarks").join(format!("{now}-{version}"));
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(&path, dir.join("report.pdf"))?;
        let summary = serde_json::json!({
            "date": now,
            "version": version,
            "commit": revision,
            "server": server,
            "command": command,
            "machine": machine,
            "startup": startup_results.as_ref().map(startup::Results::key_figures),
            "load": load_results.first().map(load::Results::key_figures),
            "players": player_results
                .iter()
                .map(players::Results::key_figures)
                .collect::<Vec<_>>(),
        });
        std::fs::write(
            dir.join("report.json"),
            serde_json::to_string_pretty(&summary)? + "\n",
        )?;
        ctx.log(format!("published to: {}", dir.display()));
    }
    Ok(path)
}

fn git_revision(root: &Path) -> String {
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .current_dir(root)
            .args(args)
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
    };
    match git(&["rev-parse", "--short", "HEAD"]) {
        Some(rev) => {
            // Changes elsewhere, such as in this tool, do not change the server.
            let server = ["src", "Cargo.toml", "Cargo.lock", "build.rs"];
            let status = [&["status", "--porcelain", "--"], &server[..]].concat();
            let clean = git(&status).is_none_or(|s| s.is_empty());
            rev + if clean {
                ""
            } else {
                ", with uncommitted changes"
            }
        }
        None => "n/a".into(),
    }
}

/// Pings a server once and logs its status.
pub fn ping(host: &str, port: u16, protocol: i32, ctx: &Ctx) -> Result<()> {
    let target = client::Target {
        host: host.to_owned(),
        port,
        protocol,
        graceful: true,
    };
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let p = rt.block_on(async {
        tokio::time::timeout(Duration::from_secs(5), client::ping(&target)).await
    });
    let Ok(p) = p else {
        bail!("{host}:{port} did not answer within 5 s");
    };
    let p = p.map_err(|e| anyhow::anyhow!("{host}:{port}: {e}"))?;
    let mut status: serde_json::Value = serde_json::from_str(&p.status)?;
    if let Some(icon) = status.get_mut("favicon")
        && let Some(s) = icon.as_str()
    {
        let start: String = s.chars().take(40).collect();
        *icon = format!("{start}... ({} chars)", s.len()).into();
    }
    ctx.log(serde_json::to_string_pretty(&status)?);
    ctx.log(format!(
        "connect {:.2} ms | status {:.2} ms | ping rtt {:.2} ms | total {:.2} ms",
        p.connect, p.status_ms, p.rtt, p.total
    ));
    Ok(())
}
