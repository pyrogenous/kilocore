//! The game's own file with the templates of villages and the like.
//!
//! They belong to Mojang, so they are not part of Kilocore: they are taken from a
//! Minecraft that is installed on this computer or, if there is none, from the client
//! that Mojang offers for download. What is needed of it (about 3 MB) is kept in the
//! folder `cache`.

use crate::http;
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The version whose structures the generator knows how to build.
const VERSION: &str = "26.3";
const MANIFEST: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
/// Much larger than any client so far.
const MAX_CLIENT: u64 = 256 << 20;
const MAX_ENTRY: usize = 32 << 20;
const NEEDED: [&str; 11] = [
    "structure/",
    "worldgen/structure/",
    "worldgen/structure_set/",
    "worldgen/template_pool/",
    "worldgen/processor_list/",
    "tags/worldgen/biome/",
    "tags/block/",
    "tags/item/",
    "tags/enchantment/",
    "enchantment/",
    "loot_table/",
];
/// What belongs to other dimensions or is built in another way.
const SKIPPED: [&str; 5] = [
    "bastion",
    "end_city",
    "woodland_mansion",
    "nether",
    "loot_table/blocks",
];

#[derive(Debug, Clone, Copy)]
struct Entry {
    /// Where its local header is.
    at: u64,
    packed: u32,
    size: u32,
    crc: u32,
    deflated: bool,
}

/// A zip file that is read piece by piece.
pub struct Pack {
    file: Mutex<File>,
    entries: HashMap<String, Entry>,
}

fn invalid(e: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from(u16_at(b, at)) | u32::from(u16_at(b, at + 2)) << 16
}

impl Pack {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let size = file.seek(SeekFrom::End(0))?;
        // The end record, behind which there can be a comment.
        let tail = size.min(66_000);
        file.seek(SeekFrom::Start(size - tail))?;
        let mut end = vec![0; tail as usize];
        file.read_exact(&mut end)?;
        let at = end.windows(4).rposition(|w| w == b"PK\x05\x06");
        let at = at.ok_or_else(|| invalid("not a zip file"))?;
        let (length, start) = (u32_at(&end, at + 12), u32_at(&end, at + 16));
        if u64::from(length) + u64::from(start) > size {
            return Err(invalid("the zip file is cut off"));
        }
        file.seek(SeekFrom::Start(start.into()))?;
        let mut list = vec![0; length as usize];
        file.read_exact(&mut list)?;
        let mut entries = HashMap::new();
        let mut rest = list.as_slice();
        while rest.len() >= 46 && rest.starts_with(b"PK\x01\x02") {
            let (name, extra, comment) = (u16_at(rest, 28), u16_at(rest, 30), u16_at(rest, 32));
            let end = 46 + name as usize;
            let name = rest
                .get(46..end)
                .ok_or_else(|| invalid("broken zip file"))?;
            let name = String::from_utf8_lossy(name);
            if let Some(name) = name.strip_prefix("data/minecraft/")
                && NEEDED.iter().any(|n| name.starts_with(n))
                && !SKIPPED.iter().any(|s| name.contains(s))
                && !name.ends_with('/')
            {
                let entry = Entry {
                    at: u32_at(rest, 42).into(),
                    packed: u32_at(rest, 20),
                    size: u32_at(rest, 24),
                    crc: u32_at(rest, 16),
                    deflated: u16_at(rest, 10) == 8,
                };
                entries.insert(name.to_owned(), entry);
            }
            let next = end + extra as usize + comment as usize;
            rest = rest.get(next..).unwrap_or_default();
        }
        if !entries.contains_key("worldgen/structure_set/villages.json") {
            return Err(invalid("it has no villages"));
        }
        Ok(Self {
            file: Mutex::new(file),
            entries,
        })
    }

    fn packed(&self, e: Entry) -> io::Result<Vec<u8>> {
        let mut file = self.file.lock().unwrap_or_else(PoisonError::into_inner);
        file.seek(SeekFrom::Start(e.at))?;
        let mut head = [0; 30];
        file.read_exact(&mut head)?;
        let skip = i64::from(u16_at(&head, 26)) + i64::from(u16_at(&head, 28));
        file.seek(SeekFrom::Current(skip))?;
        if e.packed as usize > MAX_ENTRY || e.size as usize > MAX_ENTRY {
            return Err(invalid("too large"));
        }
        let mut data = vec![0; e.packed as usize];
        file.read_exact(&mut data)?;
        Ok(data)
    }

    /// A file below `data/minecraft`.
    pub fn read(&self, name: &str) -> Option<Vec<u8>> {
        let e = *self.entries.get(name)?;
        let data = match self.packed(e) {
            Ok(data) => data,
            Err(error) => {
                tracing::error!("cannot read {name} of the game's structures: {error}");
                return None;
            }
        };
        if !e.deflated {
            return Some(data);
        }
        miniz_oxide::inflate::decompress_to_vec_with_limit(&data, e.size as usize).ok()
    }

    pub fn json(&self, name: &str) -> Option<Value> {
        serde_json::from_slice(&self.read(&format!("{name}.json"))?).ok()
    }

    /// Names of files in a folder, without `.json`, in order.
    pub fn list(&self, folder: &str) -> Vec<&str> {
        let all = self.entries.keys().filter_map(|n| n.strip_prefix(folder));
        let mut all: Vec<&str> = all.filter_map(|n| n.strip_suffix(".json")).collect();
        all.sort_unstable();
        all
    }

    /// Writes only what is needed into a zip file of its own.
    fn save(&self, path: &Path) -> io::Result<()> {
        let mut names: Vec<_> = self.entries.iter().collect();
        names.sort_unstable_by_key(|n| n.0);
        let (mut out, mut list) = (Vec::new(), Vec::new());
        for (name, e) in &names {
            let name = format!("data/minecraft/{name}");
            let data = self.packed(**e)?;
            let at = out.len() as u32;
            // From "version needed" to the length of the name; no date.
            let mut same = vec![
                20,
                0,
                0,
                8,
                if e.deflated { 8 } else { 0 },
                0,
                0,
                0,
                0x21,
                0,
            ];
            for v in [e.crc, e.packed, e.size] {
                same.extend(v.to_le_bytes());
            }
            same.extend((name.len() as u16).to_le_bytes());
            same.extend([0, 0]);
            out.extend(b"PK\x03\x04");
            out.extend(&same);
            out.extend(name.as_bytes());
            out.extend(&data);
            list.extend(b"PK\x01\x02\x14\x00");
            list.extend(&same);
            list.extend([0; 10]);
            list.extend(at.to_le_bytes());
            list.extend(name.as_bytes());
        }
        let (start, n) = (out.len() as u32, (names.len() as u16).to_le_bytes());
        out.extend(&list);
        out.extend(b"PK\x05\x06\0\0\0\0");
        out.extend(n);
        out.extend(n);
        out.extend((list.len() as u32).to_le_bytes());
        out.extend(start.to_le_bytes());
        out.extend([0, 0]);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        // Complete or not there at all.
        let new = path.with_extension("new");
        let mut file = File::create(&new)?;
        file.write_all(&out)?;
        file.sync_all()?;
        fs::rename(&new, path)
    }

    /// From the cache, from a Minecraft on this computer, or from Mojang.
    pub fn find(cache: &Path) -> io::Result<Self> {
        let kept = cache.join(format!("structures-{VERSION}.zip"));
        if let Ok(pack) = Self::open(&kept) {
            return Ok(pack);
        }
        let from = match installed().into_iter().find(|p| p.is_file()) {
            Some(path) => {
                tracing::info!("taking structures from {}", path.display());
                Self::open(&path)?
            }
            None => {
                tracing::info!("downloading the structures of Minecraft {VERSION} from Mojang");
                let client =
                    download().map_err(|e| invalid(&format!("the download failed: {e}")))?;
                fs::create_dir_all(cache)?;
                let path = cache.join("client.tmp");
                fs::write(&path, client)?;
                let pack = Self::open(&path)?;
                pack.save(&kept)?;
                drop(pack);
                fs::remove_file(&path)?;
                return Self::open(&kept);
            }
        };
        from.save(&kept)?;
        Self::open(&kept)
    }
}

