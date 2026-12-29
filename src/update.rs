//! Update checks against the GitHub releases of the repository in `Cargo.toml`,
//! and in-place replacement of the running binary (`kilocore update`).
//!
//! Releases carry one raw binary per target, named `kilocore-<target>[.exe]`, plus a
//! `<name>.sha256` file. The workflow in `.github/workflows/release.yml` produces them.

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{env, fs};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const TARGET: &str = env!("KILOCORE_TARGET");
/// Refuse downloads larger than this; a release binary is a few MB.
const MAX_BINARY: u64 = 128 << 20;
/// Lines of release notes printed before asking to install.
const NOTES_LINES: usize = 20;

type Error = Box<dyn std::error::Error + Send + Sync>;

// ---------------------------------------------------------------------------
// Versions

/// A semantic version: `MAJOR.MINOR.PATCH[-PRE][+BUILD]`, optional leading `v`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

impl Version {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let s = s.strip_prefix('v').unwrap_or(s);
        let s = s.split('+').next()?;
        let (core, pre) = match s.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_owned())),
            Some(_) => return None,
            None => (s, None),
        };
        let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
        let v = Version {
            major: parts.next()??,
            minor: parts.next()??,
            patch: parts.next()??,
            pre,
        };
        parts.next().is_none().then_some(v)
    }

    pub fn current() -> Self {
        Self::parse(VERSION).expect("CARGO_PKG_VERSION is semver")
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.pre, &other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_prerelease(a, b),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Semver precedence for pre-release tags: dot-separated identifiers, numeric ones
/// compared as numbers and ranked below alphanumeric ones.
fn cmp_prerelease(a: &str, b: &str) -> Ordering {
    let mut a = a.split('.');
    let mut b = b.split('.');
    loop {
        match (a.next(), b.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                let ord = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => x.cmp(y),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.pre {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// GitHub releases

#[derive(Debug, Deserialize)]
pub struct Release {
    pub tag_name: String,
    pub html_url: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub draft: bool,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
pub struct Asset {
    pub name: String,
    pub browser_download_url: String,
    pub size: u64,
}

/// `owner/name` of the repository to check. `KILOCORE_UPDATE_REPO` overrides the
/// `repository` field of `Cargo.toml` (useful for forks).
pub fn repo() -> String {
    env::var("KILOCORE_UPDATE_REPO")
        .ok()
        .filter(|r| !r.trim().is_empty())
        .map(|r| slug(&r))
        .unwrap_or_else(|| slug(env!("CARGO_PKG_REPOSITORY")))
}

fn slug(repo: &str) -> String {
    let r = repo.trim().trim_end_matches('/');
    let r = r.strip_suffix(".git").unwrap_or(r);
    r.strip_prefix("https://github.com/")
        .or_else(|| r.strip_prefix("http://github.com/"))
        .unwrap_or(r)
        .to_owned()
}

/// Release asset holding the binary for the target this build was compiled for.
pub fn asset_name() -> String {
    format!("kilocore-{TARGET}{}", env::consts::EXE_SUFFIX)
}

fn agent() -> ureq::Agent {
    // ureq is built without its own crypto backend; use ring. Fails only if a provider
    // is already installed, which is fine. rustls deprecates ring for lacking
    // post-quantum key exchange; that does not matter for fetching public releases.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(180)))
        .user_agent(format!("kilocore/{VERSION}"))
        .build()
        .into()
}

fn api_get<T: serde::de::DeserializeOwned>(
    agent: &ureq::Agent,
    path: &str,
) -> Result<Option<T>, Error> {
    let url = format!("https://api.github.com/repos/{}/{path}", repo());
    match agent
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .call()
    {
        Ok(mut resp) => Ok(Some(resp.body_mut().read_json()?)),
        // No release published yet, or the repository is private or gone.
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(ureq::Error::StatusCode(403 | 429)) => {
            Err("GitHub API rate limit reached, try again later".into())
        }
        Err(e) => Err(e.into()),
    }
}

/// The newest published release, if any. Stable releases only unless `prereleases`.
fn latest(agent: &ureq::Agent, prereleases: bool) -> Result<Option<(Version, Release)>, Error> {
    if !prereleases {
        let rel: Option<Release> = api_get(agent, "releases/latest")?;
        return Ok(rel.and_then(|r| Some((Version::parse(&r.tag_name)?, r))));
    }
    let list: Vec<Release> = api_get(agent, "releases?per_page=30")?.unwrap_or_default();
    Ok(list
        .into_iter()
        .filter(|r| !r.draft)
        .filter_map(|r| Some((Version::parse(&r.tag_name)?, r)))
        .max_by(|a, b| a.0.cmp(&b.0)))
}

/// The newest release if it is newer than this build.
pub fn newer(prereleases: bool) -> Result<Option<(Version, Release)>, Error> {
    let current = Version::current();
    Ok(latest(&agent(), prereleases)?.filter(|(v, _)| *v > current))
}

// ---------------------------------------------------------------------------
// Background check

/// Checks for a newer release now, then every `interval` (zero = only once), on a
/// plain thread so the network I/O never touches the server runtime. Each new version
/// is announced once in the log; failures are logged at debug level only.
pub fn spawn_checker(interval: Duration, prereleases: bool) {
    let spawned = std::thread::Builder::new()
        .name("update-check".into())
        .stack_size(1 << 20)
        .spawn(move || {
            let mut announced: Option<Version> = None;
            loop {
                match newer(prereleases) {
                    Ok(Some((v, rel))) => {
                        if announced.as_ref() != Some(&v) {
                            tracing::warn!(
                                "update available: v{v} (running v{VERSION}) - {} - stop the server and run `kilocore update`",
                                rel.html_url
                            );
                            announced = Some(v);
                        }
                    }
                    Ok(None) => tracing::debug!("update check: v{VERSION} is the latest"),
                    Err(e) => tracing::debug!("update check failed: {e}"),
                }
                if interval.is_zero() {
                    break;
                }
                std::thread::sleep(interval);
            }
        });
    if let Err(e) = spawned {
        tracing::debug!("update check not started: {e}");
    }
}

// ---------------------------------------------------------------------------
// `kilocore update`

pub struct Options {
    /// Install without asking.
    pub yes: bool,
    /// Only report whether an update exists.
    pub check_only: bool,
    pub prereleases: bool,
}

/// Exit code 0: up to date, updated, or declined. Errors are returned.
pub fn run(opts: Options) -> Result<(), Error> {
    println!(
        "kilocore v{VERSION} ({TARGET}) - checking github.com/{} for updates...",
        repo()
    );
    let agent = agent();
    let current = Version::current();
    let Some((version, rel)) = latest(&agent, opts.prereleases)?.filter(|(v, _)| *v > current)
    else {
        println!("Up to date.");
        return Ok(());
    };

    println!("\nNew version available: v{version} (current v{VERSION})");
    println!("{}", rel.html_url);
    if let Some(body) = rel.body.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
        println!();
        for line in body.lines().take(NOTES_LINES) {
            println!("  {line}");
        }
        if body.lines().count() > NOTES_LINES {
            println!("  ...");
        }
    }
    if opts.check_only {
        return Ok(());
    }

    let name = asset_name();
    let bin = rel.assets.iter().find(|a| a.name == name).ok_or_else(|| {
        format!(
            "release v{version} has no build for {TARGET} (expected asset {name}); download it from {}",
            rel.html_url
        )
    })?;
    let sum_name = format!("{name}.sha256");
    let sum = rel
        .assets
        .iter()
        .find(|a| a.name == sum_name)
        .ok_or_else(|| {
            format!(
                "release v{version} has no {sum_name}; refusing to install an unverified binary"
            )
        })?;
    let exe = env::current_exe()?;

    println!(
        "\nThis downloads {name} ({:.1} MB) and replaces\n  {}",
        bin.size as f64 / (1 << 20) as f64,
        exe.display()
    );
    if !opts.yes && !confirm(&format!("Install v{version}? [y/N] "))? {
        println!("Cancelled, nothing changed.");
        return Ok(());
    }

    let expected = parse_checksum(&download(&agent, &sum.browser_download_url, 4096)?)
        .ok_or_else(|| format!("{sum_name} is not a SHA-256 checksum"))?;
    println!("Downloading {name}...");
    let bytes = download(&agent, &bin.browser_download_url, MAX_BINARY)?;
    let actual = hex(&Sha256::digest(&bytes));
    if actual != expected {
        return Err(
            format!("checksum mismatch for {name}: expected {expected}, got {actual}").into(),
        );
    }
    replace_exe(&exe, &bytes)?;
    println!("Updated to v{version} (SHA-256 verified). Restart the server to run it.");
    Ok(())
}

/// Asks on the terminal; anything but y/yes, or no terminal at all, means no.
fn confirm(prompt: &str) -> io::Result<bool> {
    if !io::stdin().is_terminal() {
        println!("{prompt}no terminal to confirm on; rerun with --yes to install");
        return Ok(false);
    }
    print!("{prompt}");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn download(agent: &ureq::Agent, url: &str, limit: u64) -> Result<Vec<u8>, Error> {
    let mut resp = agent.get(url).call()?;
    Ok(resp.body_mut().with_config().limit(limit).read_to_vec()?)
}

/// Accepts `sha256sum` output (`<hex>  <file>`) or a bare hex digest.
fn parse_checksum(file: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(file).ok()?;
    let hex = text.split_whitespace().next()?.to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

fn hex(bytes: &[u8]) -> String {
    use fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}

fn sibling(exe: &Path, suffix: &str) -> PathBuf {
    let mut name = exe.as_os_str().to_owned();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

/// Swaps in the new binary next to the old one. A running executable cannot be
/// overwritten on Windows but can be renamed, so the current file moves to
/// `<exe>.old` (deleted on the next start) and the new one takes its name.
fn replace_exe(exe: &Path, bytes: &[u8]) -> Result<(), Error> {
    let new = sibling(exe, "new");
    let old = sibling(exe, "old");
    fs::write(&new, bytes).map_err(|e| format!("write {}: {e}", new.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&new, fs::Permissions::from_mode(0o755))?;
    }
    let _ = fs::remove_file(&old);
    if let Err(e) = fs::rename(exe, &old) {
        let _ = fs::remove_file(&new);
        return Err(format!("move {} aside: {e}", exe.display()).into());
    }
    if let Err(e) = fs::rename(&new, exe) {
        let _ = fs::rename(&old, exe);
        let _ = fs::remove_file(&new);
        return Err(format!("install {}: {e}", exe.display()).into());
    }
    #[cfg(unix)]
    let _ = fs::remove_file(&old);
    Ok(())
}

/// Removes the binary left behind by a previous update, if it is no longer running.
pub fn cleanup_previous() {
    if let Ok(exe) = env::current_exe() {
        let _ = fs::remove_file(sibling(&exe, "old"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn parses_versions() {
        assert_eq!(v("v1.2.3").to_string(), "1.2.3");
        assert_eq!(v("0.10.0-rc.1+build.5").to_string(), "0.10.0-rc.1");
        for bad in ["1.2", "1.2.3.4", "1.x.3", "", "v", "1.2.3-"] {
            assert!(Version::parse(bad).is_none(), "{bad}");
        }
        Version::current();
    }

    #[test]
    fn orders_versions() {
        let order = [
            "0.9.9",
            "0.10.0-alpha",
            "0.10.0-alpha.1",
            "0.10.0-alpha.beta",
            "0.10.0-beta.2",
            "0.10.0-beta.11",
            "0.10.0-rc.1",
            "0.10.0",
            "0.10.1",
            "1.0.0",
        ];
        for pair in order.windows(2) {
            assert!(v(pair[0]) < v(pair[1]), "{} < {}", pair[0], pair[1]);
        }
        assert_eq!(v("v1.0.0"), v("1.0.0+meta"));
    }

    #[test]
    fn repo_slug() {
        assert_eq!(
            slug("https://github.com/pyrogenous/kilocore"),
            "pyrogenous/kilocore"
        );
        assert_eq!(slug("https://github.com/a/b.git/"), "a/b");
        assert_eq!(slug("a/b"), "a/b");
    }

    #[test]
    fn checksum_files() {
        let h = "ab".repeat(32);
        assert_eq!(
            parse_checksum(format!("{h}  kilocore.exe\n").as_bytes()),
            Some(h.clone())
        );
        assert_eq!(parse_checksum(h.to_uppercase().as_bytes()), Some(h));
        assert_eq!(parse_checksum(b"nope"), None);
        assert_eq!(hex(&Sha256::digest(b"")).len(), 64);
        assert_eq!(
            hex(&Sha256::digest(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn replaces_binary() {
        let dir = env::temp_dir().join(format!("kilocore-update-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("kilocore.exe");
        fs::write(&exe, b"old").unwrap();
        replace_exe(&exe, b"new").unwrap();
        assert_eq!(fs::read(&exe).unwrap(), b"new");
        assert!(!sibling(&exe, "new").exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
