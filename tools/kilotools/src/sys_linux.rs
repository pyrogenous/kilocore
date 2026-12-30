use super::{Core, Stats};
use std::fs;
use std::io;
use std::path::Path;

/// Fields of `/proc/<pid>/stat` after the command name (which may contain spaces).
fn stat(pid: u32) -> Option<Vec<String>> {
    let text = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &text[text.rfind(')')? + 1..];
    Some(rest.split_whitespace().map(str::to_owned).collect())
}

pub fn descendants(pid: u32) -> Vec<u32> {
    let all: Vec<(u32, u32)> = fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .filter_map(|p| Some((p, stat(p)?.get(1)?.parse().ok()?)))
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
    let f = stat(pid)?;
    let num = |i: usize| f.get(i)?.parse::<u64>().ok();
    // SAFETY: sysconf has no memory requirements.
    let (hz, page) = unsafe {
        (
            libc::sysconf(libc::_SC_CLK_TCK) as f64,
            libc::sysconf(libc::_SC_PAGESIZE) as u64,
        )
    };
    Some(Stats {
        user_s: num(11)? as f64 / hz,
        kernel_s: num(12)? as f64 / hz,
        rss: num(21)? * page,
        threads: num(17)? as u32,
        handles: fs::read_dir(format!("/proc/{pid}/fd")).map_or(0, |d| d.count()) as u32,
    })
}

pub fn kill(pid: u32) {
    // SAFETY: kill has no memory requirements.
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
}

/// `tid` 0 is the calling thread.
fn pin(tid: i32, cpus: &[usize]) -> io::Result<()> {
    // SAFETY: cpu_set_t is plain data; CPU numbers are checked against its size.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for &c in cpus {
            if c >= libc::CPU_SETSIZE as usize {
                return Err(io::Error::other(format!("cannot pin to CPU {c}")));
            }
            libc::CPU_SET(c, &mut set);
        }
        if libc::sched_setaffinity(tid, size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub fn pin_process(pid: u32, cpus: &[usize]) -> io::Result<()> {
    pin(pid as i32, cpus)
}

pub fn pin_thread(cpus: &[usize]) -> io::Result<()> {
    pin(0, cpus)
}

fn read_list(path: &Path) -> Option<Vec<usize>> {
    let mut out = Vec::new();
    for part in fs::read_to_string(path).ok()?.trim().split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        out.extend(a.parse::<usize>().ok()?..=b.parse::<usize>().ok()?);
    }
    Some(out)
}

pub fn cores() -> Vec<Core> {
    let n = std::thread::available_parallelism().map_or(1, |n| n.get());
    let cpus = read_list(Path::new("/sys/devices/system/cpu/online"));
    let mut seen = Vec::new();
    let mut out = Vec::new();
    for cpu in cpus.unwrap_or_else(|| (0..n).collect()) {
        if seen.contains(&cpu) {
            continue;
        }
        let dir = format!("/sys/devices/system/cpu/cpu{cpu}");
        let siblings = Path::new(&dir).join("topology/thread_siblings_list");
        let logical = read_list(&siblings).unwrap_or_else(|| vec![cpu]);
        seen.extend(&logical);
        let class = fs::read_to_string(Path::new(&dir).join("cpu_capacity"))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0);
        out.push(Core { class, logical });
    }
    out
}
