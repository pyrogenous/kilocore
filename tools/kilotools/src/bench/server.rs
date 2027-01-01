//! Launching the server under test and sampling its resources.

use super::client::{self, Target};
use super::pdf::HIDDEN;
use super::{Options, World};
use crate::sys;
use crate::task::{Ctx, KillOnDrop};
use anyhow::{Context as _, Result, bail};
use std::fs;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const MIB: f64 = (1 << 20) as f64;
const READY_TIMEOUT: Duration = Duration::from_secs(120);

fn config(port: u16, workers: usize, world: World) -> String {
    // A key that a release does not know keeps it from starting.
    let world = match world {
        World::Default => "",
        World::Noise => "[world]\ngenerator = \"noise\"\nseed = 1234\n",
        World::Flat => "[world]\ngenerator = \"flat\"\n",
    };
    format!(
        r##"[network]
bind = "127.0.0.1:{port}"
max_connections = 100000
handshake_timeout_ms = 5000
worker_threads = {workers}

[status]
version_name = "kilocore-bench"
protocol = -1
max_players = 100000
# Not used since 0.3, but required by the releases before it.
online_players = 0
player_sample = []
motd = ["<gradient:#00c6ff:#0072ff>KC Powered Minecraft Server</gradient>", "&7benchmark run"]
icon = "server-icon.png"

[login]
online_mode = false
disconnect_message = "&cbench"

[update]
# No GitHub requests while measuring.
check = false
{world}"##
    )
}

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// How to run the server under test.
pub struct Spec {
    pub program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    pub label: String,
    pub target: Target,
    addr: SocketAddr,
    /// Logical CPUs the server may run on. Unpinned, the scheduler moves a
    /// single-threaded server between cores mid-run: onto an efficiency core (about
    /// half the speed) or next to a load generator on the same core (about -17%).
    pub cpus: Option<Vec<usize>>,
    _tmp: Option<TempDir>,
}

