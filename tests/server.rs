use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;

use kvdb::client::Client;
use kvdb::protocol::{read_frame, write_frame, ErrorCode, Request, Response};
use kvdb::server::Server;
use kvdb::{Db, Error, Options};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-server-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn start(name: &str) -> SocketAddr {
    let opts = Options {
        sync_writes: false,
        ..Options::default()
    };
    let db = Arc::new(Db::open(temp_dir(name), opts).unwrap());
    let server = Server::bind("127.0.0.1:0", db).unwrap();
    let addr = server.local_addr().unwrap();
    thread::spawn(move || server.run().unwrap());
    addr
}

#[test]
fn basic_commands() {
    let addr = start("basic");
    let mut c = Client::connect(addr).unwrap();
    c.ping().unwrap();
    assert_eq!(c.get(b"k").unwrap(), None);
    c.set(b"k", b"v").unwrap();
    assert_eq!(c.get(b"k").unwrap(), Some(b"v".to_vec()));
    c.delete(b"k").unwrap();
    assert_eq!(c.get(b"k").unwrap(), None);
}

#[test]
fn clients_see_each_other() {
    let addr = start("shared");
    let mut a = Client::connect(addr).unwrap();
    let mut b = Client::connect(addr).unwrap();
    a.set(b"x", b"from a").unwrap();
    assert_eq!(b.get(b"x").unwrap(), Some(b"from a".to_vec()));
}

#[test]
fn invalid_argument_is_reported() {
    let addr = start("invalid");
    let mut c = Client::connect(addr).unwrap();
    match c.set(b"", b"v") {
        Err(Error::Server { code, .. }) => assert_eq!(code, ErrorCode::InvalidArgument),
        other => panic!("{other:?}"),
    }
    c.ping().unwrap();
}

#[test]
fn bad_request_keeps_connection_alive() {
    let addr = start("bad");
    let mut s = TcpStream::connect(addr).unwrap();
    write_frame(&mut s, &[42, 1, 2, 3]).unwrap();
    let resp = Response::decode(&read_frame(&mut s).unwrap().unwrap()).unwrap();
    assert!(matches!(
        resp,
        Response::Error {
            code: ErrorCode::BadRequest,
            ..
        }
    ));

    write_frame(&mut s, &Request::Ping.encode().unwrap()).unwrap();
    let resp = Response::decode(&read_frame(&mut s).unwrap().unwrap()).unwrap();
    assert_eq!(resp, Response::Ok);
}

#[test]
fn oversized_frame_closes_connection() {
    let addr = start("huge");
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(&u32::MAX.to_le_bytes()).unwrap();
    let mut buf = [0u8; 1];
    assert_eq!(s.read(&mut buf).unwrap_or(0), 0);
    Client::connect(addr).unwrap().ping().unwrap();
}

#[test]
fn many_parallel_clients() {
    let addr = start("parallel");
    let handles: Vec<_> = (0..16)
        .map(|t| {
            thread::spawn(move || {
                let mut c = Client::connect(addr).unwrap();
                for i in 0..200 {
                    let key = format!("c{t}:k{i}");
                    c.set(key.as_bytes(), i.to_string().as_bytes()).unwrap();
                    assert_eq!(
                        c.get(key.as_bytes()).unwrap(),
                        Some(i.to_string().into_bytes())
                    );
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let mut c = Client::connect(addr).unwrap();
    for t in 0..16 {
        assert_eq!(
            c.get(format!("c{t}:k199").as_bytes()).unwrap(),
            Some(b"199".to_vec())
        );
    }
}

#[test]
fn transactions_over_network() {
    let addr = start("txn");
    let mut a = Client::connect(addr).unwrap();
    let mut b = Client::connect(addr).unwrap();

    a.begin().unwrap();
    a.set(b"acc:1", b"50").unwrap();
    a.set(b"acc:2", b"150").unwrap();
    assert_eq!(a.get(b"acc:1").unwrap(), Some(b"50".to_vec()));
    assert_eq!(b.get(b"acc:1").unwrap(), None);
    a.commit().unwrap();
    assert_eq!(b.get(b"acc:2").unwrap(), Some(b"150".to_vec()));

    a.begin().unwrap();
    a.set(b"tmp", b"x").unwrap();
    a.rollback().unwrap();
    assert_eq!(b.get(b"tmp").unwrap(), None);
}

#[test]
fn transaction_errors_over_network() {
    let addr = start("txnerr");
    let mut a = Client::connect(addr).unwrap();
    let mut b = Client::connect(addr).unwrap();

    let code = |r: kvdb::Result<()>| match r {
        Err(Error::Server { code, .. }) => code,
        other => panic!("{other:?}"),
    };
    assert_eq!(code(a.commit()), ErrorCode::NoTransaction);
    assert_eq!(code(a.rollback()), ErrorCode::NoTransaction);
    a.begin().unwrap();
    assert_eq!(code(a.begin()), ErrorCode::AlreadyInTransaction);

    a.get(b"x").unwrap();
    a.set(b"x", b"from a").unwrap();
    b.set(b"x", b"from b").unwrap();
    assert_eq!(code(a.commit()), ErrorCode::Conflict);
    assert_eq!(a.get(b"x").unwrap(), Some(b"from b".to_vec()));
    assert_eq!(code(a.commit()), ErrorCode::NoTransaction);
}

#[test]
fn disconnect_rolls_back() {
    let addr = start("disconnect");
    {
        let mut a = Client::connect(addr).unwrap();
        a.begin().unwrap();
        a.set(b"k", b"uncommitted").unwrap();
    }
    let mut b = Client::connect(addr).unwrap();
    assert_eq!(b.get(b"k").unwrap(), None);
}
