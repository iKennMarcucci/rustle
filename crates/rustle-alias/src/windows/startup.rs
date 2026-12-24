use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::book::{FsError, RcRemoval, RcStatus};
use crate::rc::{BASH_LOGIN_FILES, BASH_RC, RC_MARK, RcShell, RcState, RcTarget, Refusal};

pub const POWERSHELL_FILE: &str = "aliases.ps1";
pub const BASH_FILE: &str = "aliases.bash";

const POWERSHELL_FOLDER: &str = "PowerShell";
const WINDOWS_POWERSHELL_FOLDER: &str = "WindowsPowerShell";
const PROFILE: &str = "Microsoft.PowerShell_profile.ps1";
const BREAK_ADDED: &str = " (after a new line)";
const UTF8_MARK: &[u8] = &[0xef, 0xbb, 0xbf];
const UTF16_MARK: &[u8] = &[0xff, 0xfe];
const UTF32_MARK: &[u8] = &[0xff, 0xfe, 0, 0];
const UTF16_BIG_MARK: &[u8] = &[0xfe, 0xff];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartupError {
    Refused(Refusal),
    Fs(FsError),
}

pub trait StartupFs {
    /// Reads the bytes of a file that Rustle may change.
    ///
    /// # Arguments
    /// * `path` - The file.
    ///
    /// # Returns
    /// The bytes, or `None` when the file does not exist.
    ///
    /// # Errors
    /// Returns why Rustle leaves the file alone, or why it could not be read.
    fn read_bytes(&self, path: &Path) -> Result<Option<Vec<u8>>, StartupError>;

    /// Replaces the file in one step, creating its folder when it is missing.
    ///
    /// # Arguments
    /// * `path` - The file.
    /// * `bytes` - The new contents.
    ///
    /// # Errors
    /// Returns why the file could not be written; nothing is changed then.
    fn write_bytes(&self, path: &Path, bytes: &[u8]) -> Result<(), FsError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupText<'a> {
    bytes: &'a [u8],
    start: usize,
    wide: bool,
}

impl<'a> StartupText<'a> {
    /// Finds out how a startup file is written.
    ///
    /// # Arguments
    /// * `bytes` - The file.
    ///
    /// # Returns
    /// The text, or `None` when it is neither UTF-16 LE nor made of single bytes that hold ASCII as it is.
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        let (start, wide) = if bytes.starts_with(UTF32_MARK) || bytes.starts_with(UTF16_BIG_MARK) {
            return None;
        } else if bytes.starts_with(UTF16_MARK) {
            (UTF16_MARK.len(), true)
        } else if bytes.starts_with(UTF8_MARK) {
            (UTF8_MARK.len(), false)
        } else {
            (0, false)
        };
        let readable = if wide {
            bytes.len().is_multiple_of(2)
        } else {
            !bytes.contains(&0)
        };
        readable.then_some(Self { bytes, start, wide })
    }

    /// Tells how the file loads the aliases of a shell.
    ///
    /// # Arguments
    /// * `shell` - The shell that runs the file.
    ///
    /// # Returns
    /// `Installed` for Rustle's marked line, `Manual` for a line of the user's own, else `Absent`.
    pub fn state(&self, shell: RcShell) -> RcState {
        let lines: Vec<String> = self.lines().map(|line| self.decode(line)).collect();
        if lines.iter().any(|line| is_ours(line, shell)) {
            RcState::Installed
        } else if lines.iter().any(|line| loads_aliases(line, shell)) {
            RcState::Manual
        } else {
            RcState::Absent
        }
    }

    /// Adds Rustle's line at the end, in the file's own encoding and with its own line breaks.
    ///
    /// # Arguments
    /// * `line` - The line, only ASCII.
    /// * `shell` - The shell that runs the file.
    ///
    /// # Returns
    /// The new bytes; the line says so when it had to end the one before it, so that removing it finds the way back.
    pub fn with_line(&self, line: &str, shell: RcShell) -> Vec<u8> {
        let mut bytes = self.bytes.to_vec();
        let text = self.decode(self.start..self.bytes.len());
        let returns = text.contains("\r\n") || text.ends_with('\r');
        let newline = match (returns, text.contains('\n'), shell) {
            (true, _, _) | (false, false, RcShell::PowerShell | RcShell::WindowsPowerShell) => {
                "\r\n"
            }
            _ => "\n",
        };
        let added = if text.is_empty() || text.ends_with('\n') {
            format!("{line}{newline}")
        } else {
            format!("{newline}{line}{BREAK_ADDED}{newline}")
        };
        bytes.extend(self.encode(&added));
        bytes
    }

    /// Takes Rustle's lines out, leaving every other byte in place, what was written right behind them too.
    ///
    /// # Arguments
    /// * `shell` - The shell that runs the file.
    ///
    /// # Returns
    /// The bytes as they were before the line was added, and what came after it.
    pub fn without_line(&self, shell: RcShell) -> Vec<u8> {
        let mut bytes = self.bytes[..self.start].to_vec();
        for line in self.lines() {
            let (own, break_added) = self.own_part(line.clone(), shell);
            if break_added && own == self.bytes.len() {
                let added = ["\r\n", "\n"]
                    .map(|newline| self.encode(newline))
                    .into_iter()
                    .find(|newline| bytes[self.start..].ends_with(newline));
                bytes.truncate(bytes.len() - added.map_or(0, |newline| newline.len()));
            }
            bytes.extend_from_slice(&self.bytes[own..line.end]);
        }
        bytes
    }

    /// Finds how much of a line Rustle wrote.
    ///
    /// # Arguments
    /// * `line` - The bytes of the line, its break included.
    /// * `shell` - The shell that runs the file.
    ///
    /// # Returns
    /// Where Rustle's part ends, which is the start for a line of the user's, and whether Rustle ended the line before it.
    fn own_part(&self, line: Range<usize>, shell: RcShell) -> (usize, bool) {
        if !is_ours(&self.decode(line.clone()), shell) {
            return (line.start, false);
        }
        let mark = self.encode(RC_MARK);
        let starts = |at: usize, text: &[u8]| self.bytes[at..line.end].starts_with(text);
        let found = line
            .clone()
            .step_by(self.encode("\n").len())
            .find(|at| starts(*at, &mark))
            .unwrap_or(line.start);
        let break_mark = self.encode(BREAK_ADDED);
        let mut own = found + mark.len();
        let break_added = starts(own, &break_mark);
        if break_added {
            own += break_mark.len();
        }
        let rest = self.decode(own..line.end);
        if rest.trim().is_empty() {
            own = line.end;
        } else if rest.starts_with(char::is_whitespace) {
            own = found;
        }
        (own, break_added)
    }

    /// Splits the text after the encoding mark into lines.
    ///
    /// # Returns
    /// The bytes of each line, its break included.
    fn lines(&self) -> impl Iterator<Item = Range<usize>> {
        let newline = self.encode("\n");
        let mut from = self.start;
        std::iter::from_fn(move || {
            if from >= self.bytes.len() {
                return None;
            }
            let to = self.bytes[from..]
                .chunks(newline.len())
                .position(|unit| unit == newline)
                .map_or(self.bytes.len(), |at| from + (at + 1) * newline.len());
            Some(std::mem::replace(&mut from, to)..to)
        })
    }

    /// Reads bytes of the file as text; what is not ASCII may come out changed.
    ///
    /// # Arguments
    /// * `range` - The bytes.
    ///
    /// # Returns
    /// The text, only to be compared with ASCII.
    fn decode(&self, range: Range<usize>) -> String {
        let bytes = &self.bytes[range];
        if self.wide {
            let units: Vec<u16> = bytes
                .as_chunks()
                .0
                .iter()
                .map(|unit| u16::from_le_bytes(*unit))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        }
    }

    /// Writes ASCII text the way the file is written.
    ///
    /// # Arguments
    /// * `text` - The text.
    ///
    /// # Returns
    /// Its bytes.
    fn encode(&self, text: &str) -> Vec<u8> {
        if self.wide {
            text.encode_utf16().flat_map(u16::to_le_bytes).collect()
        } else {
            text.as_bytes().to_vec()
        }
    }
}

