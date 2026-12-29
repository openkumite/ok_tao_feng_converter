//! The disc: XDVDFS (the Xbox file system) and the JWAD archives (zlib) in it.

use anyhow::{Context, Result, ensure};
use ok_converter_common::disc::sector::{RAW, SYNC};
use ok_converter_common::io::{DiscFile, ReadSeek};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, SeekFrom};
use std::sync::Mutex;

const SECTOR: u64 = 2048;
const MAGIC: &[u8] = b"MICROSOFT*XBOX*MEDIA";
/// Where the game partition starts: a full (redump) image, then one with the partition alone.
const PARTITIONS: [u64; 2] = [0x1830_0000, 0];
/// The common disc reader gives whole CD sectors of any image, their 2048 bytes of data after 16 (mode 1) or 24 bytes
/// (mode 2; the mode is byte 15).
const WHOLE: u64 = RAW as u64;
/// Larger than any file inside an archive: a damaged size must not ask for all the memory.
const MAX_FILE: u32 = 1 << 28;

pub fn u16le(d: &[u8], o: usize) -> u16 {
    u16::from_le_bytes([d[o], d[o + 1]])
}
pub fn u32le(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

/// A reader of little endian fields that never goes past the end.
pub struct Reader<'a> {
    pub data: &'a [u8],
    pub at: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Reader { data, at: 0 }
    }
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let b = self
            .at
            .checked_add(n)
            .and_then(|end| self.data.get(self.at..end))
            .with_context(|| format!("the file ends early (0x{:x} + {n})", self.at))?;
        self.at += n;
        Ok(b)
    }
    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }
    pub fn flag(&mut self) -> Result<bool> {
        let v = self.u8()?;
        ensure!(v < 2, "not a flag at 0x{:x}: {v}", self.at - 1);
        Ok(v == 1)
    }
    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32le(self.bytes(4)?, 0))
    }
    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_bits(self.u32()?))
    }
    pub fn floats<const N: usize>(&mut self) -> Result<[f32; N]> {
        let b = self.bytes(4 * N)?;
        Ok(std::array::from_fn(|i| f32::from_bits(u32le(b, 4 * i))))
    }
    /// A count of things of at least `size` bytes each, so that it can be allocated.
    pub fn count(&mut self, size: usize) -> Result<usize> {
        let n = self.u32()? as usize;
        ensure!(n.saturating_mul(size) <= self.data.len() - self.at, "a bad count at 0x{:x}: {n}", self.at - 4);
        Ok(n)
    }
    pub fn text(&mut self, n: usize) -> Result<String> {
        Ok(String::from_utf8_lossy(self.bytes(n)?).trim_end_matches('\0').to_owned())
    }
}

pub struct Disc {
    file: Mutex<Box<dyn ReadSeek>>,
    /// The image is given in whole CD sectors.
    whole: bool,
    /// path (lower case, `/`) -> (byte offset, size)
    pub files: BTreeMap<String, (u64, u64)>,
}

/// A JWAD: path (lower case, `/`) -> its packed place on the disc.
pub type Wad = BTreeMap<String, Packed>;

#[derive(Clone, Copy)]
pub struct Packed {
    at: u64,
    packed: u32,
    pub size: u32,
}

/// `n` bytes of data at `at`.
fn fetch(f: &mut dyn ReadSeek, whole: bool, at: u64, n: u64) -> Result<Vec<u8>> {
    let (from, count) = if whole { (at / SECTOR * WHOLE, (at % SECTOR + n).div_ceil(SECTOR) * WHOLE) } else { (at, n) };
    let mut b = vec![0; count as usize];
    f.seek(SeekFrom::Start(from))?;
    f.read_exact(&mut b)?;
    if whole {
        let data = b.as_chunks::<RAW>().0.iter().flat_map(|s| {
            let head = if s[15] == 2 { 24 } else { 16 };
            &s[head..head + SECTOR as usize]
        });
        b = data.skip((at % SECTOR) as usize).take(n as usize).copied().collect();
    }
    Ok(b)
}

