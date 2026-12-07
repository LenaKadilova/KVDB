// Формат записи:  [crc32: u32][len: u32][payload: len байт]
// payload:        [count: u32] + count * op
// op:             [kind: u8][key_len: u16][key][value_len: u32][value]   (value только для Put)
// Все числа little-endian. Одна запись = один атомарный пакет операций.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::codec::Cursor;
use crate::crc32;
use crate::error::{Error, Result};

const HEADER_LEN: usize = 8;
const KIND_PUT: u8 = 1;
const KIND_DELETE: u8 = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    Put { key: Vec<u8>, value: Vec<u8> },
    Delete { key: Vec<u8> },
}

pub struct Wal {
    path: PathBuf,
    writer: BufWriter<File>,
    sync: bool,
}

pub struct Recovered {
    pub batches: Vec<Vec<Op>>,
    // сколько байт битого хвоста было отрезано
    pub truncated_bytes: u64,
}

impl Wal {
    // Открывает журнал, читает все целые записи и отрезает повреждённый хвост.
    pub fn open(path: impl AsRef<Path>, sync: bool) -> Result<(Self, Recovered)> {
        let path = path.as_ref().to_path_buf();
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)?;

        let mut data = Vec::new();
        file.read_to_end(&mut data)?;
        let (batches, valid_len) = read_records(&data);
        let truncated_bytes = data.len() as u64 - valid_len as u64;
        if truncated_bytes > 0 {
            file.set_len(valid_len as u64)?;
            file.sync_all()?;
        }
        file.seek(SeekFrom::Start(valid_len as u64))?;

        let wal = Self {
            path,
            writer: BufWriter::new(file),
            sync,
        };
        Ok((
            wal,
            Recovered {
                batches,
                truncated_bytes,
            },
        ))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(&mut self, ops: &[Op]) -> Result<()> {
        let payload = encode_payload(ops);
        let len = u32::try_from(payload.len())
            .map_err(|_| Error::InvalidArgument("batch is too large".into()))?;
        self.writer
            .write_all(&crc32::checksum(&payload).to_le_bytes())?;
        self.writer.write_all(&len.to_le_bytes())?;
        self.writer.write_all(&payload)?;
        self.writer.flush()?;
        if self.sync {
            self.writer.get_ref().sync_data()?;
        }
        Ok(())
    }

    // Вызывается после того, как содержимое memtable надёжно лежит в SSTable.
    pub fn reset(&mut self) -> Result<()> {
        self.writer.flush()?;
        let file = self.writer.get_mut();
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.sync_all()?;
        Ok(())
    }

    pub fn sync(&mut self) -> Result<()> {
        self.writer.flush()?;
        self.writer.get_ref().sync_data()?;
        Ok(())
    }
}

fn encode_payload(ops: &[Op]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&(ops.len() as u32).to_le_bytes());
    for op in ops {
        match op {
            Op::Put { key, value } => {
                buf.push(KIND_PUT);
                buf.extend_from_slice(&(key.len() as u16).to_le_bytes());
                buf.extend_from_slice(key);
                buf.extend_from_slice(&(value.len() as u32).to_le_bytes());
                buf.extend_from_slice(value);
            }
            Op::Delete { key } => {
                buf.push(KIND_DELETE);
                buf.extend_from_slice(&(key.len() as u16).to_le_bytes());
                buf.extend_from_slice(key);
            }
        }
    }
    buf
}

// Возвращает целые пакеты и длину корректного префикса файла.
fn read_records(data: &[u8]) -> (Vec<Vec<Op>>, usize) {
    let mut batches = Vec::new();
    let mut pos = 0;
    while data.len() - pos >= HEADER_LEN {
        let crc = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
        let len = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let start = pos + HEADER_LEN;
        let Some(end) = start.checked_add(len).filter(|&e| e <= data.len()) else {
            break;
        };
        let payload = &data[start..end];
        if crc32::checksum(payload) != crc {
            break;
        }
        match decode_payload(payload) {
            Ok(ops) => batches.push(ops),
            Err(_) => break,
        }
        pos = end;
    }
    (batches, pos)
}

