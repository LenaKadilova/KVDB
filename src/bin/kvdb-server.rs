use std::process::ExitCode;
use std::sync::Arc;

use kvdb::server::Server;
use kvdb::{Db, Options};

const USAGE: &str = "использование: kvdb-server [--addr HOST:PORT] [--data DIR] [--no-sync]";

fn main() -> ExitCode {
    let mut addr = "127.0.0.1:7878".to_string();
    let mut data = "data".to_string();
    let mut options = Options::default();

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--addr" => match args.next() {
                Some(v) => addr = v,
                None => return usage(),
            },
            "--data" => match args.next() {
                Some(v) => data = v,
                None => return usage(),
            },
            "--no-sync" => options.sync_writes = false,
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => return usage(),
        }
    }

    let db = match Db::open(&data, options) {
        Ok(db) => Arc::new(db),
        Err(e) => {
            eprintln!("не удалось открыть базу в {data}: {e}");
            return ExitCode::FAILURE;
        }
    };
    let server = match Server::bind(&addr, db) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("не удалось открыть {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };
    match server.local_addr() {
        Ok(a) => eprintln!("kvdb: данные в {data}, слушаю {a}"),
        Err(e) => eprintln!("kvdb: {e}"),
    }
    if let Err(e) = server.run() {
        eprintln!("kvdb: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}
