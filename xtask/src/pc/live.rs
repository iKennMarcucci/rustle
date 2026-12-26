use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::dirs::{CONFIG_DIR, DATA_ROOT_VARIABLE};
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_core::secret::KEYCHAIN_VARIABLE;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;

use super::desktop::{Control, Desktop, Shown, capture, click, point_at, wait_for};
use super::hands::{ask_to_close, write};
use super::keyboard::stroke;
use super::png;
use super::processes::{Process, family, left};
use crate::util::{XResult, io_context};

pub const AREA: [i32; 4] = [10, 10, 1000, 700];
const START: Duration = Duration::from_secs(30);
const REPLY: Duration = Duration::from_secs(10);
const ENTERED: Duration = Duration::from_millis(300);
const GONE: Duration = Duration::from_secs(12);
const MOMENT: Duration = Duration::from_millis(1);
const SECRETS: &str = "rustle-suites";
const TEST_SHELL_VARIABLE: &str = "RUSTLE_TEST_SHELL";
const SKIPS_OWN_FOLDER: &str = "NoDefaultCurrentDirectoryInExePath";
const START_TRACE: &str = "RUSTLE_TRACE_START";
const FRAMES_TRACE: &str = "RUSTLE_TRACE_FRAMES";
const LAST_EVENTS: usize = 60;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    None,
    User,
}

pub struct App {
    child: Child,
    root: PathBuf,
    profile: Profile,
}

pub struct Session<'a> {
    pub app: App,
    pub window: Shown,
    desktop: &'a Desktop,
    folder: &'a Path,
}

impl App {
    /// Takes charge of a copy that a suite started by itself.
    ///
    /// # Arguments
    /// * `child` - The program.
    /// * `root` - Its folders.
    ///
    /// # Returns
    /// The running program, stopped and cleaned up when dropped.
    pub fn of(child: Child, root: PathBuf) -> Self {
        Self {
            child,
            root,
            profile: Profile::None,
        }
    }

    /// Starts Rustle on folders of its own.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the default shell, empty for the best one.
    /// * `profile` - Whether shells read and write the user's own files.
    ///
    /// # Returns
    /// The running program, stopped and cleaned up when dropped.
    ///
    /// # Errors
    /// Returns an error when the folders or the program fail.
    pub fn start(program: &Path, shell: &str, profile: Profile) -> XResult<Self> {
        Self::start_on(program, folders(shell)?, profile)
    }

    /// Starts Rustle on folders that already have its settings.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `root` - Its folders.
    /// * `profile` - Whether shells read and write the user's own files.
    ///
    /// # Returns
    /// The running program, stopped and cleaned up when dropped.
    ///
    /// # Errors
    /// Returns an error when the program does not start.
    pub fn start_on(program: &Path, root: PathBuf, profile: Profile) -> XResult<Self> {
        let child = launch(program, &root, profile)?;
        Ok(Self {
            child,
            root,
            profile,
        })
    }

    /// Finds a window of Rustle's by its title.
    ///
    /// # Arguments
    /// * `title` - The title.
    ///
    /// # Returns
    /// The window.
    ///
    /// # Errors
    /// Returns an error when it does not open.
    pub fn window_titled(&self, title: &str) -> XResult<Shown> {
        wait_for(&format!("opening the window \"{title}\""), START, || {
            Shown::find(self.child.id(), title)
        })
    }

    /// Waits for the main window.
    ///
    /// # Returns
    /// The window.
    ///
    /// # Errors
    /// Returns an error when it does not open.
    pub fn window(&self) -> XResult<Shown> {
        self.window_titled("Rustle")
    }

    /// Lists Rustle, its shells and their console hosts.
    ///
    /// # Returns
    /// The processes, Rustle first.
    ///
    /// # Errors
    /// Returns an error when Windows does not list the processes.
    pub fn family(&self) -> XResult<Vec<Process>> {
        family(self.child.id())
    }

    /// Returns the folder of this run.
    ///
    /// # Returns
    /// The folder, removed at the end.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Starts another copy on the same folders.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Returns
    /// The exit code of the copy.
    ///
    /// # Errors
    /// Returns an error when it does not end by itself.
    pub fn start_again(&self, program: &Path) -> XResult<i32> {
        let mut copy = launch(program, &self.root, self.profile)?;
        let ended = wait_for("ending the second copy", REPLY, || {
            copy.try_wait().ok().flatten()
        });
        if ended.is_err() {
            let _ = copy.kill();
        }
        Ok(ended?.code().unwrap_or(-1))
    }

