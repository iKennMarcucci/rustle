use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::i18n::{Language, Text};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_CONTROL, VK_D, VK_ESCAPE, VK_RETURN, VK_SHIFT,
};

use super::{
    Case, FRAMES, LIMIT, PAUSE, Step, Words, blocks, follow, prompt_after, prompt_count, run, vim,
};
use crate::pc::desktop::{Desktop, wait_for};
use crate::pc::hands::write;
use crate::pc::jobs::holding;
use crate::pc::keyboard::stroke;
use crate::pc::live::{Session, git, label};
use crate::util::{XResult, io_context, run as start};

const GIT_BASH: &str = "git-bash";
const LINES: usize = 10_000;
const COMMITS: usize = 80;
const SOON: Duration = Duration::from_secs(5);
const SECRET: &str = "n0t-shown-4nywhere";
const FOLDER: &str = "a & ñ b";
const HERE_DOCUMENT: [&str; 4] = ["cat <<END", "one $((1 + 1))", "$HOME", "END"];

pub(super) const WORDS: Words = Words {
    codes: &CODES,
    daily: &DAILY,
    several: ["for n in 1 2; do", "echo \"turn $n\"", "done"],
    editor: "ls -la 'a b' | nosuchname --flag $x && git sta",
    endless: [
        ("sleep 100", 130, &[]),
        ("ping -t 127.0.0.1", 130, &["127.0.0.1"]),
    ],
    vim: "'{}' -u NONE",
    rows: "for n in $(seq {}); do echo \"row $n .\"; ((n % 25)) || sleep 0.01; done",
    resized: ("echo after resizing", 0, &["after resizing"]),
    prompts: &[
        "PROMPT_COMMAND='PS1=\"\\[\\e[36m\\]\\w\\[\\e[0m\\]\\nmain > \"'; true",
        "PROMPT_COMMAND=(true 'git --version >/dev/null' 'PS1=\"$?> \"'); true",
        ". /etc/profile.d/git-prompt.sh; PROMPT_COMMAND='__git_ps1 \"\\u\" \"\\$ \"; sleep 0.3'; true",
    ],
    prompted: [("echo fine", 0, &["fine"]), ("(exit 2)", 2, &[])],
    activate: ". '{}/Scripts/activate'",
    python: [
        ("(exit 5)", 5, &[]),
        ("echo \"${VIRTUAL_ENV:+turned on}\"", 0, &["turned on"]),
    ],
    no_python: [
        ("(exit 6)", 6, &[]),
        ("echo \"${VIRTUAL_ENV:-turned off}\"", 0, &["turned off"]),
    ],
    wait: "until [ -e '{}' ]; do sleep 0.01; done",
    across: "echo typed across the prompt",
    clear: ["clear", "echo gone; clear; echo kept", "echo only this"],
    early: ["first=one", "echo \"$first, two\" | tee '{}'"],
};

const CODES: [Case; 20] = [
    ("true", 0, &[]),
    ("cmd //c exit 3", 3, &[]),
    ("echo after a failure", 0, &["after a failure"]),
    ("(exit 4)", 4, &[]),
    ("(exit 4)", 4, &[]),
    ("cat nofile", 1, &["nofile"]),
    ("cat nofile; echo last one worked", 0, &["last one worked"]),
    ("nosuchcommand", 127, &["nosuchcommand"]),
    ("fi", 2, &["fi"]),
    ("false | true", 0, &[]),
    ("true | (exit 5)", 5, &[]),
    ("sh -c 'kill -9 $$'", 137, &[]),
    ("echo said >&2; false", 1, &["said"]),
    ("x=1", 0, &[]),
    ("echo x is $x", 0, &["x is 1"]),
    (
        "[[ abc123 =~ ([0-9]+) ]] && echo \"got ${BASH_REMATCH[1]}\"",
        0,
        &["got 123"],
    ),
    ("git --version", 0, &["git version"]),
    ("git nosuch", 1, &["nosuch"]),
    ("env | grep ^RUSTLE", 1, &[]),
    (
        "echo \"unset: [$NoDefaultCurrentDirectoryInExePath]\"",
        0,
        &["unset: []"],
    ),
];

