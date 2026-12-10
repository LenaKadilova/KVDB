use crate::protocol::Request;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Request(Request),
    Help,
    Exit,
}

pub const HELP: &str = "\
Команды:
  GET <key>
  SET <key> <value>      значение — весь остаток строки, можно в кавычках
  DEL <key>
  BEGIN | COMMIT | ROLLBACK
  PING
  HELP
  EXIT";

pub fn parse(line: &str) -> Result<Option<Command>, String> {
    let line = line.trim();
    if line.is_empty() {
        return Ok(None);
    }
    let (cmd, rest) = split_word(line);
    let cmd = cmd.to_ascii_uppercase();
    let no_args = |c: Command| {
        if rest.is_empty() {
            Ok(Some(c))
        } else {
            Err(format!("{cmd} не принимает аргументов"))
        }
    };

    match cmd.as_str() {
        "GET" => Ok(Some(Command::Request(Request::Get {
            key: one_key(&cmd, rest)?,
        }))),
        "DEL" | "DELETE" => Ok(Some(Command::Request(Request::Delete {
            key: one_key(&cmd, rest)?,
        }))),
        "SET" => {
            let (key, value) = split_word(rest);
            if key.is_empty() {
                return Err("использование: SET <key> <value>".into());
            }
            Ok(Some(Command::Request(Request::Set {
                key: key.as_bytes().to_vec(),
                value: unquote(value).as_bytes().to_vec(),
            })))
        }
        "BEGIN" => no_args(Command::Request(Request::Begin)),
        "COMMIT" => no_args(Command::Request(Request::Commit)),
        "ROLLBACK" => no_args(Command::Request(Request::Rollback)),
        "PING" => no_args(Command::Request(Request::Ping)),
        "HELP" | "?" => no_args(Command::Help),
        "EXIT" | "QUIT" => no_args(Command::Exit),
        _ => Err(format!("неизвестная команда {cmd}, см. HELP")),
    }
}

fn split_word(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}

fn one_key(cmd: &str, rest: &str) -> Result<Vec<u8>, String> {
    let (key, extra) = split_word(rest);
    if key.is_empty() || !extra.is_empty() {
        return Err(format!("использование: {cmd} <key>"));
    }
    Ok(key.as_bytes().to_vec())
}

fn unquote(s: &str) -> &str {
    let s = s.trim_end();
    if s.len() >= 2 && s.starts_with('"') && s.ends_with('"') {
        &s[1..s.len() - 1]
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(line: &str) -> Request {
        match parse(line).unwrap().unwrap() {
            Command::Request(r) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn parses_commands() {
        assert_eq!(req("get a"), Request::Get { key: b"a".to_vec() });
        assert_eq!(
            req("  DEL  user:1 "),
            Request::Delete {
                key: b"user:1".to_vec()
            }
        );
        assert_eq!(req("begin"), Request::Begin);
        assert_eq!(parse("exit").unwrap(), Some(Command::Exit));
        assert_eq!(parse("   ").unwrap(), None);
    }

    #[test]
    fn set_takes_rest_of_line() {
        assert_eq!(
            req("SET greeting hello   world"),
            Request::Set {
                key: b"greeting".to_vec(),
                value: b"hello   world".to_vec()
            }
        );
        assert_eq!(
            req(r#"SET k "  spaced  ""#),
            Request::Set {
                key: b"k".to_vec(),
                value: b"  spaced  ".to_vec()
            }
        );
        assert_eq!(
            req("SET k"),
            Request::Set {
                key: b"k".to_vec(),
                value: Vec::new()
            }
        );
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse("GET").is_err());
        assert!(parse("GET a b").is_err());
        assert!(parse("SET").is_err());
        assert!(parse("COMMIT now").is_err());
        assert!(parse("FLY away").is_err());
    }
}
