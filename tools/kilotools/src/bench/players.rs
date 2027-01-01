//! Players benchmark: simulated clients log in, walk around, chat and answer
//! Keep-Alives, all in sight of each other, while the server is sampled. One fresh
//! server per player count.

use super::Options;
use super::client::{self, Target, bad, frame, read_varint, varint};
use super::pdf::{self, Pdf};
use super::server::{Sample, Sampler, Spec};
use super::stats::{Summary, describe, fmt};
use crate::sys;
use crate::task::Ctx;
use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// The server's own packet tables, so the simulated client always matches it.
#[allow(dead_code)]
#[path = "../../../../src/net/versions/mod.rs"]
mod versions;

/// How often a vanilla client reports its position.
const STEP: Duration = Duration::from_millis(50);
const JOIN_TIMEOUT: Duration = Duration::from_secs(60);
/// Clients that log in at the same time.
const JOINS_AT_ONCE: usize = 16;

#[derive(Default)]
struct Totals {
    packets: AtomicU64,
    bytes: AtomicU64,
    moves: AtomicU64,
    chat: AtomicU64,
}

impl Totals {
    fn read(&self) -> [u64; 4] {
        [&self.packets, &self.bytes, &self.moves, &self.chat].map(|c| c.load(Ordering::Relaxed))
    }
}

#[derive(Clone)]
struct Job {
    target: Target,
    v: &'static versions::Version,
    epoch: Instant,
    chat_interval: Duration,
    /// Set while the load phase is measured.
    measuring: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    totals: Arc<Totals>,
}

fn string(s: &str, out: &mut Vec<u8>) {
    varint(s.len() as i32, out);
    out.extend_from_slice(s.as_bytes());
}

struct Player {
    stream: TcpStream,
    buf: Vec<u8>,
    out: Vec<u8>,
    compressed: bool,
    /// Where the server placed them.
    place: [f64; 3],
}

/// One packet in the buffer: where its body starts and ends. The id is `None` when it
/// is compressed; everything the client must answer is smaller than the threshold.
struct Packet {
    id: Option<i32>,
    body: std::ops::Range<usize>,
}

impl Player {
    fn send(&mut self, id: i32, fields: &[u8]) {
        let mut body = Vec::with_capacity(fields.len() + 2);
        if self.compressed {
            body.push(0);
        }
        varint(id, &mut body);
        body.extend_from_slice(fields);
        frame(&body, &mut self.out);
    }

    async fn flush(&mut self) -> std::io::Result<()> {
        self.stream.write_all(&self.out).await?;
        self.out.clear();
        Ok(())
    }

    /// The packet that starts at `at`, if all of it has arrived.
    fn parse(&self, at: usize) -> std::io::Result<Option<Packet>> {
        let Some((len, n)) = read_varint(&self.buf[at..])? else {
            return Ok(None);
        };
        let (mut start, end) = (at + n, at + n + len as usize);
        if self.buf.len() < end {
            return Ok(None);
        }
        let mut field = || -> std::io::Result<i32> {
            let (v, n) =
                read_varint(&self.buf[start..end])?.ok_or_else(|| bad("truncated packet"))?;
            start += n;
            Ok(v)
        };
        let id = if self.compressed && field()? != 0 {
            None
        } else {
            Some(field()?)
        };
        Ok(Some(Packet {
            id,
            body: start..end,
        }))
    }

    async fn next(&mut self) -> std::io::Result<(i32, Vec<u8>)> {
        loop {
            while let Some(p) = self.parse(0)? {
                let body = self.buf[p.body.clone()].to_vec();
                self.buf.drain(..p.body.end);
                if let Some(id) = p.id {
                    return Ok((id, body));
                }
            }
            if self.stream.read_buf(&mut self.buf).await? == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
        }
    }

