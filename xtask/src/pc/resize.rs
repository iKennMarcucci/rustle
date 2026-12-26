use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::Language;
use rustle_core::metrics::size::{SIDEBAR_DEFAULT, TITLEBAR};
use rustle_core::metrics::spacing::S12;
use rustle_windows::shells;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL, VK_RETURN, VK_UP};

use super::blocks::{blocks, prompt_after, prompt_count};
use super::desktop::Desktop;
use super::hands::{drag, scale, write};
use super::keyboard::{clipboard, stroke};
use super::live::Session;
use super::shells::greet;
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
const PAUSE: Duration = Duration::from_secs(1);
const ASKED: Duration = Duration::from_secs(5);
const PLAIN: &str =
    "[general]\nlanguage = \"en\"\n\n[shell]\ndefault = \"cmd\"\nclassic = [\"cmd\"]\n";
const LONG_NAME: &str = "a folder with a name as long as people give to some of them";
const QUESTION: &str = "Does this answer stay behind its question when the window gets narrower>";
const TYPED: [([i32; 4], &str); 4] = [
    ([10, 10, 700, 700], "echo one"),
    ([10, 10, 700, 480], " two"),
    ([10, 10, 1000, 480], " three"),
    ([10, 10, 820, 640], " four"),
];

struct Reader {
    name: &'static str,
    asks: String,
    ends: Vec<String>,
    leaves: &'static str,
}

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
                let asked = Instant::now();
                greet(&session, &shell.id, &format!("{start}-{step}"), LIMIT).map_err(|error| {
                    let _ = session.picture(&format!("stuck-{}", shell.id));
                    format!("{} in start {start}, size {step}: {error}", shell.name)
                })?;
                slowest = slowest.max(asked.elapsed());
                if start == 0 {
                    session.picture(&format!("resize-{}-{step}", shell.id))?;
                }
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
    typed(program, folder, &desktop)
}

/// Types into programs that read a line through the console, in a Command Prompt without blocks and between changes of size.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `desktop` - The connection to UI Automation.
///
/// # Errors
/// Returns an error when a pane shows a line away from its prompt or a program gets another one.
fn typed(program: &Path, folder: &Path, desktop: &Desktop) -> XResult<()> {
    let mut session = Session::open(program, "cmd", desktop, folder)?;
    session.finish(Language::En)?;
    let settings = session.app.root().join(CONFIG_DIR).join("config.toml");
    fs::write(settings, PLAIN).map_err(io_context("write the settings"))?;
    session.open_again(program)?;
    let long = session.app.root().join(LONG_NAME);
    fs::create_dir_all(&long).map_err(io_context("create a folder"))?;
    session.enter(&format!("cd /d \"{}\"", long.display()))?;
    let mut wrong = 0;
    for reader in readers(session.app.root()) {
        session.window.place(AREAS[1])?;
        session.enter(&reader.asks)?;
        thread::sleep(ASKED);
        wrong += read(&session, &reader)?;
    }
    session.close()?;
    if wrong == 0 {
        Ok(())
    } else {
        Err(format!("{wrong} lines are away from their prompts"))
    }
}

/// Lists the programs that read a line.
///
/// # Arguments
/// * `root` - Where each one leaves what it read.
///
/// # Returns
/// What makes each one ask and what makes it leave its answer, without Python where there is none.
fn readers(root: &Path) -> Vec<Reader> {
    let file = |name: &str| root.join(format!("{name}.txt")).display().to_string();
    let mut readers = vec![
        Reader {
            name: "prompt",
            asks: "cls".to_string(),
            ends: vec![format!(" >\"{}\"", file("prompt"))],
            leaves: "one two three four",
        },
        Reader {
            name: "set",
            asks: format!("cls & echo. & set /p \"ANSWER={QUESTION}\""),
            ends: vec![String::new(), format!("%ANSWER%>\"{}\"", file("set"))],
            leaves: "one two three four",
        },
    ];
    let python = Command::new("python").arg("--version").output();
    if python.is_ok_and(|python| python.status.success()) {
        readers.push(Reader {
            name: "python",
            asks: format!(
                "cls & echo. & python -c \"open(r'{}', 'w').write(input('{QUESTION}'))\"",
                file("python")
            ),
            ends: vec![String::new()],
            leaves: "echo one two three four",
        });
    }
    readers
}