const DAILY: [Case; 10] = [
    ("echo 'ñandú 漢字 €'", 0, &["ñandú 漢字 €"]),
    ("cmd //c echo native", 0, &["native"]),
    (
        "for i in 1 2 3 4 5 6; do printf \"\\e[3${i}mcolour $i \\e[4${i};30m on $i \\e[0m \"; done; echo",
        0,
        &["colour 1", "colour 6"],
    ),
    ("ls --color=always /etc", 0, &["profile"]),
    ("printf 'long %.0s' {1..60}", 0, &["long long"]),
    ("ls /c/Windows/System32/drivers/etc", 0, &["hosts"]),
    (
        "for n in 1 2 3; do printf '\\rstep %s' $n; sleep 0.2; done; echo",
        0,
        &["step 3"],
    ),
    ("printf 'no line break'", 0, &["no line break"]),
    ("cd /c/Windows", 0, &[]),
    ("pwd", 0, &["/c/Windows"]),
];

/// Does what only a POSIX shell has: a here-document, a password, subshells, a pager and a program that is killed.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
///
/// # Errors
/// Returns the first thing that did not work.
pub(super) fn daily(session: &Session<'_>, steps: &mut Vec<Step>) -> XResult<()> {
    let numbers: Vec<String> = (1..=LINES).map(|line| line.to_string()).collect();
    let numbers: Vec<&str> = numbers.iter().map(String::as_str).collect();
    run(
        session,
        steps,
        Step::new(&format!("seq {LINES}"), Some(0), &numbers),
    )?;
    let [first @ .., last] = HERE_DOCUMENT;
    for line in first {
        write(line)?;
        stroke(&[VK_RETURN])?;
    }
    session.picture("08-here-document")?;
    run(session, steps, Step::new(last, Some(0), &["one 2"]))?;
    if let Some(step) = steps.last_mut() {
        step.line = HERE_DOCUMENT.join("\n");
    }
    password(session, steps)?;
    subshells(session, steps)?;
    pager(session, steps)?;
    killed(session, steps)
}

/// Types a password, which nothing may show or keep.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
///
/// # Errors
/// Returns an error when a file of Rustle has it.
fn password(session: &Session<'_>, steps: &mut Vec<Step>) -> XResult<()> {
    let line = "read -rsp 'Say it: ' word; echo; echo ${#word} letters";
    let before = prompt_count(session);
    write(line)?;
    stroke(&[VK_RETURN])?;
    thread::sleep(PAUSE);
    write(SECRET)?;
    session.picture("08-password")?;
    stroke(&[VK_RETURN])?;
    prompt_after(session, before, "taking the password")?;
    let letters = format!("{} letters", SECRET.len());
    steps.push(Step::new(line, Some(0), &["Say it:", &letters]));
    session.picture("08-password-taken")?;
    let kept = holding(session.app.root(), &[SECRET.as_bytes()])?;
    if kept.is_empty() {
        Ok(())
    } else {
        Err(format!("the password is in {kept:?}"))
    }
}

/// Answers a question and leaves vim inside subshells, whose start bash does not tell.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
///
/// # Errors
/// Returns an error when the keys come late or not at all, or the block only comes at the end.
fn subshells(session: &Session<'_>, steps: &mut Vec<Step>) -> XResult<()> {
    let question = "(read -p 'Go on? ' word; echo \"<$word>\")";
    let editor = "(cd /; vim -u NONE -n)";
    let blocks_begun = || {
        let events = session.app.trace(FRAMES);
        events
            .iter()
            .filter(|(_, event)| event == "command")
            .count()
    };
    for (line, keys, shows) in [(question, "yes", &["<yes>"][..]), (editor, ":q!", &[])] {
        let before = prompt_count(session);
        let begun = blocks_begun();
        write(line)?;
        stroke(&[VK_RETURN])?;
        thread::sleep(PAUSE * 3);
        session.picture(&format!("08-subshell-{}", steps.len()))?;
        if blocks_begun() == begun {
            return Err(format!("`{line}` has no block while it runs"));
        }
        write(keys)?;
        stroke(&[VK_RETURN])?;
        let typed = Instant::now();
        prompt_after(session, before, "leaving a subshell")?;
        if typed.elapsed() > SOON {
            return Err(format!("`{line}` got its keys after {:?}", typed.elapsed()));
        }
        steps.push(Step::new(line, Some(0), shows));
    }
    Ok(())
}