    /// Logs in and answers until the server has placed the player in the world.
    async fn join(job: &Job, name: &str, small_buffer: bool) -> std::io::Result<Self> {
        let addr = tokio::net::lookup_host((job.target.host.as_str(), job.target.port))
            .await?
            .next()
            .ok_or_else(|| bad("no address"))?;
        let socket = if addr.is_ipv4() {
            TcpSocket::new_v4()?
        } else {
            TcpSocket::new_v6()?
        };
        if small_buffer {
            socket.set_recv_buffer_size(4096)?;
        }
        let stream = socket.connect(addr).await?;
        stream.set_nodelay(true)?;
        let mut p = Self {
            stream,
            buf: Vec::with_capacity(16 * 1024),
            out: Vec::new(),
            compressed: false,
            place: [0.0; 3],
        };
        let (v, ids) = (job.v, &job.v.data.ids);
        let mut hello = Vec::new();
        varint(v.data.protocol, &mut hello);
        string(&job.target.host, &mut hello);
        hello.extend_from_slice(&job.target.port.to_be_bytes());
        varint(2, &mut hello);
        p.send(0, &hello);
        let mut start = Vec::new();
        string(name, &mut start);
        start.extend_from_slice(&[0; 16]);
        p.send(0, &start);
        p.flush().await?;
        loop {
            match p.next().await? {
                (3, _) => p.compressed = true,
                (2, _) => break,
                (id, body) => {
                    let text = String::from_utf8_lossy(&body).into_owned();
                    return Err(bad(format!("login ended with packet {id}: {text}")));
                }
            }
        }
        p.send(3, &[]); // Login Acknowledged
        p.flush().await?;
        loop {
            let (id, _) = p.next().await?;
            if id == ids.cfg_known_packs {
                let mut packs = vec![1];
                for s in ["minecraft", "core", v.data.name] {
                    string(s, &mut packs);
                }
                p.send(ids.cfg_sb_known_packs, &packs);
                p.flush().await?;
            } else if id == ids.cfg_finish {
                p.send(ids.cfg_sb_finish, &[]);
                p.flush().await?;
                break;
            } else if id == ids.cfg_disconnect {
                return Err(bad("disconnected during configuration"));
            }
        }
        loop {
            let (id, body) = p.next().await?;
            if id == ids.player_position {
                let (teleport, n) = read_varint(&body)?.ok_or_else(|| bad("empty teleport"))?;
                for (place, b) in p.place.iter_mut().zip(body[n..].as_chunks::<8>().0) {
                    *place = f64::from_be_bytes(*b);
                }
                let mut accept = Vec::new();
                varint(teleport, &mut accept);
                if v.layout.teleport_ack_has_position {
                    accept.extend_from_slice(&body[n..n + 24]);
                    accept.extend_from_slice(&[0; 8]);
                }
                p.send(ids.sb_accept_teleport, &accept);
                p.flush().await?;
            } else if id == ids.chunk_batch_finished {
                return Ok(p);
            }
        }
    }

    /// Handles everything that has arrived; returns chat latencies in ms.
    fn receive(&mut self, job: &Job, latency: &mut Vec<f64>) -> std::io::Result<()> {
        let ids = &job.v.data.ids;
        let (mut at, mut packets, mut moves, mut chat) = (0, 0, 0, 0);
        while let Some(p) = self.parse(at)? {
            at = p.body.end;
            packets += 1;
            let Some(id) = p.id else { continue };
            if id == ids.entity_move
                || id == ids.entity_move_rot
                || id == ids.entity_rot
                || id == ids.entity_sync
            {
                moves += 1;
            } else if id == ids.keep_alive {
                let body = self.buf[p.body].to_vec();
                self.send(ids.sb_keep_alive, &body);
            } else if id == ids.system_chat {
                chat += 1;
                let text = String::from_utf8_lossy(&self.buf[p.body]).into_owned();
                let sent = text.split("t=").nth(1).and_then(|t| {
                    let digits = t.split(|c: char| !c.is_ascii_digit()).next()?;
                    digits.parse::<u64>().ok()
                });
                if let Some(sent) = sent
                    && job.measuring.load(Ordering::Relaxed)
                {
                    let now = job.epoch.elapsed().as_micros() as u64;
                    latency.push(now.saturating_sub(sent) as f64 / 1e3);
                }
            } else if id == ids.disconnect {
                return Err(bad("disconnected by the server"));
            }
        }
        self.buf.drain(..at);
        let t = &job.totals;
        t.packets.fetch_add(packets, Ordering::Relaxed);
        t.moves.fetch_add(moves, Ordering::Relaxed);
        t.chat.fetch_add(chat, Ordering::Relaxed);
        Ok(())
    }

