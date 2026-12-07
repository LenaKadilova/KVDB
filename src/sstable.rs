// Формат файла:
//   [блок 0][блок 1]...[блок N-1][индекс][футер]
// блок:    последовательность записей [kind: u8][key_len: u16][key][value_len: u32][value]
//          (value только для kind = PUT), ключи строго возрастают
// индекс:  [count: u32] + count * [key_len: u16][первый ключ блока][offset: u64][len: u32][crc: u32]
// футер:   [index_offset: u64][index_len: u32][index_crc: u32][entries: u64][magic: u64]

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use crate::codec::Cursor;
use crate::crc32;
use crate::error::{Error, Result};
use crate::memtable::Entry;

const MAGIC: u64 = 0x4B56_4442_5353_5431; // "KVDBSST1"
const FOOTER_LEN: usize = 32;
const KIND_PUT: u8 = 1;
const KIND_TOMBSTONE: u8 = 2;
pub const DEFAULT_BLOCK_SIZE: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum Get {
    Found(Vec<u8>),
    Deleted,
    NotFound,
}

struct IndexEntry {
    first_key: Vec<u8>,
    offset: u64,
    len: u32,
    crc: u32,
}

pub struct SsTableWriter {
    file: File,
    block_size: usize,
    block: Vec<u8>,
    block_first_key: Option<Vec<u8>>,
    last_key: Option<Vec<u8>>,
    offset: u64,
    index: Vec<IndexEntry>,
    entries: u64,
}

impl SsTableWriter {
    pub fn create(path: impl AsRef<Path>, block_size: usize) -> Result<Self> {
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        Ok(Self {
            file,
            block_size,
            block: Vec::new(),
            block_first_key: None,
            last_key: None,
            offset: 0,
            index: Vec::new(),
            entries: 0,
        })
    }

    pub fn add(&mut self, key: &[u8], entry: &Entry) -> Result<()> {
        if let Some(last) = &self.last_key {
            if key <= last.as_slice() {
                return Err(Error::InvalidArgument(
                    "sstable keys must be added in increasing order".into(),
                ));
            }
        }
        if self.block_first_key.is_none() {
            self.block_first_key = Some(key.to_vec());
        }
        match entry {
            Entry::Value(v) => {
                self.block.push(KIND_PUT);
                self.block
                    .extend_from_slice(&(key.len() as u16).to_le_bytes());
                self.block.extend_from_slice(key);
                self.block
                    .extend_from_slice(&(v.len() as u32).to_le_bytes());
                self.block.extend_from_slice(v);
            }
            Entry::Tombstone => {
                self.block.push(KIND_TOMBSTONE);
                self.block
                    .extend_from_slice(&(key.len() as u16).to_le_bytes());
                self.block.extend_from_slice(key);
            }
        }
        self.last_key = Some(key.to_vec());
        self.entries += 1;
        if self.block.len() >= self.block_size {
            self.finish_block()?;
        }
        Ok(())
    }

    fn finish_block(&mut self) -> Result<()> {
        let Some(first_key) = self.block_first_key.take() else {
            return Ok(());
        };
        self.file.write_all(&self.block)?;
        self.index.push(IndexEntry {
            first_key,
            offset: self.offset,
            len: self.block.len() as u32,
            crc: crc32::checksum(&self.block),
        });
        self.offset += self.block.len() as u64;
        self.block.clear();
        Ok(())
    }

    // Дописывает индекс и футер, делает fsync.
    pub fn finish(mut self) -> Result<u64> {
        self.finish_block()?;

        let mut index = Vec::new();
        index.extend_from_slice(&(self.index.len() as u32).to_le_bytes());
        for e in &self.index {
            index.extend_from_slice(&(e.first_key.len() as u16).to_le_bytes());
            index.extend_from_slice(&e.first_key);
            index.extend_from_slice(&e.offset.to_le_bytes());
            index.extend_from_slice(&e.len.to_le_bytes());
            index.extend_from_slice(&e.crc.to_le_bytes());
        }
        self.file.write_all(&index)?;

        let mut footer = Vec::with_capacity(FOOTER_LEN);
        footer.extend_from_slice(&self.offset.to_le_bytes());
        footer.extend_from_slice(&(index.len() as u32).to_le_bytes());
        footer.extend_from_slice(&crc32::checksum(&index).to_le_bytes());
        footer.extend_from_slice(&self.entries.to_le_bytes());
        footer.extend_from_slice(&MAGIC.to_le_bytes());
        self.file.write_all(&footer)?;
        self.file.sync_all()?;
        Ok(self.entries)
    }
}

