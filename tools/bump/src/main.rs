//! Bumps the kilocore version in `Cargo.toml` and `Cargo.lock` and prints the result.
//! The release workflow runs it; it has no GUI because CI has no screen.

use bump::{Channel, Part};
use std::path::Path;

const USAGE: &str = "\
usage: bump patch|minor|major [--channel=stable|alpha|beta|rc] [--dry-run]
       bump patch|minor|major --from=1.2.3 [--channel=...]   (only prints, changes nothing)
       bump current";

fn run() -> Result<String, String> {
    let (mut command, mut from, mut dry_run) = (None, None, false);
    let mut channel = Channel::Stable;
    for arg in std::env::args().skip(1) {
        if arg == "--dry-run" {
            dry_run = true;
        } else if let Some(v) = arg.strip_prefix("--from=") {
            from = Some(v.to_owned());
        } else if let Some(v) = arg.strip_prefix("--channel=") {
            channel = v.parse()?;
        } else if arg.starts_with('-') || command.replace(arg).is_some() {
            return Err(USAGE.into());
        }
    }
    let command = command.ok_or(USAGE)?;
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    if command == "current" {
        return bump::current(&root);
    }
    let part: Part = command.parse()?;
    if let Some(from) = from {
        return bump::bumped(&from, part, channel);
    }
    let version = bump::bumped(&bump::current(&root)?, part, channel)?;
    if !dry_run {
        bump::write(&root, &version)?;
    }
    Ok(version)
}

fn main() {
    match run() {
        Ok(version) => println!("{version}"),
        Err(e) => {
            eprintln!("bump: {e}");
            std::process::exit(1);
        }
    }
}