    /// Walks in a circle around the spawn and chats until told to stop.
    async fn play(mut self, job: &Job, index: usize) -> std::io::Result<Vec<f64>> {
        let ids = &job.v.data.ids;
        let [x, y, z] = self.place;
        let mut latency = Vec::new();
        let mut step = tokio::time::interval(STEP);
        step.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Spread over rings of 4 to 60 blocks, all within the default view distance.
        let radius = 4.0 + (index % 57) as f64;
        let mut angle = index as f64 * 2.4;
        // Not everyone at the same moment.
        let offset = job.chat_interval.mul_f64((index as f64 * 0.618).fract());
        let mut next_chat = Instant::now() + offset;
        while !job.stop.load(Ordering::Relaxed) {
            tokio::select! {
                n = self.stream.read_buf(&mut self.buf) => {
                    let n = n?;
                    if n == 0 {
                        return Err(ErrorKind::UnexpectedEof.into());
                    }
                    job.totals.bytes.fetch_add(n as u64, Ordering::Relaxed);
                    self.receive(job, &mut latency)?;
                }
                _ = step.tick() => {
                    angle += 0.216 / radius; // walking speed: 4.3 blocks per second
                    let (sin, cos) = angle.sin_cos();
                    let mut m = Vec::with_capacity(33);
                    for c in [x + radius * cos, y, z + radius * sin] {
                        m.extend_from_slice(&c.to_be_bytes());
                    }
                    let yaw = (angle.to_degrees() % 360.0) as f32;
                    m.extend_from_slice(&yaw.to_be_bytes());
                    m.extend_from_slice(&0f32.to_be_bytes());
                    m.push(1);
                    self.send(ids.sb_move_pos_rot, &m);
                    if Instant::now() >= next_chat {
                        next_chat += job.chat_interval;
                        let mut chat = Vec::new();
                        let now = job.epoch.elapsed().as_micros();
                        string(&format!("t={now} hello from {index}"), &mut chat);
                        // Timestamp, salt, no signature, nothing seen.
                        chat.extend_from_slice(&[0; 16 + 1 + 5]);
                        self.send(ids.sb_chat, &chat);
                    }
                }
            }
            if !self.out.is_empty() {
                self.flush().await?;
            }
        }
        Ok(latency)
    }
}

impl Results {
    /// For the website.
    pub fn key_figures(&self) -> serde_json::Value {
        serde_json::json!({
            "players": self.players,
            "seconds": self.duration_s,
            "cpuPercent": self.cpu_pct.mean,
            "peakMiB": self.rss_peak_mb,
            "packetsPerSecond": self.packets_per_s,
            "chatMs": self.chat_latency_ms.p50,
            "lost": self.lost.values().sum::<usize>(),
        })
    }
}

#[derive(Debug, Serialize)]
pub struct Results {
    pub server: String,
    pub command: String,
    players: usize,
    stalled: usize,
    protocol: i32,
    duration_s: f64,
    chat_interval_s: f64,
    binary_size_mb: Option<f64>,
    /// Until the last client was in the world.
    join_all_s: f64,
    rss_idle_mb: f64,
    rss_load_mb: Summary,
    /// Over the whole run, joining included.
    rss_peak_mb: f64,
    rss_after_leaving_mb: f64,
    cpu_pct: Summary,
    chat_latency_ms: Summary,
    chat_samples: usize,
    packets_per_s: f64,
    moves_per_s: f64,
    chat_lines_per_s: f64,
    mb_per_s: f64,
    client_cpu_pct: f64,
    /// Clients that read normally but lost their connection, by reason.
    lost: BTreeMap<String, usize>,
    /// Clients that had stopped reading and were disconnected by the server.
    stalled_disconnected: usize,
    /// Players the server still counts after everyone left.
    online_after_leaving: u64,
}

pub fn run_all(root: &Path, o: &Options, ctx: &Ctx) -> Result<Vec<Results>> {
    ctx.log(format!(
        "players benchmark: {:?} players for {} s, each chatting every {} s",
        o.players, o.duration, o.chat_interval
    ));
    o.players.iter().map(|&n| run(root, o, n, ctx)).collect()
}

async fn online(target: &Target) -> std::io::Result<u64> {
    let p = client::ping(target).await?;
    let v: serde_json::Value = serde_json::from_str(&p.status)?;
    v["players"]["online"]
        .as_u64()
        .ok_or_else(|| bad("status has no player count"))
}

