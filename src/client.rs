use std::io::{BufReader, BufWriter};
use std::net::{TcpStream, ToSocketAddrs};

use crate::error::{Error, Result};
use crate::protocol::{read_frame, write_frame, Request, Response};

pub struct Client {
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
}

impl Client {
    pub fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        Ok(Self {
            reader: BufReader::new(stream.try_clone()?),
            writer: BufWriter::new(stream),
        })
    }

    pub fn request(&mut self, req: &Request) -> Result<Response> {
        write_frame(&mut self.writer, &req.encode()?)?;
        match read_frame(&mut self.reader)? {
            Some(payload) => Response::decode(&payload),
            None => Err(Error::Protocol("server closed the connection".into())),
        }
    }

    pub fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>> {
        match self.request(&Request::Get { key: key.to_vec() })? {
            Response::Value(v) => Ok(Some(v)),
            Response::NotFound => Ok(None),
            other => Err(unexpected(other)),
        }
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> Result<()> {
        self.expect_ok(&Request::Set {
            key: key.to_vec(),
            value: value.to_vec(),
        })
    }

    pub fn delete(&mut self, key: &[u8]) -> Result<()> {
        self.expect_ok(&Request::Delete { key: key.to_vec() })
    }

    pub fn begin(&mut self) -> Result<()> {
        self.expect_ok(&Request::Begin)
    }

    pub fn commit(&mut self) -> Result<()> {
        self.expect_ok(&Request::Commit)
    }

    pub fn rollback(&mut self) -> Result<()> {
        self.expect_ok(&Request::Rollback)
    }

    pub fn ping(&mut self) -> Result<()> {
        self.expect_ok(&Request::Ping)
    }

    fn expect_ok(&mut self, req: &Request) -> Result<()> {
        match self.request(req)? {
            Response::Ok => Ok(()),
            other => Err(unexpected(other)),
        }
    }
}

fn unexpected(resp: Response) -> Error {
    match resp {
        Response::Error { code, message } => Error::Server { code, message },
        other => Error::Protocol(format!("unexpected response {other:?}")),
    }
}
