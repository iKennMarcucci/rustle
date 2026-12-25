use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use rustle_core::shell::{MARKER_CODE, MarkerKind};
use rustle_pty::{ConsoleHost, PtyCallbacks, PtyHandle, PtySize, Purpose, SpawnSpec};
use rustle_shell::{INTEGRATION_FILES, LaunchRequest, ShellKind, ShellProfile, launch};
use rustle_windows::{Folder, fresh_environment, known_folder, shells};

use super::super::load::stamped;
use super::super::processes::created;
use crate::util::{XResult, io_context};

pub const CREATED: &str = "created";
pub const PROMPT: &str = "prompt";
pub const MARKED_PROMPT: &str = "marked-prompt";
pub const ASKED: &str = "asked ";
const CURSOR_QUESTION: &[u8] = b"\x1b[6n";
const CURSOR: &[u8] = b"\x1b[1;1R";
const KIND_QUESTION: &[u8] = b"\x1b[c";
const KIND: &[u8] = b"\x1b[?6c";
const LIMIT: Duration = Duration::from_secs(120);
const HISTORY: &str = "bare-history.txt";
const NONCE: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";
const POWERSHELL: [&str; 3] = ["-NoProfile", "-NoExit", "-Command"];

#[derive(Default)]
struct Listener {
    seen: Vec<u8>,
    prompt: Option<Vec<u8>>,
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
        let Some(prompt) = self.prompt.as_deref() else {
            return (answer, false);
        };
        if holds(bytes, KIND_QUESTION) {
            answer.extend(KIND);
        }
        self.seen.extend(bytes);
        let came = holds(&self.seen, prompt);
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
/// * `program` - `prompt` or `marked-prompt` with the id of a shell, or one of the suite's inner programs.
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
        [PROMPT, shell] => shell_of(shell, &folder, size).map(|(spec, shown)| (spec, Some(shown))),
        [MARKED_PROMPT, shell] => shell_of(shell, &folder, size)
            .and_then(|(spec, _)| marked(spec, &folder))
            .map(|(spec, shown)| (spec, Some(shown))),
        _ => tool(program, &folder, size).map(|spec| (spec, None)),
    }?;
    let waits = prompt.is_some();
    let asked = Arc::new(AtomicUsize::new(0));
    let mut listener = Listener {
        prompt,
        asked: Arc::clone(&asked),
        ..Listener::default()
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
    let said = match news.recv_timeout(LIMIT) {
        Ok(Some(prompt)) => format!("{started:.3} {CREATED}\n{prompt}"),
        Ok(None) if waits => return Err("the shell ended without a prompt".to_string()),
        Ok(None) => stamped(&format!("{ASKED}{}", asked.load(Ordering::Relaxed))),
        Err(_) => return Err(format!("nothing came of the program in {LIMIT:?}")),
    };
    OpenOptions::new()
        .append(true)
        .create(true)
        .open(notes)
        .and_then(|mut file| file.write_all(said.as_bytes()))
        .map_err(io_context("write the notes"))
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
    let kind = if launched.kind == ShellKind::Cmd {
        MarkerKind::PromptEnd
    } else {
        MarkerKind::EditorReady
    };
    let marker = format!("{MARKER_CODE};{NONCE};{}", char::from(kind.code()));
    Ok((spec, marker.into_bytes()))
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
    }
}
