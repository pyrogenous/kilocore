//! Region files: 32×32 chunks each, in sectors of 4 KiB.
//!
//! The first sector says where each chunk is and the second when it was saved. A chunk
//! is a length, the kind of compression and the data. One of 1 MiB or more gets a file
//! of its own (`c.<x>.<z>.mcc`).
//!
//! Chunks are never overwritten in place. New data goes to free sectors and reaches the
//! disk before the table says so: if the power fails, the file has the old chunk or the
//! new one, never half of each.

use super::nbt::gunzip;
use crate::world::ChunkPos;
use miniz_oxide::deflate::compress_to_vec_zlib;
use miniz_oxide::inflate::decompress_to_vec_zlib_with_limit;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const SECTOR: usize = 4096;
const TABLES: usize = 2;
/// More sectors than the table can say.
const TOO_LONG: usize = 256;
const GZIP: u8 = 1;
const ZLIB: u8 = 2;
const RAW: u8 = 3;
/// Added to the compression if the data is in a file of its own.
const OUTSIDE: u8 = 128;
/// Region files kept open.
const OPEN: usize = 16;
const MAX_CHUNK: usize = 64 << 20;

type RegionPos = (i32, i32);

struct Region {
    at: RegionPos,
    /// `None` while there is no file; it is made by the first save.
    file: Option<File>,
    /// First sector << 8 | sectors, as in the file; 0 without a chunk.
    table: Box<[u32; 1024]>,
}

/// The region files in one folder.
pub struct Regions {
    dir: PathBuf,
    /// The last used one is at the back.
    open: VecDeque<Region>,
}

fn invalid(e: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

fn slot((x, z): ChunkPos) -> usize {
    ((z & 31) << 5 | x & 31) as usize
}

fn read_at(file: &mut File, at: usize, buf: &mut [u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(at as u64))?;
    file.read_exact(buf)
}

impl Region {
    fn open(dir: &Path, at: RegionPos) -> io::Result<Self> {
        let path = dir.join(format!("r.{}.{}.mca", at.0, at.1));
        let file = OpenOptions::new().read(true).write(true).open(&path);
        let mut region = Self {
            at,
            file: None,
            table: Box::new([0; 1024]),
        };
        let mut file = match file {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(region),
            Err(e) => return Err(e),
        };
        let length = file.metadata()?.len() as usize;
        // Shorter than its tables: the first save was cut off, so nothing is in it.
        if length >= TABLES * SECTOR {
            let mut bytes = [0; SECTOR];
            read_at(&mut file, 0, &mut bytes)?;
            for (i, (t, b)) in region
                .table
                .iter_mut()
                .zip(bytes.as_chunks::<4>().0)
                .enumerate()
            {
                let entry = u32::from_be_bytes(*b);
                let (first, count) = ((entry >> 8) as usize, (entry & 0xff) as usize);
                if entry != 0 && (first < TABLES || count == 0 || first * SECTOR >= length) {
                    tracing::error!(
                        "{} has no data for chunk {}, {}; it will be generated again",
                        path.display(),
                        at.0 * 32 + i as i32 % 32,
                        at.1 * 32 + i as i32 / 32
                    );
                    continue;
                }
                *t = entry;
            }
        }
        region.file = Some(file);
        Ok(region)
    }

    /// Which sectors are in use.
    fn used(&self) -> Vec<bool> {
        let mut used = vec![true; TABLES];
        for entry in self.table.iter().filter(|e| **e != 0) {
            let (first, count) = ((entry >> 8) as usize, (entry & 0xff) as usize);
            if used.len() < first + count {
                used.resize(first + count, false);
            }
            used[first..first + count].fill(true);
        }
        used
    }
}

/// The first place with `count` free sectors, marked as used.
fn allocate(used: &mut Vec<bool>, count: usize) -> usize {
    let mut run = 0;
    let mut first = used.len();
    for (i, u) in used.iter().enumerate() {
        run = if *u { 0 } else { run + 1 };
        if run == count {
            first = i + 1 - count;
            break;
        }
    }
    if first == used.len() {
        first -= run; // the free end of the file can be continued
    }
    if used.len() < first + count {
        used.resize(first + count, false);
    }
    used[first..first + count].fill(true);
    first
}

fn outside(dir: &Path, (x, z): ChunkPos) -> PathBuf {
    dir.join(format!("c.{x}.{z}.mcc"))
}

/// Writes a file so that after a power failure the old or the new one is there.
pub fn write_safely(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".new");
    let new = path.with_file_name(name);
    let mut f = File::create(&new)?;
    f.write_all(data)?;
    f.sync_all()?;
    drop(f);
    fs::rename(&new, path)
}