/// Types a line in pieces, each after a change of size, and compares what the pane shows.
///
/// # Arguments
/// * `session` - The run, with the program asking.
/// * `reader` - The program.
///
/// # Returns
/// How often the pane showed something else than the prompt with the line behind it.
///
/// # Errors
/// Returns an error when the program gets another line.
fn read(session: &Session<'_>, reader: &Reader) -> XResult<usize> {
    let name = reader.name;
    let before = shown(session)?;
    let prompt = before.lines().last().unwrap_or_default();
    let mut line = String::new();
    let mut wrong = 0;
    for (step, (area, piece)) in TYPED.into_iter().enumerate() {
        session.window.place(area)?;
        session.picture(&format!("line-{name}-{step}-before"))?;
        write(piece)?;
        line.push_str(piece);
        session.picture(&format!("line-{name}-{step}"))?;
        let now = shown(session)?.replace(['\r', '\n'], "");
        if !now.ends_with(&format!("{prompt}{line}")) {
            println!("resize: {name}, size {step}: \"{line}\" is away from \"{prompt}\": {now:?}");
            wrong += 1;
        }
    }
    let proof = session.app.root().join(format!("{name}.txt"));
    let (last, first) = reader.ends.split_last().ok_or("a reader without an end")?;
    for line in first {
        session.enter(line)?;
    }
    session.prove(last, &proof, reader.leaves, LIMIT)?;
    println!(
        "resize: {name}: read {:?}, {wrong} of {} sizes wrong",
        reader.leaves,
        TYPED.len()
    );
    Ok(wrong)
}

/// Copies everything a pane shows with the mouse and Ctrl+C.
///
/// # Arguments
/// * `session` - The run, with the side bar as wide as in a new Rustle.
///
/// # Returns
/// The text down to its last character.
///
/// # Errors
/// Returns an error when nothing was copied.
fn shown(session: &Session<'_>) -> XResult<String> {
    let area = session.window.area()?;
    let scaled = |size: f32| size as i32 * scale(session.window) as i32 / 100;
    let inside = scaled(S12);
    drag(
        (area.right - 2 * inside, area.bottom - 2 * inside),
        (
            area.left + scaled(SIDEBAR_DEFAULT) + inside,
            area.top + scaled(TITLEBAR) + inside,
        ),
    )?;
    stroke(&[VK_CONTROL, VK_C])?;
    thread::sleep(PAUSE);
    Ok(clipboard()?.trim_end().to_string())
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
    let mut played = 0;
    let stopped: XResult<()> = (0..ROUNDS).try_for_each(|round| {
        play(&session, line, round)?;
        played += 1;
        Ok(())
    });
    let took = begun.elapsed().as_secs();
    let _ = session.picture("ran");
    let closed = session.finish(Language::En);
    let compared = closed.and_then(|_| whole(session.app.root(), &proof, played));
    if let Err(error) = stopped {
        let compared = compared.map_or_else(|wrong| wrong, |()| "all right".to_string());
        return Err(format!(
            "{error}; the {played} rounds before it: {compared}"
        ));
    }
    compared?;
    println!("resize-lines: {shell}: {ROUNDS} lines beside a change of size in {took} s, 0 lost");
    Ok(())
}

/// Runs the line again with Enter and a change of size at the same moment, and waits for the prompt.
///
/// # Arguments
/// * `session` - The run.
/// * `line` - The line, typed in the first round and taken from the history in the others.
/// * `round` - The round, which says how far apart both are and which comes first.
///
/// # Errors
/// Returns an error when no prompt comes.
fn play(session: &Session<'_>, line: &str, round: usize) -> XResult<()> {
    let before = prompt_count(session);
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
    prompt_after(session, before, &format!("round {round}"))
}

/// Compares what the lines wrote and what Rustle stored of them, once it has ended.
///
/// # Arguments
/// * `root` - The folder of the run.
/// * `proof` - The file the lines wrote.
/// * `played` - How many rounds were played to their end.
///
/// # Errors
/// Returns what is wrong when a line did not run once, or its block is not whole.
fn whole(root: &Path, proof: &Path, played: usize) -> XResult<()> {
    let ran = fs::read_to_string(proof).map_err(io_context("read the rounds"))?;
    let limit = if played < ROUNDS { played } else { usize::MAX };
    let numbers: Vec<String> = (0..played).map(|round| round.to_string()).collect();
    if !ran.lines().take(limit).eq(numbers.iter()) {
        return Err(format!("{played} lines were sent and these ran: {ran}"));
    }
    let stored = blocks(root)?.blocks;
    let shown = stored[1..].iter().take(limit).map(|block| {
        let lines: Vec<&str> = block.lines.iter().map(|line| line.text()).collect();
        lines.join("\n")
    });
    let shown: Vec<String> = shown.collect();
    let wrong: Vec<String> = shown
        .iter()
        .zip(&numbers)
        .filter(|(shown, number)| shown != number)
        .map(|(shown, number)| format!("round {number} shows {shown:?}"))
        .collect();
    if shown.len() == played && wrong.is_empty() {
        Ok(())
    } else {
        Err(format!("{} blocks: {wrong:?}", shown.len()))
    }
}
