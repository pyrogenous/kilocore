//! Systems without a dedicated implementation (macOS): numbers come from `ps`, and
//! processes are not pinned to CPUs.

use super::{Core, Stats};
use std::io;
use std::process::Command;

fn ps(args: &[&str]) -> Option<String> {
    let out = Command::new("ps").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `[[dd-]hh:]mm:ss.cc` in seconds.
fn seconds(s: &str) -> f64 {
    s.split([':', '-'])
        .rev()
        .zip([1.0, 60.0, 3600.0, 86400.0])
        .map(|(v, unit)| v.parse::<f64>().unwrap_or(0.0) * unit)
        .sum()
}

pub fn descendants(pid: u32) -> Vec<u32> {
    let text = ps(&["-axo", "pid=,ppid="]).unwrap_or_default();
    let all: Vec<(u32, u32)> = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
        })
        .collect();
    let mut found = Vec::new();
    let mut queue = vec![pid];
    while let Some(parent) = queue.pop() {
        for &(p, pp) in &all {
            if pp == parent && !found.contains(&p) {
                found.push(p);
                queue.push(p);
            }
        }
    }
    found
}

pub fn stats(pid: u32) -> Option<Stats> {
    let text = ps(&["-o", "rss=,utime=,time=", "-p", &pid.to_string()])?;
    let mut f = text.split_whitespace();
    let rss = f.next()?.parse::<u64>().ok()? * 1024;
    let user_s = seconds(f.next()?);
    let total = seconds(f.next()?);
    Some(Stats {
        user_s,
        kernel_s: (total - user_s).max(0.0),
        rss,
        threads: 0,
        handles: 0,
    })
}

pub fn kill(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
}

pub fn pin_process(_pid: u32, _cpus: &[usize]) -> io::Result<()> {
    Err(io::Error::other("CPU pinning is not supported here"))
}

pub fn pin_thread(_cpus: &[usize]) -> io::Result<()> {
    Ok(())
}

pub fn cores() -> Vec<Core> {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    (0..n)
        .map(|c| Core {
            class: 0,
            logical: vec![c],
        })
        .collect()
}
