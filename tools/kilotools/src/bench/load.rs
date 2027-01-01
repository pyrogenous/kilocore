//! Load benchmark: many clients at once for N seconds while the server's CPU, memory,
//! threads and handles are sampled. Phases: idle, load, cooldown.
//!
//! In a closed loop at saturation, a request's latency is queueing time and equals
//! concurrency / throughput (Little's law). A separate probe sends one ping per
//! interval on its own connection; its latency is what a single client sees.

use super::client::{self, Client, Target};
use super::pdf::{self, Pdf};
use super::server::{Sample, Sampler, Spec};
use super::stats::{Summary, describe, fmt, percentile};
use super::{Mode, Options};
use crate::sys;
use crate::task::Ctx;
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(5);

type Errors = BTreeMap<String, u64>;

#[derive(Default)]
struct Counts {
    latency: Vec<f64>,
    per_second: Vec<u64>,
    errors: Errors,
    connections: u64,
    reconnects: u64,
}

#[derive(Clone)]
struct Job {
    target: Target,
    mode: Mode,
    start: Instant,
    end: Instant,
    stop: Arc<AtomicBool>,
}

impl Job {
    fn active(&self) -> bool {
        Instant::now() < self.end && !self.stop.load(Ordering::Relaxed)
    }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1e3
}

async fn limit<T>(f: impl Future<Output = std::io::Result<T>>) -> std::io::Result<T> {
    tokio::time::timeout(TIMEOUT, f)
        .await
        .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()))
}

async fn persistent(
    job: &Job,
    slot: &mut Option<Client>,
    out: &mut Counts,
) -> std::io::Result<f64> {
    let c = match slot {
        Some(c) => c,
        None => {
            let mut c = Client::connect(&job.target).await?;
            c.status(&job.target).await?;
            out.connections += 1;
            slot.insert(c)
        }
    };
    let t0 = Instant::now();
    c.ping().await?;
    Ok(ms(t0.elapsed()))
}