pub struct SsTable {
    path: PathBuf,
    file: File,
    index: Vec<IndexEntry>,
    entries: u64,
}

impl SsTable {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = File::open(&path)?;
        let size = file.metadata()?.len();
        if size < FOOTER_LEN as u64 {
            return Err(corrupt(&path, "file is too small"));
        }

        let mut footer = [0u8; FOOTER_LEN];
        file.read_exact_at(&mut footer, size - FOOTER_LEN as u64)?;
        let mut c = Cursor::new(&footer);
        let index_offset = c.u64()?;
        let index_len = c.u32()? as u64;
        let index_crc = c.u32()?;
        let entries = c.u64()?;
        if c.u64()? != MAGIC {
            return Err(corrupt(&path, "bad magic"));
        }
        if index_offset + index_len + FOOTER_LEN as u64 != size {
            return Err(corrupt(&path, "bad index position"));
        }

        let mut raw = vec![0u8; index_len as usize];
        file.read_exact_at(&mut raw, index_offset)?;
        if crc32::checksum(&raw) != index_crc {
            return Err(corrupt(&path, "index checksum mismatch"));
        }
        let mut c = Cursor::new(&raw);
        let count = c.u32()? as usize;
        let mut index = Vec::with_capacity(count);
        for _ in 0..count {
            let key_len = c.u16()? as usize;
            index.push(IndexEntry {
                first_key: c.take(key_len)?.to_vec(),
                offset: c.u64()?,
                len: c.u32()?,
                crc: c.u32()?,
            });
        }

        Ok(Self {
            path,
            file,
            index,
            entries,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn len(&self) -> u64 {
        self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries == 0
    }

    pub fn get(&self, key: &[u8]) -> Result<Get> {
        // последний блок, у которого первый ключ <= key
        let i = self
            .index
            .partition_point(|e| e.first_key.as_slice() <= key);
        if i == 0 {
            return Ok(Get::NotFound);
        }
        let block = self.read_block(i - 1)?;
        for (k, entry) in BlockIter::new(&block) {
            let k = k?;
            if k == key {
                return Ok(match entry {
                    Entry::Value(v) => Get::Found(v),
                    Entry::Tombstone => Get::Deleted,
                });
            }
            if k > key {
                break;
            }
        }
        Ok(Get::NotFound)
    }

    // Все записи по порядку ключей.
    pub fn scan(&self) -> Result<Vec<(Vec<u8>, Entry)>> {
        let mut out = Vec::with_capacity(self.entries as usize);
        for i in 0..self.index.len() {
            let block = self.read_block(i)?;
            for (k, entry) in BlockIter::new(&block) {
                out.push((k?.to_vec(), entry));
            }
        }
        Ok(out)
    }

    fn read_block(&self, i: usize) -> Result<Vec<u8>> {
        let e = &self.index[i];
        let mut buf = vec![0u8; e.len as usize];
        self.file.read_exact_at(&mut buf, e.offset)?;
        if crc32::checksum(&buf) != e.crc {
            return Err(corrupt(&self.path, &format!("block {i} checksum mismatch")));
        }
        Ok(buf)
    }
}

struct BlockIter<'a> {
    c: Cursor<'a>,
    failed: bool,
}

impl<'a> BlockIter<'a> {
    fn new(block: &'a [u8]) -> Self {
        Self {
            c: Cursor::new(block),
            failed: false,
        }
    }

