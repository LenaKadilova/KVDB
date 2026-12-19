use std::io::{self, BufRead, IsTerminal, Write};
use std::process::ExitCode;

use kvdb::cli::{self, Command};
use kvdb::client::Client;
use kvdb::protocol::{Request, Response};

const USAGE: &str = "использование: kvdb-cli [--addr HOST:PORT] [КОМАНДА...]";

fn main() -> ExitCode {
    let mut addr = "127.0.0.1:7878".to_string();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--addr") {
        if args.len() < 2 {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
        addr = args[1].clone();
        args.drain(..2);
    }

    let mut client = match Client::connect(&addr) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("не удалось подключиться к {addr}: {e}");
            return ExitCode::FAILURE;
        }
    };

    if !args.is_empty() {
        return match run_line(&mut client, &args.join(" "), &mut false) {
            Ok(true) => ExitCode::SUCCESS,
            _ => ExitCode::FAILURE,
        };
    }

    let interactive = io::stdin().is_terminal();
    if interactive {
        println!("подключено к {addr}, HELP — список команд");
    }
    let mut in_tx = false;
    let mut stdin = io::stdin().lock();
    let mut buf = Vec::new();
    loop {
        if interactive {
            print!("{}", if in_tx { "kvdb(tx)> " } else { "kvdb> " });
            let _ = io::stdout().flush();
        }
        buf.clear();
        match stdin.read_until(b'\n', &mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) => {
                eprintln!("(error) не удалось прочитать ввод: {e}");
                return ExitCode::FAILURE;
            }
        }
        // остатки стёртых русских букв и т.п.
        let Ok(line) = std::str::from_utf8(&buf) else {
            println!(
                "(error) в строке есть некорректные символы (не UTF-8), введите команду заново"
            );
            continue;
        };
        match run_line(&mut client, line, &mut in_tx) {
            Ok(_) => {}
            Err(Exit) => break,
        }
    }
    ExitCode::SUCCESS
}

struct Exit;

// Ok(true) — команда выполнена успешно
fn run_line(client: &mut Client, line: &str, in_tx: &mut bool) -> Result<bool, Exit> {
    let cmd = match cli::parse(line) {
        Ok(Some(c)) => c,
        Ok(None) => return Ok(true),
        Err(msg) => {
            println!("(error) {msg}");
            return Ok(false);
        }
    };
    let req = match cmd {
        Command::Help => {
            println!("{}", cli::HELP);
            return Ok(true);
        }
        Command::Exit => return Err(Exit),
        Command::Request(r) => r,
    };

    let resp = match client.request(&req) {
        Ok(r) => r,
        Err(e) => {
            println!("(error) {e}");
            return Err(Exit);
        }
    };
    let ok = !matches!(resp, Response::Error { .. });
    match (&req, ok) {
        (Request::Begin, true) => *in_tx = true,
        (Request::Commit | Request::Rollback, _) => *in_tx = false,
        _ => {}
    }
    print_response(&resp);
    Ok(ok)
}

fn print_response(resp: &Response) {
    match resp {
        Response::Ok => println!("OK"),
        Response::Value(v) => match std::str::from_utf8(v) {
            Ok(s) => println!("\"{s}\""),
            Err(_) => println!("{v:02x?}"),
        },
        Response::NotFound => println!("(nil)"),
        Response::Error { code, message } => println!("(error) {code}: {message}"),
    }
}
