mod git_bash;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, SystemTime};

use rustle_core::i18n::{Language, Text};
use rustle_core::settings::Settings;
use rustle_session::{Library, Redactor, Retention};
use rustle_shell::ShellKind;
use rustle_store::SqliteStore;
use rustle_term::{Block, BlockKind};
use rustle_windows::{app_dirs, shells};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_C, VK_CONTROL, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};

use super::desktop::{Desktop, wait_for};
use super::hands::write;
use super::keyboard::stroke;
use super::live::{Session, label};
use super::meter::Clock;
use crate::util::{XResult, io_context};

const LIMIT: Duration = Duration::from_secs(60);
const LEARNING: Duration = Duration::from_secs(300);
const PAUSE: Duration = Duration::from_millis(700);
const DRAG: Duration = Duration::from_millis(60);
const PROMPTS: &str = "starts.txt";
const FRAMES: &str = "frames.txt";
const SLOWEST: usize = 3;
const BESIDE: Duration = Duration::from_millis(5);
const ROWS: usize = 1500;
const HOME: [i32; 4] = [10, 10, 1000, 700];
const SIZES: [[i32; 4]; 6] = [
    [10, 10, 900, 700],
    [10, 10, 760, 560],
    [10, 10, 760, 420],
    [10, 10, 940, 420],
    [10, 10, 940, 640],
    HOME,
];
const INTERRUPTED: i32 = -1_073_741_510;
const LEARNED: &str = "Get-OnlyInTheCache";
const LEARNED_TYPED: &str = "Get-OnlyInTheC";
const ACROSS: &str = "typed across the prompt";
const VIM: &str = r"..\..\usr\bin\vim.exe";