fn run(root: &Path, o: &Options, players: usize, ctx: &Ctx) -> Result<Results> {
    let secs = |s: f64| Duration::from_secs_f64(s.max(0.0));
    if players == 0 {
        bail!("at least one player is needed");
    }
    let Some(v) = versions::get(o.protocol) else {
        bail!("protocol {} cannot enter the world", o.protocol);
    };
    let spec = Spec::new(root, o)?;
    let t0 = Instant::now();
    let mut child = spec.launch(ctx)?;
    spec.wait_ready(&mut child, t0, ctx)?;
    let pid = child.0.id();
    let sampler = Sampler::start(pid);
    let at = |t: Instant| (t - sampler.t0).as_secs_f64();
    ctx.log(format!("  {players} players: idle {} s ...", o.idle));
    ctx.sleep(secs(o.idle))?;

    let cpus = sys::client_cpus(spec.cpus.as_deref());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(o.threads.max(1))
        .enable_all()
        .on_thread_start(move || {
            if let Some(c) = &cpus {
                let _ = sys::pin_thread(c);
            }
        })
        .build()?;
    let job = Job {
        target: o.target(),
        v,
        epoch: Instant::now(),
        chat_interval: secs(o.chat_interval.max(0.1)),
        measuring: Arc::default(),
        stop: Arc::default(),
        totals: Arc::default(),
    };

    let join_start = Instant::now();
    let gate = Arc::new(tokio::sync::Semaphore::new(JOINS_AT_ONCE));
    let (joined_tx, joined_rx) = std::sync::mpsc::channel();
    let mut tasks = Vec::new();
    for i in 0..players + o.stalled {
        let (job, gate, joined) = (job.clone(), gate.clone(), joined_tx.clone());
        tasks.push(rt.spawn(async move {
            let stalled = i >= players;
            let permit = gate.acquire().await;
            let p = tokio::time::timeout(
                JOIN_TIMEOUT,
                Player::join(&job, &format!("Bot{i}"), stalled),
            )
            .await
            .unwrap_or_else(|_| Err(ErrorKind::TimedOut.into()));
            drop(permit);
            let _ = joined.send(p.is_ok());
            let p = p?;
            if stalled {
                // Never reads again; the socket stays open until the end.
                while !job.stop.load(Ordering::Relaxed) {
                    tokio::time::sleep(STEP).await;
                }
                return Ok(Vec::new());
            }
            p.play(&job, i).await
        }));
    }
    drop(joined_tx);
    let joined = joined_rx.iter().take(tasks.len()).filter(|ok| *ok).count();
    let join_all = join_start.elapsed();
    ctx.log(format!(
        "  {joined} of {} joined in {:.2} s, load {} s ...",
        tasks.len(),
        join_all.as_secs_f64(),
        o.duration
    ));

    ctx.sleep(Duration::from_secs(1))?; // let the join burst settle
    let load_start = Instant::now();
    let own_before = sys::own_cpu_s();
    let before = job.totals.read();
    job.measuring.store(true, Ordering::Relaxed);
    ctx.sleep(secs(o.duration))?;
    let load_end = Instant::now();
    let after = job.totals.read();
    let own_after = sys::own_cpu_s();
    job.measuring.store(false, Ordering::Relaxed);
    let took = (load_end - load_start).as_secs_f64();
    let still_online = rt.block_on(online(&job.target))? as usize;

    job.stop.store(true, Ordering::Relaxed);
    let (mut latency, mut lost) = (Vec::new(), BTreeMap::new());
    for t in tasks {
        match rt.block_on(t)? {
            Ok(l) => latency.extend(l),
            Err(e) => *lost.entry(e.to_string()).or_insert(0) += 1,
        }
    }
    let lost_count: usize = lost.values().sum();
    ctx.sleep(secs(o.cooldown))?;
    let online_after_leaving = rt.block_on(online(&job.target))?;
    let rss_after =
        sys::tree_stats(pid).context("the server exited")?.rss as f64 / (1 << 20) as f64;

    let (idle_end, from, to) = (at(join_start), at(load_start), at(load_end));
    let samples = sampler.finish();
    let window = |f: fn(&Sample) -> f64, from: f64, to: f64| {
        let w = samples.iter().filter(|s| s.t > from && s.t <= to);
        describe(&w.map(f).collect::<Vec<_>>())
    };
    let [packets, bytes, moves, chat] =
        std::array::from_fn(|i| (after[i] - before[i]) as f64 / took);
    let r = Results {
        server: spec.label.clone(),
        command: spec.command_line(),
        players,
        stalled: o.stalled,
        protocol: o.protocol,
        duration_s: took,
        chat_interval_s: o.chat_interval,
        binary_size_mb: std::fs::metadata(&spec.program)
            .ok()
            .map(|m| m.len() as f64 / (1 << 20) as f64),
        join_all_s: join_all.as_secs_f64(),
        rss_idle_mb: window(|s| s.rss_mb, 0.0, idle_end).p50,
        rss_load_mb: window(|s| s.rss_mb, from, to),
        rss_peak_mb: window(|s| s.rss_mb, 0.0, f64::MAX).max,
        rss_after_leaving_mb: rss_after,
        cpu_pct: window(|s| s.cpu, from, to),
        chat_samples: latency.len(),
        chat_latency_ms: describe(&latency),
        packets_per_s: packets,
        moves_per_s: moves,
        chat_lines_per_s: chat,
        mb_per_s: bytes / 1e6,
        client_cpu_pct: 100.0 * (own_after - own_before) / took,
        stalled_disconnected: (players + o.stalled).saturating_sub(still_online + lost_count),
        lost,
        online_after_leaving,
    };
    ctx.log(format!(
        "  CPU {}% of one core, RSS idle {} / load {} / peak {} / after leaving {} MiB",
        fmt(r.cpu_pct.mean, 1),
        fmt(r.rss_idle_mb, 2),
        fmt(r.rss_load_mb.mean, 2),
        fmt(r.rss_peak_mb, 2),
        fmt(r.rss_after_leaving_mb, 2),
    ));
    ctx.log(format!(
        "  delivered {} packets/s ({} moves/s, {} chat lines/s, {} MB/s), chat p50 {} ms p99 {} ms",
        fmt(packets, 0),
        fmt(moves, 0),
        fmt(chat, 0),
        fmt(r.mb_per_s, 2),
        fmt(r.chat_latency_ms.p50, 2),
        fmt(r.chat_latency_ms.p99, 2),
    ));
    ctx.log(format!(
        "  lost {lost_count} {:?}, stalled clients disconnected {}/{}, online after leaving {}, load generator CPU {}%",
        r.lost,
        r.stalled_disconnected,
        r.stalled,
        r.online_after_leaving,
        fmt(r.client_cpu_pct, 0),
    ));
    Ok(r)
}