    /// Asks for the removal of everything Rustle keeps, from the command line and on the same folders.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Returns
    /// The exit code and what it printed.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    pub fn purge(&self, program: &Path) -> XResult<(i32, String)> {
        let output = Command::new(program)
            .arg("--purge-all-data")
            .envs(variables(&self.root))
            .output()
            .map_err(io_context("start the purge"))?;
        let said = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok((output.status.code().unwrap_or(-1), said))
    }

    /// Waits until Rustle ends by itself.
    ///
    /// # Errors
    /// Returns an error when it keeps running or fails.
    pub fn ended(&mut self) -> XResult<()> {
        let status = wait_for("ending Rustle", GONE, || {
            self.child.try_wait().ok().flatten()
        })?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("Rustle ended with {status}"))
        }
    }

    /// Reads the events of one of Rustle's traces.
    ///
    /// # Arguments
    /// * `name` - `starts.txt` or `frames.txt`.
    ///
    /// # Returns
    /// Each event with the milliseconds since the process started.
    pub fn trace(&self, name: &str) -> Vec<(f64, String)> {
        fs::read_to_string(self.root.join(name))
            .unwrap_or_default()
            .lines()
            .filter_map(|line| {
                let (time, event) = line.split_once(' ')?;
                Some((time.parse().ok()?, event.to_string()))
            })
            .collect()
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.root);
    }
}

/// Gives a text as the suites' copies of Rustle show it.
///
/// # Arguments
/// * `key` - The text.
///
/// # Returns
/// The English one.
pub fn label(key: Text) -> &'static str {
    text(Platform::Windows, Language::En, key)
}

/// Makes the folders of a copy of Rustle, with its settings.
///
/// # Arguments
/// * `shell` - The id of the default shell, empty for the best one.
///
/// # Returns
/// The folder that holds them.
///
/// # Errors
/// Returns an error when a folder or the settings cannot be written.
pub fn folders(shell: &str) -> XResult<PathBuf> {
    settings_with(&format!("[shell]\ndefault = \"{shell}\"\n"))
}

