use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_core::ports::SecretStore;
use rustle_core::secret::{KEYCHAIN_VARIABLE, Service};
use rustle_store::{FILE_HEADER, RUNS_DIR, decode_frame};
use rustle_windows::SecretVault;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_CONTROL, VK_RETURN, VK_TAB};

use super::desktop::{Control, Desktop, click, point_at, strike, wait_for};
use super::hands::{wheel, write};
use super::live::{Session, all_gone, label, readable, variables};
use super::processes::Process;
use crate::util::{XResult, io_context};

const REPLY: Duration = Duration::from_secs(10);
const FIRST_RUN: Duration = Duration::from_secs(45);
const NEXT_MINUTE: Duration = Duration::from_secs(90);
const MOMENT: Duration = Duration::from_millis(1_500);
const MOST_TURNS: usize = 25;
const TABS_TO_COMMAND: usize = 3;
const EVERY_MINUTE: &str = "* * * * *";
const SECRET: &str = "Zq7-suite-secret-ñ€";
const HIDDEN: &str = "it is ******";
const FRAME_HEADER: usize = 13;

pub struct Board<'a> {
    desktop: &'a Desktop,
    pub session: Session<'a>,
    pub language: Language,
}

/// Makes a job with the keyboard and others with the mouse, then runs, pauses, resumes and stops them.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let board = Board::open(program, "", &desktop, folder, Language::En, Text::TabJobs)?;
    let quiet = board.session.app.family()?;
    board.session.picture("jobs-empty")?;

    let greeting = board.file("greeting.txt");
    board.press(Text::NewJob)?;
    write("Typed ñ")?;
    for _ in 0..TABS_TO_COMMAND {
        strike(&[VK_TAB])?;
    }
    write(&format!(
        "\"Hello ñ € from $($PSVersionTable.PSVersion)\" | Tee-Object '{}'",
        greeting.display()
    ))?;
    board.session.picture("jobs-form")?;
    strike(&[VK_CONTROL, VK_RETURN])?;
    board.play("Typed ñ")?;
    let said = board.reads(&greeting, FIRST_RUN)?;
    println!("jobs: a job typed with the keyboard ran in a session: {said:?}");
    board.session.picture("jobs-visible-run")?;

    let ticks = board.file("ticks.txt");
    board.press(Text::NewJob)?;
    write("Clicked")?;
    board.press(Text::JobShell)?;
    board.session.picture("jobs-form-shells")?;
    board.session.press("Git Bash")?;
    board.command(&format!(
        "for i in $(seq 900); do echo tick $i; echo $i >> '{}'; sleep 0.1; done",
        ticks.to_string_lossy().replace('\\', "/")
    ))?;
    board.reach(Text::ModeBackground)?;
    board.session.picture("jobs-form-end")?;
    board.press(Text::Save)?;
    board.play("Clicked")?;
    board.grows(&ticks)?;
    board.button("Clicked", Text::PauseRun)?;
    thread::sleep(MOMENT);
    board.stands_still(&ticks)?;
    board.session.picture("jobs-paused")?;
    board.button("Clicked", Text::ResumeRun)?;
    board.grows(&ticks)?;
    println!("jobs: a run in the background paused and went on");
    let mut family = board.beyond(&quiet)?;
    if family.is_empty() {
        return Err("the job runs without a program of its own".to_string());
    }
    let running = family.len();
    board.stop("Clicked", &ticks)?;
    family.extend(board.beyond(&quiet)?);
    all_gone(&family)?;
    println!("jobs: Stop ended the {running} programs of the job");

    let kept = board.file("kept.txt");
    board.press(Text::NewJob)?;
    write("Kept")?;
    board.command(&format!(
        "1..900 | ForEach-Object {{ \"tick $_\"; Add-Content '{}' $_; Start-Sleep -Milliseconds 100 }}",
        kept.display()
    ))?;
    board.reach(Text::ModeBackground)?;
    board.press(Text::Save)?;
    board.play("Kept")?;
    board.grows(&kept)?;
    board.running("Kept")?;
    board.session.picture("jobs-kept-run")?;
    board.press(Text::TabSessions)?;
    board.session.press(label(Text::CloseSession))?;
    board.session.picture("jobs-close-session")?;
    board.press(Text::KeepRunning)?;
    board.grows(&kept)?;
    println!("jobs: a run went on after its session closed");
    board.press(Text::TabJobs)?;
    board.stop("Kept", &kept)?;
    board.press_named("Clicked")?;
    board.session.picture("jobs-history")?;
    let ended = board.session.close()?;
    println!("jobs: closing the window ended {ended} programs");
    Ok(())
}

