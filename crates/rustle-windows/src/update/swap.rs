use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use rustle_update::{Installer, Problem, Version};

use super::program::version_of;
use super::release::{CONSOLE_FOLDER, PROGRAM, Release, is_console, new_folder, write_whole};
use super::{PATIENCE, clear, entry, is_held, patiently, until};

const CONSOLE_PIN: &str = include_str!("../../../../packaging/windows/conpty.toml");
const OLD: &str = "old";
const NEXT: &str = "next";
const JOURNAL: &str = "swap";
const CALLED_OFF: &str = "called-off";
const HELD: &str = "held";
const ADDED: &str = "+";
const REPLACED: &str = "=";

pub struct Install {
    running: Version,
    console: Option<&'static str>,
    environment: fn() -> Vec<(String, String)>,
}

struct Journal {
    from: Version,
    to: Version,
    files: Vec<(bool, String)>,
}

struct Place<'a> {
    staging: &'a Path,
    installed: &'a Path,
}

enum Step {
    Link { from: PathBuf, to: PathBuf },
    Rename { from: PathBuf, to: PathBuf },
    Remove(PathBuf),
}

impl Step {
    /// Carries out the step, which can be repeated.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn run(&self) -> io::Result<()> {
        let make_room = |path: &Path| match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        match self {
            Self::Link { from, to } => {
                fs::create_dir_all(to.parent().unwrap_or(to))?;
                make_room(to)?;
                fs::hard_link(from, to)
            }
            Self::Rename { from, to } => {
                fs::create_dir_all(to.parent().unwrap_or(to))?;
                fs::rename(from, to)
            }
            Self::Remove(path) => make_room(path),
        }
    }
}

impl Journal {
    /// Writes the journal as text.
    ///
    /// # Returns
    /// The two versions and a line per file, marked by whether it is new.
    fn text(&self) -> String {
        let mut text = format!("{}\n{}\n", self.from, self.to);
        for (added, name) in &self.files {
            text.push_str(if *added { ADDED } else { REPLACED });
            text.push_str(name);
            text.push('\n');
        }
        text
    }

    /// Reads a journal.
    ///
    /// # Arguments
    /// * `text` - What `text` wrote.
    ///
    /// # Returns
    /// The journal, or `None` for any other text.
    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        let from = Version::parse(lines.next()?)?;
        let to = Version::parse(lines.next()?)?;
        let files = lines
            .map(|line| {
                let (mark, name) = line.split_at_checked(1)?;
                Some((mark == ADDED, name.to_string()))
            })
            .collect::<Option<_>>()?;
        Some(Self { from, to, files })
    }
}