/// Makes the folders of a copy of Rustle in English, with other settings beside the language.
///
/// # Arguments
/// * `others` - The other settings, as their file has them.
///
/// # Returns
/// The folder that holds them.
///
/// # Errors
/// Returns an error when a folder or the settings cannot be written.
pub fn settings_with(others: &str) -> XResult<PathBuf> {
    let root = std::env::temp_dir().join(format!("rustle-suite-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let settings = root.join(CONFIG_DIR);
    fs::create_dir_all(&settings).map_err(io_context("create the settings folder"))?;
    fs::write(
        settings.join("config.toml"),
        format!("[general]\nlanguage = \"en\"\n\n{others}"),
    )
    .map_err(io_context("write the settings"))?;
    Ok(root)
}

/// Lists the variables that keep a copy of Rustle on folders of its own.
///
/// # Arguments
/// * `root` - Its folders.
///
/// # Returns
/// The names and values.
pub fn variables(root: &Path) -> [(&'static str, OsString); 5] {
    [
        (DATA_ROOT_VARIABLE, root.into()),
        (KEYCHAIN_VARIABLE, SECRETS.into()),
        (TEST_SHELL_VARIABLE, "1".into()),
        (START_TRACE, root.join("starts.txt").into()),
        (FRAMES_TRACE, root.join("frames.txt").into()),
    ]
}

/// Prepares Git for a repository of a suite, without the settings of the user.
///
/// # Arguments
/// * `folder` - The repository.
/// * `words` - What Git is told to do.
///
/// # Returns
/// The command.
pub fn git(folder: &Path, words: &[&str]) -> Command {
    let mut command = Command::new("git");
    command
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .args(["-c", "user.name=Ana", "-c", "user.email=ana@example.com"])
        .args(words)
        .current_dir(folder);
    command
}

/// Starts a copy of Rustle on given folders.
///
/// # Arguments
/// * `program` - The program.
/// * `root` - Its folders.
/// * `profile` - Whether shells read and write the user's own files.
///
/// # Returns
/// The process.
///
/// # Errors
/// Returns an error when it cannot start.
fn launch(program: &Path, root: &Path, profile: Profile) -> XResult<Child> {
    let mut command = Command::new(program);
    command.envs(variables(root)).env(SKIPS_OWN_FOLDER, "1");
    if profile == Profile::User {
        command.env_remove(TEST_SHELL_VARIABLE);
    }
    command.spawn().map_err(io_context("start Rustle"))
}

impl<'a> Session<'a> {
    /// Opens Rustle with its window at a known place and shells that leave the user's files alone.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the default shell, empty for the best one.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where pictures go.
    ///
    /// # Returns
    /// The session.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    pub fn open(
        program: &Path,
        shell: &str,
        desktop: &'a Desktop,
        folder: &'a Path,
    ) -> XResult<Self> {
        Self::open_with(program, shell, Profile::None, desktop, folder)
    }

    /// Opens Rustle with its window at a known place.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the default shell, empty for the best one.
    /// * `profile` - Whether shells read and write the user's own files.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where pictures go.
    ///
    /// # Returns
    /// The session.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    pub fn open_with(
        program: &Path,
        shell: &str,
        profile: Profile,
        desktop: &'a Desktop,
        folder: &'a Path,
    ) -> XResult<Self> {
        Self::of(App::start(program, shell, profile)?, desktop, folder)
    }

    /// Waits for the window of a running copy and puts it at a known place.
    ///
    /// # Arguments
    /// * `app` - The copy.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where pictures go.
    ///
    /// # Returns
    /// The session.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    pub fn of(app: App, desktop: &'a Desktop, folder: &'a Path) -> XResult<Self> {
        fs::create_dir_all(folder).map_err(io_context("create the picture folder"))?;
        let window = app.window()?;
        window.place(AREA)?;
        Ok(Self {
            app,
            window,
            desktop,
            folder,
        })
    }

    /// Finds the controls with a name.
    ///
    /// # Arguments
    /// * `name` - The name screen readers get.
    ///
    /// # Returns
    /// The visible ones, from the top.
    ///
    /// # Errors
    /// Returns an error when none appears.
    pub fn named(&self, name: &str) -> XResult<Vec<Control>> {
        self.matching(name, |found| found == name)
    }

    /// Finds the controls whose name fulfils a condition.
    ///
    /// # Arguments
    /// * `what` - What is looked for, for the error.
    /// * `fits` - Tells whether a name is wanted.
    ///
    /// # Returns
    /// The visible ones, from the top.
    ///
    /// # Errors
    /// Returns an error when none appears.
    pub fn matching(&self, what: &str, fits: impl Fn(&str) -> bool) -> XResult<Vec<Control>> {
        wait_for(&format!("showing \"{what}\""), REPLY, || {
            let mut found: Vec<Control> = self
                .desktop
                .controls(self.window)
                .ok()?
                .into_iter()
                .filter(|control| fits(&control.name) && control.area.right > control.area.left)
                .collect();
            found.sort_by_key(|control| control.area.top);
            (!found.is_empty()).then_some(found)
        })
    }

    /// Clicks the lowest control with a name, which in a menu is the entry itself.
    ///
    /// # Arguments
    /// * `name` - The name.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    pub fn press(&self, name: &str) -> XResult<()> {
        let found = self.named(name)?;
        let area = found.last().map(|control| control.area).unwrap_or_default();
        point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
        click()
    }

    /// Types a line and presses Enter.
    ///
    /// # Arguments
    /// * `line` - The line.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    pub fn enter(&self, line: &str) -> XResult<()> {
        write(line)?;
        stroke(&[VK_RETURN])?;
        thread::sleep(ENTERED);
        Ok(())
    }

    /// Types a command that leaves a file and compares the whole file with what the command has to print, with a picture when they differ.
    ///
    /// # Arguments
    /// * `line` - The command.
    /// * `proof` - The file.
    /// * `wanted` - All that the file must say.
    /// * `limit` - How long the command may take.
    ///
    /// # Errors
    /// Returns an error with both texts when a letter is wrong or missing, or when nothing comes.
    pub fn prove(&self, line: &str, proof: &Path, wanted: &str, limit: Duration) -> XResult<()> {
        self.enter(line)?;
        says(proof, wanted, limit).map_err(|error| {
            let name = proof.file_stem().unwrap_or_default().to_string_lossy();
            self.explain(&format!("not-run-{name}"));
            format!("`{line}` {error}")
        })
    }

    /// Types a command that leaves a file and reads an answer that is not known beforehand, with a picture when none comes.
    ///
    /// # Arguments
    /// * `line` - The command.
    /// * `proof` - The file.
    /// * `limit` - How long the command may take.
    ///
    /// # Returns
    /// What the file says.
    ///
    /// # Errors
    /// Returns an error when nothing comes.
    pub fn ask(&self, line: &str, proof: &Path, limit: Duration) -> XResult<String> {
        self.enter(line)?;
        wait_for(&format!("running `{line}`"), limit, || {
            let text = fs::read(proof).ok().map(|bytes| readable(&bytes))?;
            (!text.trim().is_empty()).then(|| text.trim().to_string())
        })
        .inspect_err(|_| {
            let name = proof.file_stem().unwrap_or_default().to_string_lossy();
            self.explain(&format!("not-run-{name}"));
        })
    }

    /// Keeps a picture of the window.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    ///
    /// # Returns
    /// The pixels.
    ///
    /// # Errors
    /// Returns an error when it cannot be taken or written.
    pub fn picture(&self, name: &str) -> XResult<Vec<u8>> {
        thread::sleep(Duration::from_millis(600));
        let (width, pixels) = capture(self.window.area()?)?;
        fs::write(
            self.folder.join(format!("{name}.png")),
            png::encode(width, &pixels),
        )
        .map_err(io_context("write a picture"))?;
        Ok(pixels)
    }

    /// Keeps a picture and prints what the terminal sent, held and heard last, all by length, when something did not happen.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    pub fn explain(&self, name: &str) {
        let _ = self.picture(name);
        let mut events = self.app.trace("frames.txt");
        events.retain(|(_, event)| !event.contains("frame "));
        let first = events.len().saturating_sub(LAST_EVENTS);
        let told = events[first..].iter();
        let told: Vec<String> = told.map(|(at, event)| format!("{at:.0} {event}")).collect();
        println!("{name}: the last events in ms: {}", told.join(", "));
    }

    /// Pins the lowest session, because one that ran nothing Rustle recorded is forgotten when it closes.
    ///
    /// # Errors
    /// Returns an error when its menu does not open.
    pub fn pin(&self) -> XResult<()> {
        self.press(label(Text::SessionOptions))?;
        self.press(label(Text::Pin))
    }

    /// Changes the language of the window from English to Spanish.
    ///
    /// # Errors
    /// Returns an error when the menu does not open.
    pub fn in_spanish(&self) -> XResult<()> {
        self.press(label(Text::AppMenu))?;
        self.press(label(Text::LanguageMenu))?;
        self.press(Language::Es.native_name())
    }

    /// Closes the window and starts Rustle again on the same folders the moment the window is gone.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Errors
    /// Returns an error when the first copy leaves something running or the second opens no window.
    pub fn restart(&mut self, program: &Path) -> XResult<()> {
        let family = self.app.family()?;
        ask_to_close(self.window);
        let asked = Instant::now();
        while self.window.is_open() {
            if asked.elapsed() > GONE {
                return Err("the window did not close".to_string());
            }
            thread::sleep(MOMENT);
        }
        let next = launch(program, &self.app.root, self.app.profile)?;
        self.follow(next)?;
        all_gone(&family)
    }

    /// Goes on with the copy that takes the place of this one, which is ending.
    ///
    /// # Arguments
    /// * `next` - The new copy.
    ///
    /// # Errors
    /// Returns an error when the first copy stays or the new one opens no window.
    pub fn follow(&mut self, next: Child) -> XResult<()> {
        let ended = self.app.ended();
        if ended.is_err() {
            let _ = self.app.child.kill();
        }
        self.app.child = next;
        ended?;
        self.window = self.app.window()?;
        self.window.place(AREA)
    }

    /// Closes the window with its own button and waits until nothing it started is left.
    ///
    /// # Returns
    /// How many processes ended.
    ///
    /// # Errors
    /// Returns an error when Rustle or one of its programs stays.
    pub fn close(mut self) -> XResult<usize> {
        self.finish(Language::En)
    }

    /// Starts Rustle on the same folders, once [`Session::finish`] has closed it.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    pub fn open_again(&mut self, program: &Path) -> XResult<()> {
        self.app.child = launch(program, &self.app.root, self.app.profile)?;
        self.window = self.app.window()?;
        self.window.place(AREA)
    }

    /// Closes the window like `close` when its texts are in another language.
    ///
    /// # Arguments
    /// * `language` - The language.
    ///
    /// # Returns
    /// How many processes ended.
    ///
    /// # Errors
    /// Returns an error when Rustle or one of its programs stays.
    pub fn close_in(mut self, language: Language) -> XResult<usize> {
        self.finish(language)
    }

    /// Does what `close_in` does and keeps the folders to look at.
    ///
    /// # Arguments
    /// * `language` - The language.
    ///
    /// # Returns
    /// How many processes ended.
    ///
    /// # Errors
    /// Returns an error when Rustle or one of its programs stays.
    pub fn finish(&mut self, language: Language) -> XResult<usize> {
        let family = self.app.family()?;
        let top = self.named(text(Platform::Windows, language, Text::Close))?;
        let area = top.first().map(|control| control.area).unwrap_or_default();
        point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
        click()?;
        self.app.ended()?;
        all_gone(&family)?;
        Ok(family.len())
    }
}