/// Runs a job with a secret of Credential Manager and looks for it in everything Rustle wrote.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work, once no credential of the suite is left.
pub fn secret(program: &Path, folder: &Path) -> XResult<()> {
    let vault = variables(folder)
        .into_iter()
        .find(|(name, _)| *name == KEYCHAIN_VARIABLE)
        .map(|(_, prefix)| SecretVault::throwaway(&prefix.to_string_lossy()))
        .ok_or("the suites have no prefix for credentials")?;
    let clean = |when: &str| {
        vault
            .delete_all(Service::Jobs)
            .map_err(|error| format!("could not clean the credentials {when}: {error:?}"))
    };
    clean("before")?;
    let done = use_secret(program, folder);
    let left = clean("after")?;
    done?;
    if left > 0 {
        return Err(format!("deleting the job left {left} credentials"));
    }
    println!("job-secret: deleting the job removed its credential");
    Ok(())
}

/// Makes, runs and deletes the job of `secret`.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
fn use_secret(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let board = Board::open(program, "", &desktop, folder, Language::En, Text::TabJobs)?;
    let length = board.file("length.txt");
    board.press(Text::NewJob)?;
    write("Vault")?;
    let command = |name: &str| {
        let file = length.display();
        format!("\"{{{{{name}}}}}\".Length | Out-File '{file}'; \"it is {{{{{name}}}}}\"")
    };
    board.command(&command("token"))?;
    board.reach(Text::SecretVariable)?;
    board.reach(Text::SaveInKeychain)?;
    write(SECRET)?;
    board.session.picture("job-secret-form")?;
    board.reach(Text::ModeBackground)?;
    strike(&[VK_CONTROL, VK_RETURN])?;
    for _ in 0..2 {
        board.gets_the_secret(&length)?;
    }
    println!("job-secret: the step got the whole secret without a question");
    board.button("Vault", Text::JobOptions)?;
    board.press(Text::Edit)?;
    board.press(Text::StepPlaceholder)?;
    strike(&[VK_CONTROL, VK_A])?;
    write(&command("TOKEN"))?;
    board.session.picture("job-secret-renamed")?;
    strike(&[VK_CONTROL, VK_RETURN])?;
    board.gets_the_secret(&length)?;
    println!("job-secret: the secret followed its variable from token to TOKEN");
    thread::sleep(MOMENT);
    board.press_named("Vault")?;
    board.session.picture("job-secret-history")?;
    board.oldest_run()?;
    board.session.picture("job-secret-log")?;
    let wide: Vec<u8> = SECRET.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let files = holding(board.session.app.root(), &[SECRET.as_bytes(), &wide])?;
    if !files.is_empty() {
        return Err(format!("the secret is in {files:?}"));
    }
    let mut masked = holding(board.session.app.root(), &[HIDDEN.as_bytes()])?;
    masked.retain(|file| file.iter().any(|part| part == RUNS_DIR));
    if masked.is_empty() {
        return Err("the search does not see the saved output of the runs".to_string());
    }
    println!("job-secret: no file of Rustle holds the secret, its saved output included");
    board.press(Text::Back)?;
    board.button("Vault", Text::JobOptions)?;
    board.press(Text::Delete)?;
    board.press(Text::Delete)?;
    wait_for("deleting the job", REPLY, || {
        board.find("Vault").ok()?.is_empty().then_some(())
    })?;
    board.session.close()?;
    Ok(())
}