    fn next_entry(&mut self) -> Result<(&'a [u8], Entry)> {
        let kind = self.c.u8()?;
        let key_len = self.c.u16()? as usize;
        let key = self.c.take(key_len)?;
        let entry = match kind {
            KIND_PUT => {
                let len = self.c.u32()? as usize;
                Entry::Value(self.c.take(len)?.to_vec())
            }
            KIND_TOMBSTONE => Entry::Tombstone,
            other => return Err(Error::Corruption(format!("unknown entry kind {other}"))),
        };
        Ok((key, entry))
    }
}

impl<'a> Iterator for BlockIter<'a> {
    type Item = (Result<&'a [u8]>, Entry);

    fn next(&mut self) -> Option<Self::Item> {
        if self.failed || self.c.is_empty() {
            return None;
        }
        match self.next_entry() {
            Ok((k, e)) => Some((Ok(k), e)),
            Err(err) => {
                self.failed = true;
                Some((Err(err), Entry::Tombstone))
            }
        }
    }
}

fn corrupt(path: &Path, msg: &str) -> Error {
    Error::Corruption(format!("{}: {msg}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kvdb-sst-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("000001.sst")
    }

    fn build(path: &Path, block_size: usize, n: u32) {
        let mut w = SsTableWriter::create(path, block_size).unwrap();
        for i in 0..n {
            let key = format!("key{i:06}");
            let entry = if i % 10 == 0 {
                Entry::Tombstone
            } else {
                Entry::Value(format!("value{i}").into_bytes())
            };
            w.add(key.as_bytes(), &entry).unwrap();
        }
        assert_eq!(w.finish().unwrap(), n as u64);
    }

    #[test]
    fn write_and_read_many_blocks() {
        let path = temp_path("many");
        build(&path, 256, 2000);
        let t = SsTable::open(&path).unwrap();
        assert_eq!(t.len(), 2000);
        assert!(t.index.len() > 10);
        assert_eq!(t.get(b"key000001").unwrap(), Get::Found(b"value1".to_vec()));
        assert_eq!(
            t.get(b"key001999").unwrap(),
            Get::Found(b"value1999".to_vec())
        );
        assert_eq!(t.get(b"key000020").unwrap(), Get::Deleted);
        assert_eq!(t.get(b"key0000015").unwrap(), Get::NotFound);
        assert_eq!(t.get(b"a").unwrap(), Get::NotFound);
        assert_eq!(t.get(b"z").unwrap(), Get::NotFound);
    }

    #[test]
    fn scan_returns_everything_in_order() {
        let path = temp_path("scan");
        build(&path, 128, 500);
        let all = SsTable::open(&path).unwrap().scan().unwrap();
        assert_eq!(all.len(), 500);
        assert!(all.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn empty_table() {
        let path = temp_path("empty");
        build(&path, 128, 0);
        let t = SsTable::open(&path).unwrap();
        assert!(t.is_empty());
        assert_eq!(t.get(b"x").unwrap(), Get::NotFound);
    }

    #[test]
    fn rejects_unsorted_keys() {
        let path = temp_path("unsorted");
        let mut w = SsTableWriter::create(&path, 128).unwrap();
        w.add(b"b", &Entry::Tombstone).unwrap();
        assert!(w.add(b"a", &Entry::Tombstone).is_err());
        assert!(w.add(b"b", &Entry::Tombstone).is_err());
    }

    #[test]
    fn detects_block_corruption() {
        let path = temp_path("corrupt");
        build(&path, 256, 100);
        let mut data = std::fs::read(&path).unwrap();
        data[10] ^= 0xFF;
        std::fs::write(&path, &data).unwrap();
        let t = SsTable::open(&path).unwrap();
        assert!(matches!(t.get(b"key000001"), Err(Error::Corruption(_))));
    }

    #[test]
    fn detects_truncated_file() {
        let path = temp_path("trunc");
        build(&path, 256, 100);
        let len = std::fs::metadata(&path).unwrap().len();
        OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(len - 1)
            .unwrap();
        assert!(matches!(SsTable::open(&path), Err(Error::Corruption(_))));
    }
}
