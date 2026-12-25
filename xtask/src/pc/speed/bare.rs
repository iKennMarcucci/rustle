use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use rustle_core::shell::{MARKER_CODE, MarkerKind, UNREAD_END};
use rustle_pty::{ConsoleHost, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_shell::{INTEGRATION_FILES, LaunchRequest, ShellKind, ShellProfile, launch};
use rustle_windows::{Folder, fresh_environment, known_folder, shells};

use super::super::load::stamped;
use super::super::processes::created;
use super::interrupt::{POWERSHELL_FLOOD, early};
use super::pane::soon;
use crate::util::{XResult, io_context};

pub const CREATED: &str = "created";
pub const PROMPT: &str = "prompt";
pub const MARKED_PROMPT: &str = "marked-prompt";
pub const STOPS: &str = "stops";
pub const STOPPED: &str = "stopped ";
pub const ASKED: &str = "asked ";
const CURSOR_QUESTION: &[u8] = b"\x1b[6n";
const CURSOR: &[u8] = b"\x1b[1;1R";
const KIND_QUESTION: &[u8] = b"\x1b[c";
const KIND: &[u8] = b"\x1b[?6c";
const LIMIT: Duration = Duration::from_secs(120);
const INTERRUPT: u8 = 3;
const HISTORY: &str = "bare-history.txt";
const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const POWERSHELL: [&str; 3] = ["-NoProfile", "-NoExit", "-Command"];

const UNREAD: MarkerKind = MarkerKind::Unread;
const STOP_ROUNDS: usize = 20;
const FLOWS: usize = 20_000;
const RUNS: Duration = Duration::from_millis(400);
const LONGER_EACH: Duration = Duration::from_millis(17);
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Listener {
    seen: Arc<Mutex<Vec<u8>>>,
    prompt: Option<Vec<u8>>,
    keeps: bool,
    asked: Arc<AtomicUsize>,
}

impl Listener {
    /// Answers the console host's questions, which it waits for, and looks for a prompt.
    ///
    /// # Arguments
    /// * `bytes` - What was just read.
    ///
    /// # Returns
    /// The answer, and whether the prompt has come with these bytes.
    fn hear(&mut self, bytes: &[u8]) -> (Vec<u8>, bool) {
        let mut answer = Vec::new();
        if bytes.ends_with(CURSOR_QUESTION) {
            self.asked.fetch_add(1, Ordering::Relaxed);
            answer.extend(CURSOR);
        }
        if self.prompt.is_none() && !self.keeps {
            return (answer, false);
        }
        if holds(bytes, KIND_QUESTION) {
            answer.extend(KIND);
        }
        let unread = [marker(UNREAD), marker(UNREAD) + ";"];
        if holds(bytes, unread[0].as_bytes()) {
            let whole_line = !holds(bytes, format!("{}\x07", unread[1]).as_bytes());
            answer.extend(UNREAD_END);
            answer.extend(whole_line.then_some(b'\r'));
        }
        let mut seen = locked(&self.seen);
        seen.extend(bytes);
        let came = self
            .prompt
            .as_ref()
            .is_some_and(|prompt| holds(&seen, prompt));
        if came {
            self.prompt = None;
        }
        (answer, came)
    }
}

/// Runs a program on Rustle's console host with nothing behind it that draws, parses or keeps its output.
///
/// # Arguments
/// * `notes` - Where the times go.
/// * `columns` - The columns of the console.
/// * `rows` - Its rows.
/// * `program` - `prompt`, `marked-prompt` or `stops` with the id of a shell, or one of the suite's inner programs.
///
/// # Errors
/// Returns an error when the host is another one or the program does not do what it should.
pub fn run(notes: &Path, columns: &str, rows: &str, program: &[&str]) -> XResult<()> {
    let number = |text: &str| -> XResult<u16> {
        text.parse()
            .map_err(|error| format!("{text} is not a size: {error}"))
    };
    let size = PtySize {
        cols: number(columns)?,
        rows: number(rows)?,
        cell_width: 8,
        cell_height: 16,
    };
    let folder = std::env::current_dir().map_err(io_context("find the folder"))?;
    let (spec, prompt) = match program {
        [PROMPT | STOPS, shell] => {
            shell_of(shell, &folder, size).map(|(spec, shown)| (spec, Some(shown)))
        }
        [MARKED_PROMPT, shell] => shell_of(shell, &folder, size)
            .and_then(|(spec, _)| marked(spec, &folder))
            .map(|(spec, shown)| (spec, Some(shown))),
        _ => tool(program, &folder, size).map(|spec| (spec, None)),
    }?;
    let shown = prompt.clone();
    let asked = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::new()));
    let mut listener = Listener {
        seen: Arc::clone(&seen),
        prompt,
        keeps: program.first() == Some(&STOPS),
        asked: Arc::clone(&asked),
    };
    let (told, news) = mpsc::channel();
    let ended = told.clone();
    let callbacks = PtyCallbacks {
        output: Box::new(move |bytes, writer| {
            let (answer, came) = listener.hear(bytes);
            writer.write(answer);
            if came {
                told.send(Some(stamped(PROMPT))).ok();
            }
        }),
        closed: Box::new(|| {}),
        exited: Box::new(move |_| {
            ended.send(None).ok();
        }),
    };
    let console = PtyHandle::spawn(spec, callbacks).map_err(io_context("start the program"))?;
    if console.console_host() != ConsoleHost::Bundled {
        return Err("another console host than Rustle's answered".to_string());
    }
    let started = created(console.pid())?.duration_since(SystemTime::UNIX_EPOCH);
    let started = started.unwrap_or_default().as_secs_f64() * 1000.0;
    let said = match (news.recv_timeout(LIMIT), &shown) {
        (Ok(Some(_)), Some(prompt)) if program.first() == Some(&STOPS) => {
            let running = stops(&console, &seen, prompt, false)?;
            let soon = stops(&console, &seen, prompt, true)?;
            stamped(&format!(
                "{STOPPED}{running} of {STOP_ROUNDS} times, and {soon} of {STOP_ROUNDS} times 50 to 500 ms after Enter"
            ))
        }
        (Ok(Some(prompt)), _) => format!("{started:.3} {CREATED}\n{prompt}"),
        (Ok(None), Some(_)) => return Err("the shell ended without a prompt".to_string()),
        (Ok(None), None) => stamped(&format!("{ASKED}{}", asked.load(Ordering::Relaxed))),
        (Err(_), _) => return Err(format!("nothing came of the program in {LIMIT:?}")),
    };
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(notes)
        .and_then(|mut file| file.write_all(said.as_bytes()))
        .map_err(io_context("write the notes"))
}

