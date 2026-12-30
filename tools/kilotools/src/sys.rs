//! The operating-system parts of benchmarking: CPU topology and pinning, and the
//! CPU time, memory, threads and handles of a process and its children.

#[cfg(target_os = "linux")]
#[path = "sys_linux.rs"]
mod imp;
#[cfg(not(any(windows, target_os = "linux")))]
#[path = "sys_other.rs"]
mod imp;
#[cfg(windows)]
#[path = "sys_windows.rs"]
mod imp;

pub use imp::{pin_process, pin_thread};

/// A physical core. A higher class is a faster core (Intel P-cores, ARM big cores);
/// every class is the same on a CPU whose cores are all alike.
#[derive(Debug, Clone)]
pub struct Core {
    pub class: u32,
    pub logical: Vec<usize>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub user_s: f64,
    pub kernel_s: f64,
    pub rss: u64,
    pub threads: u32,
    /// Handles on Windows, file descriptors on Linux.
    pub handles: u32,
}

impl Stats {
    pub fn cpu_s(&self) -> f64 {
        self.user_s + self.kernel_s
    }
}

/// The process and its descendants added up; `None` once the process is gone.
pub fn tree_stats(pid: u32) -> Option<Stats> {
    let mut total = imp::stats(pid)?;
    for child in imp::descendants(pid) {
        if let Some(s) = imp::stats(child) {
            total.user_s += s.user_s;
            total.kernel_s += s.kernel_s;
            total.rss += s.rss;
            total.threads += s.threads;
            total.handles += s.handles;
        }
    }
    Some(total)
}

pub fn own_cpu_s() -> f64 {
    imp::stats(std::process::id()).map_or(0.0, |s| s.cpu_s())
}

/// Kills a process this tool started, and what that process started.
pub fn kill_tree(pid: u32) {
    let children = imp::descendants(pid);
    imp::kill(pid);
    for c in children {
        imp::kill(c);
    }
}

pub fn cores() -> Vec<Core> {
    imp::cores()
}

/// Default pinning. A single-threaded server gets one whole fast physical core (both
/// hyperthreads), so the scheduler cannot move it to a slow core and the load
/// generator cannot share its core. A multi-threaded one gets all fast cores.
/// `None` (no pinning) on a machine with one or two cores.
fn auto_cpus(cores: &[Core], workers: usize) -> Option<Vec<usize>> {
    if cores.len() < 3 {
        return None;
    }
    let top = cores.iter().map(|c| c.class).max()?;
    let fast: Vec<&Core> = cores.iter().filter(|c| c.class == top).collect();
    if workers == 1 {
        // Skip core 0 when possible: it takes most interrupts.
        return Some(fast.get(1).unwrap_or(&fast[0]).logical.clone());
    }
    if fast.len() == cores.len() {
        return None; // all cores alike, nothing to choose
    }
    let mut all: Vec<usize> = fast.iter().flat_map(|c| c.logical.clone()).collect();
    all.sort_unstable();
    Some(all)
}

/// `auto`, `none`, or a list such as `2,3` or `0-5`.
pub fn parse_cpus(arg: &str, workers: usize) -> anyhow::Result<Option<Vec<usize>>> {
    match arg.trim() {
        "auto" | "" => return Ok(auto_cpus(&cores(), workers)),
        "none" => return Ok(None),
        _ => {}
    }
    let mut out = Vec::new();
    for part in arg.split(',') {
        let (a, b) = part.split_once('-').unwrap_or((part, part));
        let range = (a.trim().parse::<usize>(), b.trim().parse::<usize>());
        match range {
            (Ok(a), Ok(b)) if a <= b && b < 1024 => out.extend(a..=b),
            _ => anyhow::bail!("bad CPU list {arg:?}: use auto, none, 2,3 or 0-5"),
        }
    }
    Ok(Some(out))
}

/// Every CPU the server does not use (`None`: no pinning).
pub fn client_cpus(server: Option<&[usize]>) -> Option<Vec<usize>> {
    let server = server?;
    let mut rest: Vec<usize> = cores()
        .into_iter()
        .flat_map(|c| c.logical)
        .filter(|c| !server.contains(c))
        .collect();
    rest.sort_unstable();
    (!rest.is_empty()).then_some(rest)
}