/// Lets a schedule start a job, in Spanish, and opens the history it leaves.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn clock(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let board = Board::open(program, "", &desktop, folder, Language::Es, Text::TabJobs)?;
    let clock = board.file("clock.txt");
    board.press(Text::NewJob)?;
    write("Reloj")?;
    board.press(Text::JobShell)?;
    board.press(Text::CommandPrompt)?;
    board.command(&format!(
        "(if defined NoDefaultCurrentDirectoryInExePath (echo seen) else echo %TIME%) >> \"{}\" & echo mañana",
        clock.display()
    ))?;
    board.session.picture("es-jobs-form")?;
    board.reach(Text::ModeBackground)?;
    board.reach(Text::ScheduleCron)?;
    write(EVERY_MINUTE)?;
    board.session.picture("es-jobs-form-end")?;
    board.press(Text::Save)?;
    board.session.picture("es-jobs-list")?;
    let at = board.reads(&clock, NEXT_MINUTE)?;
    println!("job-clock: the schedule ran the job at {at:?}");
    board.beside("Reloj", Text::RunJob)?;
    board.press_named("Reloj")?;
    board.session.picture("es-jobs-history")?;
    board.oldest_run()?;
    board.session.picture("es-jobs-log")?;
    board.press(Text::RunAgain)?;
    board.session.picture("es-jobs-run")?;
    let runs = fs::read_to_string(&clock).map_err(io_context("read the runs"))?;
    if runs.contains("seen") {
        return Err("a job sees where Rustle was told to look for programs".to_string());
    }
    board.session.close_in(Language::Es)?;
    Ok(())
}

impl<'a> Board<'a> {
    /// Opens Rustle on a tab in a language.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the default shell, empty for the best one.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    /// * `language` - The language.
    /// * `tab` - The tab's text.
    ///
    /// # Returns
    /// The board.
    ///
    /// # Errors
    /// Returns an error when the window or the tab does not open.
    pub fn open(
        program: &Path,
        shell: &str,
        desktop: &'a Desktop,
        folder: &'a Path,
        language: Language,
        tab: Text,
    ) -> XResult<Self> {
        let session = Session::open(program, shell, desktop, folder)?;
        if language != Language::En {
            session.press(label(Text::AppMenu))?;
            session.press(label(Text::LanguageMenu))?;
            session.press(language.native_name())?;
        }
        let board = Self {
            desktop,
            session,
            language,
        };
        board.press(tab)?;
        Ok(board)
    }

    /// Names a file of this run.
    ///
    /// # Arguments
    /// * `name` - Its name.
    ///
    /// # Returns
    /// Its path in the run's own folder.
    pub fn file(&self, name: &str) -> PathBuf {
        self.session.app.root().join(name)
    }

    /// Finds the controls with a name, wherever the form or the list has scrolled them.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Returns
    /// The controls, from the top.
    ///
    /// # Errors
    /// Returns an error when the window does not answer.
    pub fn find(&self, name: &str) -> XResult<Vec<Control>> {
        let mut found = self.desktop.controls(self.session.window)?;
        found.retain(|control| control.name == name && control.area.right > control.area.left);
        found.sort_by_key(|control| control.area.top);
        Ok(found)
    }