async fn worker(job: Job) -> Counts {
    let mut out = Counts::default();
    let mut conn = None;
    tokio::time::sleep_until(job.start.into()).await;
    while job.active() {
        let result = match job.mode {
            Mode::Tcp => {
                limit(async {
                    let t0 = Instant::now();
                    Client::connect(&job.target).await?;
                    Ok(ms(t0.elapsed()))
                })
                .await
            }
            Mode::Persistent => limit(persistent(&job, &mut conn, &mut out)).await,
            Mode::Ping | Mode::Compare => limit(client::ping(&job.target)).await.map(|p| p.total),
        };
        match result {
            Ok(latency) => {
                out.latency.push(latency);
                let second = job.start.elapsed().as_secs() as usize;
                if out.per_second.len() <= second {
                    out.per_second.resize(second + 1, 0);
                }
                out.per_second[second] += 1;
            }
            Err(e) => {
                let had_connection = conn.take().is_some();
                let closed = matches!(
                    e.kind(),
                    ErrorKind::UnexpectedEof
                        | ErrorKind::ConnectionReset
                        | ErrorKind::ConnectionAborted
                );
                if had_connection && closed {
                    // The server's connection timeout ended it: connect again.
                    out.reconnects += 1;
                    continue;
                }
                *out.errors.entry(format!("{:?}", e.kind())).or_default() += 1;
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
    }
    out
}

/// Sequential pings on fresh connections, one per interval: latency without queueing.
fn probe(job: &Job, interval: Duration) -> Result<(Vec<f64>, Errors)> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let (mut latency, mut errors) = (Vec::new(), Errors::new());
    let mut next = job.start;
    loop {
        next += interval;
        if next > job.end || !job.active() {
            return Ok((latency, errors));
        }
        // std sleeps on a high-resolution timer on Windows, tokio in 15.6 ms steps.
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
        match rt.block_on(limit(client::ping(&job.target))) {
            Ok(p) => latency.push(p.total),
            Err(e) => *errors.entry(format!("{:?}", e.kind())).or_default() += 1,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Resources {
    cpu: Summary,
    rss_mb: Summary,
    threads: Summary,
    handles: Summary,
}

impl Resources {
    fn between(samples: &[Sample], from: f64, to: f64) -> Self {
        let of = |f: fn(&Sample) -> f64| {
            let window = samples.iter().filter(|s| s.t > from && s.t <= to);
            describe(&window.map(f).collect::<Vec<_>>())
        };
        Self {
            cpu: of(|s| s.cpu),
            rss_mb: of(|s| s.rss_mb),
            threads: of(|s| s.threads),
            handles: of(|s| s.handles),
        }
    }
}

#[derive(Debug, Serialize)]
struct Config {
    mode: &'static str,
    close: &'static str,
    duration_s: f64,
    concurrency: usize,
    client_threads: usize,
    idle_s: f64,
    protocol: i32,
}

#[derive(Debug, Serialize)]
struct CpuSplit {
    user_s: f64,
    kernel_s: f64,
}

#[derive(Debug, Serialize)]
struct Timeline {
    t: Vec<f64>,
    cpu: Vec<f64>,
    rss_mb: Vec<f64>,
    threads: Vec<f64>,
    handles: Vec<f64>,
    load_start: f64,
    load_end: f64,
    /// Requests completed in each second of the load phase.
    rps: Vec<u64>,
}

#[derive(Debug, Serialize)]
pub struct Results {
    kind: &'static str,
    pub server: String,
    pub command: String,
    startup_ms: Option<f64>,
    config: Config,
    status_json_bytes: usize,
    requests: usize,
    errors: Errors,
    throughput_rps: f64,
    client_cpu_pct: f64,
    server_cpu_split: CpuSplit,
    latency_ms: Summary,
    probe_ms: Summary,
    probe_errors: Errors,
    littles_law_ms: f64,
    connections: u64,
    reconnects: u64,
    time_wait_after_load: Option<usize>,
    idle: Resources,
    load: Resources,
    timeline: Timeline,
    #[serde(skip)]
    samples: Vec<f64>,
}

impl Results {
    /// For the website.
    pub fn key_figures(&self) -> serde_json::Value {
        serde_json::json!({
            "seconds": self.config.duration_s,
            "connections": self.config.concurrency,
            "pingsPerSecond": self.throughput_rps,
            "cpuPercent": self.load.cpu.mean,
            "peakMiB": self.load.rss_mb.max,
            "waitMs": self.probe_ms.p50,
            "errors": self.error_count(),
        })
    }

    pub fn mode(&self) -> &'static str {
        self.config.mode
    }

    /// Server CPU time in ms per 1000 requests during the load phase.
    fn cpu_ms_per_1k(&self) -> f64 {
        let total = self.server_cpu_split.user_s + self.server_cpu_split.kernel_s;
        1e6 * total / self.requests.max(1) as f64
    }

    fn error_count(&self) -> u64 {
        self.errors.values().sum()
    }
}

/// One result per mode; `compare` runs all three against fresh servers.
pub fn run_all(root: &Path, o: &Options, ctx: &Ctx) -> Result<Vec<Results>> {
    ctx.log(format!(
        "load benchmark: {} s, mode {}, concurrency {}",
        o.duration,
        o.mode.name(),
        o.concurrency
    ));
    let modes: &[Mode] = match o.mode {
        Mode::Compare => &[Mode::Tcp, Mode::Ping, Mode::Persistent],
        ref m => std::slice::from_ref(m),
    };
    modes.iter().map(|&m| run(root, o, m, ctx)).collect()
}

fn run(root: &Path, o: &Options, mode: Mode, ctx: &Ctx) -> Result<Results> {
    let secs = |s: f64| Duration::from_secs_f64(s.max(0.0));
    let target = o.target();
    // Kept until the end: dropping them stops the server and removes its folder.
    let mut spec = None;
    let mut child = None;
    let (pid, startup_ms, status_bytes) = match o.pid {
        Some(pid) => {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            let ping = rt
                .block_on(async { limit(client::ping(&target)).await })
                .with_context(|| format!("no server answers on {}:{}", o.host, o.port))?;
            (pid, None, ping.status.len())
        }
        None => {
            let s = spec.insert(Spec::new(root, o)?);
            let t0 = Instant::now();
            let c = child.insert(s.launch(ctx)?);
            let ready = s.wait_ready(c, t0, ctx)?;
            (c.0.id(), Some(ready.first_status_ms), ready.status_bytes)
        }
    };
    let cpus = sys::client_cpus(spec.as_ref().and_then(|s| s.cpus.as_deref()));
    let concurrency = o.concurrency.max(1);
    let threads = o.threads.clamp(1, concurrency);

    let sampler = Sampler::start(pid);
    ctx.log(format!("  idle {} s ...", o.idle));
    ctx.sleep(secs(o.idle))?;
    ctx.log(format!(
        "  load {} s, mode {}, {concurrency} concurrent clients on {threads} threads ...",
        o.duration,
        mode.name()
    ));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(threads)
        .enable_all()
        .on_thread_start({
            let cpus = cpus.clone();
            move || {
                if let Some(c) = &cpus {
                    let _ = sys::pin_thread(c);
                }
            }
        })
        .build()?;
    let start = Instant::now() + Duration::from_millis(200);
    let job = Job {
        target,
        mode,
        start,
        end: start + secs(o.duration),
        stop: Arc::default(),
    };
    let before = sys::tree_stats(pid).context("the server exited")?;
    let own_before = sys::own_cpu_s();
    let workers: Vec<_> = (0..concurrency)
        .map(|_| rt.spawn(worker(job.clone())))
        .collect();
    let prober = (o.probe_interval > 0.0).then(|| {
        let (job, cpus) = (job.clone(), cpus.clone());
        let interval = secs(o.probe_interval / 1e3);
        std::thread::spawn(move || {
            if let Some(c) = &cpus {
                let _ = sys::pin_thread(c);
            }
            probe(&job, interval)
        })
    });
    let waited = ctx.sleep(job.end.saturating_duration_since(Instant::now()));
    job.stop.store(true, Ordering::Relaxed);
    let mut total = Counts::default();
    for w in workers {
        let c = rt.block_on(w)?;
        total.latency.extend(c.latency);
        total.connections += c.connections;
        total.reconnects += c.reconnects;
        for (k, v) in c.errors {
            *total.errors.entry(k).or_default() += v;
        }
        if total.per_second.len() < c.per_second.len() {
            total.per_second.resize(c.per_second.len(), 0);
        }
        for (sum, n) in total.per_second.iter_mut().zip(c.per_second) {
            *sum += n;
        }
    }
    let (probe_latency, probe_errors) = match prober.map(|p| p.join()) {
        Some(Ok(r)) => r?,
        Some(Err(_)) => anyhow::bail!("the probe thread panicked"),
        None => Default::default(),
    };
    waited?;
    let own_after = sys::own_cpu_s();
    let after = sys::tree_stats(pid).context("the server exited during the load phase")?;
    let time_wait = sys::time_wait(o.port);
    ctx.log(format!("  cooldown {} s ...", o.cooldown));
    ctx.sleep(secs(o.cooldown))?;

    let load_start = (job.start - sampler.t0).as_secs_f64();
    let load_end = (job.end - sampler.t0).as_secs_f64();
    let samples = sampler.finish();
    // Whole seconds only: requests that finish after the end make a partial one.
    total.per_second.resize(o.duration.max(0.0) as usize, 0);
    let rps = total.latency.len() as f64 / o.duration.max(1e-9);
    let column = |f: fn(&Sample) -> f64| samples.iter().map(f).collect::<Vec<_>>();
    let r = Results {
        kind: "load",
        server: spec
            .as_ref()
            .map_or_else(|| format!("attached pid {pid}"), |s| s.label.clone()),
        command: spec
            .as_ref()
            .map_or_else(|| pdf::HIDDEN.to_owned(), Spec::command_line),
        startup_ms,
        config: Config {
            mode: mode.name(),
            close: if o.graceful_close { "FIN" } else { "RST" },
            duration_s: o.duration,
            concurrency,
            client_threads: threads,
            idle_s: o.idle,
            protocol: o.protocol,
        },
        status_json_bytes: status_bytes,
        requests: total.latency.len(),
        errors: total.errors,
        throughput_rps: rps,
        client_cpu_pct: 100.0 * (own_after - own_before) / o.duration.max(1e-9),
        server_cpu_split: CpuSplit {
            user_s: after.user_s - before.user_s,
            kernel_s: after.kernel_s - before.kernel_s,
        },
        latency_ms: describe(&total.latency),
        probe_ms: describe(&probe_latency),
        probe_errors,
        littles_law_ms: 1e3 * concurrency as f64 / rps.max(1e-9),
        connections: total.connections,
        reconnects: total.reconnects,
        time_wait_after_load: time_wait,
        idle: Resources::between(&samples, 0.0, load_start),
        load: Resources::between(&samples, load_start, load_end),
        timeline: Timeline {
            t: column(|s| s.t),
            cpu: column(|s| s.cpu),
            rss_mb: column(|s| s.rss_mb),
            threads: column(|s| s.threads),
            handles: column(|s| s.handles),
            load_start,
            load_end,
            rps: total.per_second,
        },
        samples: total.latency,
    };
    ctx.log(format!(
        "  {} requests, {}/s, closed-loop p50 {} ms, probe p50 {} ms p99 {} ms, errors {}, TIME_WAIT after {}",
        r.requests,
        fmt(r.throughput_rps, 0),
        fmt(r.latency_ms.p50, 2),
        fmt(r.probe_ms.p50, 3),
        fmt(r.probe_ms.p99, 3),
        r.error_count(),
        time_wait.map_or("n/a".into(), |n| n.to_string()),
    ));
    ctx.log(format!(
        "  server CPU idle {}% / load {}% of one core, RSS idle {} MiB / load max {} MiB",
        fmt(r.idle.cpu.mean, 2),
        fmt(r.load.cpu.mean, 1),
        fmt(r.idle.rss_mb.mean, 2),
        fmt(r.load.rss_mb.max, 2),
    ));
    Ok(r)
}

fn describe_mode(mode: &str) -> &'static str {
    match mode {
        "tcp" => "TCP connect only",
        "persistent" => "ping RTT, persistent connection",
        _ => "full ping, fresh connection",
    }
}

pub fn render(all: &[Results], pdf: &mut Pdf) {
    if let [tcp, ping, persistent] = all {
        compare_page(tcp, ping, persistent, pdf);
    }
    for r in all {
        tables(r, pdf);
        timeline(r, pdf);
        histogram(r, pdf);
    }
}

fn tables(r: &Results, pdf: &mut Pdf) {
    const COLS: [&str; 7] = ["metric", "min", "mean", "p50", "p90", "p99", "max"];
    let row = |label: &str, s: &Summary, digits| {
        let mut row = vec![label.to_owned()];
        row.extend([s.min, s.mean, s.p50, s.p90, s.p99, s.max].map(|v| fmt(v, digits)));
        row
    };
    let c = &r.config;
    let what = describe_mode(c.mode);
    let item = |k: &str, v: String| vec![k.to_owned(), v];
    let errors: Vec<String> = r.errors.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    let summary = vec![
        item(
            "mode",
            format!("{} ({what}), close with {}", c.mode, c.close),
        ),
        item("load duration", format!("{} s", c.duration_s)),
        item(
            "concurrent clients",
            format!("{} on {} threads", c.concurrency, c.client_threads),
        ),
        item("completed requests", fmt(r.requests as f64, 0)),
        item(
            "throughput",
            format!("{} requests/s", fmt(r.throughput_rps, 0)),
        ),
        item(
            "Little's law: concurrency / throughput",
            format!("{} ms (= closed-loop mean)", fmt(r.littles_law_ms, 2)),
        ),
        item(
            "TIME_WAIT on server port after load",
            r.time_wait_after_load
                .map_or("n/a".into(), |n| fmt(n as f64, 0)),
        ),
        item(
            "errors",
            if errors.is_empty() {
                "none".into()
            } else {
                errors.join(", ")
            },
        ),
        item(
            "server startup",
            r.startup_ms
                .map_or("n/a (attached)".into(), |v| format!("{} ms", fmt(v, 1))),
        ),
        item(
            "load generator CPU",
            format!("{}% of one core", fmt(r.client_cpu_pct, 0)),
        ),
        item(
            "server CPU user / kernel",
            format!(
                "{} s / {} s (whole load phase)",
                fmt(r.server_cpu_split.user_s, 2),
                fmt(r.server_cpu_split.kernel_s, 2)
            ),
        ),
        item(
            "server CPU per 1k requests",
            format!("{} ms", fmt(r.cpu_ms_per_1k(), 2)),
        ),
    ];
    pdf::table_page(
        pdf,
        &format!("Load performances: {}", c.mode),
        &[
            ("Summary", &["item", "value"], summary),
            (
                "Latency (ms)",
                &COLS,
                vec![
                    row("probe: 1 client, full ping", &r.probe_ms, 3),
                    row(&format!("closed loop: {what}"), &r.latency_ms, 3),
                ],
            ),
            (
                "Server resources",
                &COLS,
                vec![
                    row("CPU idle (% of 1 core)", &r.idle.cpu, 2),
                    row("CPU under load (% of 1 core)", &r.load.cpu, 2),
                    row("RSS idle (MiB)", &r.idle.rss_mb, 2),
                    row("RSS under load (MiB)", &r.load.rss_mb, 2),
                    row("threads under load", &r.load.threads, 0),
                    row("handles/fds under load", &r.load.handles, 0),
                ],
            ),
        ],
    );
}

fn timeline(r: &Results, pdf: &mut Pdf) {
    let tl = &r.timeline;
    let mode = r.config.mode;
    let mut p = pdf.page(&format!(
        "Load performances: {mode}, over time (shaded: under load)"
    ));
    let over = |v: &[f64]| {
        tl.t.iter()
            .copied()
            .zip(v.iter().copied())
            .collect::<Vec<_>>()
    };
    let rps = tl
        .rps
        .iter()
        .enumerate()
        .map(|(i, &n)| (tl.load_start + i as f64 + 0.5, n as f64))
        .collect();
    let end = tl.t.last().copied().unwrap_or(1.0).max(tl.load_end);
    let charts = [
        ("requests / s", rps),
        ("server CPU (% of 1 core)", over(&tl.cpu)),
        ("server RSS (MiB)", over(&tl.rss_mb)),
        ("server threads", over(&tl.threads)),
    ];
    for (i, (label, points)) in charts.into_iter().enumerate() {
        let top = points.iter().map(|p| p.1).fold(0.0, f64::max) * 1.05;
        let area = [110.0, 130.0 + 158.0 * i as f64, 428.0, 125.0];
        // Shade first, then draw the frame and its grid over it.
        let mut shade = pdf.layer();
        let ax = shade.axes(area, (0.0, end, 0.0), top, "", "");
        ax.shade(&mut p, tl.load_start, tl.load_end);
        let x_label = if i == 3 {
            "seconds since sampling started"
        } else {
            ""
        };
        let ax = p.axes(area, (0.0, end, 0.0), top, x_label, label);
        ax.line(&mut p, &points, pdf::BLACK, 1.2);
    }
    pdf.add(p);
}

fn histogram(r: &Results, pdf: &mut Pdf) {
    const BINS: usize = 80;
    if r.samples.is_empty() {
        return;
    }
    let mut sorted = r.samples.clone();
    sorted.sort_unstable_by(f64::total_cmp);
    let (min, cap) = (sorted[0], percentile(&sorted, 99.5));
    let width = ((cap - min) / BINS as f64).max(1e-6);
    let mut bins = vec![0u64; BINS];
    for v in sorted.iter().take_while(|v| **v <= cap) {
        bins[(((v - min) / width) as usize).min(BINS - 1)] += 1;
    }
    let bars: Vec<_> = bins
        .iter()
        .enumerate()
        .map(|(i, &n)| (min + (i as f64 + 0.5) * width, n as f64))
        .collect();
    let top = bars.iter().map(|b| b.1).fold(0.0, f64::max) * 1.05;
    let mut p = pdf.page(&format!(
        "Load performances: latency of {} (up to p99.5)",
        describe_mode(r.config.mode)
    ));
    let range = (min, min + width * BINS as f64, 0.0);
    let ax = p.axes([110.0, 130.0, 428.0, 300.0], range, top, "ms", "requests");
    ax.bars(&mut p, &bars, width, pdf::LIGHT);
    let s = &r.latency_ms;
    for (i, (name, v)) in [("p50", s.p50), ("p90", s.p90), ("p99", s.p99)]
        .into_iter()
        .enumerate()
    {
        ax.vertical(&mut p, v, i, &format!("{name} = {v:.3} ms"));
    }
    pdf.add(p);
}

fn compare_page(tcp: &Results, ping: &Results, persistent: &Results, pdf: &mut Pdf) {
    let all = [tcp, ping, persistent];
    let row = |label: &str, f: &dyn Fn(&Results) -> String| {
        let mut row = vec![label.to_owned()];
        row.extend(all.iter().map(|r| f(r)));
        row
    };
    let rows = vec![
        row("throughput (requests/s)", &|r| fmt(r.throughput_rps, 0)),
        row("server CPU (% of 1 core)", &|r| fmt(r.load.cpu.mean, 1)),
        row("server CPU per 1k requests (ms)", &|r| {
            fmt(r.cpu_ms_per_1k(), 2)
        }),
        row("  user (s, whole run)", &|r| {
            fmt(r.server_cpu_split.user_s, 2)
        }),
        row("  kernel (s, whole run)", &|r| {
            fmt(r.server_cpu_split.kernel_s, 2)
        }),
        row("closed-loop p50 (ms)", &|r| fmt(r.latency_ms.p50, 3)),
        row("probe p50, full ping (ms)", &|r| fmt(r.probe_ms.p50, 3)),
        row("server RSS max (MiB)", &|r| fmt(r.load.rss_mb.max, 2)),
        row("errors", &|r| r.error_count().to_string()),
    ];
    let [t, p, k] = all.map(Results::cpu_ms_per_1k);
    let cost = |label: &str, v: f64| vec![label.to_owned(), format!("{} ms CPU / 1k", fmt(v, 2))];
    let mut protocol = cost("protocol on top of TCP (ping - tcp)", p - t);
    protocol[1] += &format!(" ({}% of a ping)", fmt(100.0 * (p - t) / p.max(1e-9), 0));
    pdf::table_page(
        pdf,
        "Load performances: tcp vs ping vs persistent",
        &[
            (
                "Modes side by side",
                &["metric", "tcp", "ping", "persistent"],
                rows,
            ),
            (
                "Where the server CPU goes",
                &["cost", "value"],
                vec![
                    cost("TCP connect + close (tcp)", t),
                    cost("full ping, fresh connection (ping)", p),
                    protocol,
                    cost("ping/pong only, no TCP setup (persistent)", k),
                ],
            ),
        ],
    );
}