impl Regions {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            open: VecDeque::new(),
        }
    }

    fn region(&mut self, (x, z): ChunkPos) -> io::Result<&mut Region> {
        let at = (x >> 5, z >> 5);
        let region = match self.open.iter().position(|r| r.at == at) {
            Some(i) => self.open.remove(i),
            None => None,
        };
        let region = match region {
            Some(r) => r,
            None => Region::open(&self.dir, at)?,
        };
        if self.open.len() >= OPEN {
            self.open.pop_front();
        }
        self.open.push_back(region);
        self.open.back_mut().ok_or_else(|| invalid("no region"))
    }

    pub fn contains(&mut self, at: ChunkPos) -> io::Result<bool> {
        Ok(self.region(at)?.table[slot(at)] != 0)
    }

    /// The chunk's data as it is in the file: see [`unpack`].
    pub fn read(&mut self, at: ChunkPos) -> io::Result<Option<(u8, Vec<u8>)>> {
        let dir = self.dir.clone();
        let region = self.region(at)?;
        let entry = region.table[slot(at)];
        let Some(file) = region.file.as_mut().filter(|_| entry != 0) else {
            return Ok(None);
        };
        let start = (entry >> 8) as usize * SECTOR;
        let mut head = [0; 5];
        read_at(file, start, &mut head)?;
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let kind = head[4];
        if kind & OUTSIDE != 0 {
            return Ok(Some((kind & !OUTSIDE, fs::read(outside(&dir, at))?)));
        }
        if length == 0 || length + 4 > (entry & 0xff) as usize * SECTOR {
            return Err(invalid("wrong length"));
        }
        let mut data = vec![0; length - 1];
        file.read_exact(&mut data)?;
        Ok(Some((kind, data)))
    }

    /// Saves chunks, packed with [`pack`]. All of them are on the disk when it returns.
    pub fn write(&mut self, chunks: &[(ChunkPos, Vec<u8>)]) -> io::Result<()> {
        let mut order: Vec<_> = chunks.iter().collect();
        order.sort_by_key(|(at, _)| (at.0 >> 5, at.1 >> 5));
        for group in order.chunk_by(|a, b| (a.0.0 >> 5, a.0.1 >> 5) == (b.0.0 >> 5, b.0.1 >> 5)) {
            self.write_region(group)?;
        }
        Ok(())
    }

    fn write_region(&mut self, chunks: &[&(ChunkPos, Vec<u8>)]) -> io::Result<()> {
        let dir = self.dir.clone();
        let region = self.region(chunks[0].0)?;
        if region.file.is_none() {
            fs::create_dir_all(&dir)?;
            let path = dir.join(format!("r.{}.{}.mca", region.at.0, region.at.1));
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(path)?;
            file.write_all(&[0; TABLES * SECTOR])?;
            region.file = Some(file);
        }
        let mut used = region.used();
        let mut table = region.table.clone();
        let file = region.file.as_mut().ok_or_else(|| invalid("no file"))?;
        let mut left_over = Vec::new();
        for (at, data) in chunks {
            let mut sectors = (data.len() + 5).div_ceil(SECTOR);
            let mut block = Vec::with_capacity(sectors.min(TOO_LONG) * SECTOR);
            if sectors >= TOO_LONG {
                write_safely(&outside(&dir, *at), data)?;
                sectors = 1;
                block.extend_from_slice(&1u32.to_be_bytes());
                block.push(ZLIB | OUTSIDE);
            } else {
                left_over.push(outside(&dir, *at));
                block.extend_from_slice(&(data.len() as u32 + 1).to_be_bytes());
                block.push(ZLIB);
                block.extend_from_slice(data);
            }
            block.resize(sectors * SECTOR, 0);
            let first = allocate(&mut used, sectors);
            file.seek(SeekFrom::Start((first * SECTOR) as u64))?;
            file.write_all(&block)?;
            table[slot(*at)] = (first as u32) << 8 | sectors as u32;
        }
        file.sync_data()?;
        // From here on the new chunks count.
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as u32);
        for (at, _) in chunks {
            let i = slot(*at);
            for (from, value) in [(0, table[i]), (SECTOR, now)] {
                file.seek(SeekFrom::Start((from + i * 4) as u64))?;
                file.write_all(&value.to_be_bytes())?;
            }
        }
        file.sync_data()?;
        region.table = table;
        for path in left_over {
            // Most chunks never had one.
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    /// Copies the region file of a chunk that cannot be read, once, so that saving the
    /// region again loses nothing someone could still rescue.
    pub fn keep_damaged(&self, (x, z): ChunkPos) -> io::Result<()> {
        let name = format!("r.{}.{}.mca", x >> 5, z >> 5);
        let copy = self.dir.join(format!("{name}.damaged"));
        if !copy.exists() {
            fs::copy(self.dir.join(name), copy)?;
        }
        Ok(())
    }

    /// Closes the files.
    #[cfg(test)]
    pub fn close(&mut self) {
        self.open = VecDeque::new();
    }
}