    /// Clicks the control with a text.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    pub fn press(&self, key: Text) -> XResult<()> {
        self.press_named(text(Platform::Windows, self.language, key))
    }

    /// Clicks the control with a name.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    pub fn press_named(&self, name: &str) -> XResult<()> {
        self.session.press(name)
    }

    /// Scrolls the form until a control can be clicked and clicks it.
    ///
    /// # Arguments
    /// * `key` - The control's text.
    ///
    /// # Errors
    /// Returns an error when the form has no such control.
    fn reach(&self, key: Text) -> XResult<()> {
        let name = text(Platform::Windows, self.language, key);
        let save = text(Platform::Windows, self.language, Text::Save);
        for _ in 0..MOST_TURNS {
            let floor = self.find(save)?;
            let floor = floor.last().ok_or("the form is not open")?.area;
            let found = self.find(name)?;
            if let Some(control) = found.last()
                && control.area.bottom < floor.top
            {
                return center(control).and_then(|()| click());
            }
            point_at(floor.left, floor.top - (floor.bottom - floor.top) * 4)?;
            wheel(-1)?;
        }
        Err(format!("the form never showed \"{name}\""))
    }

    /// Types the command of the only step.
    ///
    /// # Arguments
    /// * `command` - The command.
    ///
    /// # Errors
    /// Returns an error when the form does not show it.
    fn command(&self, command: &str) -> XResult<()> {
        self.press(Text::StepPlaceholder)?;
        write(command)
    }

    /// Finds a button on the row of a job.
    ///
    /// # Arguments
    /// * `job` - The job's name.
    /// * `key` - The button's text.
    ///
    /// # Returns
    /// The button.
    ///
    /// # Errors
    /// Returns an error when the row or its button does not appear.
    fn beside(&self, job: &str, key: Text) -> XResult<Control> {
        let name = text(Platform::Windows, self.language, key);
        wait_for(&format!("showing \"{name}\" beside {job}"), REPLY, || {
            let row = self.find(job).ok()?.pop()?.area;
            self.find(name).ok()?.into_iter().find(|button| {
                let middle = i32::midpoint(button.area.top, button.area.bottom);
                (row.top..row.bottom).contains(&middle)
            })
        })
    }

    /// Clicks a button on the row of a job.
    ///
    /// # Arguments
    /// * `job` - The job's name.
    /// * `key` - The button's text.
    ///
    /// # Errors
    /// Returns an error when the row or its button does not appear.
    fn button(&self, job: &str, key: Text) -> XResult<()> {
        center(&self.beside(job, key)?)?;
        click()
    }

    /// Runs a job from its row, on the Jobs tab.
    ///
    /// # Arguments
    /// * `job` - The job's name.
    ///
    /// # Errors
    /// Returns an error when the job is not there.
    fn play(&self, job: &str) -> XResult<()> {
        self.press(Text::TabJobs)?;
        self.button(job, Text::RunJob)
    }

    /// Runs the job of `secret` and checks that its step gets the whole secret with no question.
    ///
    /// # Arguments
    /// * `length` - The file where the step writes how many characters it got.
    ///
    /// # Errors
    /// Returns an error when it gets anything else.
    fn gets_the_secret(&self, length: &Path) -> XResult<()> {
        let expected = SECRET.chars().count().to_string();
        fs::remove_file(length).ok();
        self.play("Vault")?;
        let said = self.reads(length, FIRST_RUN)?;
        if said != expected {
            return Err(format!("the step got {said} characters, not {expected}"));
        }
        self.beside("Vault", Text::RunJob)?;
        Ok(())
    }

    /// Lists the programs of Rustle that were not there before.
    ///
    /// # Arguments
    /// * `before` - The ones that were.
    ///
    /// # Returns
    /// The new ones.
    ///
    /// # Errors
    /// Returns an error when Windows does not list the processes.
    fn beyond(&self, before: &[Process]) -> XResult<Vec<Process>> {
        let mut family = self.session.app.family()?;
        family.retain(|process| !before.contains(process));
        Ok(family)
    }

    /// Stops a job from its row and checks that its program writes no more.
    ///
    /// # Arguments
    /// * `job` - The job's name.
    /// * `proof` - The file its program writes.
    ///
    /// # Errors
    /// Returns an error when it goes on.
    fn stop(&self, job: &str, proof: &Path) -> XResult<()> {
        self.button(job, Text::StopRun)?;
        self.beside(job, Text::RunJob)?;
        self.stands_still(proof)
    }

    /// Opens the session of a run from the list of those going on, above the jobs.
    ///
    /// # Arguments
    /// * `job` - The job's name.
    ///
    /// # Errors
    /// Returns an error when the job is not running.
    fn running(&self, job: &str) -> XResult<()> {
        let rows = self.find(job)?;
        match rows.as_slice() {
            [going, _, ..] => center(going).and_then(|()| click()),
            _ => Err(format!("{job} is not among the running ones")),
        }
    }

    /// Opens the oldest run of the job whose page shows, which Rustle reads from its store.
    ///
    /// # Errors
    /// Returns an error when it has none.
    fn oldest_run(&self) -> XResult<()> {
        let done = text(Platform::Windows, self.language, Text::Succeeded);
        let runs = wait_for("showing a run", REPLY, || {
            let mut runs = self.desktop.controls(self.session.window).ok()?;
            runs.retain(|control| control.name.starts_with(done));
            runs.sort_by_key(|control| control.area.top);
            (!runs.is_empty()).then_some(runs)
        })?;
        center(&runs[runs.len() - 1])?;
        click()
    }

    /// Waits until a file says something.
    ///
    /// # Arguments
    /// * `file` - The file.
    /// * `limit` - How long to wait.
    ///
    /// # Returns
    /// What it says.
    ///
    /// # Errors
    /// Returns an error when it stays empty.
    fn reads(&self, file: &Path, limit: Duration) -> XResult<String> {
        wait_for(&format!("writing {}", file.display()), limit, || {
            let said = readable(&fs::read(file).ok()?);
            (!said.trim().is_empty()).then(|| said.trim().to_string())
        })
    }

    /// Waits until a program adds to its file.
    ///
    /// # Arguments
    /// * `file` - The file.
    ///
    /// # Errors
    /// Returns an error when the file stays as it is.
    fn grows(&self, file: &Path) -> XResult<()> {
        let before = size(file);
        wait_for(&format!("adding to {}", file.display()), FIRST_RUN, || {
            (size(file) > before + 8).then_some(())
        })
    }

    /// Checks that a program adds nothing to its file.
    ///
    /// # Arguments
    /// * `file` - The file.
    ///
    /// # Errors
    /// Returns an error when the file grows.
    fn stands_still(&self, file: &Path) -> XResult<()> {
        let before = size(file);
        thread::sleep(MOMENT);
        if size(file) == before {
            Ok(())
        } else {
            Err(format!("{} still grows", file.display()))
        }
    }
}

