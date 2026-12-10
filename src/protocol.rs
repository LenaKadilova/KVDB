// Описание формата: docs/PROTOCOL.md

use std::io::{ErrorKind, Read, Write};

use crate::codec::Cursor;
use crate::error::{Error, Result};

pub const MAX_FRAME_LEN: usize = 32 * 1024 * 1024;

const OP_GET: u8 = 1;
const OP_SET: u8 = 2;
const OP_DELETE: u8 = 3;
const OP_BEGIN: u8 = 4;
const OP_COMMIT: u8 = 5;
const OP_ROLLBACK: u8 = 6;
const OP_PING: u8 = 7;

const ST_OK: u8 = 0;
const ST_VALUE: u8 = 1;
const ST_NOT_FOUND: u8 = 2;
const ST_ERROR: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Get { key: Vec<u8> },
    Set { key: Vec<u8>, value: Vec<u8> },
    Delete { key: Vec<u8> },
    Begin,
    Commit,
    Rollback,
    Ping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ErrorCode {
    BadRequest = 1,
    InvalidArgument = 2,
    Conflict = 3,
    NoTransaction = 4,
    AlreadyInTransaction = 5,
    Internal = 6,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Ok,
    Value(Vec<u8>),
    NotFound,
    Error { code: ErrorCode, message: String },
}

impl Request {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        match self {
            Request::Get { key } => {
                buf.push(OP_GET);
                put_key(&mut buf, key)?;
            }
            Request::Set { key, value } => {
                buf.push(OP_SET);
                put_key(&mut buf, key)?;
                put_bytes(&mut buf, value)?;
            }
            Request::Delete { key } => {
                buf.push(OP_DELETE);
                put_key(&mut buf, key)?;
            }
            Request::Begin => buf.push(OP_BEGIN),
            Request::Commit => buf.push(OP_COMMIT),
            Request::Rollback => buf.push(OP_ROLLBACK),
            Request::Ping => buf.push(OP_PING),
        }
        Ok(buf)
    }

    pub fn decode(payload: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(payload);
        let op = c.u8().map_err(proto)?;
        let req = match op {
            OP_GET => Request::Get {
                key: get_key(&mut c)?,
            },
            OP_SET => Request::Set {
                key: get_key(&mut c)?,
                value: get_bytes(&mut c)?,
            },
            OP_DELETE => Request::Delete {
                key: get_key(&mut c)?,
            },
            OP_BEGIN => Request::Begin,
            OP_COMMIT => Request::Commit,
            OP_ROLLBACK => Request::Rollback,
            OP_PING => Request::Ping,
            other => return Err(Error::Protocol(format!("unknown opcode {other}"))),
        };
        expect_end(&c)?;
        Ok(req)
    }
}

impl Response {
    pub fn error(code: ErrorCode, message: impl Into<String>) -> Self {
        Response::Error {
            code,
            message: message.into(),
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut buf = Vec::new();
        match self {
            Response::Ok => buf.push(ST_OK),
            Response::Value(v) => {
                buf.push(ST_VALUE);
                put_bytes(&mut buf, v)?;
            }
            Response::NotFound => buf.push(ST_NOT_FOUND),
            Response::Error { code, message } => {
                buf.push(ST_ERROR);
                buf.push(*code as u8);
                put_bytes(&mut buf, message.as_bytes())?;
            }
        }
        Ok(buf)
    }

    pub fn decode(payload: &[u8]) -> Result<Self> {
        let mut c = Cursor::new(payload);
        let status = c.u8().map_err(proto)?;
        let resp = match status {
            ST_OK => Response::Ok,
            ST_VALUE => Response::Value(get_bytes(&mut c)?),
            ST_NOT_FOUND => Response::NotFound,
            ST_ERROR => {
                let code = ErrorCode::from_u8(c.u8().map_err(proto)?)?;
                let message = String::from_utf8(get_bytes(&mut c)?)
                    .map_err(|_| Error::Protocol("error message is not utf-8".into()))?;
                Response::Error { code, message }
            }
            other => return Err(Error::Protocol(format!("unknown status {other}"))),
        };
        expect_end(&c)?;
        Ok(resp)
    }
}

impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            ErrorCode::BadRequest => "BAD_REQUEST",
            ErrorCode::InvalidArgument => "INVALID_ARGUMENT",
            ErrorCode::Conflict => "CONFLICT",
            ErrorCode::NoTransaction => "NO_TRANSACTION",
            ErrorCode::AlreadyInTransaction => "ALREADY_IN_TRANSACTION",
            ErrorCode::Internal => "INTERNAL",
        };
        f.write_str(name)
    }
}

impl ErrorCode {
    fn from_u8(v: u8) -> Result<Self> {
        Ok(match v {
            1 => ErrorCode::BadRequest,
            2 => ErrorCode::InvalidArgument,
            3 => ErrorCode::Conflict,
            4 => ErrorCode::NoTransaction,
            5 => ErrorCode::AlreadyInTransaction,
            6 => ErrorCode::Internal,
            other => return Err(Error::Protocol(format!("unknown error code {other}"))),
        })
    }
}

// Кадр: [len: u32][payload]
pub fn write_frame(w: &mut impl Write, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_FRAME_LEN {
        return Err(Error::Protocol(format!(
            "frame is too large: {}",
            payload.len()
        )));
    }
    w.write_all(&(payload.len() as u32).to_le_bytes())?;
    w.write_all(payload)?;
    w.flush()?;
    Ok(())
}