/// Tells whether a line loads the aliases of a shell.
///
/// # Arguments
/// * `line` - The line.
/// * `shell` - The shell.
///
/// # Returns
/// True for an active line that names Rustle and the file generated for that shell.
fn loads_aliases(line: &str, shell: RcShell) -> bool {
    let line = line.to_ascii_lowercase();
    !line.trim_start().starts_with('#') && line.contains("rustle") && line.contains(file_of(shell))
}

/// Tells whether a line is the one Rustle adds.
///
/// # Arguments
/// * `line` - The line.
/// * `shell` - The shell.
///
/// # Returns
/// True for a line that loads the aliases and carries the mark.
fn is_ours(line: &str, shell: RcShell) -> bool {
    loads_aliases(line, shell) && line.contains(RC_MARK)
}

/// Names the generated file a shell loads.
///
/// # Arguments
/// * `shell` - The shell.
///
/// # Returns
/// `aliases.ps1` or `aliases.bash`.
fn file_of(shell: RcShell) -> &'static str {
    match shell {
        RcShell::PowerShell | RcShell::WindowsPowerShell => POWERSHELL_FILE,
        RcShell::GitBash | RcShell::Bash | RcShell::Zsh => BASH_FILE,
    }
}

/// Writes the line that loads the aliases in a startup file.
///
/// # Arguments
/// * `shell` - The shell that runs the file.
/// * `folder` - Where the generated files are, or `None` for the usual folder, which the line names through a variable.
///
/// # Returns
/// The line, which does nothing when Rustle is gone.
pub fn loader_line(shell: RcShell, folder: Option<&Path>) -> String {
    let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
    let file = file_of(shell);
    match shell {
        RcShell::PowerShell | RcShell::WindowsPowerShell => {
            let folder = folder.unwrap_or_else(|| r"$env:LOCALAPPDATA\Rustle\aliases".to_string());
            let path = format!(r#""{folder}\{file}""#);
            format!("if (Test-Path -LiteralPath {path}) {{ . {path} }} {RC_MARK}")
        }
        RcShell::GitBash | RcShell::Bash | RcShell::Zsh => {
            let folder = folder.map_or_else(
                || "$LOCALAPPDATA/Rustle/aliases".to_string(),
                |folder| folder.replace('\\', "/"),
            );
            let path = format!("\"{folder}/{file}\"");
            format!("[ -f {path} ] && . {path} {RC_MARK}")
        }
    }
}

/// Lists the startup files of Windows that Rustle offers to change.
///
/// # Arguments
/// * `fs` - The file system.
/// * `documents` - The user's documents folder, where both PowerShells keep their profile.
/// * `bash_home` - The folder Git Bash takes as home.
///
/// # Returns
/// The profile of PowerShell 7, the one of Windows PowerShell and the file Git Bash reads.
pub fn startup_targets(fs: &dyn StartupFs, documents: &Path, bash_home: &Path) -> [RcTarget; 3] {
    let profile = |shell, folder| RcTarget {
        shell,
        path: documents.join(folder).join(PROFILE),
    };
    [
        profile(RcShell::PowerShell, POWERSHELL_FOLDER),
        profile(RcShell::WindowsPowerShell, WINDOWS_POWERSHELL_FOLDER),
        RcTarget {
            shell: RcShell::GitBash,
            path: git_bash_rc(fs, bash_home),
        },
    ]
}

/// Finds the file an interactive Git Bash ends up reading.
///
/// # Arguments
/// * `fs` - The file system.
/// * `home` - The folder Git Bash takes as home.
///
/// # Returns
/// `.bashrc` when the login file loads it or there is none, because Git then writes one that does; else the login file, one Rustle cannot read included.
fn git_bash_rc(fs: &dyn StartupFs, home: &Path) -> PathBuf {
    for name in BASH_LOGIN_FILES {
        let login = home.join(name);
        match fs.read_bytes(&login) {
            Ok(None) => {}
            Ok(Some(bytes)) if String::from_utf8_lossy(&bytes).contains(BASH_RC) => break,
            _ => return login,
        }
    }
    home.join(BASH_RC)
}

/// Reads how a startup file loads the aliases.
///
/// # Arguments
/// * `fs` - The file system.
/// * `target` - The startup file.
///
/// # Returns
/// Its state, `Refused` when Rustle leaves the file alone.
///
/// # Errors
/// Returns why it could not be read.
pub fn startup_status(fs: &dyn StartupFs, target: &RcTarget) -> Result<RcStatus, FsError> {
    let state = match fs.read_bytes(&target.path) {
        Ok(None) => RcState::Missing,
        Ok(Some(bytes)) => match StartupText::new(&bytes) {
            Some(text) => text.state(target.shell),
            None => RcState::Refused(Refusal::Encoding),
        },
        Err(StartupError::Refused(refusal)) => RcState::Refused(refusal),
        Err(StartupError::Fs(error)) => return Err(error),
    };
    Ok(RcStatus {
        target: target.clone(),
        real: target.path.clone(),
        state,
    })
}

/// Adds or removes Rustle's line in a startup file, reading it right before writing.
///
/// # Arguments
/// * `fs` - The file system.
/// * `target` - The startup file.
/// * `line` - The line to add, or `None` to take it out.
///
/// # Errors
/// Returns why Rustle leaves the file alone, or why it could not be read or written; it is then as it was.
pub fn set_startup(
    fs: &dyn StartupFs,
    target: &RcTarget,
    line: Option<&str>,
) -> Result<(), StartupError> {
    let bytes = fs.read_bytes(&target.path)?.unwrap_or_default();
    let text = StartupText::new(&bytes).ok_or(StartupError::Refused(Refusal::Encoding))?;
    let changed = match line {
        Some(_) if text.state(target.shell) == RcState::Installed => return Ok(()),
        Some(line) => text.with_line(line, target.shell),
        None => text.without_line(target.shell),
    };
    if changed == bytes {
        return Ok(());
    }
    fs.write_bytes(&target.path, &changed)
        .map_err(StartupError::Fs)
}

/// Takes Rustle's line out of the startup files of Windows, for a purge.
///
/// # Arguments
/// * `fs` - The file system.
/// * `targets` - The startup files.
///
/// # Returns
/// What happened to each file that loads the aliases; one Rustle leaves alone is not listed, as its line does nothing without Rustle.
pub fn remove_startup_lines(fs: &dyn StartupFs, targets: &[RcTarget]) -> Vec<RcRemoval> {
    targets
        .iter()
        .filter_map(|target| {
            let path = target.path.clone();
            match startup_status(fs, target) {
                Ok(status) if status.state == RcState::Installed => {
                    Some(match set_startup(fs, target, None) {
                        Ok(()) => RcRemoval::Removed(path),
                        Err(StartupError::Fs(error)) => RcRemoval::Failed(error),
                        Err(StartupError::Refused(refusal)) => RcRemoval::Refused(path, refusal),
                    })
                }
                Ok(status) if status.state == RcState::Manual => Some(RcRemoval::KeptManual(path)),
                Ok(_) => None,
                Err(error) => Some(RcRemoval::Failed(error)),
            }
        })
        .collect()
}
