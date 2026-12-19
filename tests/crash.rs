// Настоящий процесс сервера убивается через SIGKILL посреди нагрузки,
// затем запускается заново на тех же данных.

use std::net::{SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use kvdb::client::Client;
use kvdb::Error;

const ACCOUNTS: u32 = 10;
const INITIAL: i64 = 1000;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kvdb-crash-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn free_addr() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
}

// Убивает процесс сервера при выходе из области видимости, даже если тест упал.
struct ServerProcess(Child);

impl Drop for ServerProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_server(addr: SocketAddr, data: &Path) -> ServerProcess {
    let child = Command::new(env!("CARGO_BIN_EXE_kvdb-server"))
        .args(["--addr", &addr.to_string(), "--data"])
        .arg(data)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let server = ServerProcess(child);
    let deadline = Instant::now() + Duration::from_secs(10);
    while Client::connect(addr).is_err() {
        assert!(Instant::now() < deadline, "server did not start");
        thread::sleep(Duration::from_millis(20));
    }
    server
}

// Child::kill в Unix посылает SIGKILL: процесс не успевает ничего дописать.
fn kill(server: ServerProcess) {
    drop(server);
}

fn try_read(c: &mut Client, key: &str) -> kvdb::Result<i64> {
    match c.get(key.as_bytes())? {
        Some(raw) => Ok(String::from_utf8(raw).unwrap().parse().unwrap()),
        None => Err(kvdb::Error::Protocol(format!("account {key} is missing"))),
    }
}

// Ждём, пока нагрузка наберёт `target` операций: от скорости диска тест не зависит.
fn wait_for(counter: impl Fn() -> usize, target: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while counter() < target {
        assert!(
            Instant::now() < deadline,
            "only {} of {target} operations in 60s",
            counter()
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn read_i64(c: &mut Client, key: &str) -> i64 {
    try_read(c, key).unwrap()
}

#[test]
fn acknowledged_writes_survive_sigkill() {
    let data = temp_dir("acked");
    let addr = free_addr();
    let server = spawn_server(addr, &data);

    let acked = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let writers: Vec<_> = (0..4)
        .map(|t| {
            let acked = Arc::clone(&acked);
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let mut c = Client::connect(addr).unwrap();
                let mut i = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    let key = format!("w{t}:{i:06}");
                    // после SIGKILL запросы начнут падать — это ожидаемо
                    if c.set(key.as_bytes(), key.as_bytes()).is_err() {
                        break;
                    }
                    acked.lock().unwrap().push(key);
                    i += 1;
                }
            })
        })
        .collect();

    wait_for(|| acked.lock().unwrap().len(), 500);
    kill(server);
    stop.store(true, Ordering::Relaxed);
    for w in writers {
        w.join().unwrap();
    }

    let acked = acked.lock().unwrap().clone();

    let server = spawn_server(addr, &data);
    let mut c = Client::connect(addr).unwrap();
    for key in &acked {
        assert_eq!(
            c.get(key.as_bytes()).unwrap(),
            Some(key.as_bytes().to_vec()),
            "lost acknowledged write {key}"
        );
    }
    kill(server);
}

#[test]
fn transfers_stay_atomic_across_sigkill() {
    let data = temp_dir("transfers");
    let addr = free_addr();
    let server = spawn_server(addr, &data);

    let mut c = Client::connect(addr).unwrap();
    c.begin().unwrap();
    for a in 0..ACCOUNTS {
        c.set(
            format!("acc:{a}").as_bytes(),
            INITIAL.to_string().as_bytes(),
        )
        .unwrap();
    }
    c.commit().unwrap();

    let stop = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicUsize::new(0));
    let workers: Vec<_> = (0..4)
        .map(|t| {
            let stop = Arc::clone(&stop);
            let done = Arc::clone(&done);
            thread::spawn(move || {
                let mut c = Client::connect(addr).unwrap();
                let mut n = t as u32;
                while !stop.load(Ordering::Relaxed) {
                    n = n.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    let from = format!("acc:{}", n % ACCOUNTS);
                    let to = format!("acc:{}", (n / 7 + 1) % ACCOUNTS);
                    if from == to {
                        continue;
                    }
                    if transfer(&mut c, &from, &to, 1 + (n % 50) as i64).is_err() {
                        break;
                    }
                    done.fetch_add(1, Ordering::Relaxed);
                }
            })
        })
        .collect();

    wait_for(|| done.load(Ordering::Relaxed), 200);
    kill(server);
    stop.store(true, Ordering::Relaxed);
    for w in workers {
        w.join().unwrap();
    }

    let server = spawn_server(addr, &data);
    let mut c = Client::connect(addr).unwrap();
    let total: i64 = (0..ACCOUNTS)
        .map(|a| read_i64(&mut c, &format!("acc:{a}")))
        .sum();
    assert_eq!(total, INITIAL * ACCOUNTS as i64);
    kill(server);
}

// Ok(()) — перевод выполнен или откатился из-за конфликта; Err — связь потеряна.
fn transfer(c: &mut Client, from: &str, to: &str, amount: i64) -> kvdb::Result<()> {
    c.begin()?;
    let a = try_read(c, from)?;
    let b = try_read(c, to)?;
    c.set(from.as_bytes(), (a - amount).to_string().as_bytes())?;
    c.set(to.as_bytes(), (b + amount).to_string().as_bytes())?;
    match c.commit() {
        Ok(()) | Err(Error::Server { .. }) => Ok(()),
        Err(e) => Err(e),
    }
}