/// Waits until some processes have ended.
///
/// # Arguments
/// * `processes` - The processes.
///
/// # Errors
/// Returns an error naming those that stay.
pub fn all_gone(processes: &[Process]) -> XResult<()> {
    all_gone_unless(processes, || None)
}

/// Waits until some processes have ended or Rustle says why they do not.
///
/// # Arguments
/// * `processes` - The processes.
/// * `refusal` - Reads what Rustle says about it.
///
/// # Errors
/// Returns an error with what it says, or naming those that stay.
pub fn all_gone_unless(processes: &[Process], refusal: impl Fn() -> Option<String>) -> XResult<()> {
    let ended = wait_for("ending every program", GONE, || {
        if left(processes).ok()?.is_empty() {
            return Some(None);
        }
        refusal().map(Some)
    });
    match ended {
        Ok(None) => Ok(()),
        Ok(Some(refusal)) => Err(format!("Rustle stays and says \"{refusal}\"")),
        Err(error) => {
            let names: Vec<String> = left(processes)
                .unwrap_or_default()
                .into_iter()
                .map(|process| process.name)
                .collect();
            Err(format!("{error}: {} stayed", names.join(", ")))
        }
    }
}

/// Waits until a file says exactly what it has to.
///
/// # Arguments
/// * `proof` - The file.
/// * `wanted` - The text, without what surrounds it.
/// * `limit` - How long it may take.
///
/// # Errors
/// Returns what was expected and what the file said last.
pub fn says(proof: &Path, wanted: &str, limit: Duration) -> XResult<()> {
    let mut said = String::new();
    wait_for("the answer", limit, || {
        said = fs::read(proof)
            .map(|bytes| readable(&bytes).trim().to_string())
            .unwrap_or_default();
        (said == wanted).then_some(())
    })
    .map_err(|_| format!("had to say {wanted:?} and said {said:?}"))
}

