//! Version arithmetic for kilocore releases, and the edits it needs in `Cargo.toml`
//! and `Cargo.lock`. No dependencies, so CI compiles it in a moment.

use std::fmt;
use std::fs;
use std::path::Path;
use std::str::FromStr;

const PACKAGE: &str = "kilocore";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Patch,
    Minor,
    Major,
}

impl Part {
    pub const ALL: [Part; 3] = [Part::Patch, Part::Minor, Part::Major];

    pub fn name(self) -> &'static str {
        match self {
            Part::Patch => "patch",
            Part::Minor => "minor",
            Part::Major => "major",
        }
    }
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Part {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Part::ALL
            .into_iter()
            .find(|p| p.name() == s)
            .ok_or_else(|| format!("unknown part {s:?} (patch, minor or major)"))
    }
}

/// The version after increasing `part`. A pre-release suffix is dropped, and
/// releasing 1.2.3-rc.1 as a patch means releasing 1.2.3 itself.
pub fn bumped(version: &str, part: Part) -> Result<String, String> {
    let bad = || format!("{version:?} is not a semantic version");
    let without_build = version.split('+').next().unwrap_or_default();
    let (core, pre) = match without_build.split_once('-') {
        Some((core, pre)) if !pre.is_empty() => (core, true),
        Some(_) => return Err(bad()),
        None => (without_build, false),
    };
    let numbers = core
        .split('.')
        .map(|n| {
            if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            n.parse::<u64>().map_err(|_| bad())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let [major, minor, patch] = numbers[..] else {
        return Err(bad());
    };
    Ok(match part {
        Part::Major => format!("{}.0.0", major + 1),
        Part::Minor => format!("{major}.{}.0", minor + 1),
        Part::Patch => format!("{major}.{minor}.{}", if pre { patch } else { patch + 1 }),
    })
}

/// Byte range of the version string inside the table that starts with `header` and
/// contains the line `name = "kilocore"`.
fn find_version(text: &str, header: &str) -> Option<std::ops::Range<usize>> {
    let (mut in_table, mut named, mut version) = (false, false, None);
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if named && version.is_some() {
                break;
            }
            (in_table, named, version) = (trimmed == header, false, None);
        } else if in_table && let Some((key, value)) = trimmed.split_once('=') {
            let value = value.trim();
            match key.trim() {
                "name" => named = value == format!("\"{PACKAGE}\""),
                "version" => {
                    let open = line.find('"')? + 1;
                    let close = open + line[open..].find('"')?;
                    version = Some(at + open..at + close);
                }
                _ => {}
            }
        }
        at += line.len();
    }
    version.filter(|_| named)
}

/// The `[package]` version in the text of a `Cargo.toml`.
pub fn manifest_version(text: &str) -> Option<&str> {
    find_version(text, "[package]").map(|r| &text[r])
}

fn replace(path: &Path, header: &str, version: &str) -> Result<(), String> {
    let mut text = read(path)?;
    let range = find_version(&text, header)
        .ok_or_else(|| format!("version of {PACKAGE} not found in {}", path.display()))?;
    text.replace_range(range, version);
    fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn current(root: &Path) -> Result<String, String> {
    let path = root.join("Cargo.toml");
    manifest_version(&read(&path)?)
        .map(str::to_owned)
        .ok_or_else(|| format!("no [package] version in {}", path.display()))
}

/// Writes `version` to `Cargo.toml` and, if there is one, `Cargo.lock`.
pub fn write(root: &Path, version: &str) -> Result<(), String> {
    replace(&root.join("Cargo.toml"), "[package]", version)?;
    let lock = root.join("Cargo.lock");
    if lock.exists() {
        replace(&lock, "[[package]]", version)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bumps_each_part() {
        for (from, part, to) in [
            ("0.1.4", Part::Patch, "0.1.5"),
            ("0.1.4", Part::Minor, "0.2.0"),
            ("0.1.4", Part::Major, "1.0.0"),
            ("0.3.0-rc.1", Part::Patch, "0.3.0"),
            ("0.3.0-rc.1", Part::Minor, "0.4.0"),
            ("1.2.3+a-b", Part::Patch, "1.2.4"),
        ] {
            assert_eq!(bumped(from, part).unwrap(), to, "{from} {part}");
        }
        for bad in ["", "1.2", "1.2.3.4", "1.x.3", "v1.2.3", "1.2.3-", "1.+2.3"] {
            assert!(bumped(bad, Part::Patch).is_err(), "{bad}");
        }
        assert!("huge".parse::<Part>().is_err());
    }

    #[test]
    fn edits_only_the_kilocore_version() {
        let dir = std::env::temp_dir().join(format!("kilocore-bump-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let toml = "[package]\r\nname = \"kilocore\"\r\nversion = \"0.1.1\"\r\n\r\n[dependencies]\r\nversion = \"9.9.9\"\r\n";
        let lock = "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"0.1.1\"\n\n[[package]]\nname = \"kilocore\"\nversion = \"0.1.1\"\n\n[[package]]\nname = \"z\"\nversion = \"0.1.1\"\n";
        fs::write(dir.join("Cargo.toml"), toml).unwrap();
        fs::write(dir.join("Cargo.lock"), lock).unwrap();
        assert_eq!(current(&dir).unwrap(), "0.1.1");
        write(&dir, "0.2.0").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("Cargo.toml")).unwrap(),
            toml.replace("0.1.1", "0.2.0")
        );
        assert_eq!(
            fs::read_to_string(dir.join("Cargo.lock")).unwrap(),
            lock.replace(
                "name = \"kilocore\"\nversion = \"0.1.1\"",
                "name = \"kilocore\"\nversion = \"0.2.0\""
            )
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