/// Moves the pointer to the middle of a control.
///
/// # Arguments
/// * `control` - The control.
///
/// # Errors
/// Returns an error when the pointer cannot be moved.
pub fn center(control: &Control) -> XResult<()> {
    let area = control.area;
    point_at(
        i32::midpoint(area.left, area.right),
        i32::midpoint(area.top, area.bottom),
    )
}

/// Reads the size of a file.
///
/// # Arguments
/// * `file` - The file.
///
/// # Returns
/// The bytes, 0 without the file.
fn size(file: &Path) -> u64 {
    fs::metadata(file).map_or(0, |found| found.len())
}

/// Reads what the frames of a saved output hold, which is compressed in the file.
///
/// # Arguments
/// * `bytes` - A file of Rustle.
///
/// # Returns
/// The content of each frame, nothing for a file of another kind.
///
/// # Errors
/// Returns an error when a frame cannot be read.
fn saved(bytes: &[u8]) -> XResult<Vec<Vec<u8>>> {
    let mut rest = bytes.strip_prefix(FILE_HEADER).unwrap_or_default();
    let mut found = Vec::new();
    while !rest.is_empty() {
        let frame = rest
            .first_chunk()
            .map(|length| u32::from_le_bytes(*length) as usize + FRAME_HEADER)
            .and_then(|length| rest.split_at_checked(length))
            .and_then(|(frame, after)| Some((decode_frame(frame)?, after)));
        let (content, after) = frame.ok_or("a frame of saved output cannot be read")?;
        found.push(content);
        rest = after;
    }
    Ok(found)
}

/// Finds the files under a folder that hold any of some bytes, as they are or in saved output.
///
/// # Arguments
/// * `folder` - The folder.
/// * `needles` - The bytes.
///
/// # Returns
/// The files.
///
/// # Errors
/// Returns an error when the folder cannot be listed or a saved output cannot be read.
pub(super) fn holding(folder: &Path, needles: &[&[u8]]) -> XResult<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).map_err(io_context("list Rustle's files"))? {
        let path = entry.map_err(io_context("list Rustle's files"))?.path();
        if path.is_dir() {
            found.extend(holding(&path, needles)?);
            continue;
        }
        let bytes = fs::read(&path).unwrap_or_else(|error| {
            println!(
                "looking for a secret: could not read {}: {error}",
                path.display()
            );
            Vec::new()
        });
        let mut parts = saved(&bytes)?;
        parts.push(bytes);
        let holds = |needle: &&[u8]| {
            let mut windows = parts.iter().flat_map(|part| part.windows(needle.len()));
            windows.any(|window| window == *needle)
        };
        if needles.iter().any(holds) {
            found.push(path);
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_store::encode_frame;

    #[test]
    fn a_text_is_found_in_the_compressed_frames_of_a_saved_output() {
        let folder = std::env::temp_dir().join(format!("rustle-frames-{}", std::process::id()));
        let inner = folder.join(RUNS_DIR);
        fs::create_dir_all(&inner).unwrap();
        let mut bytes = FILE_HEADER.to_vec();
        bytes.extend(encode_frame(b"first"));
        bytes.extend(encode_frame(
            format!("{}{SECRET}", "again ".repeat(99)).as_bytes(),
        ));
        assert!(!bytes.windows(3).any(|part| part == b"Zq7"));
        let file = inner.join("seg-000001.bin");
        fs::write(&file, &bytes).unwrap();
        let found = holding(&folder, &[SECRET.as_bytes()]).unwrap();
        assert_eq!(found, vec![file.clone()]);
        assert!(holding(&folder, &[b"nowhere"]).unwrap().is_empty());
        bytes.pop();
        fs::write(&file, &bytes).unwrap();
        assert!(holding(&folder, &[b"nowhere"]).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