/// Reads the text a shell wrote, whatever its encoding.
///
/// # Arguments
/// * `bytes` - The file's bytes.
///
/// # Returns
/// The text; Windows PowerShell writes UTF-16.
pub fn readable(bytes: &[u8]) -> String {
    match bytes {
        [0xFF, 0xFE, rest @ ..] => {
            let units: Vec<u16> = rest
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_le_bytes(*pair))
                .collect();
            String::from_utf16_lossy(&units)
        }
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrong_letter_in_an_answer_is_an_error_with_both_texts() {
        let proof = std::env::temp_dir().join(format!("rustle-says-{}.txt", std::process::id()));
        fs::write(&proof, "Hello from Msys\r\n").unwrap();
        let says = |wanted: &str| says(&proof, wanted, Duration::ZERO);
        assert_eq!(says("Hello from Msys"), Ok(()));
        fs::write(&proof, "Hllo from Msys\r\n").unwrap();
        let error = says("Hello from Msys").unwrap_err();
        assert!(error.contains("\"Hello from Msys\"") && error.contains("\"Hllo from Msys\""));
        fs::write(&proof, "Hello from Msys, twice").unwrap();
        assert!(says("Hello from Msys").is_err());
        fs::remove_file(&proof).unwrap();
        assert!(says("Hello from Msys").is_err());
    }

    #[test]
    fn a_shells_file_reads_in_every_encoding() {
        let wide: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain("año".encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        assert_eq!(readable(&wide), "año");
        assert_eq!(readable("\u{FEFF}año".as_bytes()), "año");
        assert_eq!(readable("año".as_bytes()), "año");
    }
}