// None — собеседник закрыл соединение между кадрами.
pub fn read_frame(r: &mut impl Read) -> Result<Option<Vec<u8>>> {
    let mut len_buf = [0u8; 4];
    let mut got = 0;
    while got < 4 {
        match r.read(&mut len_buf[got..]) {
            Ok(0) if got == 0 => return Ok(None),
            Ok(0) => {
                return Err(Error::Protocol(
                    "connection closed inside frame header".into(),
                ))
            }
            Ok(n) => got += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e.into()),
        }
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_LEN {
        return Err(Error::Protocol(format!("frame is too large: {len}")));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload).map_err(|e| {
        if e.kind() == ErrorKind::UnexpectedEof {
            Error::Protocol("connection closed inside frame".into())
        } else {
            e.into()
        }
    })?;
    Ok(Some(payload))
}

fn put_key(buf: &mut Vec<u8>, key: &[u8]) -> Result<()> {
    let len = u16::try_from(key.len())
        .map_err(|_| Error::InvalidArgument(format!("key is too long: {}", key.len())))?;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(key);
    Ok(())
}

fn put_bytes(buf: &mut Vec<u8>, data: &[u8]) -> Result<()> {
    let len = u32::try_from(data.len())
        .map_err(|_| Error::InvalidArgument(format!("value is too long: {}", data.len())))?;
    buf.extend_from_slice(&len.to_le_bytes());
    buf.extend_from_slice(data);
    Ok(())
}

fn get_key(c: &mut Cursor) -> Result<Vec<u8>> {
    let len = c.u16().map_err(proto)? as usize;
    Ok(c.take(len).map_err(proto)?.to_vec())
}

fn get_bytes(c: &mut Cursor) -> Result<Vec<u8>> {
    let len = c.u32().map_err(proto)? as usize;
    Ok(c.take(len).map_err(proto)?.to_vec())
}

fn expect_end(c: &Cursor) -> Result<()> {
    if c.is_empty() {
        Ok(())
    } else {
        Err(Error::Protocol("trailing bytes in message".into()))
    }
}

fn proto(_: Error) -> Error {
    Error::Protocol("message is truncated".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_requests() -> Vec<Request> {
        vec![
            Request::Get { key: b"k".to_vec() },
            Request::Set {
                key: b"key".to_vec(),
                value: b"value".to_vec(),
            },
            Request::Set {
                key: b"empty".to_vec(),
                value: Vec::new(),
            },
            Request::Delete { key: b"k".to_vec() },
            Request::Begin,
            Request::Commit,
            Request::Rollback,
            Request::Ping,
        ]
    }

    fn all_responses() -> Vec<Response> {
        vec![
            Response::Ok,
            Response::Value(b"v".to_vec()),
            Response::Value(Vec::new()),
            Response::NotFound,
            Response::error(ErrorCode::Conflict, "key was changed"),
            Response::error(ErrorCode::Internal, "ошибка"),
        ]
    }

    #[test]
    fn request_roundtrip() {
        for r in all_requests() {
            assert_eq!(Request::decode(&r.encode().unwrap()).unwrap(), r);
        }
    }

    #[test]
    fn response_roundtrip() {
        for r in all_responses() {
            assert_eq!(Response::decode(&r.encode().unwrap()).unwrap(), r);
        }
    }

    #[test]
    fn truncated_messages_are_rejected() {
        for r in all_requests() {
            let bytes = r.encode().unwrap();
            for cut in 0..bytes.len() {
                assert!(
                    Request::decode(&bytes[..cut]).is_err(),
                    "{r:?} cut at {cut}"
                );
            }
        }
        for r in all_responses() {
            let bytes = r.encode().unwrap();
            for cut in 0..bytes.len() {
                assert!(
                    Response::decode(&bytes[..cut]).is_err(),
                    "{r:?} cut at {cut}"
                );
            }
        }
    }

    #[test]
    fn garbage_is_rejected() {
        assert!(matches!(Request::decode(&[99]), Err(Error::Protocol(_))));
        assert!(matches!(Response::decode(&[99]), Err(Error::Protocol(_))));
        assert!(matches!(
            Response::decode(&[ST_ERROR, 200, 0, 0, 0, 0]),
            Err(Error::Protocol(_))
        ));
        let mut ping = Request::Ping.encode().unwrap();
        ping.push(0);
        assert!(matches!(Request::decode(&ping), Err(Error::Protocol(_))));
    }

    #[test]
    fn too_long_key_cannot_be_encoded() {
        let r = Request::Get {
            key: vec![0; 70_000],
        };
        assert!(matches!(r.encode(), Err(Error::InvalidArgument(_))));
    }

    #[test]
    fn frames_roundtrip() {
        let mut wire = Vec::new();
        write_frame(&mut wire, b"first").unwrap();
        write_frame(&mut wire, b"").unwrap();
        write_frame(&mut wire, b"third").unwrap();
        let mut r = wire.as_slice();
        assert_eq!(read_frame(&mut r).unwrap(), Some(b"first".to_vec()));
        assert_eq!(read_frame(&mut r).unwrap(), Some(Vec::new()));
        assert_eq!(read_frame(&mut r).unwrap(), Some(b"third".to_vec()));
        assert_eq!(read_frame(&mut r).unwrap(), None);
    }

    #[test]
    fn broken_frames() {
        let mut wire = Vec::new();
        write_frame(&mut wire, b"hello").unwrap();
        for cut in 1..wire.len() {
            let mut r = &wire[..cut];
            assert!(
                matches!(read_frame(&mut r), Err(Error::Protocol(_))),
                "cut at {cut}"
            );
        }
        let huge = (MAX_FRAME_LEN as u32 + 1).to_le_bytes();
        assert!(matches!(
            read_frame(&mut huge.as_slice()),
            Err(Error::Protocol(_))
        ));
    }
}