impl Spec {
    pub fn new(root: &Path, o: &Options) -> Result<Self> {
        let custom = o.cmd.as_deref().map(str::trim).filter(|c| !c.is_empty());
        let workers = if custom.is_some() { 1 } else { o.workers };
        let cpus = sys::parse_cpus(&o.server_cpus, workers)?;
        let addr = (o.host.as_str(), o.port)
            .to_socket_addrs()?
            .next()
            .with_context(|| format!("{} has no address", o.host))?;
        let mut spec = if let Some(cmd) = custom {
            let mut words = split_command(cmd)?.into_iter();
            Self {
                program: words.next().context("empty server command")?.into(),
                args: words.collect(),
                cwd: o.cwd.clone().unwrap_or_else(|| ".".into()),
                label: redact(split_command(cmd)?),
                target: o.target(),
                addr,
                cpus,
                _tmp: None,
            }
        } else {
            let program = match &o.binary {
                Some(b) => std::path::absolute(b)?,
                None => root
                    .join("target/release")
                    .join(format!("kilocore{}", std::env::consts::EXE_SUFFIX)),
            };
            if !program.exists() {
                bail!(
                    "server binary not found: {} (build it first)",
                    program.display()
                );
            }
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let dir = std::env::temp_dir().join(format!(
                "kilocore-bench-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&dir)?;
            let tmp = TempDir(dir.clone());
            let toml = dir.join("server.toml");
            fs::write(&toml, config(o.port, o.workers, o.world))?;
            let icon = root.join("server-icon.png");
            if icon.exists() {
                fs::copy(icon, dir.join("server-icon.png"))?;
            }
            Self {
                program,
                args: vec!["--config".into(), toml.to_string_lossy().into_owned()],
                cwd: dir,
                label: format!("kilocore (workers={})", o.workers),
                target: o.target(),
                addr,
                cpus,
                _tmp: Some(tmp),
            }
        };
        if let Some(c) = &spec.cpus {
            spec.label += &format!(", pinned to CPUs {}", sys::ranges(c));
        }
        if accepts(&spec.addr, Duration::from_millis(500)) {
            bail!("{addr} is already in use; stop that server or pick another port");
        }
        Ok(spec)
    }

    /// For the report, so without anything private.
    pub fn command_line(&self) -> String {
        let program = self.program.display().to_string();
        redact(std::iter::once(program).chain(self.args.iter().cloned()))
    }

    /// What the server calls itself with `--version`. Only for Kilocore.
    pub fn version(program: &Path) -> Option<String> {
        let out = Command::new(program).arg("--version").output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        Some(version_in(&text)?.to_owned())
    }

    pub fn launch(&self, ctx: &Ctx) -> Result<KillOnDrop> {
        let mut cmd = Command::new(&self.program);
        cmd.args(&self.args)
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NEW_PROCESS_GROUP: Ctrl+C stops this tool, which then stops the server.
            // Not CREATE_NO_WINDOW: that starts a conhost.exe, which would be measured too.
            cmd.creation_flags(0x0000_0200);
        }
        let child = cmd
            .spawn()
            .with_context(|| format!("starting {}", self.program.display()))?;
        if let Some(cpus) = &self.cpus
            && let Err(e) = sys::pin_process(child.id(), cpus)
        {
            ctx.log(format!("  warning: could not pin the server to CPUs: {e}"));
        }
        Ok(KillOnDrop(child))
    }

    /// Polls until the server answers a full status ping. `t0` is just before the
    /// spawn; the resolution is a few ms (the connect timeout).
    pub fn wait_ready(&self, child: &mut KillOnDrop, t0: Instant, ctx: &Ctx) -> Result<Ready> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut port_open = None;
        while t0.elapsed() < READY_TIMEOUT {
            ctx.check()?;
            if let Some(status) = child.0.try_wait()? {
                bail!("the server exited early ({status})");
            }
            let open_ms = match port_open {
                Some(v) => v,
                // A short timeout matters on Windows, where the system retries a refused
                // connection for up to 2 s instead of failing at once.
                None if accepts(&self.addr, Duration::from_millis(5)) => {
                    *port_open.insert(t0.elapsed().as_secs_f64() * 1e3)
                }
                None => {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
            };
            let ping = rt.block_on(async {
                tokio::time::timeout(Duration::from_secs(2), client::ping(&self.target)).await
            });
            if let Ok(Ok(p)) = ping
                && serde_json::from_str::<serde_json::Value>(&p.status).is_ok()
            {
                return Ok(Ready {
                    port_open_ms: open_ms,
                    first_status_ms: t0.elapsed().as_secs_f64() * 1e3,
                    status_bytes: p.status.len(),
                });
            }
            // The port is open but pings are not answered yet (Java still loading).
            std::thread::sleep(Duration::from_millis(10));
        }
        bail!("the server did not become ready");
    }
}

pub struct Ready {
    pub port_open_ms: f64,
    pub first_status_ms: f64,
    pub status_bytes: usize,
}

fn accepts(addr: &SocketAddr, timeout: Duration) -> bool {
    TcpStream::connect_timeout(addr, timeout).is_ok()
}

/// Joins the words of a command line, without what reports must not show: folders, which
/// often have a user name in them, addresses, and the values of secrets.
fn redact(words: impl IntoIterator<Item = String>) -> String {
    let secret = |name: &str| {
        let name = name.to_ascii_lowercase();
        ["password", "passwd", "secret", "token", "key", "auth"]
            .iter()
            .any(|s| name.contains(s))
    };
    let mut hide_next = false;
    let mut out = Vec::new();
    for word in words {
        let (name, value) = match word.split_once('=') {
            Some((n, v)) => (format!("{n}="), v),
            None => (String::new(), word.as_str()),
        };
        let value = if hide_next || (!name.is_empty() && secret(&name)) {
            HIDDEN.to_owned()
        } else if let Some(at) = value.rfind(['/', '\\']) {
            format!("{HIDDEN}{}", &value[at..])
        } else if value.parse::<std::net::IpAddr>().is_ok() || value.contains('@') {
            HIDDEN.to_owned()
        } else {
            value.to_owned()
        };
        hide_next = name.is_empty() && word.starts_with('-') && secret(&word);
        out.push(name + &value);
    }
    out.join(" ")
}

/// Splits a command line at spaces outside quotes. Backslashes are kept as they are,
/// for Windows paths.
fn split_command(s: &str) -> Result<Vec<String>> {
    let (mut out, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in s.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => (quote, started) = (Some(c), true),
            None if c.is_whitespace() => {
                if started {
                    out.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if quote.is_some() {
        bail!("unclosed quote in the server command");
    }
    if started {
        out.push(word);
    }
    Ok(out)
}

/// One measurement; `t` is seconds since sampling started, `cpu` % of one core.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub t: f64,
    pub cpu: f64,
    pub rss_mb: f64,
    pub threads: f64,
    pub handles: f64,
}

/// Background thread that samples a process every 250 ms.
pub struct Sampler {
    pub t0: Instant,
    stop: mpsc::Sender<()>,
    thread: std::thread::JoinHandle<Vec<Sample>>,
}

impl Sampler {
    pub fn start(pid: u32) -> Self {
        let t0 = Instant::now();
        let (stop, stopped) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut out = Vec::new();
            let mut last = sys::tree_stats(pid).map(|s| (Instant::now(), s.cpu_s()));
            while let Err(mpsc::RecvTimeoutError::Timeout) =
                stopped.recv_timeout(Duration::from_millis(250))
            {
                let now = Instant::now();
                let (Some(s), Some((then, cpu))) = (sys::tree_stats(pid), last) else {
                    break;
                };
                out.push(Sample {
                    t: (now - t0).as_secs_f64(),
                    cpu: 100.0 * (s.cpu_s() - cpu) / (now - then).as_secs_f64(),
                    rss_mb: s.rss as f64 / MIB,
                    threads: s.threads as f64,
                    handles: s.handles as f64,
                });
                last = Some((now, s.cpu_s()));
            }
            out
        });
        Self { t0, stop, thread }
    }

    pub fn finish(self) -> Vec<Sample> {
        drop(self.stop);
        self.thread.join().unwrap_or_default()
    }
}

/// The version in `kilocore 1.2.3 (platform)`.
fn version_in(text: &str) -> Option<&str> {
    text.split_whitespace()
        .find(|w| w.starts_with(|c: char| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_version_is_found_among_the_rest() {
        let of = |text| version_in(text);
        assert_eq!(
            of("kilocore 0.3.0 (x86_64-pc-windows-msvc)\n"),
            Some("0.3.0")
        );
        assert_eq!(of("kilocore 0.4.0-nightly.2"), Some("0.4.0-nightly.2"));
        assert_eq!(of("something else"), None);
    }

    #[test]
    fn splits_commands() {
        assert_eq!(
            split_command(r#"java -Xmx1G -jar "C:\my server\paper.jar" '' nogui"#).unwrap(),
            [
                "java",
                "-Xmx1G",
                "-jar",
                r"C:\my server\paper.jar",
                "",
                "nogui"
            ]
        );
        assert!(split_command("a \"b").is_err());
    }

    #[test]
    fn reports_show_nothing_private() {
        let words = |s: &str| redact(split_command(s).unwrap());
        assert_eq!(
            words(r"C:\Users\Jane\target\kilocore.exe --config C:\Users\Jane\server.toml"),
            format!(r"{HIDDEN}\kilocore.exe --config {HIDDEN}\server.toml")
        );
        assert_eq!(
            words("java -Xmx1G -Drcon.password=abc -Ddir=/home/jane/x --token abc nogui"),
            format!("java -Xmx1G -Drcon.password={HIDDEN} -Ddir={HIDDEN}/x --token {HIDDEN} nogui")
        );
        assert_eq!(words("--bind 10.1.2.3"), format!("--bind {HIDDEN}"));
    }
}
