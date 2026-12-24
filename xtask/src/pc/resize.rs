use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::Language;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_UP};

use super::blocks::{blocks, prompt_after, prompt_count};
use super::desktop::Desktop;
use super::hands::write;
use super::keyboard::stroke;
use super::live::Session;
use super::shells::greeting;
use crate::util::{XResult, io_context};

const STARTS: usize = 2;
const LIMIT: Duration = Duration::from_secs(20);
const ROUNDS: usize = 1_000;
const GAPS: usize = 40;
const GAP: Duration = Duration::from_micros(500);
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
                    .prove(&greeting(&shell.id, &proof), &proof, LIMIT)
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

/// Runs one line a thousand times, each time with Enter and a change of size at the same moment, the size a little before the key or a little after it.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `shell` - `pwsh`, `powershell` or `git-bash`.
///
/// # Errors
/// Returns an error when a line did not run once, or its block is not whole.
pub fn lines(program: &Path, folder: &Path, shell: &str) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = folder.join(format!("resize-lines-{shell}"));
    let mut session = Session::open(program, shell, &desktop, &folder)?;
    let proof = session.app.root().join("rounds.txt");
    let (first, line) = match shell {
        "git-bash" => (
            format!("n=0; out='{}'", proof.display()),
            "echo $n; echo $((n++)) >> \"$out\"",
        ),
        _ => (
            format!("$n = 0; $out = '{}'", proof.display()),
            "$n; Add-Content $out ($n++)",
        ),
    };
    prompt_after(&session, 0, "the first prompt")?;
    session.enter(&first)?;
    prompt_after(&session, 1, "setting the names")?;
    let begun = Instant::now();
    for round in 0..ROUNDS {
        let before = prompt_count(&session);
        match round {
            0 => write(line)?,
            _ => stroke(&[VK_UP])?,
        }
        let gap = GAP * (round / 2 % GAPS) as u32;
        let (key, size) = match round % 2 {
            0 => (gap, Duration::ZERO),
            _ => (Duration::ZERO, gap),
        };
        thread::scope(|scope| {
            let enter = scope.spawn(move || {
                thread::sleep(key);
                stroke(&[VK_RETURN])
            });
            thread::sleep(size);
            session.window.stretch(AREAS[round % AREAS.len()])?;
            enter.join().map_err(|_| "Enter was not sent")?
        })?;
        prompt_after(&session, before, &format!("round {round}"))?;
    }
    let took = begun.elapsed().as_secs();
    session.picture("ran")?;
    session.finish(Language::En)?;
    let ran = fs::read_to_string(&proof).map_err(io_context("read the rounds"))?;
    let numbers: Vec<String> = (0..ROUNDS).map(|round| round.to_string()).collect();
    if !ran.lines().eq(numbers.iter()) {
        return Err(format!("{ROUNDS} lines were sent and these ran: {ran}"));
    }
    let stored = blocks(session.app.root())?.blocks;
    let shown = stored[1..].iter().map(|block| {
        let lines: Vec<&str> = block.lines.iter().map(|line| line.text()).collect();
        lines.join("\n")
    });
    let wrong: Vec<String> = shown
        .zip(&numbers)
        .filter(|(shown, number)| shown != *number)
        .map(|(shown, number)| format!("round {number} shows {shown:?}"))
        .collect();
    if stored.len() != ROUNDS + 1 || !wrong.is_empty() {
        return Err(format!("{} blocks: {wrong:?}", stored.len()));
    }
    println!("resize-lines: {shell}: {ROUNDS} lines beside a change of size in {took} s, 0 lost");
    Ok(())
}
