use std::io::Read;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use crate::sys::{self, Hidden};

const POLL: Duration = Duration::from_millis(5);

pub struct Capture<'a> {
    pub argv: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a [(String, String)],
    pub clear_env: bool,
    pub timeout: Duration,
    pub limit: usize,
}

/// Runs a short command without a terminal and returns its output, killing its whole process tree at the deadline.
///
/// # Arguments
/// * `request` - The command line, folder, environment, deadline and output cap.
///
/// # Returns
/// The output of a successful run, or the first `limit` bytes of a longer one; `None` on failure or timeout.
pub fn capture(request: &Capture<'_>) -> Option<Vec<u8>> {
    let started = Instant::now();
    let Hidden {
        output,
        mut child,
        tree,
    } = sys::spawn_hidden(request).ok()?;
    let limit = u64::try_from(request.limit).unwrap_or(u64::MAX);
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = output.take(limit).read_to_end(&mut bytes).is_ok();
        sender.send(read.then_some(bytes)).ok();
    });
    let deadline = started + request.timeout;
    let success = loop {
        match child.try_wait() {
            Ok(Some(code)) => break code == 0,
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            _ => {
                tree.kill().ok();
                child.wait();
                break false;
            }
        }
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    let output = match receiver.recv_timeout(remaining) {
        Ok(output) => output,
        Err(_) => {
            tree.kill().ok();
            receiver.recv().ok().flatten()
        }
    }?;
    let full = u64::try_from(output.len()).is_ok_and(|length| length >= limit);
    (success || full).then_some(output)
}
