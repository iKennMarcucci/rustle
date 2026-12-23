use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();

/// Names the log file kept beside the program.
///
/// # Returns
/// `rustle-check.log` in the program's folder.
pub fn path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|folder| folder.join("rustle-check.log")))
        .unwrap_or_else(|| PathBuf::from("rustle-check.log"))
}

/// Writes one line with the time since the program started.
///
/// # Arguments
/// * `line` - The text.
pub fn line(line: &str) {
    let elapsed = START.get_or_init(Instant::now).elapsed().as_millis();
    let text = format!("{elapsed:>7} ms  {line}\n");
    print!("{text}");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path()) {
        let _ = file.write_all(text.as_bytes());
    }
}
