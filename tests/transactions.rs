use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use kvdb::{Db, Error, Options};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-txn-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn open(name: &str) -> Db {
    let opts = Options {
        sync_writes: false,
        ..Options::default()
    };
    Db::open(temp_dir(name), opts).unwrap()
}

#[test]
fn writes_are_invisible_until_commit() {
    let db = open("visibility");
    let mut tx = db.begin();
    tx.set(b"a", b"1").unwrap();
    tx.set(b"b", b"2").unwrap();
    assert_eq!(db.get(b"a").unwrap(), None);
    tx.commit(&db).unwrap();
    assert_eq!(db.get(b"a").unwrap(), Some(b"1".to_vec()));
    assert_eq!(db.get(b"b").unwrap(), Some(b"2".to_vec()));
}

#[test]
fn reads_own_writes() {
    let db = open("own");
    db.set(b"k", b"old").unwrap();
    let mut tx = db.begin();
    assert_eq!(tx.get(&db, b"k").unwrap(), Some(b"old".to_vec()));
    tx.set(b"k", b"new").unwrap();
    assert_eq!(tx.get(&db, b"k").unwrap(), Some(b"new".to_vec()));
    tx.delete(b"k").unwrap();
    assert_eq!(tx.get(&db, b"k").unwrap(), None);
    tx.commit(&db).unwrap();
    assert_eq!(db.get(b"k").unwrap(), None);
}

#[test]
fn rollback_discards_writes() {
    let db = open("rollback");
    let mut tx = db.begin();
    tx.set(b"k", b"v").unwrap();
    tx.rollback();
    assert_eq!(db.get(b"k").unwrap(), None);
    assert_eq!(db.active_transactions(), 0);
}

#[test]
fn conflict_when_read_key_changes() {
    let db = open("conflict");
    db.set(b"x", b"1").unwrap();
    let mut tx = db.begin();
    assert_eq!(tx.get(&db, b"x").unwrap(), Some(b"1".to_vec()));
    tx.set(b"y", b"derived from x=1").unwrap();

    db.set(b"x", b"2").unwrap();

    assert!(matches!(tx.commit(&db), Err(Error::Conflict(_))));
    assert_eq!(db.get(b"y").unwrap(), None);
    assert_eq!(db.active_transactions(), 0);
}

#[test]
fn reading_missing_key_is_also_protected() {
    let db = open("phantom");
    let mut tx = db.begin();
    assert_eq!(tx.get(&db, b"slot").unwrap(), None);
    tx.set(b"slot", b"mine").unwrap();
    db.set(b"slot", b"theirs").unwrap();
    assert!(matches!(tx.commit(&db), Err(Error::Conflict(_))));
    assert_eq!(db.get(b"slot").unwrap(), Some(b"theirs".to_vec()));
}

#[test]
fn lost_update_is_prevented() {
    let db = open("lost");
    db.set(b"balance", b"100").unwrap();
    let mut t1 = db.begin();
    let mut t2 = db.begin();
    t1.get(&db, b"balance").unwrap();
    t2.get(&db, b"balance").unwrap();
    t1.set(b"balance", b"150").unwrap();
    t2.set(b"balance", b"70").unwrap();
    t1.commit(&db).unwrap();
    assert!(matches!(t2.commit(&db), Err(Error::Conflict(_))));
    assert_eq!(db.get(b"balance").unwrap(), Some(b"150".to_vec()));
}

#[test]
fn disjoint_transactions_both_commit() {
    let db = open("disjoint");
    let mut t1 = db.begin();
    let mut t2 = db.begin();
    t1.get(&db, b"a").unwrap();
    t2.get(&db, b"b").unwrap();
    t1.set(b"a", b"1").unwrap();
    t2.set(b"b", b"2").unwrap();
    t1.commit(&db).unwrap();
    t2.commit(&db).unwrap();
}

#[test]
fn changes_before_begin_do_not_conflict() {
    let db = open("before");
    db.set(b"x", b"1").unwrap();
    let mut tx = db.begin();
    tx.get(&db, b"x").unwrap();
    tx.set(b"x", b"2").unwrap();
    tx.commit(&db).unwrap();
}

#[test]
fn dropped_transaction_is_rolled_back() {
    let db = open("drop");
    {
        let mut tx = db.begin();
        tx.set(b"k", b"v").unwrap();
        assert_eq!(db.active_transactions(), 1);
    }
    assert_eq!(db.active_transactions(), 0);
    assert_eq!(db.get(b"k").unwrap(), None);
}

#[test]
fn committed_batch_survives_reopen() {
    let dir = temp_dir("durable");
    {
        let db = Db::open(&dir, Options::default()).unwrap();
        let mut tx = db.begin();
        for i in 0..100 {
            tx.set(format!("k{i}").as_bytes(), b"v").unwrap();
        }
        tx.commit(&db).unwrap();
    }
    let db = Db::open(&dir, Options::default()).unwrap();
    for i in 0..100 {
        assert_eq!(
            db.get(format!("k{i}").as_bytes()).unwrap(),
            Some(b"v".to_vec())
        );
    }
}

#[test]
fn concurrent_increments_are_serializable() {
    let db = Arc::new(open("counter"));
    db.set(b"counter", b"0").unwrap();
    let threads = 8;
    let per_thread = 100;
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let db = Arc::clone(&db);
            thread::spawn(move || {
                let mut conflicts = 0;
                for _ in 0..per_thread {
                    loop {
                        let mut tx = db.begin();
                        let v: u64 = String::from_utf8(tx.get(&db, b"counter").unwrap().unwrap())
                            .unwrap()
                            .parse()
                            .unwrap();
                        tx.set(b"counter", (v + 1).to_string().as_bytes()).unwrap();
                        match tx.commit(&db) {
                            Ok(()) => break,
                            Err(Error::Conflict(_)) => conflicts += 1,
                            Err(e) => panic!("{e}"),
                        }
                    }
                }
                conflicts
            })
        })
        .collect();
    let conflicts: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
    let expected = (threads * per_thread).to_string();
    assert_eq!(db.get(b"counter").unwrap(), Some(expected.into_bytes()));
    assert_eq!(db.active_transactions(), 0);
    println!("conflicts retried: {conflicts}");
}
