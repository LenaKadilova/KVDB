use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use kvdb::{Db, Options};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-compact-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn opts(trigger: usize) -> Options {
    Options {
        memtable_limit: 4 * 1024,
        sync_writes: false,
        block_size: 512,
        compaction_trigger: trigger,
    }
}

fn sst_files(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".sst"))
        .collect();
    v.sort();
    v
}

#[test]
fn compaction_keeps_table_count_low() {
    let dir = temp_dir("auto");
    let db = Db::open(&dir, opts(4)).unwrap();
    for i in 0..5000 {
        db.set(format!("key{i:05}").as_bytes(), b"some value")
            .unwrap();
    }
    assert!(db.sstable_count() < 4);
    assert_eq!(sst_files(&dir).len(), db.sstable_count());
    for i in (0..5000).step_by(41) {
        assert_eq!(
            db.get(format!("key{i:05}").as_bytes()).unwrap(),
            Some(b"some value".to_vec())
        );
    }
}

#[test]
fn manual_compaction_merges_versions() {
    let dir = temp_dir("manual");
    let db = Db::open(&dir, opts(usize::MAX)).unwrap();
    db.set(b"a", b"1").unwrap();
    db.set(b"b", b"1").unwrap();
    db.flush().unwrap();
    db.set(b"a", b"2").unwrap();
    db.delete(b"b").unwrap();
    db.set(b"c", b"2").unwrap();
    db.flush().unwrap();
    assert_eq!(db.sstable_count(), 2);

    db.compact().unwrap();
    assert_eq!(db.sstable_count(), 1);
    assert_eq!(sst_files(&dir).len(), 1);
    assert_eq!(db.get(b"a").unwrap(), Some(b"2".to_vec()));
    assert_eq!(db.get(b"b").unwrap(), None);
    assert_eq!(db.get(b"c").unwrap(), Some(b"2".to_vec()));
}

#[test]
fn deleted_keys_do_not_come_back_after_reopen() {
    let dir = temp_dir("resurrect");
    {
        let db = Db::open(&dir, opts(usize::MAX)).unwrap();
        db.set(b"k", b"v").unwrap();
        db.flush().unwrap();
        db.delete(b"k").unwrap();
        db.flush().unwrap();
        db.compact().unwrap();
        assert_eq!(db.sstable_count(), 0);
    }
    let db = Db::open(&dir, opts(usize::MAX)).unwrap();
    assert_eq!(db.get(b"k").unwrap(), None);
}

#[test]
fn unlisted_sstable_is_removed_on_open() {
    let dir = temp_dir("garbage");
    {
        let db = Db::open(&dir, opts(usize::MAX)).unwrap();
        db.set(b"k", b"v").unwrap();
        db.flush().unwrap();
    }
    // как будто компакция успела записать файл, но не обновила MANIFEST
    let live = sst_files(&dir);
    std::fs::copy(dir.join(&live[0]), dir.join("000099.sst")).unwrap();

    let db = Db::open(&dir, opts(usize::MAX)).unwrap();
    assert_eq!(sst_files(&dir), live);
    assert_eq!(db.get(b"k").unwrap(), Some(b"v".to_vec()));

    db.set(b"x", b"y").unwrap();
    db.flush().unwrap();
    assert!(sst_files(&dir)
        .iter()
        .all(|n| n.as_str() > "000099.sst" || live.contains(n)));
}

#[test]
fn readers_survive_compaction() {
    let dir = temp_dir("conc");
    let db = Arc::new(Db::open(&dir, opts(3)).unwrap());
    for i in 0..300 {
        db.set(format!("fixed{i:03}").as_bytes(), b"stable")
            .unwrap();
    }
    let writer = {
        let db = Arc::clone(&db);
        thread::spawn(move || {
            for i in 0..5000 {
                db.set(format!("w{i:05}").as_bytes(), b"payload payload")
                    .unwrap();
                if i % 3 == 0 {
                    db.delete(format!("w{:05}", i / 2).as_bytes()).unwrap();
                }
            }
        })
    };
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let db = Arc::clone(&db);
            thread::spawn(move || {
                for round in 0..3000 {
                    let key = format!("fixed{:03}", round % 300);
                    assert_eq!(db.get(key.as_bytes()).unwrap(), Some(b"stable".to_vec()));
                }
            })
        })
        .collect();
    writer.join().unwrap();
    for r in readers {
        r.join().unwrap();
    }
}
