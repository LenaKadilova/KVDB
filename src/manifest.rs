// Список живых SSTable. Формат: [crc32: u32][count: u32][id: u64] * count
// Файл заменяется атомарно через rename, поэтому всегда либо старая, либо новая версия.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::codec::Cursor;
use crate::crc32;
use crate::error::{Error, Result};

const FILE: &str = "MANIFEST";
const TMP_FILE: &str = "MANIFEST.tmp";

pub fn load(dir: &Path) -> Result<Vec<u64>> {
    let data = match std::fs::read(dir.join(FILE)) {
        Ok(d) => d,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    if data.len() < 4 {
        return Err(Error::Corruption("manifest is too small".into()));
    }
    let (crc, body) = data.split_at(4);
    if crc32::checksum(body) != u32::from_le_bytes(crc.try_into().unwrap()) {
        return Err(Error::Corruption("manifest checksum mismatch".into()));
    }
    let mut c = Cursor::new(body);
    let count = c.u32()? as usize;
    let mut ids = Vec::with_capacity(count);
    for _ in 0..count {
        ids.push(c.u64()?);
    }
    if !c.is_empty() {
        return Err(Error::Corruption("trailing bytes in manifest".into()));
    }
    Ok(ids)
}

pub fn store(dir: &Path, ids: &[u64]) -> Result<()> {
    let mut body = Vec::with_capacity(4 + ids.len() * 8);
    body.extend_from_slice(&(ids.len() as u32).to_le_bytes());
    for id in ids {
        body.extend_from_slice(&id.to_le_bytes());
    }
    let tmp = dir.join(TMP_FILE);
    {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        f.write_all(&crc32::checksum(&body).to_le_bytes())?;
        f.write_all(&body)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, dir.join(FILE))?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("kvdb-man-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_manifest_is_empty() {
        assert!(load(&temp_dir("missing")).unwrap().is_empty());
    }

    #[test]
    fn roundtrip() {
        let dir = temp_dir("roundtrip");
        store(&dir, &[1, 5, 9]).unwrap();
        assert_eq!(load(&dir).unwrap(), vec![1, 5, 9]);
        store(&dir, &[]).unwrap();
        assert!(load(&dir).unwrap().is_empty());
    }

    #[test]
    fn detects_corruption() {
        let dir = temp_dir("corrupt");
        store(&dir, &[1, 2]).unwrap();
        let mut data = std::fs::read(dir.join(FILE)).unwrap();
        let last = data.len() - 1;
        data[last] ^= 1;
        std::fs::write(dir.join(FILE), data).unwrap();
        assert!(matches!(load(&dir), Err(Error::Corruption(_))));
    }
}
