use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use crate::error::{Error, Result};
use crate::memtable::{Lookup, MemTable};
use crate::wal::{Op, Wal};

const WAL_FILE: &str = "wal.log";

// длина ключа хранится в u16
pub const MAX_KEY_LEN: usize = u16::MAX as usize;
pub const MAX_VALUE_LEN: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Options {
    pub memtable_limit: usize,
    // fsync после каждой записи
    pub sync_writes: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            memtable_limit: 4 * 1024 * 1024,
            sync_writes: true,
        }
    }
}

pub struct Db {
    dir: PathBuf,
    options: Options,
    memtable: RwLock<MemTable>,
    wal: Mutex<Wal>,
}

impl Db {
    pub fn open(dir: impl AsRef<Path>, options: Options) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;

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
        let mem = self.memtable.read().expect("memtable lock poisoned");
        Ok(match mem.get(key) {
            Lookup::Found(v) => Some(v.to_vec()),
            Lookup::Deleted | Lookup::NotFound => None,
        })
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
        let mut mem = self.memtable.write().expect("memtable lock poisoned");
        apply(&mut mem, ops);
        Ok(())
    }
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