pub fn pack(data: &[u8]) -> Vec<u8> {
    compress_to_vec_zlib(data, 6)
}

pub fn unpack(kind: u8, data: Vec<u8>) -> io::Result<Vec<u8>> {
    match kind {
        ZLIB => decompress_to_vec_zlib_with_limit(&data, MAX_CHUNK)
            .map_err(|_| invalid("broken compressed data")),
        GZIP => gunzip(&data),
        RAW => Ok(data),
        4 => Err(invalid(
            "it uses LZ4 compression, which is not supported; set region-file-compression \
             to deflate in the server that wrote it and have it optimize the world",
        )),
        _ => Err(invalid("unknown compression")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::tests::Folder;

    /// Something that does not compress.
    fn noise(n: usize, mut seed: u32) -> Vec<u8> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect()
    }

    fn load(r: &mut Regions, at: ChunkPos) -> Option<Vec<u8>> {
        r.read(at).unwrap().map(|(k, d)| unpack(k, d).unwrap())
    }

    #[test]
    fn chunks_come_back_after_many_saves() {
        let dir = Folder::new("region");
        let mut r = Regions::new(dir.path().into());
        assert!(load(&mut r, (0, 0)).is_none());
        let spots = [(0, 0), (31, 31), (-1, 5), (-33, -70), (7, 0), (3, 3)];
        let mut now = std::collections::HashMap::new();
        for round in 0..30u32 {
            let some: Vec<_> = spots
                .iter()
                .enumerate()
                .filter(|(i, _)| !(round as usize + i).is_multiple_of(3))
                .map(|(i, at)| {
                    let data = noise(
                        (round as usize * 7919 + i * 5003) % 40_000,
                        round * 9 + i as u32,
                    );
                    (*at, data)
                })
                .collect();
            let packed: Vec<_> = some.iter().map(|(at, d)| (*at, pack(d))).collect();
            r.write(&packed).unwrap();
            now.extend(some);
            if round % 7 == 0 {
                r.close();
            }
            for (at, data) in &now {
                assert_eq!(load(&mut r, *at).as_ref(), Some(data), "{at:?}");
            }
        }
        assert!(r.contains((0, 0)).unwrap() && !r.contains((1, 0)).unwrap());
        // Free sectors are used again: it does not grow with every save.
        let size = fs::metadata(dir.path().join("r.0.0.mca")).unwrap().len();
        assert!(size < 400_000, "{size}");
    }

    #[test]
    fn a_huge_chunk_gets_its_own_file() {
        let dir = Folder::new("huge");
        let mut r = Regions::new(dir.path().into());
        let big = noise(2 << 20, 1);
        r.write(&[((40, -2), pack(&big))]).unwrap();
        let file = dir.path().join("c.40.-2.mcc");
        assert!(file.exists());
        r.close();
        assert_eq!(load(&mut r, (40, -2)), Some(big));
        r.write(&[((40, -2), pack(b"small"))]).unwrap();
        assert!(!file.exists());
        assert_eq!(load(&mut r, (40, -2)).unwrap(), b"small");
    }

    #[test]
    fn damaged_files_are_errors_and_not_crashes() {
        let dir = Folder::new("damaged");
        let mut r = Regions::new(dir.path().into());
        r.write(&[((0, 0), pack(&noise(9000, 2))), ((1, 0), pack(b"ok"))])
            .unwrap();
        r.close();
        let path = dir.path().join("r.0.0.mca");
        let mut bytes = fs::read(&path).unwrap();
        bytes[2 * SECTOR + 100] ^= 0xff;
        bytes[8..12].copy_from_slice(&[0xff, 0xff, 0xff, 9]); // far behind the end
        fs::write(&path, &bytes).unwrap();
        let (kind, data) = r.read((0, 0)).unwrap().unwrap();
        assert!(unpack(kind, data).is_err());
        assert!(r.read((2, 0)).unwrap().is_none());
        assert_eq!(load(&mut r, (1, 0)).unwrap(), b"ok");
        r.keep_damaged((0, 0)).unwrap();
        assert_eq!(
            fs::read(dir.path().join("r.0.0.mca.damaged")).unwrap(),
            bytes
        );
        r.close();
        // Cut off while it was made.
        fs::write(&path, &bytes[..5000]).unwrap();
        assert!(r.read((0, 0)).unwrap().is_none());
        r.write(&[((0, 0), pack(b"new"))]).unwrap();
        assert_eq!(load(&mut r, (0, 0)).unwrap(), b"new");
    }
}
