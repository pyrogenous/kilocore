//! Startup benchmark: start the server N times, time until it answers a ping, and
//! record its memory.

use super::Options;
use super::pdf::{self, Pdf};
use super::server::Spec;
use super::stats::{Summary, describe, fmt};
use crate::sys;
use crate::task::Ctx;
use anyhow::{Context as _, Result};
use serde::Serialize;
use std::path::Path;
use std::time::{Duration, Instant};

const MIB: f64 = (1 << 20) as f64;

#[derive(Debug, Serialize)]
pub struct Run {
    run: usize,
    port_open_ms: f64,
    first_status_ms: f64,
    rss_ready_mb: f64,
    rss_settled_mb: f64,
    threads: u32,
    handles: u32,
}

#[derive(Debug, Serialize)]
pub struct Summaries {
    port_open_ms: Summary,
    first_status_ms: Summary,
    rss_ready_mb: Summary,
    rss_settled_mb: Summary,
}

#[derive(Debug, Serialize)]
pub struct Results {
    kind: &'static str,
    pub server: String,
    pub command: String,
    binary_size_mb: Option<f64>,
    runs: Vec<Run>,
    summary: Summaries,
}

impl Results {
    /// For the website.
    pub fn key_figures(&self) -> serde_json::Value {
        serde_json::json!({
            "runs": self.runs.len(),
            "readyMs": self.summary.first_status_ms.p50,
            "idleMiB": self.summary.rss_settled_mb.p50,
            "programMiB": self.binary_size_mb,
        })
    }
}

pub fn run(root: &Path, o: &Options, ctx: &Ctx) -> Result<Results> {
    ctx.log(format!("startup benchmark: {} runs", o.runs));
    let spec = Spec::new(root, o)?;
    let mut runs = Vec::new();
    for i in 1..=o.runs.max(1) {
        let t0 = Instant::now();
        let mut child = spec.launch(ctx)?;
        let ready = spec.wait_ready(&mut child, t0, ctx)?;
        let at_ready = sys::tree_stats(child.0.id()).context("the server exited")?;
        ctx.sleep(Duration::from_secs_f64(o.settle.max(0.0)))?;
        let settled = sys::tree_stats(child.0.id()).context("the server exited")?;
        let r = Run {
            run: i,
            port_open_ms: ready.port_open_ms,
            first_status_ms: ready.first_status_ms,
            rss_ready_mb: at_ready.rss as f64 / MIB,
            rss_settled_mb: settled.rss as f64 / MIB,
            threads: settled.threads,
            handles: settled.handles,
        };
        ctx.log(format!(
            "  run {i:>2}/{}: ready in {:8.2} ms, RSS {:6.2} MiB, {} threads",
            o.runs.max(1),
            r.first_status_ms,
            r.rss_settled_mb,
            r.threads
        ));
        runs.push(r);
        drop(child);
        ctx.sleep(Duration::from_millis(200))?; // let the system release the port
    }
    let of = |f: fn(&Run) -> f64| describe(&runs.iter().map(f).collect::<Vec<_>>());
    let summary = Summaries {
        port_open_ms: of(|r| r.port_open_ms),
        first_status_ms: of(|r| r.first_status_ms),
        rss_ready_mb: of(|r| r.rss_ready_mb),
        rss_settled_mb: of(|r| r.rss_settled_mb),
    };
    Ok(Results {
        kind: "startup",
        server: spec.label.clone(),
        command: spec.command_line(),
        binary_size_mb: std::fs::metadata(&spec.program)
            .ok()
            .map(|m| m.len() as f64 / MIB),
        runs,
        summary,
    })
}

pub fn render(r: &Results, pdf: &mut Pdf) {
    let row = |label: &str, s: &Summary| {
        let mut row = vec![label.to_owned()];
        row.extend([s.min, s.mean, s.p50, s.p90, s.max, s.stdev].map(|v| fmt(v, 2)));
        row
    };
    let s = &r.summary;
    let last = r.runs.last();
    let item = |k: &str, v: String| vec![k.to_owned(), v];
    let count = |f: fn(&Run) -> u32| last.map_or("-".into(), |l| f(l).to_string());
    let mut page = pdf.page("Startup performances");
    let y = pdf::tables(
        &mut page,
        &[
            (
                "Cold start timings and memory",
                &["metric", "min", "mean", "p50", "p90", "max", "stdev"],
                vec![
                    row("TCP port open (ms)", &s.port_open_ms),
                    row("first status reply (ms)", &s.first_status_ms),
                    row("RSS at ready (MiB)", &s.rss_ready_mb),
                    row("RSS idle after settle (MiB)", &s.rss_settled_mb),
                ],
            ),
            (
                "Process",
                &["item", "value"],
                vec![
                    item("runs", r.runs.len().to_string()),
                    item(
                        "binary size (MiB)",
                        r.binary_size_mb.map_or("-".into(), |v| fmt(v, 2)),
                    ),
                    item("threads (idle)", count(|l| l.threads)),
                    item("handles / fds (idle)", count(|l| l.handles)),
                ],
            ),
        ],
    );

    type Field = fn(&Run) -> f64;
    type Series = (&'static str, Field, u32);
    let charts: [(&str, Series, Series); 2] = [
        (
            "ms since spawn",
            ("first status reply", |r| r.first_status_ms, pdf::LIGHT),
            ("TCP port open", |r| r.port_open_ms, pdf::BLACK),
        ),
        (
            "MiB",
            ("RSS idle", |r| r.rss_settled_mb, pdf::LIGHT),
            ("RSS at ready", |r| r.rss_ready_mb, pdf::BLACK),
        ),
    ];
    for (i, (unit, bars, line)) in charts.into_iter().enumerate() {
        let points =
            |f: Field| -> Vec<(f64, f64)> { r.runs.iter().map(|x| (x.run as f64, f(x))).collect() };
        let (b, l) = (points(bars.1), points(line.1));
        let top = b.iter().chain(&l).map(|p| p.1).fold(0.0, f64::max);
        let area = [110.0, y + 20.0 + 205.0 * i as f64, 428.0, 140.0];
        let ax = page.axes(
            area,
            (0.4, r.runs.len() as f64 + 0.6, 1.0),
            top * 1.05,
            "run",
            unit,
        );
        ax.bars(&mut page, &b, 0.8, bars.2);
        ax.line(&mut page, &l, line.2, 1.2);
        page.legend(
            pdf::RIGHT,
            area[1] - 8.0,
            &[(bars.0, bars.2), (line.0, line.2)],
        );
    }
    pdf.add(page);
}