impl Place<'_> {
    /// Notes what is about to change, which is what a start after a power cut goes by.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    ///
    /// # Returns
    /// The journal: every file but those of a console host that is already there.
    ///
    /// # Errors
    /// Returns the I/O error, also when an earlier swap is not undone yet, no whole release waits or an old file is in use.
    fn begin(&self, running: &Version) -> io::Result<Journal> {
        self.repair(running)?;
        let release = Release::waiting(self.staging)
            .filter(|release| release.is_whole(self.staging))
            .ok_or(io::ErrorKind::InvalidData)?;
        let old = self.staging.join(OLD);
        patiently(|| clear_all(&old))?;
        let files = release
            .names()
            .into_iter()
            .map(|name| (!self.installed.join(name).exists(), name.to_string()))
            .filter(|(added, name)| *added || !is_console(name))
            .collect();
        let journal = Journal {
            from: running.clone(),
            to: release.version,
            files,
        };
        write_whole(&self.staging.join(JOURNAL), &journal.text())?;
        Ok(journal)
    }

    /// Puts a copy of a file in place in one step, so that its name never misses a file.
    ///
    /// # Arguments
    /// * `from` - The copy, which stays where it is.
    /// * `name` - The installed file.
    ///
    /// # Returns
    /// The steps.
    fn put(&self, from: PathBuf, name: &str) -> [Step; 2] {
        let next = self.staging.join(NEXT);
        [
            Step::Link {
                from,
                to: next.clone(),
            },
            Step::Rename {
                from: next,
                to: self.installed.join(name),
            },
        ]
    }

    /// Lists the steps that install the release.
    ///
    /// # Arguments
    /// * `journal` - What changes.
    ///
    /// # Returns
    /// For each file, a second name for the old one and then the new one in its place.
    fn forward(&self, journal: &Journal) -> Vec<Step> {
        let mut steps = Vec::new();
        for (added, name) in &journal.files {
            if !added {
                steps.push(Step::Link {
                    from: self.installed.join(name),
                    to: self.staging.join(OLD).join(name),
                });
            }
            steps.extend(self.put(new_folder(self.staging).join(name), name));
        }
        steps
    }

    /// Lists the steps that put back what was installed, whatever `forward` got to do.
    ///
    /// # Arguments
    /// * `journal` - What was changing.
    ///
    /// # Returns
    /// The steps of each file that changed, the last one first.
    fn backward(&self, journal: &Journal) -> Vec<Vec<Step>> {
        let changed = journal.files.iter().rev().filter_map(|(added, name)| {
            let (old, installed) = (self.staging.join(OLD).join(name), self.installed.join(name));
            if *added {
                Some(vec![Step::Remove(installed)])
            } else {
                (old.exists() && !is_same(&old, &installed)).then(|| self.put(old, name).into())
            }
        });
        changed.collect()
    }

    /// Puts back every file it can and closes the journal when that was all of them.
    ///
    /// # Arguments
    /// * `journal` - What was changing.
    ///
    /// # Errors
    /// Returns the first I/O error; the journal stays then.
    fn undo(&self, journal: &Journal) -> io::Result<()> {
        let deadline = Instant::now() + PATIENCE;
        let mut outcome = Ok(());
        for steps in self.backward(journal) {
            outcome = outcome.and(run_all(&steps, deadline));
        }
        outcome?;
        for (_, name) in journal.files.iter().filter(|(added, _)| *added) {
            let folders = Path::new(name).ancestors().skip(1);
            for folder in folders.filter(|folder| !folder.as_os_str().is_empty()) {
                let _ = fs::remove_dir(self.installed.join(folder));
            }
        }
        self.close()
    }

    /// Reads why the last swap was called off and forgets it.
    ///
    /// # Returns
    /// The reason, or `None` when none was since the last time.
    fn called_off(&self) -> Option<Problem> {
        let note = self.staging.join(CALLED_OFF);
        let told = fs::read_to_string(&note).ok()?;
        let _ = patiently(|| fs::remove_file(&note));
        Some(if told == HELD {
            Problem::FilesInUse
        } else {
            Problem::InstallFailed
        })
    }

    /// Closes the journal: the folder is whole again.
    ///
    /// # Errors
    /// Returns the I/O error.
    fn close(&self) -> io::Result<()> {
        patiently(|| Step::Remove(self.staging.join(JOURNAL)).run())
    }

    /// Ends what a swap that was cut short left half-way.
    ///
    /// # Arguments
    /// * `running` - The version that started, which says how far the swap got: the program goes last.
    ///
    /// # Errors
    /// Returns the I/O error when the old files cannot be put back yet.
    fn repair(&self, running: &Version) -> io::Result<()> {
        let Ok(text) = fs::read_to_string(self.staging.join(JOURNAL)) else {
            return Ok(());
        };
        match Journal::parse(&text) {
            Some(journal) if journal.to != *running && journal.from == *running => {
                self.undo(&journal)
            }
            _ => self.close(),
        }
    }

    /// Removes the console hosts of other versions, each only once nothing uses it.
    ///
    /// # Arguments
    /// * `wanted` - The version this program uses.
    fn sweep_consoles(&self, wanted: &str) {
        let old = self.staging.join(OLD);
        let Ok(entries) = fs::read_dir(self.installed.join(CONSOLE_FOLDER)) else {
            return;
        };
        for entry in entries
            .flatten()
            .filter(|entry| entry.file_name() != wanted && !is_in_use(&entry.path()))
        {
            if fs::create_dir_all(&old).is_ok() {
                let _ = fs::rename(entry.path(), old.join(entry.file_name()));
            }
        }
    }
}

/// Tells whether a program runs from a folder or has a library of it loaded.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// True when Windows lets nobody write to one of its files.
fn is_in_use(folder: &Path) -> bool {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| OpenOptions::new().write(true).open(entry.path()).is_err())
}

/// Tells whether two files hold the same.
///
/// # Arguments
/// * `one` - A file.
/// * `other` - The other one.
///
/// # Returns
/// False also when one cannot be read.
fn is_same(one: &Path, other: &Path) -> bool {
    match (fs::read(one), fs::read(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => false,
    }
}

/// Carries out steps in order, waiting a bounded time for files that others hold.
///
/// # Arguments
/// * `steps` - The steps.
/// * `deadline` - When to stop waiting.
///
/// # Errors
/// Returns the I/O error of the first one that failed.
fn run_all(steps: &[Step], deadline: Instant) -> io::Result<()> {
    steps
        .iter()
        .try_for_each(|step| until(deadline, || step.run()))
}

/// Removes a folder and says whether something kept it.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Errors
/// Returns `ResourceBusy` while a program runs from it or holds a file in it.
fn clear_all(folder: &Path) -> io::Result<()> {
    clear(folder);
    if fs::symlink_metadata(folder).is_ok() {
        Err(io::ErrorKind::ResourceBusy.into())
    } else {
        Ok(())
    }
}

/// Reads the version of the console host this program uses, which names its folder.
///
/// # Returns
/// The version.
fn console_version() -> Option<&'static str> {
    CONSOLE_PIN
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "version")
        .map(|(_, value)| value.trim().trim_matches('"'))
}