fn decode_payload(payload: &[u8]) -> Result<Vec<Op>> {
    let mut c = Cursor::new(payload);
    let count = c.u32()? as usize;
    let mut ops = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        let kind = c.u8()?;
        let key_len = c.u16()? as usize;
        let key = c.take(key_len)?.to_vec();
        match kind {
            KIND_PUT => {
                let value_len = c.u32()? as usize;
                let value = c.take(value_len)?.to_vec();
                ops.push(Op::Put { key, value });
            }
            KIND_DELETE => ops.push(Op::Delete { key }),
            other => return Err(Error::Corruption(format!("unknown op kind {other}"))),
        }
    }
    if !c.is_empty() {
        return Err(Error::Corruption("trailing bytes in wal record".into()));
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kvdb-wal-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("wal.log")
    }

    fn put(k: &str, v: &str) -> Op {
        Op::Put {
            key: k.as_bytes().to_vec(),
            value: v.as_bytes().to_vec(),
        }
    }

    fn del(k: &str) -> Op {
        Op::Delete {
            key: k.as_bytes().to_vec(),
        }
    }

    #[test]
    fn payload_roundtrip() {
        let ops = vec![put("a", "1"), del("b"), put("c", "")];
        assert_eq!(decode_payload(&encode_payload(&ops)).unwrap(), ops);
    }

    #[test]
    fn append_and_replay() {
        let path = temp_file("replay");
        {
            let (mut wal, rec) = Wal::open(&path, true).unwrap();
            assert!(rec.batches.is_empty());
            wal.append(&[put("a", "1")]).unwrap();
            wal.append(&[put("b", "2"), del("a")]).unwrap();
        }
        let (_, rec) = Wal::open(&path, true).unwrap();
        assert_eq!(
            rec.batches,
            vec![vec![put("a", "1")], vec![put("b", "2"), del("a")]]
        );
        assert_eq!(rec.truncated_bytes, 0);
    }

    #[test]
    fn torn_tail_is_truncated() {
        let path = temp_file("torn");
        {
            let (mut wal, _) = Wal::open(&path, true).unwrap();
            wal.append(&[put("a", "1")]).unwrap();
            wal.append(&[put("b", "2")]).unwrap();
        }
        let full = std::fs::metadata(&path).unwrap().len();
        let f = OpenOptions::new().write(true).open(&path).unwrap();
        f.set_len(full - 3).unwrap();
        drop(f);

        let (mut wal, rec) = Wal::open(&path, true).unwrap();
        assert_eq!(rec.batches, vec![vec![put("a", "1")]]);
        assert!(rec.truncated_bytes > 0);

        wal.append(&[put("c", "3")]).unwrap();
        drop(wal);
        let (_, rec) = Wal::open(&path, true).unwrap();
        assert_eq!(rec.batches, vec![vec![put("a", "1")], vec![put("c", "3")]]);
    }

    #[test]
    fn corrupted_record_stops_replay() {
        let path = temp_file("crc");
        {
            let (mut wal, _) = Wal::open(&path, true).unwrap();
            wal.append(&[put("a", "1")]).unwrap();
            wal.append(&[put("b", "2")]).unwrap();
        }
        let mut data = std::fs::read(&path).unwrap();
        let last = data.len() - 1;
        data[last] ^= 0xFF;
        std::fs::write(&path, &data).unwrap();

        let (_, rec) = Wal::open(&path, true).unwrap();
        assert_eq!(rec.batches, vec![vec![put("a", "1")]]);
    }

    #[test]
    fn reset_clears_log() {
        let path = temp_file("reset");
        let (mut wal, _) = Wal::open(&path, true).unwrap();
        wal.append(&[put("a", "1")]).unwrap();
        wal.reset().unwrap();
        wal.append(&[put("b", "2")]).unwrap();
        drop(wal);
        let (_, rec) = Wal::open(&path, true).unwrap();
        assert_eq!(rec.batches, vec![vec![put("b", "2")]]);
    }

    #[test]
    fn garbage_length_does_not_panic() {
        let path = temp_file("garbage");
        std::fs::write(&path, [0u8, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3]).unwrap();
        let (_, rec) = Wal::open(&path, true).unwrap();
        assert!(rec.batches.is_empty());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 0);
    }
}
