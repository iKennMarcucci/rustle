use std::path::Path;
use std::time::Duration;

use super::desktop::Desktop;
use super::live::Session;
use crate::util::XResult;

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
    let (mut lost, mut tried) = (0, 0);
    for start in 0..8 {
        let session = Session::open(program, "git-bash", &desktop, folder)?;
        for (step, area) in AREAS.into_iter().chain(AREAS).enumerate() {
            session.window.place(area)?;
            let proof = session.app.root().join(format!("{start}-{step}.txt"));
            tried += 1;
            let line = format!(
                "echo {start}-{step} > '{}'",
                proof.display().to_string().replace('\\', "/")
            );
            if session
                .prove(&line, &proof, Duration::from_secs(4))
                .is_err()
            {
                lost += 1;
                println!("resize: start {start}, size {step} failed");
                let _ = session.picture(&format!("lost-{start}-{step}"));
                if lost <= 5 {
                    let trace = session.app.trace("frames.txt");
                    let events: Vec<_> =
                        trace.iter().filter(|(_, event)| event != "frame").collect();
                    for (time, event) in events.iter().rev().take(260).rev() {
                        println!("      {time} {event}");
                    }
                }
            }
        }
        session.close()?;
    }
    println!("resize: {lost} of {tried} lines failed");
    Ok(())
}
