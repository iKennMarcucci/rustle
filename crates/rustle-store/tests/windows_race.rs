#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use support::{Root, fill};

use rustle_store::SqliteStore;

const MODE: &str = "RUSTLE_RACE_MODE";
const FOLDER: &str = "RUSTLE_RACE_FOLDER";
const PAUSE: &str = "RUSTLE_RACE_PAUSE";
const ROUNDS: u64 = 150;

fn lock_of(root: &Path) -> File {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join("rustle.lock"))
        .unwrap()
}

fn old_copy(mode: &str) {
    let root = PathBuf::from(std::env::var_os(FOLDER).unwrap());
    let pause: u64 = std::env::var(PAUSE).unwrap().parse().unwrap();
    fs::create_dir_all(&root).unwrap();
    let lock = lock_of(&root);
    lock.lock().unwrap();
    let (ready, is_ready) = mpsc::channel();
    let (close, asked) = mpsc::channel::<()>();
    let (closed, is_closed) = mpsc::channel();
    let store = root.clone();
    thread::spawn(move || {
        let mut store = SqliteStore::open(&store).unwrap();
        fill(&mut store, 1, 40);
        ready.send(()).unwrap();
        if asked.recv().is_ok() {
            drop(store);
            closed.send(()).unwrap();
        }
        thread::sleep(Duration::from_secs(60));
    });
    is_ready.recv().unwrap();
    fs::write(root.join("ready"), "x").unwrap();
    while !root.join("go").exists() {
        thread::sleep(Duration::from_millis(1));
    }
    match mode {
        "closed" => {
            close.send(()).unwrap();
            is_closed.recv().unwrap();
        }
        "closing" => {
            close.send(()).unwrap();
            thread::sleep(Duration::from_micros(pause));
        }
        _ => {}
    }
    drop(lock);
    std::process::exit(0);
}

fn round(mode: &str, number: u64, seen: &mut BTreeMap<String, usize>) {
    let root = Root::new();
    let pause = number.wrapping_mul(7919) % 12_000;
    let mut old = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "race", "--nocapture"])
        .env(MODE, mode)
        .env(FOLDER, &root.0)
        .env(PAUSE, pause.to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    while !root.0.join("ready").exists() {
        thread::sleep(Duration::from_millis(1));
    }
    let lock = lock_of(&root.0);
    fs::write(root.0.join("go"), "x").unwrap();
    while lock.try_lock().is_err() {
        thread::sleep(Duration::from_micros(200));
    }
    thread::sleep(Duration::from_millis(
        [0, 0, 1, 3, 10, 30][number as usize % 6],
    ));
    let begun = Instant::now();
    let opened = SqliteStore::open(&root.0);
    let took = begun.elapsed().as_millis();
    let outcome = match opened {
        Ok(_) if took > 500 => "opened after more than 500 ms".to_string(),
        Ok(_) => "opened".to_string(),
        Err(error) => {
            let gone = old.try_wait().unwrap().is_some();
            let files = ["", "-wal", "-shm"].map(|end| {
                fs::metadata(root.0.join(format!("index.sqlite{end}")))
                    .map_or_else(|error| error.to_string(), |file| file.len().to_string())
            });
            let again = Instant::now();
            while SqliteStore::open(&root.0).is_err() && again.elapsed().as_secs() < 10 {
                thread::sleep(Duration::from_millis(5));
            }
            println!(
                "race: {mode} {number}: {error:?} after {took} ms, old copy gone {gone}, {files:?}, opens {} ms later",
                again.elapsed().as_millis()
            );
            format!("{error:?}")
        }
    };
    *seen.entry(outcome).or_default() += 1;
    old.wait().unwrap();
}

#[test]
fn race() {
    if let Ok(mode) = std::env::var(MODE) {
        old_copy(&mode);
        return;
    }
    for busy in [false, true] {
        let stop = Arc::new(AtomicBool::new(false));
        let load = busy.then(|| {
            let stop = Arc::clone(&stop);
            thread::spawn(move || {
                let path = std::env::temp_dir().join("rustle-race-load");
                let chunk = vec![7u8; 16 * 1024 * 1024];
                while !stop.load(Ordering::Relaxed) {
                    let mut file = File::create(&path).unwrap();
                    for _ in 0..16 {
                        file.write_all(&chunk).unwrap();
                    }
                    file.sync_all().unwrap();
                }
                fs::remove_file(&path).unwrap();
            })
        });
        for mode in ["open", "closed", "closing"] {
            let mut seen = BTreeMap::new();
            for number in 0..ROUNDS {
                round(mode, number, &mut seen);
            }
            println!("race: disk busy {busy}, {mode}: {seen:?}");
        }
        stop.store(true, Ordering::Relaxed);
        if let Some(load) = load {
            load.join().unwrap();
        }
    }
}
