use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use crate::error::{Error, Result};
use crate::memtable::{Lookup, MemTable};
use crate::sstable::{self, Get, SsTable, SsTableWriter};
use crate::wal::{Op, Wal};

const WAL_FILE: &str = "wal.log";
const SST_EXT: &str = "sst";
const TMP_EXT: &str = "tmp";

// длина ключа хранится в u16
pub const MAX_KEY_LEN: usize = u16::MAX as usize;
pub const MAX_VALUE_LEN: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Options {
    pub memtable_limit: usize,
    // fsync после каждой записи
    pub sync_writes: bool,
    pub block_size: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            memtable_limit: 4 * 1024 * 1024,
            sync_writes: true,
            block_size: sstable::DEFAULT_BLOCK_SIZE,
        }
    }
}

pub struct Db {
    dir: PathBuf,
    options: Options,
    memtable: RwLock<MemTable>,
    wal: Mutex<Wal>,
    // от старых к новым
    sstables: RwLock<Vec<Arc<SsTable>>>,
    next_file: AtomicU64,
}

impl Db {
    pub fn open(dir: impl AsRef<Path>, options: Options) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;

        let (sstables, max_id) = load_sstables(&dir)?;

        let (wal, recovered) = Wal::open(dir.join(WAL_FILE), options.sync_writes)?;
        let mut memtable = MemTable::new();
        for batch in recovered.batches {
            apply(&mut memtable, batch);
        }

        Ok(Self {
            dir,
            options,
            memtable: RwLock::new(memtable),
            wal: Mutex::new(wal),
            sstables: RwLock::new(sstables),
            next_file: AtomicU64::new(max_id + 1),
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn options(&self) -> &Options {
        &self.options
    }

    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        validate_key(key)?;
        {
            let mem = self.memtable.read().expect("memtable lock poisoned");
            match mem.get(key) {
                Lookup::Found(v) => return Ok(Some(v.to_vec())),
                Lookup::Deleted => return Ok(None),
                Lookup::NotFound => {}
            }
        }
        let tables = self
            .sstables
            .read()
            .expect("sstables lock poisoned")
            .clone();
        for table in tables.iter().rev() {
            match table.get(key)? {
                Get::Found(v) => return Ok(Some(v)),
                Get::Deleted => return Ok(None),
                Get::NotFound => {}
            }
        }
        Ok(None)
    }

    pub fn sstable_count(&self) -> usize {
        self.sstables.read().expect("sstables lock poisoned").len()
    }

    pub fn flush(&self) -> Result<()> {
        let mut wal = self.wal.lock().expect("wal lock poisoned");
        self.flush_locked(&mut wal)
    }

    // Порядок важен: SSTable на диске и в списке -> очистка memtable -> очистка WAL.
    // Сбой на любом шаге не теряет данных: в худшем случае WAL проиграется повторно.
    fn flush_locked(&self, wal: &mut Wal) -> Result<()> {
        let id = self.next_file.fetch_add(1, Ordering::SeqCst);
        let final_path = self.dir.join(format!("{id:06}.{SST_EXT}"));
        let tmp_path = final_path.with_extension(format!("{SST_EXT}.{TMP_EXT}"));
        {
            let mem = self.memtable.read().expect("memtable lock poisoned");
            if mem.is_empty() {
                return Ok(());
            }
            let mut writer = SsTableWriter::create(&tmp_path, self.options.block_size)?;
            for (key, entry) in mem.iter() {
                writer.add(key, entry)?;
            }
            writer.finish()?;
        }
        std::fs::rename(&tmp_path, &final_path)?;
        sync_dir(&self.dir)?;

        let table = Arc::new(SsTable::open(&final_path)?);
        self.sstables
            .write()
            .expect("sstables lock poisoned")
            .push(table);
        *self.memtable.write().expect("memtable lock poisoned") = MemTable::new();
        wal.reset()
    }

    pub fn set(&self, key: &[u8], value: &[u8]) -> Result<()> {
        self.write_batch(vec![Op::Put {
            key: key.to_vec(),
            value: value.to_vec(),
        }])
    }

    pub fn delete(&self, key: &[u8]) -> Result<()> {
        self.write_batch(vec![Op::Delete { key: key.to_vec() }])
    }

    // Атомарно применяет пакет: либо весь пакет попадает в журнал, либо ничего.
    pub fn write_batch(&self, ops: Vec<Op>) -> Result<()> {
        for op in &ops {
            match op {
                Op::Put { key, value } => {
                    validate_key(key)?;
                    validate_value(value)?;
                }
                Op::Delete { key } => validate_key(key)?,
            }
        }
        if ops.is_empty() {
            return Ok(());
        }
        // wal держим до вставки в memtable, чтобы порядок в журнале и в памяти совпадал
        let mut wal = self.wal.lock().expect("wal lock poisoned");
        wal.append(&ops)?;
        let need_flush = {
            let mut mem = self.memtable.write().expect("memtable lock poisoned");
            apply(&mut mem, ops);
            mem.approx_size() >= self.options.memtable_limit
        };
        if need_flush {
            self.flush_locked(&mut wal)?;
        }
        Ok(())
    }
}

fn load_sstables(dir: &Path) -> Result<(Vec<Arc<SsTable>>, u64)> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.ends_with(&format!(".{SST_EXT}.{TMP_EXT}")) {
            // недописанный при сбое файл
            std::fs::remove_file(&path)?;
            continue;
        }
        if path.extension().and_then(|e| e.to_str()) != Some(SST_EXT) {
            continue;
        }
        let id: u64 = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| Error::Corruption(format!("bad sstable name {}", path.display())))?;
        found.push((id, path));
    }
    found.sort();
    let max_id = found.last().map_or(0, |(id, _)| *id);
    let tables = found
        .into_iter()
        .map(|(_, p)| SsTable::open(p).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    Ok((tables, max_id))
}

fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn apply(mem: &mut MemTable, ops: Vec<Op>) {
    for op in ops {
        match op {
            Op::Put { key, value } => mem.put(key, value),
            Op::Delete { key } => mem.delete(key),
        }
    }
}

pub(crate) fn validate_key(key: &[u8]) -> Result<()> {
    if key.is_empty() {
        return Err(Error::InvalidArgument("key must not be empty".into()));
    }
    if key.len() > MAX_KEY_LEN {
        return Err(Error::InvalidArgument(format!(
            "key is too long: {} > {MAX_KEY_LEN}",
            key.len()
        )));
    }
    Ok(())
}

pub(crate) fn validate_value(value: &[u8]) -> Result<()> {
    if value.len() > MAX_VALUE_LEN {
        return Err(Error::InvalidArgument(format!(
            "value is too long: {} > {MAX_VALUE_LEN}",
            value.len()
        )));
    }
    Ok(())
}
