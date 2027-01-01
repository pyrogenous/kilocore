//! The server console: one command per line on stdin, answers on stdout.
//!
//! The reader has a thread of its own. A read from a terminal cannot be cancelled, and
//! on Tokio's blocking pool it would keep the runtime from shutting down.

use crate::net::login::valid_name;
use crate::net::play::GameMode;
use crate::players::Players;
use std::fmt::Write as _;
use std::io::{self, BufRead, Read, Write};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Notify;

/// Longer lines are refused, so that endless input cannot fill the memory.
const MAX_LINE: usize = 1024;
const STACK: usize = 256 * 1024;

const HELP: &str = "\
op <player>                 let a player use /gamemode
deop <player>               take that back
gamemode <mode> <player>    survival, creative, adventure or spectator
say <message>               send a message to everyone
list                        show who is online
kick <player> [reason]      disconnect a player
save                        save the world now; it also happens by itself
status                      show uptime, memory, chunks and players (also: stats)
help                        show this list
stop                        disconnect everyone and stop the server (also: exit)";

#[derive(Debug, PartialEq)]
enum Command {
    Hub(HubCommand),
    Save,
    Status,
    Help,
    Stop,
}

/// Commands about players, which only the hub can carry out.
#[derive(Debug, PartialEq)]
pub enum HubCommand {
    Op(String),
    Deop(String),
    GameMode(GameMode, String),
    Say(String),
    List,
    Kick(String, Option<String>),
}

/// `None` for a blank line; the error is a hint for whoever typed it.
fn parse(line: &str) -> Result<Option<Command>, String> {
    // Arrow keys and the like arrive as escape codes, and Windows shells may start
    // piped text with a byte order mark.
    let line: String = line
        .chars()
        .map(|c| if c == '\t' { ' ' } else { c })
        .filter(|c| !c.is_control() && *c != '\u{feff}')
        .collect();
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let line = line.strip_prefix('/').unwrap_or(line);
    let (name, rest) = split_word(line);
    let (first, more) = split_word(rest);
    let player = |name: &str| valid_name(name).then(|| name.to_owned());
    let (command, usage) = match name {
        "op" | "deop" => (
            player(first).filter(|_| more.is_empty()).map(|p| {
                Command::Hub(match name {
                    "op" => HubCommand::Op(p),
                    _ => HubCommand::Deop(p),
                })
            }),
            "<player>",
        ),
        "gamemode" => (
            GameMode::by_name(first)
                .zip(player(more))
                .map(|(mode, p)| Command::Hub(HubCommand::GameMode(mode, p))),
            "survival|creative|adventure|spectator <player>",
        ),
        "say" => (
            (!rest.is_empty()).then(|| Command::Hub(HubCommand::Say(rest.to_owned()))),
            "<message>",
        ),
        "kick" => (
            player(first).map(|p| {
                let reason = (!more.is_empty()).then(|| more.to_owned());
                Command::Hub(HubCommand::Kick(p, reason))
            }),
            "<player> [reason]",
        ),
        "list" | "save" | "status" | "stats" | "help" | "stop" | "exit" => (
            rest.is_empty().then_some(match name {
                "list" => Command::Hub(HubCommand::List),
                "help" => Command::Help,
                "save" => Command::Save,
                "stop" | "exit" => Command::Stop,
                _ => Command::Status,
            }),
            "",
        ),
        _ => {
            return Err(format!("Unknown command \"{name}\". Type help for a list."));
        }
    };
    match command {
        Some(c) => Ok(Some(c)),
        None => Err(format!("Usage: {name} {usage}").trim_end().to_owned()),
    }
}

/// The first word, and what follows it without the spaces in between.
fn split_word(s: &str) -> (&str, &str) {
    let (word, rest) = s.split_once(' ').unwrap_or((s, ""));
    (word, rest.trim_start())
}

