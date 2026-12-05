use std::path::{Path, PathBuf};
use std::sync::RwLock;

use crate::error::{Error, Result};
use crate::memtable::{Lookup, MemTable};

// длина ключа хранится в u16
pub const MAX_KEY_LEN: usize = u16::MAX as usize;
pub const MAX_VALUE_LEN: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Options {
    pub memtable_limit: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            memtable_limit: 4 * 1024 * 1024,
        }
    }
}

pub struct Db {
    dir: PathBuf,
    options: Options,
    memtable: RwLock<MemTable>,
}

impl Db {
    pub fn open(dir: impl AsRef<Path>, options: Options) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        std::fs::create_dir_all(&dir)?;
        Ok(Self {
            dir,
            options,
            memtable: RwLock::new(MemTable::new()),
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
        validate_key(key)?;
        validate_value(value)?;
        let mut mem = self.memtable.write().expect("memtable lock poisoned");
        mem.put(key.to_vec(), value.to_vec());
        Ok(())
    }

    pub fn delete(&self, key: &[u8]) -> Result<()> {
        validate_key(key)?;
        let mut mem = self.memtable.write().expect("memtable lock poisoned");
        mem.delete(key.to_vec());
        Ok(())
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
