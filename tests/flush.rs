use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use kvdb::{Db, Options};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-flush-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn small() -> Options {
    Options {
        memtable_limit: 4 * 1024,
        sync_writes: false,
        block_size: 512,
        compaction_trigger: usize::MAX,
    }
}

fn count_files(dir: &PathBuf, ext: &str) -> usize {
    std::fs::read_dir(dir)
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .and_then(|x| x.to_str())
                == Some(ext)
        })
        .count()
}

#[test]
fn memtable_is_flushed_when_full() {
    let dir = temp_dir("auto");
    let db = Db::open(&dir, small()).unwrap();
    for i in 0..2000 {
        db.set(format!("key{i:05}").as_bytes(), b"some value")
            .unwrap();
    }
    assert!(db.sstable_count() > 1);
    assert_eq!(count_files(&dir, "sst"), db.sstable_count());
    for i in (0..2000).step_by(37) {
        assert_eq!(
            db.get(format!("key{i:05}").as_bytes()).unwrap(),
            Some(b"some value".to_vec())
        );
    }
}

#[test]
fn wal_is_empty_after_flush() {
    let dir = temp_dir("walreset");
    let db = Db::open(&dir, Options::default()).unwrap();
    db.set(b"a", b"1").unwrap();
    db.flush().unwrap();
    assert_eq!(std::fs::metadata(dir.join("wal.log")).unwrap().len(), 0);
    assert_eq!(db.get(b"a").unwrap(), Some(b"1".to_vec()));
}

#[test]
fn newer_levels_shadow_older() {
    let dir = temp_dir("shadow");
    let db = Db::open(&dir, Options::default()).unwrap();
    db.set(b"k", b"v1").unwrap();
    db.set(b"gone", b"x").unwrap();
    db.flush().unwrap();

    db.set(b"k", b"v2").unwrap();
    db.flush().unwrap();
    assert_eq!(db.get(b"k").unwrap(), Some(b"v2".to_vec()));

    db.delete(b"gone").unwrap();
    assert_eq!(db.get(b"gone").unwrap(), None);
    db.flush().unwrap();
    assert_eq!(db.get(b"gone").unwrap(), None);

    db.set(b"k", b"v3").unwrap();
    assert_eq!(db.get(b"k").unwrap(), Some(b"v3".to_vec()));
}

#[test]
fn sstables_and_wal_survive_reopen() {
    let dir = temp_dir("reopen");
    {
        let db = Db::open(&dir, small()).unwrap();
        for i in 0..1000 {
            db.set(format!("key{i:05}").as_bytes(), format!("v{i}").as_bytes())
                .unwrap();
        }
        db.delete(b"key00005").unwrap();
    }
    let db = Db::open(&dir, small()).unwrap();
    assert!(db.sstable_count() > 0);
    assert_eq!(db.get(b"key00999").unwrap(), Some(b"v999".to_vec()));
    assert_eq!(db.get(b"key00000").unwrap(), Some(b"v0".to_vec()));
    assert_eq!(db.get(b"key00005").unwrap(), None);
}

#[test]
fn leftover_tmp_file_is_removed() {
    let dir = temp_dir("tmp");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("000007.sst.tmp"), b"half written").unwrap();
    let db = Db::open(&dir, Options::default()).unwrap();
    assert!(!dir.join("000007.sst.tmp").exists());
    assert_eq!(db.sstable_count(), 0);
}

#[test]
fn concurrent_readers_during_flushes() {
    let dir = temp_dir("conc");
    let db = Arc::new(Db::open(&dir, small()).unwrap());
    for i in 0..200 {
        db.set(format!("fixed{i:03}").as_bytes(), b"stable")
            .unwrap();
    }
    let writer = {
        let db = Arc::clone(&db);
        thread::spawn(move || {
            for i in 0..3000 {
                db.set(format!("w{i:05}").as_bytes(), b"payload payload")
                    .unwrap();
            }
        })
    };
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let db = Arc::clone(&db);
            thread::spawn(move || {
                for round in 0..2000 {
                    let key = format!("fixed{:03}", round % 200);
                    assert_eq!(db.get(key.as_bytes()).unwrap(), Some(b"stable".to_vec()));
                }
            })
        })
        .collect();
    writer.join().unwrap();
    for r in readers {
        r.join().unwrap();
    }
    assert!(db.sstable_count() > 1);
}