/// Stops a flood that PowerShell itself prints, again and again.
///
/// # Arguments
/// * `console` - The console, at a prompt.
/// * `seen` - What it prints.
/// * `prompt` - What its prompt shows.
/// * `at_once` - Presses soon after Enter instead of waiting until the flood runs.
///
/// # Returns
/// How often a single Ctrl+C was enough.
///
/// # Errors
/// Returns an error when the flood does not start or never stops.
fn stops(
    console: &PtyHandle,
    seen: &Mutex<Vec<u8>>,
    prompt: &[u8],
    at_once: bool,
) -> XResult<usize> {
    let mut once = 0;
    for round in 0..STOP_ROUNDS {
        locked(seen).clear();
        console.write(format!("{POWERSHELL_FLOOD}\r").into_bytes());
        if at_once {
            thread::sleep(early(round));
        } else {
            soon("starting the flood", LIMIT, || {
                Ok((locked(seen).len() > FLOWS).then_some(()))
            })?;
            thread::sleep(RUNS + LONGER_EACH * round as u32);
        }
        let stop = |limit: Duration| {
            locked(seen).clear();
            console.write(vec![INTERRUPT]);
            soon("stopping the flood", limit, || {
                Ok(holds(&locked(seen), prompt).then_some(()))
            })
        };
        if stop(PATIENCE).is_ok() {
            once += 1;
        } else {
            stop(PATIENCE).or_else(|_| stop(LIMIT))?;
        }
    }
    Ok(once)
}

/// Describes one of the suite's inner programs.
///
/// # Arguments
/// * `args` - The program and its arguments.
/// * `folder` - Where it runs.
/// * `size` - The console's size.
///
/// # Returns
/// How to start it.
///
/// # Errors
/// Returns an error when this program cannot be found.
fn tool(args: &[&str], folder: &Path, size: PtySize) -> XResult<SpawnSpec> {
    let args = ["pc", "inside"].iter().chain(args);
    Ok(SpawnSpec {
        purpose: Purpose::Pane,
        program: std::env::current_exe().map_err(io_context("find this program"))?,
        argv0: None,
        args: args.map(ToString::to_string).collect(),
        cwd: folder.to_path_buf(),
        env: Vec::new(),
        env_remove: Vec::new(),
        clear_env: false,
        size,
    })
}