/// Reads commands until stdin ends. `stop` is notified when one asks to stop.
pub fn spawn(players: Arc<Players>, stop: Arc<Notify>, started: Instant) {
    // Reading from the terminal while in the background (`kilocore &`) would suspend
    // the whole server. With the signal ignored, the read fails instead.
    #[cfg(unix)]
    // SAFETY: ignoring a signal installs no handler.
    unsafe {
        libc::signal(libc::SIGTTIN, libc::SIG_IGN);
    }
    let thread = std::thread::Builder::new()
        .name("console".into())
        .stack_size(STACK);
    let result = thread.spawn(move || {
        let end = run(io::stdin().lock(), io::stdout(), &players, started);
        match end {
            Ok(End::Stop) => stop.notify_one(),
            Ok(End::Eof) => tracing::debug!("console closed: end of input"),
            Err(e) => tracing::debug!("console closed: {e}"),
        }
    });
    if let Err(e) = result {
        tracing::warn!("no console: {e}");
    }
}

#[derive(Debug, PartialEq)]
enum End {
    Stop,
    Eof,
}

fn run(
    mut input: impl BufRead,
    mut out: impl Write,
    players: &Players,
    started: Instant,
) -> io::Result<End> {
    // A closed stdout must not end the server, so failed writes are ignored.
    let mut answer = |text: &str| {
        let _ = writeln!(out, "{text}").and_then(|()| out.flush());
    };
    let mut line = Vec::new();
    loop {
        line.clear();
        let limit = MAX_LINE as u64 + 1;
        match input.by_ref().take(limit).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(End::Eof),
            Ok(_) => {}
            // Text a Windows terminal could not turn into UTF-8. It is used up.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => continue,
            Err(e) => return Err(e),
        }
        if line.len() > MAX_LINE && line.last() != Some(&b'\n') {
            input.skip_until(b'\n')?;
            answer("This line is too long.");
            continue;
        }
        match parse(&String::from_utf8_lossy(&line)) {
            Ok(None) => {}
            Ok(Some(Command::Help)) => answer(HELP),
            Ok(Some(Command::Status)) => answer(&status(players, started)),
            Ok(Some(Command::Save)) => match players.save() {
                Ok(n) => answer(&format!("Saved the world ({n} changed chunks).")),
                Err(e) => answer(&format!("The world could not be saved: {e}")),
            },
            Ok(Some(Command::Stop)) => return Ok(End::Stop),
            // Waiting for the answer keeps piped commands from piling up.
            Ok(Some(Command::Hub(c))) => match players.console(c) {
                Some(text) if !text.is_empty() => answer(&text),
                _ => {}
            },
            Err(hint) => answer(&hint),
        }
    }
}

fn status(players: &Players, started: Instant) -> String {
    let s = started.elapsed().as_secs();
    let mut text = "Up for ".to_owned();
    if s >= 86400 {
        let _ = write!(text, "{} d ", s / 86400);
    }
    let _ = write!(
        text,
        "{:02}:{:02}:{:02}, memory: ",
        s / 3600 % 24,
        s / 60 % 60,
        s % 60
    );
    let _ = match rss() {
        Some(b) => write!(text, "{:.1} MiB", b as f64 / 1048576.0),
        None => write!(text, "unknown"),
    };
    let _ = write!(
        text,
        ", chunks: {}, players: {} of {}",
        players.world.chunks(),
        players.online(),
        players.max
    );
    text
}

/// Memory of this process that is in RAM, in bytes.
#[cfg(windows)]
fn rss() -> Option<u64> {
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: a plain data structure with the size the API is told.
    unsafe {
        let mut mem: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        mem.cb = size;
        let ok = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut mem, size) != 0;
        ok.then_some(mem.WorkingSetSize as u64)
    }
}

#[cfg(target_os = "linux")]
fn rss() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?;
    let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
    Some(kib * 1024)
}

#[cfg(target_os = "macos")]
fn rss() -> Option<u64> {
    let size = size_of::<libc::proc_taskinfo>() as i32;
    // SAFETY: a plain data structure with the size the API is told.
    unsafe {
        let mut info: libc::proc_taskinfo = std::mem::zeroed();
        let n = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        (n == size).then_some(info.pti_resident_size)
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn rss() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests;