/// Reads the history of a repository in the pager that Git opens.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
///
/// # Errors
/// Returns an error when the pager does not leave.
fn pager(session: &Session<'_>, steps: &mut Vec<Step>) -> XResult<()> {
    let folder = session.app.root().join("repository");
    fs::create_dir_all(&folder).map_err(io_context("create a repository"))?;
    let git = |words: &[&str]| start(&mut git(&folder, words));
    git(&["init", "-q", "-b", "trunk"])?;
    for number in 0..COMMITS {
        let message = format!("commit number {number}");
        git(&["commit", "-q", "--allow-empty", "-m", &message])?;
    }
    let go = format!("cd '{}'", folder.display());
    run(session, steps, Step::new(&go, Some(0), &[]))?;
    let before = prompt_count(session);
    write("git log")?;
    stroke(&[VK_RETURN])?;
    thread::sleep(PAUSE * 2);
    session.picture("08-pager")?;
    write(" ")?;
    session.picture("08-pager-next-page")?;
    write("q")?;
    prompt_after(session, before, "leaving the pager")?;
    steps.push(Step::new("git log", Some(0), &[]));
    follow(session, steps, &[("cd /", 0, &[])])
}

/// Ends a full-screen program from outside, which leaves the console in its state.
///
/// # Arguments
/// * `session` - The run.
/// * `steps` - The commands typed so far.
///
/// # Errors
/// Returns an error when the prompt does not come back.
fn killed(session: &Session<'_>, steps: &mut Vec<Step>) -> XResult<()> {
    let Some(vim) = vim() else {
        return Err("Git Bash has no vim".to_string());
    };
    let note = session.app.root().join("vim.pid");
    let line = format!(
        "echo above; vim -u NONE -n -c \"call writefile([getpid()], '{}')\"",
        note.display()
    );
    let before = prompt_count(session);
    write(&line)?;
    stroke(&[VK_RETURN])?;
    let id = wait_for("starting vim", LIMIT, || {
        let text = fs::read_to_string(&note).ok()?;
        text.ends_with('\n').then(|| text.trim().to_string())
    })?;
    thread::sleep(PAUSE);
    session.picture("08-vim")?;
    start(Command::new(vim.with_file_name("kill.exe")).args(["-9", &id]))?;
    prompt_after(session, before, "a prompt after a program was killed")?;
    steps.push(Step::new(&line, Some(137), &["above"]));
    session.picture("08-vim-killed")?;
    follow(session, steps, &[("echo alive", 0, &["alive"])])
}

/// Checks that a split, a restarted shell and a session of another day open in the folder where the shell was.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when a pane opens somewhere else, or `exit` or Ctrl+D do not end the shell.
pub(super) fn places(program: &Path, desktop: &Desktop, folder: &Path) -> XResult<()> {
    let mut session = Session::open(program, GIT_BASH, desktop, folder)?;
    let place = session.app.root().join(FOLDER);
    fs::create_dir_all(&place).map_err(io_context("create a folder"))?;
    let real = |path: &Path| fs::canonicalize(path).map_err(io_context("look at a folder"));
    prompt_after(&session, 0, "the first prompt")?;
    session.enter(&format!("cd '{}'", place.display()))?;
    prompt_after(&session, 1, "changing the folder")?;
    let is_there = |session: &Session<'_>, step: &str| -> XResult<()> {
        let proof = session.app.root().join(format!("{step}.txt"));
        let line = format!("pwd -W | tee '{}'", proof.display());
        let said = session.ask(&line, &proof, LIMIT)?;
        println!("blocks: {step}: {said}");
        session.picture(&format!("17-{step}"))?;
        if real(Path::new(&said))? == real(&place)? {
            Ok(())
        } else {
            Err(format!("the {step} session is not in {}", place.display()))
        }
    };
    stroke(&[VK_CONTROL, VK_SHIFT, VK_D])?;
    prompt_after(&session, 2, "a prompt in the split")?;
    is_there(&session, "split")?;
    session.enter("exit")?;
    session.press(label(Text::Restart))?;
    is_there(&session, "restarted")?;
    stroke(&[VK_CONTROL, VK_D])?;
    session.named(label(Text::Restart))?;
    session.picture("17-ended")?;
    session.finish(Language::En)?;
    let title = blocks(session.app.root())?.title;
    session.open_again(program)?;
    session.press(&title)?;
    is_there(&session, "reopened")?;
    stroke(&[VK_ESCAPE])?;
    session.finish(Language::En).map(|_| ())
}