/// `[0, 1, 2, 5]` as `0-2,5`.
pub fn ranges(cpus: &[usize]) -> String {
    let mut groups: Vec<(usize, usize)> = Vec::new();
    let mut sorted = cpus.to_vec();
    sorted.sort_unstable();
    for c in sorted {
        match groups.last_mut() {
            Some((_, end)) if c == *end + 1 => *end = c,
            _ => groups.push((c, c)),
        }
    }
    let show = |&(a, b): &(usize, usize)| {
        if a == b {
            a.to_string()
        } else {
            format!("{a}-{b}")
        }
    };
    groups.iter().map(show).collect::<Vec<_>>().join(",")
}

/// TCP connections in TIME_WAIT with `port` on either side, from `netstat`.
pub fn time_wait(port: u16) -> Option<usize> {
    let out = std::process::Command::new("netstat")
        .arg("-an")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (colon, dot) = (format!(":{port}"), format!(".{port}"));
    Some(
        text.lines()
            .filter(|l| l.contains("TIME_WAIT"))
            .filter(|l| {
                l.split_whitespace()
                    .any(|w| w.ends_with(&colon) || w.ends_with(&dot))
            })
            .count(),
    )
}

/// Facts about this machine for the report.
pub fn machine_info() -> anyhow::Result<Vec<(String, String)>> {
    let mut sys = sysinfo::System::new()?;
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let cores = cores();
    let logical: usize = cores.iter().map(|c| c.logical.len()).sum();
    let top = cores.iter().map(|c| c.class).max().unwrap_or(0);
    let fast = cores.iter().filter(|c| c.class == top).count();
    let layout = if fast == cores.len() {
        "uniform cores".to_owned()
    } else {
        format!(
            "hybrid: {fast} fast + {} efficiency cores",
            cores.len() - fast
        )
    };
    let cpu = sys.cpus().first().map(|c| c.brand().trim().to_owned());
    let os = sysinfo::System::long_os_version().ok();
    Ok(vec![
        (
            "OS".into(),
            os.unwrap_or_else(|| std::env::consts::OS.into()),
        ),
        (
            "CPU".into(),
            cpu.unwrap_or_else(|| std::env::consts::ARCH.into()),
        ),
        (
            "Cores".into(),
            format!("{} physical / {logical} logical ({layout})", cores.len()),
        ),
        (
            "RAM".into(),
            format!("{:.1} GiB", sys.total_memory() as f64 / (1u64 << 30) as f64),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn core(class: u32, logical: &[usize]) -> Core {
        Core {
            class,
            logical: logical.to_vec(),
        }
    }

    #[test]
    fn picks_a_fast_core() {
        let hybrid = [
            core(1, &[0, 1]),
            core(1, &[2, 3]),
            core(0, &[4]),
            core(0, &[5]),
        ];
        assert_eq!(auto_cpus(&hybrid, 1), Some(vec![2, 3]));
        assert_eq!(auto_cpus(&hybrid, 4), Some(vec![0, 1, 2, 3]));
        assert_eq!(auto_cpus(&hybrid[..2], 1), None);
        let uniform = [core(0, &[0]), core(0, &[1]), core(0, &[2])];
        assert_eq!(auto_cpus(&uniform, 1), Some(vec![1]));
        assert_eq!(auto_cpus(&uniform, 0), None);
    }

    #[test]
    fn cpu_lists() {
        assert_eq!(parse_cpus("2,4-6", 1).unwrap(), Some(vec![2, 4, 5, 6]));
        assert_eq!(parse_cpus("none", 1).unwrap(), None);
        assert!(parse_cpus("x", 1).is_err());
        assert!(parse_cpus("5-2", 1).is_err());
        assert_eq!(ranges(&[5, 0, 1, 2]), "0-2,5");
    }

    #[test]
    fn measures_this_process() {
        let s = tree_stats(std::process::id()).unwrap();
        assert!(s.rss > 100_000, "{s:?}");
        assert!(!cores().is_empty());
    }
}