/// Describes a shell as Rustle starts it for its suites, without Rustle's own integration.
///
/// # Arguments
/// * `id` - The shell's id.
/// * `folder` - Where its history and its home are.
/// * `size` - The console's size.
///
/// # Returns
/// How to start it and what its prompt shows.
///
/// # Errors
/// Returns an error when this PC does not have it.
fn shell_of(id: &str, folder: &Path, size: PtySize) -> XResult<(SpawnSpec, Vec<u8>)> {
    let ShellProfile {
        kind,
        program,
        mut args,
        ..
    } = shells()
        .into_iter()
        .find(|shell| shell.id == id)
        .ok_or_else(|| format!("this PC has no {id}"))?;
    let home = known_folder(Folder::Profile).ok_or("the user has no folder")?;
    let mut env = fresh_environment().map_err(io_context("read the environment"))?;
    env.push(("TERM".to_string(), "xterm-256color".to_string()));
    env.push(("CHERE_INVOKING".to_string(), "1".to_string()));
    let prompt = match kind {
        ShellKind::PowerShell => {
            args.extend(POWERSHELL.map(str::to_string));
            let history = folder.join(HISTORY);
            let history = history.display();
            args.push(format!("Set-PSReadLineOption -HistorySavePath '{history}'"));
            format!("PS {}>", home.display())
        }
        ShellKind::Cmd => {
            args.push("/d".to_string());
            format!("{}>", home.display())
        }
        _ => {
            env.push(("HOME".to_string(), folder.to_string_lossy().into_owned()));
            "$ ".to_string()
        }
    };
    let spec = SpawnSpec {
        purpose: Purpose::Pane,
        program,
        argv0: None,
        args,
        cwd: home,
        env,
        env_remove: Vec::new(),
        clear_env: true,
        size,
    };
    Ok((spec, prompt.into_bytes()))
}

/// Adds Rustle's own integration to a shell, to tell its part of the time from the rest of Rustle.
///
/// # Arguments
/// * `spec` - The shell.
/// * `folder` - Where the scripts go.
///
/// # Returns
/// How to start it and the marker that comes with its first prompt.
///
/// # Errors
/// Returns an error when a script cannot be written.
fn marked(mut spec: SpawnSpec, folder: &Path) -> XResult<(SpawnSpec, Vec<u8>)> {
    let scripts = folder.join("scripts");
    for file in INTEGRATION_FILES {
        let place = scripts.join(file.path);
        fs::create_dir_all(place.parent().unwrap_or(&scripts))
            .and_then(|()| fs::write(&place, file.contents))
            .map_err(io_context("write the integration"))?;
    }
    let run_file = folder.join("run");
    let launched = launch(LaunchRequest {
        program: &spec.program,
        args: &spec.args,
        integration_dir: &scripts,
        nonce: NONCE,
        inherited_zdotdir: None,
        aliases: None,
        run_file: Some(&run_file),
    });
    spec.args = launched.args;
    spec.env.extend(launched.env);
    let shown = marker(if launched.kind == ShellKind::Cmd {
        MarkerKind::PromptEnd
    } else {
        MarkerKind::EditorReady
    });
    Ok((spec, shown.into_bytes()))
}

/// Writes the start of one of the integration's markers.
///
/// # Arguments
/// * `kind` - The marker.
///
/// # Returns
/// Its text, up to its payload.
fn marker(kind: MarkerKind) -> String {
    format!("{MARKER_CODE};{NONCE};{}", char::from(kind.code()))
}

/// Locks a value, also after a panic of another thread.
///
/// # Arguments
/// * `value` - The value.
///
/// # Returns
/// The guard.
fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells whether some bytes hold others.
///
/// # Arguments
/// * `bytes` - The bytes.
/// * `wanted` - What to look for.
///
/// # Returns
/// True when they are there.
fn holds(bytes: &[u8], wanted: &[u8]) -> bool {
    bytes.windows(wanted.len()).any(|part| part == wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prompt_counts_once_also_when_it_comes_in_two_reads() {
        let mut listener = Listener {
            prompt: Some(b"PS C:\\>".to_vec()),
            ..Listener::default()
        };
        assert_eq!(listener.hear(b"\x1b[1t\x1b[c"), (KIND.to_vec(), false));
        assert_eq!(listener.hear(b"text PS C:"), (Vec::new(), false));
        assert_eq!(listener.hear(b"\\> \x1b[6n"), (CURSOR.to_vec(), true));
        assert_eq!(listener.hear(b"PS C:\\>"), (Vec::new(), false));
        assert_eq!(listener.asked.load(Ordering::Relaxed), 1);
        listener.prompt = Some(b"never".to_vec());
        let question = |payload: &str| format!("\x1b]{};{payload}\x07", marker(UNREAD));
        let (end, line) = (UNREAD_END.to_vec(), [UNREAD_END, b"\r"].concat());
        assert_eq!(listener.hear(question("").as_bytes()), (end, false));
        assert_eq!(listener.hear(question("6c").as_bytes()), (line, false));
    }
}