impl Disc {
    pub fn open(image: &dyn DiscFile) -> Result<Disc> {
        let mut f = image.open()?;
        let len = f.seek(SeekFrom::End(0))?;
        let mut sync = [0; 12];
        f.seek(SeekFrom::Start(0))?;
        f.read_exact(&mut sync)?;
        let whole = sync == SYNC;
        let len = if whole { len / WHOLE * SECTOR } else { len };
        let mut read = |at: u64, n: u64| -> Result<Vec<u8>> {
            ensure!(at + n <= len, "the disc image ends early (0x{at:x})");
            fetch(&mut *f, whole, at, n)
        };
        let base = PARTITIONS
            .into_iter()
            .find(|b| read(b + 0x10000, 20).is_ok_and(|m| m == MAGIC))
            .context("not an Xbox disc image")?;
        let head = read(base + 0x10014, 8)?;
        let mut files = BTreeMap::new();
        let mut folders = vec![(String::new(), u32le(&head, 0), u32le(&head, 4))];
        let mut known = BTreeSet::new();
        while let Some((path, sector, size)) = folders.pop() {
            if size == 0 || !known.insert(sector) {
                continue;
            }
            let dir = read(base + u64::from(sector) * SECTOR, u64::from(size))?;
            let (mut todo, mut seen) = (vec![0usize], BTreeSet::new());
            while let Some(o) = todo.pop() {
                if o + 14 > dir.len() || !seen.insert(o) {
                    continue;
                }
                for child in [u16le(&dir, o), u16le(&dir, o + 2)] {
                    if child != 0 && child != 0xffff {
                        todo.push(usize::from(child) * 4);
                    }
                }
                let n = usize::from(dir[o + 13]);
                let name = dir.get(o + 14..o + 14 + n).context("damaged disc directory")?;
                let name = format!("{path}{}", String::from_utf8_lossy(name).to_ascii_lowercase());
                let (first, size) = (u32le(&dir, o + 4), u32le(&dir, o + 8));
                if dir[o + 12] & 0x10 != 0 {
                    folders.push((name + "/", first, size));
                    continue;
                }
                let at = base + u64::from(first) * SECTOR;
                ensure!(at + u64::from(size) <= len, "the disc image ends early");
                files.insert(name, (at, u64::from(size)));
            }
        }
        Ok(Disc { file: Mutex::new(f), whole, files })
    }

    fn read(&self, at: u64, size: u64) -> Result<Vec<u8>> {
        let mut f = self.file.lock().map_err(|_| anyhow::anyhow!("disc reader poisoned"))?;
        fetch(&mut **f, self.whole, at, size)
    }

    pub fn file(&self, name: &str) -> Result<Vec<u8>> {
        let &(at, size) = self.files.get(name).with_context(|| format!("the disc has no {name}"))?;
        self.read(at, size)
    }

    /// The directory of an archive.
    pub fn wad(&self, name: &str) -> Result<Wad> {
        let &(at, size) = self.files.get(name).with_context(|| format!("the disc has no {name}"))?;
        let head = self.read(at, 16)?;
        let (n, start) = (u32le(&head, 4), u32le(&head, 8));
        ensure!(u32le(&head, 0) == 1 && u64::from(start) <= size, "{name} is not a JWAD archive");
        let table = self.read(at, u64::from(start))?;
        directory(&table, n, size)
            .map(|w| w.into_iter().map(|(k, p)| (k, Packed { at: at + p.at, ..p })).collect())
            .with_context(|| name.to_owned())
    }

    pub fn unpack(&self, p: &Packed) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        flate2::read::ZlibDecoder::new(&*self.packed(p)?).take(u64::from(p.size)).read_to_end(&mut out)?;
        ensure!(out.len() == p.size as usize, "a packed file ends early");
        Ok(out)
    }

    /// The bytes as they are on the disc: equal ones are equal files.
    pub fn packed(&self, p: &Packed) -> Result<Vec<u8>> {
        self.read(p.at, u64::from(p.packed))
    }
}

/// `n` entries after the 16 bytes of the head, each {u32 size, packed size, offset, name length} and its name with a NUL,
/// padded to 4 bytes.
fn directory(table: &[u8], n: u32, size: u64) -> Result<Wad> {
    let mut r = Reader { data: table, at: 16 };
    let mut out = Wad::new();
    for _ in 0..n {
        let (usize, packed, at, len) = (r.u32()?, r.u32()?, r.u32()?, r.u32()? as usize);
        let name = r.text(len)?.replace('\\', "/").to_ascii_lowercase();
        r.bytes(((len + 4) & !3) - len)?;
        // (a file that was missing when the archive was made)
        if usize == u32::MAX {
            continue;
        }
        ensure!(usize <= MAX_FILE && u64::from(at) + u64::from(packed) <= size, "{name} is past the archive's end");
        out.insert(name, Packed { at: u64::from(at), packed, size: usize });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archive_directory() {
        let mut t = vec![0; 16];
        for (size, name) in [(5u32, "a\\B.x"), (u32::MAX, "gone"), (7, "abcd")] {
            for v in [size, 4, 0, name.len() as u32] {
                t.extend(v.to_le_bytes());
            }
            t.extend(name.bytes());
            t.resize(t.len() + (((name.len() + 4) & !3) - name.len()), 0);
        }
        let w = directory(&t, 3, 4).unwrap();
        assert_eq!(w.keys().collect::<Vec<_>>(), ["a/b.x", "abcd"]);
        assert!(directory(&t, 4, 4).is_err() && directory(&t, 3, 3).is_err());
    }
}
