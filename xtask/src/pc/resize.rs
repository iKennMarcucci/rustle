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
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_C, VK_CONTROL};

use super::desktop::Desktop;
use super::hands::{drag, scale, write};
use super::keyboard::{clipboard, stroke};
use super::live::Session;
use super::shells::greeting;
use crate::util::{XResult, io_context};

const STARTS: usize = 2;
const LIMIT: Duration = Duration::from_secs(20);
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
const PROMPT: &str = "function prompt { 'PS ' + $PWD + '>' }";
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
        },
        Reader {
            name: "set",
            asks: format!("cls & echo. & set /p \"ANSWER={QUESTION}\""),
            ends: vec![String::new(), format!("%ANSWER%>\"{}\"", file("set"))],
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
        });
    }
    readers.push(Reader {
        name: "powershell",
        asks: format!("cls & powershell -NoLogo -NoProfile -NoExit -Command \"{PROMPT}\""),
        ends: vec![format!(" >\"{}\"", file("powershell"))],
    });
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
    let said = session.prove(last, &proof, LIMIT)?;
    let said: Vec<&str> = said.split_whitespace().collect();
    println!(
        "resize: {name}: read {said:?}, {wrong} of {} sizes wrong",
        TYPED.len()
    );
    if line.ends_with(&said.join(" ")) && said.len() >= TYPED.len() {
        Ok(wrong)
    } else {
        Err(format!("{name} got another line"))
    }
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