/// Where the launcher keeps the client.
pub fn installed() -> Vec<PathBuf> {
    let home = std::env::home_dir().unwrap_or_default();
    let folders = [
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(".minecraft")),
        Some(home.join(".minecraft")),
        Some(home.join("Library/Application Support/minecraft")),
    ];
    let jar = format!("versions/{VERSION}/{VERSION}.jar");
    folders
        .into_iter()
        .flatten()
        .map(|f| f.join(&jar))
        .collect()
}

fn download() -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let agent = http::agent(Duration::from_secs(10), Duration::from_secs(600));
    let get = |url: &str, limit: u64| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
        let mut answer = agent.get(url).call()?;
        if answer.status() != 200 {
            return Err(format!("{url}: {}", answer.status()).into());
        }
        Ok(answer.body_mut().with_config().limit(limit).read_to_vec()?)
    };
    let checked = |url: &str, sha1: &str, limit: u64| {
        let data = get(url, limit)?;
        let hash: String = Sha1::digest(&data)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if hash != sha1 {
            return Err(format!("{url} is damaged").into());
        }
        Ok::<_, Box<dyn std::error::Error>>(data)
    };
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let manifest: Value = serde_json::from_slice(&get(MANIFEST, 16 << 20)?)?;
    let versions = manifest["versions"].as_array().into_iter().flatten();
    let version = versions
        .into_iter()
        .find(|v| v["id"] == VERSION)
        .ok_or("Mojang does not list this version")?;
    let version = checked(&text(&version["url"]), &text(&version["sha1"]), 16 << 20)?;
    let version: Value = serde_json::from_slice(&version)?;
    let client = &version["downloads"]["client"];
    checked(&text(&client["url"]), &text(&client["sha1"]), MAX_CLIENT)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::save::tests::Folder;

    /// The structures, if this computer has the game.
    pub fn local() -> Option<Pack> {
        let jar = installed().into_iter().find(|p| p.is_file());
        if jar.is_none() {
            eprintln!("skipped: Minecraft {VERSION} is not installed here");
        }
        Some(Pack::open(&jar?).unwrap())
    }

    #[test]
    fn what_is_kept_is_the_same() {
        let Some(from) = local() else { return };
        let dir = Folder::new("pack");
        let path = dir.path().join("a/structures.zip");
        from.save(&path).unwrap();
        let kept = Pack::open(&path).unwrap();
        assert_eq!(kept.entries.len(), from.entries.len());
        for name in from.entries.keys() {
            assert_eq!(kept.read(name), from.read(name), "{name}");
            assert!(kept.read(name).is_some());
        }
        assert!(fs::metadata(&path).unwrap().len() < 8 << 20);
        assert!(kept.list("worldgen/structure_set/").contains(&"villages"));

        fs::write(&path, "PK\x05\x06 and nothing else").unwrap();
        assert!(Pack::open(&path).is_err());
    }
}
