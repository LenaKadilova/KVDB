use std::fs::OpenOptions;
use std::path::PathBuf;

use kvdb::wal::Op;
use kvdb::{Db, Options};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-rec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn data_survives_reopen() {
    let dir = temp_dir("reopen");
    {
        let db = Db::open(&dir, Options::default()).unwrap();
        db.set(b"a", b"1").unwrap();
        db.set(b"b", b"2").unwrap();
        db.set(b"a", b"10").unwrap();
        db.delete(b"b").unwrap();
    }
    let db = Db::open(&dir, Options::default()).unwrap();
    assert_eq!(db.get(b"a").unwrap(), Some(b"10".to_vec()));
    assert_eq!(db.get(b"b").unwrap(), None);
}

#[test]
fn batch_is_atomic_after_torn_write() {
    let dir = temp_dir("torn");
    {
        let db = Db::open(&dir, Options::default()).unwrap();
        db.set(b"x", b"before").unwrap();
        db.write_batch(vec![
            Op::Put {
                key: b"x".to_vec(),
                value: b"after".to_vec(),
            },
            Op::Put {
                key: b"y".to_vec(),
                value: b"after".to_vec(),
            },
        ])
        .unwrap();
    }
    // имитируем сбой посреди записи последнего пакета
    let wal = dir.join("wal.log");
    let len = std::fs::metadata(&wal).unwrap().len();
    OpenOptions::new()
        .write(true)
        .open(&wal)
        .unwrap()
        .set_len(len - 5)
        .unwrap();

    let db = Db::open(&dir, Options::default()).unwrap();
    assert_eq!(db.get(b"x").unwrap(), Some(b"before".to_vec()));
    assert_eq!(db.get(b"y").unwrap(), None);
}

#[test]
fn invalid_batch_is_rejected_entirely() {
    let dir = temp_dir("invalid");
    let db = Db::open(&dir, Options::default()).unwrap();
    let res = db.write_batch(vec![
        Op::Put {
            key: b"ok".to_vec(),
            value: b"1".to_vec(),
        },
        Op::Put {
            key: Vec::new(),
            value: b"2".to_vec(),
        },
    ]);
    assert!(res.is_err());
    assert_eq!(db.get(b"ok").unwrap(), None);
}

#[test]
fn many_writes_reopen() {
    let dir = temp_dir("many");
    let opts = Options {
        sync_writes: false,
        ..Options::default()
    };
    {
        let db = Db::open(&dir, opts.clone()).unwrap();
        for i in 0..5000u32 {
            db.set(format!("k{i}").as_bytes(), &i.to_le_bytes())
                .unwrap();
        }
    }
    let db = Db::open(&dir, opts).unwrap();
    for i in (0..5000u32).step_by(123) {
        assert_eq!(
            db.get(format!("k{i}").as_bytes()).unwrap(),
            Some(i.to_le_bytes().to_vec())
        );
    }
}
