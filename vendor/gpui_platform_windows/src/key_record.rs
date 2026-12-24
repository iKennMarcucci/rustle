use std::cell::Cell;
use std::fmt::Display;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::LazyLock;
use std::sync::mpsc::{self, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

static RECORD: LazyLock<Option<Sender<String>>> = LazyLock::new(open);

thread_local! {
    pub static PUMP: Cell<&'static str> = const { Cell::new("foreign") };
    pub static DEPTH: Cell<u32> = const { Cell::new(0) };
}

fn open() -> Option<Sender<String>> {
    let path = std::env::var_os("RUSTLE_TRACE_KEYS")?;
    let mut file = OpenOptions::new()
        .append(true)
        .create(true)
        .open(path)
        .ok()?;
    let (sender, inbox) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in inbox {
            let _ = file.write_all(line.as_bytes());
        }
    });
    Some(sender)
}

pub fn on() -> bool {
    RECORD.is_some()
}

pub fn note(event: impl Display) {
    if let Some(record) = RECORD.as_ref() {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros();
        let _ = record.send(format!("{now} {event}\n"));
    }
}