type Case = (&'static str, i32, &'static [&'static str]);

struct Step {
    line: String,
    exit: Option<i32>,
    shows: Vec<String>,
}

struct Words {
    codes: &'static [Case],
    daily: &'static [Case],
    several: [&'static str; 3],
    editor: &'static str,
    endless: [Case; 2],
    vim: &'static str,
    rows: &'static str,
    resized: Case,
    prompts: &'static [&'static str],
    prompted: [Case; 2],
    activate: &'static str,
    python: [Case; 2],
    no_python: [Case; 2],
    wait: &'static str,
    across: &'static str,
    clear: [&'static str; 3],
    early: [&'static str; 2],
}

const POWERSHELL: Words = Words {
    codes: &CODES,
    daily: &DAILY,
    several: ["foreach ($n in 1..2) {", "\"turn $n\"", "}"],
    editor: "Get-Item 'a b' | nosuchname -Flag $x; git sta",
    endless: [
        ("Start-Sleep 100", INTERRUPTED, &[]),
        ("ping -t 127.0.0.1", INTERRUPTED, &[]),
    ],
    vim: "& '{}' -u NONE",
    rows: "1..{} | ForEach-Object { \"row $_ .\"; if ($_ % 5 -eq 0) { Start-Sleep -Milliseconds 5 } }",
    resized: ("'after resizing'", 0, &["after resizing"]),
    prompts: &PROMPT_TOOLS,
    prompted: [("'fine'", 0, &["fine"]), ("cmd /c exit 2", 2, &[])],
    activate: r". '{}\Scripts\Activate.ps1'",
    python: [
        ("cmd /c exit 5", 5, &[]),
        ("$null -ne $env:VIRTUAL_ENV", 0, &["True"]),
    ],
    no_python: [
        ("cmd /c exit 6", 6, &[]),
        ("$null -ne $env:VIRTUAL_ENV", 0, &["False"]),
    ],
    wait: "while (-not (Test-Path '{}')) { Start-Sleep -Milliseconds 5 }",
    across: "'typed across the prompt'",
    clear: ["cls", "'gone'; cls; 'kept'", "'only this'"],
    early: ["$first = 'one'", "\"$first, two\" | Tee-Object '{}'"],
};

const CODES: [Case; 25] = [
    ("cmd /c exit 0", 0, &[]),
    ("Get-Item nofile -ErrorAction Ignore", 1, &[]),
    ("cmd /c exit 3", 3, &[]),
    ("'after a failure'", 0, &["after a failure"]),
    ("Get-Item nofile", 1, &["nofile"]),
    ("cmd /c exit 7; 'last one worked'", 0, &["last one worked"]),
    ("cmd /c exit 7; Get-Item nofile", 1, &["nofile"]),
    ("Get-Item nofile; cmd /c exit 7", 1, &["nofile"]),
    ("throw 'thrown'", 1, &["thrown"]),
    ("1 +* 2", 1, &[]),
    ("nosuchcommand", 1, &["nosuchcommand"]),
    ("'a' | cmd /c exit 4", 4, &[]),
    ("cmd /c exit -1073741510", INTERRUPTED, &[]),
    ("Write-Error 'said'", 1, &["said"]),
    ("$x = 1", 0, &[]),
    ("1/0", 1, &[]),
    ("cmd /c exit 5", 5, &[]),
    ("Get-Item nofile -ErrorAction SilentlyContinue", 1, &[]),
    ("cmd /c 'echo x>&2 & exit 6' 2>$null", 6, &[]),
    ("# nothing but a comment", 0, &[]),
    ("'x is ' + $x", 0, &["x is 1"]),
    ("cmd /c exit -1", -1, &[]),
    ("git --version", 0, &["git version"]),
    ("git nosuch", 1, &["nosuch"]),
    (
        "\"unset: [$env:NoDefaultCurrentDirectoryInExePath]\"",
        0,
        &["unset: []"],
    ),
];

const DAILY: [Case; 9] = [
    ("'ñandú 漢字 €'", 0, &["ñandú 漢字 €"]),
    ("cmd /c echo native", 0, &["native"]),
    (
        "Write-Host 'green' -ForegroundColor Green -BackgroundColor DarkBlue",
        0,
        &["green"],
    ),
    ("'long ' * 60", 0, &["long long"]),
    (
        "Get-ChildItem C:\\Windows\\System32\\drivers\\etc",
        0,
        &["hosts"],
    ),
    (
        "1..3 | ForEach-Object { [Console]::Write(\"`rstep $_\"); Start-Sleep -Milliseconds 200 }; ''",
        0,
        &["step 3"],
    ),
    ("Get-Date -Year 2020 -Format yyyy", 0, &["2020"]),
    ("cd C:\\Windows", 0, &[]),
    ("(Get-Location).Path", 0, &["C:\\Windows"]),
];

const PROMPT_TOOLS: [&str; 3] = [
    "function prompt { Write-Host 'C:\\work' -ForegroundColor Cyan; Write-Host 'main' -NoNewline; ' > ' }",
    "function prompt { $p = $Host.UI.RawUI.CursorPosition; $Host.UI.RawUI.CursorPosition = New-Object System.Management.Automation.Host.Coordinates 60, $p.Y; [Console]::Write('12:00'); $Host.UI.RawUI.CursorPosition = $p; '> ' }",
    "function prompt { [Console]::Write(\"$([char]27)]133;A$([char]7)\"); git --version; Start-Sleep -Milliseconds 300; '$ ' }",
];

impl Step {
    /// Describes a command and what it must leave.
    ///
    /// # Arguments
    /// * `line` - The command.
    /// * `exit` - Its exit code, `None` when it may be unknown.
    /// * `shows` - Texts its output has, each on one line only.
    ///
    /// # Returns
    /// The step.
    fn new(line: &str, exit: Option<i32>, shows: &[&str]) -> Self {
        Self {
            line: line.to_string(),
            exit,
            shows: shows.iter().map(ToString::to_string).collect(),
        }
    }
}

/// Puts a value in the place that a command leaves for it.
///
/// # Arguments
/// * `line` - The command, with `{}` where the value goes.
/// * `value` - The value.
///
/// # Returns
/// The command.
fn filled(line: &str, value: impl ToString) -> String {
    line.replacen("{}", &value.to_string(), 1)
}

/// Uses a PowerShell or Git Bash as people do, through the command editor, and checks every block that Rustle stored.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `shell` - The id of the shell.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path, shell: &str) -> XResult<()> {
    let kind = shells()
        .iter()
        .find(|found| found.id == shell)
        .map(|found| found.kind);
    let words = match kind {
        Some(ShellKind::PowerShell) => &POWERSHELL,
        Some(ShellKind::Bash) => &git_bash::WORDS,
        _ => {
            return Err(format!(
                "{shell} is not a PowerShell nor Git Bash of this PC"
            ));
        }
    };
    let desktop = Desktop::connect()?;
    let folder = folder.join(format!("blocks-{shell}"));
    let mut session = Session::open(program, shell, &desktop, &folder)?;
    prompt_after(&session, 0, "the first prompt")?;
    let events = session.app.trace(PROMPTS);
    let first = |name: &str| events.iter().find(|(_, event)| event == name);
    if let (Some((window, _)), Some((prompt, _))) = (first("window"), first("prompt")) {
        println!("blocks: window after {window:.0} ms, first prompt after {prompt:.0} ms");
    }
    session.picture("01-first-prompt")?;
    let mut steps = Vec::new();
    follow(&session, &mut steps, words.codes)?;
    session.picture("02-codes")?;
    follow(&session, &mut steps, words.daily)?;
    session.picture("03-daily")?;
    lines(&session, &mut steps, words)?;
    editor(&session, words)?;
    interrupt(&session, &mut steps, words)?;
    full_screen(&session, &mut steps, words)?;
    if kind == Some(ShellKind::Bash) {
        git_bash::daily(&session, &mut steps)?;
    }
    resize(&session, &mut steps, words)?;
    prompts(&session, &mut steps, words)?;
    environment(&session, &mut steps, words)?;
    across(&session, &mut steps, words)?;
    clear(&session, &mut steps, words)?;
    let slowest = speed(&session)?;
    let names = match kind {
        Some(ShellKind::PowerShell) => Some(names_file(&session, shell)?),
        _ => None,
    };
    session.finish(Language::En)?;
    let stored = blocks(session.app.root())?;
    name_slowest(&slowest, &stored.blocks);
    compare(&steps, &stored.blocks)?;
    if let Some(names) = &names {
        fs::write(names, format!("c\u{1f}{LEARNED}\u{1e}")).map_err(io_context("plant a name"))?;
    }
    reopen(&mut session, program, &stored, words, names.is_some())?;
    if kind == Some(ShellKind::Bash) {
        git_bash::places(program, &desktop, &folder)?;
    }
    println!("blocks: {shell}: everything worked");
    Ok(())
}

/// Counts the prompts Rustle has seen.
///
/// # Arguments
/// * `session` - The run.
///
/// # Returns
/// The count.
pub(super) fn prompt_count(session: &Session<'_>) -> usize {
    let events = session.app.trace(PROMPTS);
    events.iter().filter(|(_, event)| event == "prompt").count()
}

/// Waits until the shell is ready for another command.
///
/// # Arguments
/// * `session` - The run.
/// * `before` - The prompts seen before.
/// * `what` - What is awaited, for the error.
///
/// # Errors
/// Returns an error when no prompt comes.
pub(super) fn prompt_after(session: &Session<'_>, before: usize, what: &str) -> XResult<()> {
    let ended = wait_for(what, LIMIT, || {
        (prompt_count(session) > before).then_some(())
    });
    ended.inspect_err(|_| session.explain("stuck"))
}

/// Types a command, waits for its end and notes it.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `step` - The command.
///
/// # Errors
/// Returns an error when it does not end.
fn run(session: &Session<'_>, steps: &mut Vec<Step>, step: Step) -> XResult<()> {
    let before = prompt_count(session);
    write(&step.line)?;
    stroke(&[VK_RETURN])?;
    prompt_after(session, before, &format!("ending `{}`", step.line))?;
    steps.push(step);
    Ok(())
}

/// Types several commands, one after another.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `cases` - The commands with their exit codes and what they show.
///
/// # Errors
/// Returns an error when one does not end.
fn follow(session: &Session<'_>, steps: &mut Vec<Step>, cases: &[Case]) -> XResult<()> {
    for (line, exit, shows) in cases {
        run(session, steps, Step::new(line, Some(*exit), shows))?;
    }
    Ok(())
}

/// Types a command of several lines.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when it does not end.
fn lines(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let [start, middle, end] = words.several;
    for line in [start, middle] {
        write(line)?;
        stroke(&[VK_RETURN])?;
    }
    session.picture("04-several-lines")?;
    run(
        session,
        steps,
        Step::new(end, Some(0), &["turn 1", "turn 2"]),
    )?;
    if let Some(step) = steps.last_mut() {
        step.line = words.several.join("\n");
    }
    Ok(())
}

/// Keeps pictures of the editor with a wrong name and with suggestions.
///
/// # Arguments
/// * `session` - The run.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when Windows does not take the keys.
fn editor(session: &Session<'_>, words: &Words) -> XResult<()> {
    write(words.editor)?;
    session.picture("05-editor")?;
    stroke(&[VK_ESCAPE])?;
    stroke(&[VK_CONTROL, VK_C])?;
    Ok(())
}

/// Interrupts a command of the shell and a program of Windows.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when one goes on.
fn interrupt(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    for (line, exit, shows) in words.endless {
        let before = prompt_count(session);
        write(line)?;
        stroke(&[VK_RETURN])?;
        thread::sleep(PAUSE * 2);
        session.picture(&format!("06-running-{}", steps.len()))?;
        stroke(&[VK_CONTROL, VK_C])?;
        prompt_after(session, before, &format!("interrupting `{line}`"))?;
        steps.push(Step::new(line, Some(exit), shows));
    }
    session.picture("06-interrupted").map(|_| ())
}

/// Finds the vim that comes with Git Bash.
///
/// # Returns
/// The program, or `None` when Git Bash is not installed.
pub(super) fn vim() -> Option<PathBuf> {
    let bash = shells().into_iter().find(|shell| shell.id == "git-bash")?;
    std::path::absolute(bash.program.join(VIM)).ok()
}

/// Opens a full-screen program and leaves it.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when it does not end.
fn full_screen(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let Some(vim) = vim() else {
        println!("blocks: vim: not run, Git Bash is not installed");
        return Ok(());
    };
    let line = filled(words.vim, vim.display());
    let before = prompt_count(session);
    write(&line)?;
    stroke(&[VK_RETURN])?;
    thread::sleep(PAUSE * 3);
    write("ihello from vim")?;
    session.picture("07-vim")?;
    stroke(&[VK_ESCAPE])?;
    write(":q!")?;
    stroke(&[VK_RETURN])?;
    prompt_after(session, before, "leaving vim")?;
    steps.push(Step::new(&line, Some(0), &[]));
    session.picture("08-after-vim").map(|_| ())
}

/// Changes the window's size while a command prints numbered lines.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when the command does not end.
fn resize(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let line = filled(words.rows, ROWS);
    let before = prompt_count(session);
    write(&line)?;
    stroke(&[VK_RETURN])?;
    let mut sizes = SIZES.iter().cycle();
    while prompt_count(session) == before {
        let size = sizes.next().unwrap_or(&HOME);
        session.window.place(*size)?;
        thread::sleep(DRAG);
    }
    session.window.place(HOME)?;
    let rows: Vec<String> = (1..=ROWS).map(|row| format!("row {row} .")).collect();
    let rows: Vec<&str> = rows.iter().map(String::as_str).collect();
    steps.push(Step::new(&line, Some(0), &rows));
    follow(session, steps, &[words.resized])?;
    session.picture("09-after-resizing").map(|_| ())
}

/// Replaces the prompt with ones that do what prompt tools do.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when a command does not end.
fn prompts(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    for (number, prompt) in words.prompts.iter().enumerate() {
        run(session, steps, Step::new(prompt, None, &[]))?;
        follow(session, steps, &words.prompted)?;
        session.picture(&format!("10-prompt-{number}"))?;
    }
    Ok(())
}

/// Turns a Python environment on and off, when there is a Python.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when a command does not end.
fn environment(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let folder = session.app.root().join("python");
    let made = Command::new("python")
        .args(["-m", "venv", "--without-pip"])
        .arg(&folder)
        .status();
    if !made.is_ok_and(|status| status.success()) {
        println!("blocks: Python environment: not run, Python is missing");
        return Ok(());
    }
    let turn_on = filled(words.activate, folder.display());
    run(session, steps, Step::new(&turn_on, None, &[]))?;
    follow(session, steps, &words.python)?;
    session.picture("11-python")?;
    run(session, steps, Step::new("deactivate", None, &[]))?;
    follow(session, steps, &words.no_python)
}

/// Types a line while the prompt comes: before it, at places inside it, right before Enter and right after it.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when a command does not end.
fn across(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let gate = session.app.root().join("gate");
    let wait = filled(words.wait, gate.display());
    let line = words.across;
    let entered = format!("{line}\r");
    let enter = |text: &str| -> XResult<()> {
        write(text.trim_end())?;
        if text.ends_with('\r') {
            stroke(&[VK_RETURN])?;
        }
        Ok(())
    };
    for place in [0, 1, line.len() / 2, line.len(), entered.len()] {
        for settled in [false, true] {
            let before = prompt_count(session);
            enter(&format!("{wait}\r"))?;
            thread::sleep(PAUSE);
            let (early, late) = entered.split_at(place);
            enter(early)?;
            fs::write(&gate, "").map_err(io_context("end the wait"))?;
            if settled {
                prompt_after(session, before, "the prompt inside a line")?;
            }
            enter(late)?;
            prompt_after(session, before + 1, "a line typed across the prompt")?;
            fs::remove_file(&gate).map_err(io_context("remove the gate"))?;
            steps.push(Step::new(&wait, Some(0), &[]));
            steps.push(Step::new(line, Some(0), &[ACROSS]));
        }
    }
    session.picture("12-across").map(|_| ())
}

/// Clears the screen, alone and in the middle of a command, which keeps what it prints afterwards.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when a command does not end.
fn clear(session: &Session<'_>, steps: &mut Vec<Step>, words: &Words) -> XResult<()> {
    let [alone, inside, after] = words.clear;
    run(session, &mut Vec::new(), Step::new(alone, None, &[]))?;
    session.picture("12-cls")?;
    follow(session, steps, &[(inside, 0, &["kept"])])?;
    session.picture("12-cls-inside")?;
    follow(session, steps, &[(after, 0, &["only this"])])?;
    session.picture("13-after-cls").map(|_| ())
}

/// Waits until Rustle has kept the commands of this PowerShell for the next time.
///
/// # Arguments
/// * `session` - The run.
/// * `shell` - The id of the PowerShell.
///
/// # Returns
/// The file with the names.
///
/// # Errors
/// Returns an error when it does not come.
pub(super) fn names_file(session: &Session<'_>, shell: &str) -> XResult<PathBuf> {
    let folder = app_dirs()
        .moved_to(session.app.root())
        .state
        .join("commands");
    wait_for("learning the commands of the modules", LEARNING, || {
        let files = fs::read_dir(&folder).ok()?.flatten();
        files.map(|file| file.path()).find(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with(shell) && !name.ends_with(".tmp")
        })
    })
}

/// Types two lines before the first prompt of a session, which must run in order.
///
/// # Arguments
/// * `session` - The run, with a session just opened.
/// * `words` - What the shell calls things.
///
/// # Errors
/// Returns an error when the second ran without the first.
fn early(session: &Session<'_>, words: &Words) -> XResult<()> {
    let proof = session.app.root().join("early.txt");
    let [first, second] = words.early;
    session.enter(first)?;
    let line = filled(second, proof.display());
    session.prove(&line, &proof, "one, two", LIMIT)?;
    println!("blocks: two lines typed before the first prompt ran in order");
    Ok(())
}

/// Completes a name that only the last run knew at the first prompt, before another one makes Rustle look again.
///
/// # Arguments
/// * `session` - The run, at its first prompt.
///
/// # Errors
/// Returns an error when Tab does not complete it.
fn learned(session: &Session<'_>) -> XResult<()> {
    let before = prompt_count(session);
    write(LEARNED_TYPED)?;
    thread::sleep(PAUSE);
    session.picture("14-learned")?;
    stroke(&[VK_TAB])?;
    stroke(&[VK_RETURN])?;
    prompt_after(session, before, "running the completed name")?;
    let proof = session.app.root().join("learned.txt");
    let line = format!("$Error[0].TargetObject | Tee-Object '{}'", proof.display());
    session.prove(&line, &proof, LEARNED, LIMIT)?;
    println!("blocks: Tab made \"{LEARNED}\" of \"{LEARNED_TYPED}\"");
    Ok(())
}

/// Prints how long commands took to start, from the key to the block.
///
/// # Arguments
/// * `session` - The run.
///
/// # Returns
/// The longest waits in milliseconds, each with the moment its block started.
///
/// # Errors
/// Returns an error when nothing was measured.
pub(super) fn speed(session: &Session<'_>) -> XResult<Vec<(f64, SystemTime)>> {
    let mut sent = None;
    let mut waits = Vec::new();
    for (time, event) in session.app.trace(FRAMES) {
        match event.as_str() {
            "submit" => sent = Some(time),
            "command" => waits.extend(sent.take().map(|sent| (time - sent, time))),
            _ => {}
        }
    }
    waits.sort_by(|one, other| one.0.total_cmp(&other.0));
    let at = |share: usize| waits.get(waits.len() * share / 100).map(|wait| wait.0);
    let (Some(median), Some(most), Some((last, _))) = (at(50), at(95), waits.last()) else {
        return Err("no command was measured".to_string());
    };
    println!(
        "blocks: {} submissions, to the start of the block: median {median:.1} ms, 95 % {most:.1} ms, worst {last:.1} ms",
        waits.len()
    );
    let clock = Clock::of(&session.app)?;
    let slowest = waits.iter().rev().take(SLOWEST);
    Ok(slowest
        .map(|(wait, time)| (*wait, clock.0 + Duration::from_secs_f64(time / 1000.0)))
        .collect())
}

/// Prints which commands took longest to start.
///
/// # Arguments
/// * `slowest` - The waits in milliseconds, each with the moment its block started.
/// * `blocks` - The stored blocks, in order.
pub(super) fn name_slowest(slowest: &[(f64, SystemTime)], blocks: &[Block]) {
    for (wait, started) in slowest {
        let mut before = blocks.iter().rev();
        let block = before.find(|block| block.info.started <= *started + BESIDE);
        let command = block.map_or("", |block| block.info.command.as_str());
        println!("blocks: {wait:.1} ms for {command:?}");
    }
}

pub(super) struct Stored {
    pub(super) title: String,
    pub(super) bytes: u64,
    pub(super) blocks: Vec<Block>,
}

/// Reads the session with the most commands Rustle stored, once it has ended.
///
/// # Arguments
/// * `root` - The folder of the run.
///
/// # Returns
/// Its title and its commands.
///
/// # Errors
/// Returns an error when there is none or it cannot be read.
pub(super) fn blocks(root: &Path) -> XResult<Stored> {
    sessions(root)?
        .into_iter()
        .max_by_key(|session| session.blocks.len())
        .ok_or_else(|| "no session was stored".to_string())
}

/// Reads the sessions Rustle stored, once it has ended.
///
/// # Arguments
/// * `root` - The folder of the run.
///
/// # Returns
/// The title and the commands of each one.
///
/// # Errors
/// Returns an error when one cannot be read.
pub(super) fn sessions(root: &Path) -> XResult<Vec<Stored>> {
    let state: PathBuf = app_dirs().moved_to(root).state;
    let failed = |error| format!("could not read the stored session: {error:?}");
    let limits = Settings::default().limits.sessions;
    let store = SqliteStore::open(&state).map_err(failed)?;
    let library = Library::new(
        store,
        Redactor::new(Vec::new()),
        Retention::from_limits(&limits),
    );
    let listed = library.list().map_err(failed)?;
    let read = listed.iter().map(|session| {
        let restored = library
            .load(&session.uid)
            .map_err(failed)?
            .ok_or("a stored session is gone")?;
        let blocks = restored
            .blocks
            .into_iter()
            .map(|(_, block)| block)
            .filter(|block| block.info.kind == BlockKind::Command)
            .collect();
        Ok(Stored {
            title: session.display_title().to_string(),
            bytes: session.bytes,
            blocks,
        })
    });
    read.collect()
}

/// Compares what was typed with what was stored.
///
/// # Arguments
/// * `steps` - The commands typed.
/// * `blocks` - The blocks stored.
///
/// # Errors
/// Returns every difference.
fn compare(steps: &[Step], blocks: &[Block]) -> XResult<()> {
    let typed: Vec<&str> = steps.iter().map(|step| step.line.as_str()).collect();
    let stored: Vec<&str> = blocks
        .iter()
        .map(|block| block.info.command.as_str())
        .collect();
    if typed != stored {
        return Err(format!(
            "{} commands were typed and {} stored: {stored:#?}",
            typed.len(),
            stored.len()
        ));
    }
    let wrong: Vec<String> = steps.iter().zip(blocks).filter_map(difference).collect();
    if wrong.is_empty() {
        println!(
            "blocks: {} commands, each stored once with its exit code and output",
            steps.len()
        );
        Ok(())
    } else {
        Err(wrong.join("\n"))
    }
}

/// Finds what is wrong with a stored block.
///
/// # Arguments
/// * `pair` - The command typed and its block.
///
/// # Returns
/// The difference, or `None` when the block is right.
fn difference((step, block): (&Step, &Block)) -> Option<String> {
    let lines: Vec<&str> = block.lines.iter().map(|line| line.text()).collect();
    let code = block.info.exit;
    if step.exit.is_some() && code != step.exit {
        return Some(format!(
            "`{}` ended with {code:?} instead of {:?}: {lines:?}",
            step.line, step.exit
        ));
    }
    if step.shows.len() >= ROWS {
        let whole = lines == step.shows;
        return (!whole).then(|| format!("the numbered lines are not whole: {lines:?}"));
    }
    step.shows
        .iter()
        .find(|text| !lines.iter().any(|line| line.contains(text.as_str())))
        .map(|text| format!("`{}` does not show \"{text}\": {lines:?}", step.line))
}

/// Opens Rustle again, uses new sessions, continues the stored one and runs its last command again from the history.
///
/// # Arguments
/// * `session` - The run, closed.
/// * `program` - The program.
/// * `stored` - The session.
/// * `words` - What the shell calls things.
/// * `planted` - Whether a name was left for the first prompt to know.
///
/// # Errors
/// Returns an error when the session does not come back whole.
fn reopen(
    session: &mut Session<'_>,
    program: &Path,
    stored: &Stored,
    words: &Words,
    planted: bool,
) -> XResult<()> {
    let mut before = prompt_count(session);
    session.open_again(program)?;
    prompt_after(session, before, "a prompt after coming back")?;
    if planted {
        learned(session)?;
        before += 2;
        prompt_after(session, before, "a prompt after the learned name")?;
    }
    session.press(label(Text::NewSession))?;
    early(session, words)?;
    prompt_after(session, before + 3, "a prompt after the lines typed early")?;
    session.press(&stored.title)?;
    prompt_after(session, before + 4, "a prompt of the stored session")?;
    session.picture("14-reopened")?;
    let ready = prompt_count(session);
    stroke(&[VK_UP])?;
    session.picture("15-history")?;
    stroke(&[VK_RETURN])?;
    prompt_after(session, ready, "a command from the history")?;
    session.picture("16-continued")?;
    session.finish(Language::En)?;
    let after = blocks(session.app.root())?.blocks;
    let last = stored.blocks.last().map(|block| &block.info.command);
    let grown = after.len() == stored.blocks.len() + 1;
    if !grown || after.last().map(|block| &block.info.command) != last {
        return Err(format!(
            "{} blocks before and {} after coming back",
            stored.blocks.len(),
            after.len()
        ));
    }
    println!(
        "blocks: the session came back with {} blocks and went on",
        stored.blocks.len()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use rustle_term::{BlockId, BlockInfo};

    use super::*;

    fn block(command: &str, exit: i32) -> Block {
        Block {
            info: BlockInfo {
                id: BlockId(1),
                kind: BlockKind::Command,
                command: command.to_string(),
                cwd: String::new(),
                exit: Some(exit),
                started: SystemTime::UNIX_EPOCH,
                duration: None,
            },
            lines: Vec::new(),
        }
    }

    #[test]
    fn a_missing_a_repeated_and_a_wrong_block_are_told() {
        let steps = [
            Step::new("one", Some(0), &[]),
            Step::new("two", Some(3), &[]),
        ];
        assert!(compare(&steps, &[block("one", 0), block("two", 3)]).is_ok());
        assert!(compare(&steps, &[block("one", 0)]).is_err());
        assert!(compare(&steps, &[block("one", 0), block("one", 0), block("two", 3)]).is_err());
        assert!(compare(&steps, &[block("one", 0), block("two", 0)]).is_err());
        let shows = [Step::new("one", Some(0), &["text"])];
        assert!(compare(&shows, &[block("one", 0)]).is_err());
    }
}