pub fn render(all: &[Results], pdf: &mut Pdf) {
    let Some(first) = all.first() else { return };
    // At most five player counts fit next to each other.
    for part in all.chunks(5) {
        let mut columns = vec!["metric".to_owned()];
        columns.extend(part.iter().map(|r| format!("{} players", r.players)));
        let columns: Vec<&str> = columns.iter().map(String::as_str).collect();
        let row = |label: &str, f: &dyn Fn(&Results) -> String| {
            let mut row = vec![label.to_owned()];
            row.extend(part.iter().map(f));
            row
        };
        let load = vec![
            row("time until all joined (s)", &|r| fmt(r.join_all_s, 2)),
            row("CPU mean (% of 1 core)", &|r| fmt(r.cpu_pct.mean, 1)),
            row("CPU max (% of 1 core)", &|r| fmt(r.cpu_pct.max, 1)),
            row("packets delivered/s", &|r| fmt(r.packets_per_s, 0)),
            row("  movement/s", &|r| fmt(r.moves_per_s, 0)),
            row("  chat lines/s", &|r| fmt(r.chat_lines_per_s, 0)),
            row("sent to clients (MB/s)", &|r| fmt(r.mb_per_s, 2)),
            row("chat latency p50 (ms)", &|r| fmt(r.chat_latency_ms.p50, 2)),
            row("chat latency p99 (ms)", &|r| fmt(r.chat_latency_ms.p99, 2)),
        ];
        let memory = vec![
            row("idle, nobody joined", &|r| fmt(r.rss_idle_mb, 2)),
            row("under load, mean", &|r| fmt(r.rss_load_mb.mean, 2)),
            row("peak", &|r| fmt(r.rss_peak_mb, 2)),
            row("after everyone left", &|r| fmt(r.rss_after_leaving_mb, 2)),
        ];
        let health = vec![
            row("connections lost", &|r| {
                r.lost.values().sum::<usize>().to_string()
            }),
            row("stalled clients disconnected", &|r| {
                format!("{} of {}", r.stalled_disconnected, r.stalled)
            }),
            row("still online after leaving", &|r| {
                r.online_after_leaving.to_string()
            }),
            row("load generator CPU (%)", &|r| fmt(r.client_cpu_pct, 0)),
        ];
        pdf::table_page(
            pdf,
            &format!(
                "Player performances: {} s each, all in sight",
                fmt(first.duration_s, 0)
            ),
            &[
                ("Load", &columns, load),
                ("Memory, RSS (MiB)", &columns, memory),
                ("Connections", &columns, health),
            ],
        );
    }
}
