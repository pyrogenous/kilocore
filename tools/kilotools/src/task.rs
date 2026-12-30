//! What a job (build, benchmark, data generation) needs from whoever started it: a
//! place for its output and a way to be stopped. The CLI prints, the GUI shows a log.

use crate::sys;
use anyhow::{Context as _, Result, bail};
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const POLL: Duration = Duration::from_millis(50);

#[derive(Clone)]
pub struct Ctx {
    log: Arc<dyn Fn(String) + Send + Sync>,
    cancel: Arc<AtomicBool>,
}

impl Ctx {
    pub fn new(log: impl Fn(String) + Send + Sync + 'static, cancel: Arc<AtomicBool>) -> Self {
        Self {
            log: Arc::new(log),
            cancel,
        }
    }

    pub fn stdout() -> Self {
        Self::new(|l| println!("{l}"), Arc::default())
    }

    pub fn log(&self, line: impl Into<String>) {
        (self.log)(line.into());
    }

    /// Fails once the job was asked to stop.
    pub fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            bail!("stopped");
        }
        Ok(())
    }

    pub fn sleep(&self, d: Duration) -> Result<()> {
        let end = Instant::now() + d;
        loop {
            self.check()?;
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(POLL));
        }
    }

    /// Runs a command, logging its output line by line. Stopping the job kills it.
    pub fn run(&self, name: &str, cmd: &mut Command) -> Result<()> {
        self.check()?;
        self.log(format!("==> {name}"));
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {:?}", cmd.get_program()))?;
        let mut child = KillOnDrop(child);
        let (tx, rx) = mpsc::channel();
        let forward = |stream: Box<dyn Read + Send>, tx: mpsc::Sender<String>| {
            std::thread::spawn(move || {
                let mut r = BufReader::new(stream);
                let mut line = Vec::new();
                while matches!(r.read_until(b'\n', &mut line), Ok(n) if n > 0) {
                    let text = String::from_utf8_lossy(&line).trim_end().to_owned();
                    line.clear();
                    if tx.send(text).is_err() {
                        break;
                    }
                }
            });
        };
        forward(Box::new(child.0.stdout.take().unwrap()), tx.clone());
        forward(Box::new(child.0.stderr.take().unwrap()), tx);
        loop {
            self.check()?;
            match rx.recv_timeout(POLL) {
                Ok(line) => self.log(line),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        // Both pipes are closed; the process is gone or about to be.
        let status = loop {
            self.check()?;
            if let Some(status) = child.0.try_wait()? {
                break status;
            }
            std::thread::sleep(POLL);
        };
        if !status.success() {
            bail!("{name} failed ({status})");
        }
        Ok(())
    }
}

/// A child process that does not outlive its owner, children included.
pub struct KillOnDrop(pub Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            sys::kill_tree(self.0.id());
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}
