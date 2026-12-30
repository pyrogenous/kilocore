//! Builds the server with cargo: optional checks first, optional packaging after.

use crate::task::Ctx;
use anyhow::{Context as _, Result, bail};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

#[derive(Debug, Clone, Default, clap::Args)]
pub struct Options {
    /// Debug build instead of release
    #[arg(long)]
    pub dev: bool,
    /// cargo fmt --check, clippy (warnings are errors) and the tests first
    #[arg(long)]
    pub check: bool,
    /// Copy the binary to dist/ as kilocore-<target> with a .sha256
    #[arg(long)]
    pub package: bool,
    /// cargo clean first
    #[arg(long)]
    pub clean: bool,
    /// Target triple (default: this machine)
    #[arg(long)]
    pub target: Option<String>,
    /// Target folder (default: target, or target/build while a server runs from there)
    #[arg(long)]
    pub target_dir: Option<PathBuf>,
    /// Run the server after building; arguments for it go after --
    #[arg(long)]
    pub run: bool,
    /// Arguments for the server with --run
    #[arg(last = true)]
    pub run_args: Vec<String>,
}

pub fn host_triple() -> Result<String> {
    let out = Command::new("rustc")
        .arg("-vV")
        .output()
        .context("rustc not found. Install Rust from https://rustup.rs")?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.strip_prefix("host: ").map(|h| h.trim().to_owned()))
        .context("rustc -vV did not print a host triple")
}

/// Windows keeps the file of a running program locked, so cargo could not replace it.
fn in_use(binary: &Path) -> bool {
    cfg!(windows) && binary.exists() && fs::OpenOptions::new().write(true).open(binary).is_err()
}

/// Returns the path of the built binary.
pub fn run(root: &Path, o: &Options, ctx: &Ctx) -> Result<PathBuf> {
    let host = host_triple()?;
    let target = o.target.as_deref().map(str::trim).filter(|t| !t.is_empty());
    let triple = target.unwrap_or(&host);
    if o.run && triple != host {
        bail!("running needs a build for this machine ({host})");
    }
    let ext = if triple.contains("windows") {
        ".exe"
    } else {
        ""
    };
    let profile = if o.dev { "debug" } else { "release" };
    let binary_in = |dir: &Path| {
        let dir = target.map_or(dir.to_path_buf(), |t| dir.join(t));
        dir.join(profile).join(format!("kilocore{ext}"))
    };

    if triple != host {
        let mut rustup = Command::new("rustup");
        ctx.run(
            &format!("Add target {triple}"),
            rustup.args(["target", "add", triple]),
        )?;
    }

    let mut target_dir = root.join("target");
    if let Some(dir) = o.target_dir.as_ref().filter(|d| !d.as_os_str().is_empty()) {
        target_dir = root.join(dir);
    } else if in_use(&binary_in(&target_dir)) {
        ctx.log(
            "The usual binary is in use (a server is running). Building to target/build instead.",
        );
        target_dir = target_dir.join("build");
    }
    let cargo = |args: &[&str]| {
        let mut c = Command::new("cargo");
        c.current_dir(root).args(args);
        c
    };
    let dir = target_dir.to_string_lossy().into_owned();

    if o.clean {
        ctx.run("Clean", &mut cargo(&["clean", "--target-dir", &dir]))?;
    }
    if o.check {
        ctx.run("cargo fmt --check", &mut cargo(&["fmt", "--check"]))?;
        ctx.run(
            "cargo clippy",
            &mut cargo(&[
                "clippy",
                "--all-targets",
                "--locked",
                "--target-dir",
                &dir,
                "--",
                "-D",
                "warnings",
            ]),
        )?;
        ctx.run(
            "cargo test",
            &mut cargo(&["test", "--locked", "--target-dir", &dir]),
        )?;
    }

    let mut build = cargo(&["build", "--locked", "--target-dir", &dir]);
    if !o.dev {
        build.arg("--release");
    }
    if let Some(t) = target {
        build.args(["--target", t]);
    }
    let started = Instant::now();
    ctx.run(&format!("Build {triple} ({profile})"), &mut build)?;
    let binary = binary_in(&target_dir);
    let size = fs::metadata(&binary)
        .with_context(|| format!("build finished but {} is missing", binary.display()))?
        .len();
    ctx.log(format!(
        "Built {} ({:.2} MiB) in {:.1} s",
        binary.display(),
        size as f64 / (1 << 20) as f64,
        started.elapsed().as_secs_f64()
    ));

    if o.package {
        let out = package(
            &binary,
            &root.join("dist"),
            &format!("kilocore-{triple}{ext}"),
        )?;
        ctx.log(format!("Packaged {}", out.display()));
    }
    if o.run {
        let mut server = Command::new(&binary);
        server.current_dir(root).args(&o.run_args);
        ctx.run(&format!("Run {}", binary.display()), &mut server)?;
    }
    Ok(binary)
}

/// Copies the binary and writes its checksum in `sha256sum` format, which the
/// release workflow and the updater use.
fn package(binary: &Path, dist: &Path, name: &str) -> Result<PathBuf> {
    fs::create_dir_all(dist)?;
    let out = dist.join(name);
    let bytes = fs::read(binary)?;
    fs::write(&out, &bytes)?;
    #[cfg(unix)]
    fs::set_permissions(&out, fs::metadata(binary)?.permissions())?;
    let hash: String = Sha256::digest(&bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    fs::write(
        dist.join(format!("{name}.sha256")),
        format!("{hash}  {name}\n"),
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_with_checksum() {
        let dir = std::env::temp_dir().join(format!("kilotools-package-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("bin"), "abc").unwrap();
        package(&dir.join("bin"), &dir.join("dist"), "kilocore-x").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("dist/kilocore-x.sha256")).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  kilocore-x\n"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
