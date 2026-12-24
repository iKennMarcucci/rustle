use std::path::Path;
use std::time::{Duration, Instant};

use rustle_windows::shells;

use super::desktop::Desktop;
use super::live::Session;
use super::shells::greeting;
use crate::util::XResult;

const STARTS: usize = 2;
const LIMIT: Duration = Duration::from_secs(20);
const AREAS: [[i32; 4]; 4] = [
    [10, 10, 820, 560],
    [10, 10, 1000, 700],
    [10, 10, 700, 660],
    [10, 10, 900, 480],
];

/// Changes the size of the window from the moment it opens and types a command after every change, in every shell.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when a shell stops answering.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    for shell in shells() {
        let mut slowest = Duration::ZERO;
        for start in 0..STARTS {
            let session = Session::open(program, &shell.id, &desktop, folder)?;
            for (step, area) in AREAS.into_iter().enumerate() {
                session.window.place(area)?;
                let proof = session.app.root().join(format!("{start}-{step}.txt"));
                let asked = Instant::now();
                session
                    .prove(&after_resize(&greeting(&shell.id, &proof)), &proof, LIMIT)
                    .map_err(|error| {
                        let _ = session.picture(&format!("stuck-{}", shell.id));
                        format!(
                            "{} stopped in start {start}, size {step}: {error}",
                            shell.name
                        )
                    })?;
                slowest = slowest.max(asked.elapsed());
            }
            session.close()?;
        }
        println!(
            "resize: {} answered after {} sizes, in {} ms at most",
            shell.name,
            STARTS * AREAS.len(),
            slowest.as_millis()
        );
    }
    Ok(())
}

/// Puts a space before a line, because Git Bash itself may drop the first key after a change of size.
///
/// # Arguments
/// * `line` - The line.
///
/// # Returns
/// The line to type.
pub fn after_resize(line: &str) -> String {
    format!(" {line}")
}
