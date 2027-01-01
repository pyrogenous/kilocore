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

/// How finished a release is. The names are the usual semver pre-release tags, whose
/// alphabetical order is also their order of precedence: `1.2.0-alpha.1` is older than
/// `1.2.0-beta.1`, then comes `1.2.0-rc.1`, and `1.2.0` itself is the newest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Channel {
    Alpha,
    Beta,
    Rc,
    Stable,
}

impl Channel {
    pub const ALL: [Channel; 4] = [Channel::Stable, Channel::Rc, Channel::Beta, Channel::Alpha];

    pub fn name(self) -> &'static str {
        match self {
            Channel::Alpha => "alpha",
            Channel::Beta => "beta",
            Channel::Rc => "rc",
            Channel::Stable => "stable",
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl FromStr for Channel {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        Channel::ALL
            .into_iter()
            .find(|c| c.name() == s)
            .ok_or_else(|| format!("unknown channel {s:?} (stable, alpha, beta or rc)"))
    }
}

/// The next version after increasing `part`, released on `channel`.
///
/// A pre-release already carries the number it leads to. So `minor` after 0.4.0-beta.1
/// stays at 0.4.0: it gives 0.4.0-beta.2, 0.4.0-rc.1 or, on the stable channel, 0.4.0.
pub fn bumped(version: &str, part: Part, channel: Channel) -> Result<String, String> {
    let bad = || format!("{version:?} is not a semantic version");
    let number = |n: &str| {
        if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
            return Err(bad());
        }
        n.parse::<u64>().map_err(|_| bad())
    };
    let without_build = version.split('+').next().unwrap_or_default();
    let (core, pre) = match without_build.split_once('-') {
        Some((_, "")) => return Err(bad()),
        Some((core, pre)) => (core, Some(pre)),
        None => (without_build, None),
    };
    let numbers = core.split('.').map(number).collect::<Result<Vec<_>, _>>()?;
    let [major, minor, patch] = numbers[..] else {
        return Err(bad());
    };
    let same_core = pre.is_some()
        && match part {
            Part::Major => minor == 0 && patch == 0,
            Part::Minor => patch == 0,
            Part::Patch => true,
        };
    let core = match part {
        _ if same_core => core.to_owned(),
        Part::Major => format!("{}.0.0", major + 1),
        Part::Minor => format!("{major}.{}.0", minor + 1),
        Part::Patch => format!("{major}.{minor}.{}", patch + 1),
    };
    if channel == Channel::Stable {
        return Ok(core);
    }
    let mut count = 1;
    if let Some(pre) = pre.filter(|_| same_core) {
        let (name, n) = pre
            .split_once('.')
            .ok_or_else(|| format!("cannot continue from {version}: expected {core}-beta.1"))?;
        let current: Channel = name.parse()?;
        if channel < current {
            return Err(format!(
                "{core} is already at {current}, {channel} is older"
            ));
        }
        if channel == current {
            count = number(n)? + 1;
        }
    }
    Ok(format!("{core}-{channel}.{count}"))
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
            ("0.3.0-rc.1", Part::Minor, "0.3.0"),
            ("0.3.1-rc.1", Part::Minor, "0.4.0"),
            ("0.3.0-rc.1", Part::Major, "1.0.0"),
            ("1.0.0-rc.1", Part::Major, "1.0.0"),
            ("1.2.3+a-b", Part::Patch, "1.2.4"),
        ] {
            let got = bumped(from, part, Channel::Stable).unwrap();
            assert_eq!(got, to, "{from} {part}");
        }
        for bad in ["", "1.2", "1.2.3.4", "1.x.3", "v1.2.3", "1.2.3-", "1.+2.3"] {
            for channel in Channel::ALL {
                assert!(bumped(bad, Part::Patch, channel).is_err(), "{bad}");
            }
        }
        assert!("huge".parse::<Part>().is_err());
    }

    #[test]
    fn numbers_pre_releases() {
        use Channel::{Alpha, Beta, Rc};
        for (from, part, channel, to) in [
            ("0.3.0", Part::Minor, Alpha, "0.4.0-alpha.1"),
            ("0.3.0", Part::Patch, Beta, "0.3.1-beta.1"),
            ("0.3.0", Part::Major, Rc, "1.0.0-rc.1"),
            ("0.4.0-alpha.1", Part::Minor, Alpha, "0.4.0-alpha.2"),
            ("0.4.0-beta.9", Part::Patch, Beta, "0.4.0-beta.10"),
            ("0.4.0-alpha.3", Part::Minor, Beta, "0.4.0-beta.1"),
            ("0.4.0-beta.2", Part::Minor, Rc, "0.4.0-rc.1"),
            ("0.4.0-rc.2", Part::Major, Alpha, "1.0.0-alpha.1"),
            ("0.4.1-rc.2", Part::Minor, Alpha, "0.5.0-alpha.1"),
        ] {
            assert_eq!(
                bumped(from, part, channel).unwrap(),
                to,
                "{from} {part} {channel}"
            );
        }
        // Would be older than what is out, or has no number to continue from.
        for (from, channel) in [
            ("0.4.0-rc.1", Beta),
            ("0.4.0-beta.1", Alpha),
            ("0.4.0-beta", Beta),
            ("0.4.0-beta.x", Beta),
            ("0.4.0-dev.1", Beta),
        ] {
            assert!(bumped(from, Part::Minor, channel).is_err(), "{from}");
        }
        assert!("nightly".parse::<Channel>().is_err());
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
