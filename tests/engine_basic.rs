use std::sync::Arc;
use std::thread;

use kvdb::{Db, Error, Options};

fn temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-test-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

#[test]
fn set_get_delete() {
    let db = Db::open(temp_dir("sgd"), Options::default()).unwrap();
    assert_eq!(db.get(b"user:1").unwrap(), None);

    db.set(b"user:1", b"Alice").unwrap();
    assert_eq!(db.get(b"user:1").unwrap(), Some(b"Alice".to_vec()));

    db.set(b"user:1", b"Bob").unwrap();
    assert_eq!(db.get(b"user:1").unwrap(), Some(b"Bob".to_vec()));

    db.delete(b"user:1").unwrap();
    assert_eq!(db.get(b"user:1").unwrap(), None);
}

#[test]
fn empty_value_is_allowed() {
    let db = Db::open(temp_dir("empty"), Options::default()).unwrap();
    db.set(b"k", b"").unwrap();
    assert_eq!(db.get(b"k").unwrap(), Some(Vec::new()));
}

#[test]
fn rejects_empty_key() {
    let db = Db::open(temp_dir("badkey"), Options::default()).unwrap();
    assert!(matches!(db.set(b"", b"v"), Err(Error::InvalidArgument(_))));
    assert!(matches!(db.get(b""), Err(Error::InvalidArgument(_))));
}

#[test]
fn concurrent_writers() {
    let db = Arc::new(Db::open(temp_dir("conc"), Options::default()).unwrap());
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let db = Arc::clone(&db);
            thread::spawn(move || {
                for i in 0..1000 {
                    let key = format!("t{t}:k{i}");
                    db.set(key.as_bytes(), i.to_string().as_bytes()).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    for t in 0..8 {
        for i in (0..1000).step_by(97) {
            let key = format!("t{t}:k{i}");
            assert_eq!(
                db.get(key.as_bytes()).unwrap(),
                Some(i.to_string().into_bytes())
            );
        }
    }
}
