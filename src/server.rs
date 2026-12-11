use std::io::{BufReader, BufWriter};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use crate::engine::Db;
use crate::error::{Error, Result};
use crate::protocol::{read_frame, write_frame, ErrorCode, Request, Response};
use crate::txn::Transaction;

pub struct Server {
    db: Arc<Db>,
    listener: TcpListener,
    active: Arc<AtomicUsize>,
}

impl Server {
    pub fn bind(addr: impl ToSocketAddrs, db: Arc<Db>) -> Result<Self> {
        Ok(Self {
            db,
            listener: TcpListener::bind(addr)?,
            active: Arc::new(AtomicUsize::new(0)),
        })
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.listener.local_addr()?)
    }

    // Поток на каждое соединение.
    pub fn run(self) -> Result<()> {
        for stream in self.listener.incoming() {
            let stream = match stream {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("accept failed: {e}");
                    continue;
                }
            };
            let db = Arc::clone(&self.db);
            let active = Arc::clone(&self.active);
            thread::spawn(move || {
                let peer = stream
                    .peer_addr()
                    .map_or_else(|_| "?".to_string(), |a| a.to_string());
                let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                eprintln!("[{peer}] connected ({n} active)");
                if let Err(e) = serve_connection(stream, db) {
                    eprintln!("[{peer}] {e}");
                }
                let n = active.fetch_sub(1, Ordering::SeqCst) - 1;
                eprintln!("[{peer}] disconnected ({n} active)");
            });
        }
        Ok(())
    }
}

fn serve_connection(stream: TcpStream, db: Arc<Db>) -> Result<()> {
    stream.set_nodelay(true)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = BufWriter::new(stream);
    let mut session = Session::new(db);

    while let Some(payload) = read_frame(&mut reader)? {
        let response = match Request::decode(&payload) {
            Ok(req) => session.handle(req),
            Err(e) => Response::error(ErrorCode::BadRequest, e.to_string()),
        };
        write_frame(&mut writer, &response.encode()?)?;
    }
    Ok(())
}

pub struct Session {
    db: Arc<Db>,
    tx: Option<Transaction>,
}

impl Session {
    pub fn new(db: Arc<Db>) -> Self {
        Self { db, tx: None }
    }

    pub fn in_transaction(&self) -> bool {
        self.tx.is_some()
    }

    pub fn handle(&mut self, req: Request) -> Response {
        let result = match req {
            Request::Get { key } => self.get(&key).map(|v| match v {
                Some(v) => Response::Value(v),
                None => Response::NotFound,
            }),
            Request::Set { key, value } => match &mut self.tx {
                Some(tx) => tx.set(&key, &value),
                None => self.db.set(&key, &value),
            }
            .map(|_| Response::Ok),
            Request::Delete { key } => match &mut self.tx {
                Some(tx) => tx.delete(&key),
                None => self.db.delete(&key),
            }
            .map(|_| Response::Ok),
            Request::Ping => Ok(Response::Ok),
            Request::Begin => Ok(if self.tx.is_some() {
                Response::error(
                    ErrorCode::AlreadyInTransaction,
                    "transaction already started",
                )
            } else {
                self.tx = Some(self.db.begin());
                Response::Ok
            }),
            Request::Commit => match self.tx.take() {
                Some(tx) => tx.commit(&self.db).map(|_| Response::Ok),
                None => Ok(no_transaction()),
            },
            Request::Rollback => Ok(match self.tx.take() {
                Some(tx) => {
                    tx.rollback();
                    Response::Ok
                }
                None => no_transaction(),
            }),
        };
        result.unwrap_or_else(error_response)
    }

    fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        match &mut self.tx {
            Some(tx) => tx.get(&self.db, key),
            None => self.db.get(key),
        }
    }
}

fn no_transaction() -> Response {
    Response::error(ErrorCode::NoTransaction, "no active transaction")
}

fn error_response(e: Error) -> Response {
    match e {
        Error::InvalidArgument(msg) => Response::error(ErrorCode::InvalidArgument, msg),
        Error::Conflict(msg) => Response::error(ErrorCode::Conflict, msg),
        other => Response::error(ErrorCode::Internal, other.to_string()),
    }
}