/// Tells whether an update went in after a program was loaded, which then is not the installed one any more.
///
/// # Arguments
/// * `installed` - The folder it was loaded from.
/// * `running` - Its version.
///
/// # Returns
/// True when the program there says another version.
fn is_replaced(installed: &Path, running: &Version) -> bool {
    version_of(&installed.join(PROGRAM)).is_some_and(|found| found != *running)
}

/// Tells the user's side of an error that called a swap off.
///
/// # Arguments
/// * `error` - The I/O error.
///
/// # Returns
/// `FilesInUse` when another program was the cause, else `InstallFailed`.
fn problem_of(error: &io::Error) -> Problem {
    if is_held(error) {
        Problem::FilesInUse
    } else {
        Problem::InstallFailed
    }
}

impl Install {
    /// Makes an installer.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    /// * `environment` - Gives the variables the new copy starts with.
    ///
    /// # Returns
    /// The installer.
    pub fn new(running: Version, environment: fn() -> Vec<(String, String)>) -> Self {
        Self {
            running,
            console: console_version(),
            environment,
        }
    }

    /// Puts back what a swap that was cut short had changed, so that nothing where updates wait is needed any more.
    ///
    /// # Arguments
    /// * `staging` - Where updates wait.
    /// * `installed` - The program folder.
    ///
    /// # Errors
    /// Returns the I/O error while an old file cannot go back; the release that waits is forgotten all the same.
    pub fn make_whole(&self, staging: &Path, installed: &Path) -> io::Result<()> {
        if is_replaced(installed, &self.running) {
            return Ok(());
        }
        Place { staging, installed }
            .repair(&self.running)
            .inspect_err(|_| Release::forget(staging))
    }

    /// Starts the version an update installed while this copy waited for the older one to end.
    ///
    /// # Arguments
    /// * `leave` - Called before that, so that the other one does not take this one for the Rustle in use.
    ///
    /// # Returns
    /// True when it did, with what this copy was asked to open; this one must end then.
    pub fn gives_way(&self, leave: impl FnOnce()) -> bool {
        let Ok(program) = std::env::current_exe() else {
            return false;
        };
        let folder = program.parent().unwrap_or(&program);
        if !is_replaced(folder, &self.running) {
            return false;
        }
        leave();
        self.installed_program(folder)
            .args(std::env::args_os().skip(1))
            .spawn()
            .is_ok()
    }

    /// Prepares the start of the installed version, which then does not depend on this copy.
    ///
    /// # Arguments
    /// * `folder` - Where it is installed.
    ///
    /// # Returns
    /// The command.
    fn installed_program(&self, folder: &Path) -> Command {
        let mut command = Command::new(folder.join(PROGRAM));
        command
            .env_clear()
            .envs((self.environment)())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        command
    }
}

impl Installer for Install {
    fn swap(&self, staging: &Path, installed: &Path) -> Result<(), Problem> {
        if is_replaced(installed, &self.running) {
            return Err(Problem::InstallFailed);
        }
        let place = Place { staging, installed };
        let outcome = place.begin(&self.running).and_then(|journal| {
            run_all(&place.forward(&journal), Instant::now() + PATIENCE).inspect_err(|_| {
                let _ = place.undo(&journal);
            })?;
            let _ = place.close();
            Ok(journal.to)
        });
        match outcome {
            Ok(version) => {
                let _ = entry::note(installed, &version);
                Ok(())
            }
            Err(error) => {
                let problem = problem_of(&error);
                let held = if is_held(&error) { HELD } else { "" };
                let _ = write_whole(&staging.join(CALLED_OFF), held);
                Err(problem)
            }
        }
    }

    fn settle(&self, staging: &Path, installed: &Path) -> Option<Problem> {
        if is_replaced(installed, &self.running) {
            return None;
        }
        let place = Place { staging, installed };
        let called_off = place.called_off();
        if let Err(error) = place.repair(&self.running) {
            return Some(problem_of(&error));
        }
        let _ = entry::note(installed, &self.running);
        if let Some(wanted) = self.console {
            place.sweep_consoles(wanted);
        }
        let _ = patiently(|| clear_all(&staging.join(OLD)));
        called_off
    }

    fn discard(&self, path: &Path) {
        if path.join(JOURNAL).exists() {
            Release::forget(path);
        } else {
            clear(path);
        }
    }

    fn relaunch(&self, bundle: &Path, _leftover: &Path) -> Result<(), Problem> {
        self.installed_program(bundle)
            .current_dir(bundle)
            .spawn()
            .map(|_| ())
            .map_err(|_| Problem::InstallFailed)
    }
}

#[cfg(test)]
mod tests;
