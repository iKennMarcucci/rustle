use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::Duration;

use rustle_core::dirs::{CONFIG_DIR, DATA_ROOT_VARIABLE};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_core::secret::KEYCHAIN_VARIABLE;
use rustle_update::Problem;
use rustle_windows::app_dirs;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_OEM_COMMA, VK_RETURN};

use crate::conpty::system_tool;
use crate::pc::desktop::{Control, Desktop, Shown, capture, click, point_at, wait_for};
use crate::pc::hands::{ask_to_close, write};
use crate::pc::keyboard::stroke;
use crate::pc::live::{all_gone, all_gone_unless, readable, says};
use crate::pc::png;
use crate::pc::processes::{Process, family, running};
use crate::pc::shells::greeting;
use crate::util::{XResult, io_context};

const AREA: [i32; 4] = [10, 10, 1000, 700];
const SETTINGS_AREA: [i32; 4] = [120, 80, 800, 600];
const LIMIT: Duration = Duration::from_secs(45);
const SETTLE: Duration = Duration::from_millis(800);
const PROGRAM: &str = "rustle.exe";
const SECRETS: &str = "rustle-suites";
const FEED_VARIABLE: &str = "RUSTLE_UPDATE_FEED";
const TEST_SHELL_VARIABLE: &str = "RUSTLE_TEST_SHELL";
pub const POWERSHELL: &str = "Windows PowerShell";
const ROW_INSET: i32 = 110;
const HISTORY: &str = "the session store";
const NO_HISTORY: &str = "the session store did not";

pub struct Player<'a> {
    program: PathBuf,
    desktop: &'a Desktop,
    language: Language,
    root: PathBuf,
    pictures: PathBuf,
    feed: String,
    child: Option<Child>,
    process: u32,
    window: Shown,
    over: bool,
}

impl<'a> Player<'a> {
    /// Opens a copy of Rustle on data of its own, told where to look for updates.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `desktop` - The connection to UI Automation.
    /// * `root` - Its data, kept from an earlier run when there is any.
    /// * `pictures` - Where pictures go.
    /// * `language` - The language of its texts.
    /// * `feed` - The address of the list of releases.
    ///
    /// # Returns
    /// The running program, ended when dropped.
    ///
    /// # Errors
    /// Returns an error when its window does not open.
    pub fn open(
        program: &Path,
        desktop: &'a Desktop,
        root: &Path,
        pictures: &Path,
        language: Language,
        feed: &str,
    ) -> XResult<Self> {
        let settings = root.join(CONFIG_DIR);
        fs::create_dir_all(&settings).map_err(io_context("create the settings folder"))?;
        fs::create_dir_all(pictures).map_err(io_context("create the picture folder"))?;
        let settings = settings.join("config.toml");
        if !settings.exists() {
            let text = format!(
                "[general]\nlanguage = \"{}\"\n\n[shell]\ndefault = \"powershell\"\n",
                code(language)
            );
            fs::write(settings, text).map_err(io_context("write the settings"))?;
        }
        let mut child = start(program, root, feed)?;
        let process = child.id();
        let window = open_window(process).inspect_err(|_| {
            let _ = child.kill();
        })?;
        Ok(Self {
            program: program.to_path_buf(),
            desktop,
            language,
            root: root.to_path_buf(),
            pictures: pictures.to_path_buf(),
            feed: feed.to_string(),
            child: Some(child),
            process,
            window,
            over: false,
        })
    }

    /// Opens Rustle again on the same data, once it has ended.
    ///
    /// # Errors
    /// Returns an error when its window does not open.
    pub fn open_again(&mut self) -> XResult<()> {
        let next = Self::open(
            &self.program,
            self.desktop,
            &self.root,
            &self.pictures,
            self.language,
            &self.feed,
        )?;
        *self = next;
        Ok(())
    }

    /// Gives a text as this copy shows it.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Returns
    /// The text in its language.
    pub fn say(&self, key: Text) -> &'static str {
        text(Platform::Windows, self.language, key)
    }

    /// Lists what a window shows that fulfils a condition.
    ///
    /// # Arguments
    /// * `window` - The window.
    /// * `fits` - Tells whether a name is wanted.
    ///
    /// # Returns
    /// The visible controls, from the top.
    ///
    /// # Errors
    /// Returns an error when the window does not answer or names nothing at all.
    fn shown(&self, window: Shown, fits: impl Fn(&str) -> bool) -> XResult<Vec<Control>> {
        let all = self.desktop.controls(window)?;
        if all.is_empty() {
            return Err("the window names nothing".to_string());
        }
        let mut found: Vec<Control> = all
            .into_iter()
            .filter(|control| fits(&control.name) && control.area.right > control.area.left)
            .collect();
        found.sort_by_key(|control| control.area.top);
        Ok(found)
    }

    /// Waits until the main window shows something.
    ///
    /// # Arguments
    /// * `name` - The name screen readers get.
    ///
    /// # Returns
    /// The highest control with that name.
    ///
    /// # Errors
    /// Returns an error, after a picture, when it does not appear.
    pub fn wait_for(&self, name: &str) -> XResult<Control> {
        wait_for(&format!("showing \"{name}\""), LIMIT, || {
            self.shown(self.window, |found| found == name)
                .ok()?
                .into_iter()
                .next()
        })
        .inspect_err(|_| {
            let _ = self.picture("not-shown");
        })
    }

    /// Tells whether the main window shows something now.
    ///
    /// # Arguments
    /// * `name` - The name screen readers get.
    ///
    /// # Returns
    /// True when it does.
    ///
    /// # Errors
    /// Returns an error when the window cannot be read.
    pub fn shows(&self, name: &str) -> XResult<bool> {
        wait_for("reading the window", LIMIT, || {
            self.shown(self.window, |found| found == name).ok()
        })
        .map(|found| !found.is_empty())
    }

    /// Waits for the message that an update did not work.
    ///
    /// # Arguments
    /// * `problem` - The reason it must give.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    pub fn told(&self, problem: Problem) -> XResult<()> {
        let message = format::update_problem(self.language, false, self.say(problem.text()));
        self.wait_for(&message).map(|_| ())
    }

    /// Clicks the highest control of the main window with a text.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Errors
    /// Returns an error when it does not appear.
    pub fn press(&self, key: Text) -> XResult<()> {
        aim_and_click(&self.wait_for(self.say(key))?)
    }

    /// Opens a session of another shell from the menu.
    ///
    /// # Arguments
    /// * `name` - The shell's name in the menu.
    ///
    /// # Errors
    /// Returns an error when the menu does not show it.
    pub fn open_session(&self, name: &str) -> XResult<()> {
        self.press(Text::NewSessionOptions)?;
        let entries = wait_for(&format!("offering {name}"), LIMIT, || {
            self.shown(self.window, |found| found == name)
                .ok()
                .filter(|found| !found.is_empty())
        })?;
        entries.last().map_or(Ok(()), aim_and_click)
    }

    /// Runs a command in the session with the keyboard and compares the whole file it leaves.
    ///
    /// # Arguments
    /// * `shell` - The id of the shell in that session.
    /// * `step` - What was just done, which names the file.
    ///
    /// # Errors
    /// Returns an error when the shell does not answer or a letter is wrong.
    pub fn prove(&self, shell: &str, step: &str) -> XResult<()> {
        let proof = self.root.join(format!("{step}-{shell}.txt"));
        let _ = fs::remove_file(&proof);
        let (line, wanted) = greeting(shell, &proof);
        write(&line)?;
        stroke(&[VK_RETURN])?;
        says(&proof, wanted, LIMIT).map_err(|error| {
            let _ = self.picture(&format!("silent-{step}-{shell}"));
            format!("{shell} {step} {error}")
        })?;
        println!("update: {step}: \"{wanted}\"");
        Ok(())
    }

    /// Checks that no copy of Rustle has written in the log that its history did not open, and prints what else it says of it.
    ///
    /// # Errors
    /// Returns an error with what it wrote, after a picture.
    pub fn has_history(&self) -> XResult<()> {
        let log = self.log()?;
        for line in log.lines().filter(|line| line.contains(HISTORY)) {
            println!("update: the log says \"{line}\"");
        }
        let Some(line) = log.lines().find(|line| line.contains(NO_HISTORY)) else {
            return Ok(());
        };
        let _ = self.picture("no-history");
        Err(format!("the log says \"{line}\""))
    }

    /// Waits until the list holds a number of sessions of an earlier run, which have no button to close them.
    ///
    /// # Arguments
    /// * `count` - How many.
    ///
    /// # Returns
    /// The buttons of their menus, from the top.
    ///
    /// # Errors
    /// Returns an error when there are more or fewer.
    fn stored(&self, count: usize) -> XResult<Vec<Control>> {
        let close = self.say(Text::CloseSession);
        let wanted = [close, self.say(Text::SessionOptions)];
        wait_for(&format!("listing {count} stored sessions"), LIMIT, || {
            let mut rows = self
                .shown(self.window, |name| wanted.contains(&name))
                .ok()?;
            let open: Vec<i32> = rows
                .iter()
                .filter(|button| button.name == close)
                .map(|button| button.area.top)
                .collect();
            rows.retain(|row| !open.contains(&row.area.top));
            Some(rows).filter(|rows| rows.len() == count)
        })
    }

    /// Opens again every session an earlier run left, and runs a command in each.
    ///
    /// # Arguments
    /// * `count` - How many there must be.
    ///
    /// # Returns
    /// The ids of their shells, in order.
    ///
    /// # Errors
    /// Returns an error when there are more or fewer, or one does not open or answer.
    pub fn reopen(&self, count: usize) -> XResult<Vec<&'static str>> {
        let shells = [
            (self.say(Text::CommandPrompt), "cmd"),
            (POWERSHELL, "powershell"),
        ];
        let left = self.window.area()?.left;
        let mut opened = Vec::new();
        for rest in (0..count).rev() {
            let rows = self.stored(rest + 1)?;
            let row = rows.last().ok_or("no session is stored")?;
            let middle = (row.area.top + row.area.bottom) / 2;
            let is_name = |name: &str| shells.iter().any(|(shell, _)| *shell == name);
            let id = self
                .shown(self.window, is_name)?
                .iter()
                .filter(|name| name.area.top <= middle && middle <= name.area.bottom)
                .find_map(|name| shells.iter().find(|(shell, _)| *shell == name.name))
                .map(|(_, id)| *id)
                .ok_or("a stored session has the name of no shell")?;
            point_at(left + ROW_INSET, middle)?;
            click()?;
            self.stored(rest)?;
            self.prove(id, &format!("reopened-{}", rest + 1))?;
            opened.push(id);
        }
        opened.sort_unstable();
        Ok(opened)
    }

    /// Opens the page about updates in Settings, keeps a picture of it and closes it.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    /// * `wanted` - A button or banner the page must show.
    ///
    /// # Errors
    /// Returns an error when the page does not show it.
    pub fn settings(&self, name: &str, wanted: Text) -> XResult<()> {
        stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
        let title = self.say(Text::SettingsWindowTitle);
        let window = wait_for("opening Settings", LIMIT, || {
            Shown::find(self.process, title)
        })?;
        window.place(SETTINGS_AREA)?;
        let find = |key: Text| {
            wait_for(&format!("showing {key:?} in Settings"), LIMIT, || {
                self.shown(window, |found| found == self.say(key))
                    .ok()?
                    .into_iter()
                    .next()
            })
        };
        aim_and_click(&find(Text::UpdatesSection)?)?;
        let shown = find(wanted);
        self.keep(name, window)?;
        shown?;
        aim_and_click(&find(Text::Close)?)?;
        wait_for("closing Settings", LIMIT, || {
            (!window.is_open()).then_some(())
        })?;
        self.window.place(AREA)
    }

    /// Keeps a picture of the main window.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    ///
    /// # Errors
    /// Returns an error when it cannot be taken or written.
    pub fn picture(&self, name: &str) -> XResult<()> {
        self.keep(name, self.window)
    }

    /// Keeps a picture of a window.
    ///
    /// # Arguments
    /// * `name` - The picture's name.
    /// * `window` - The window.
    ///
    /// # Errors
    /// Returns an error when it cannot be taken or written.
    fn keep(&self, name: &str, window: Shown) -> XResult<()> {
        thread::sleep(SETTLE);
        let (width, pixels) = capture(window.area()?)?;
        let file = format!("{}-{name}.png", code(self.language));
        fs::write(self.pictures.join(file), png::encode(width, &pixels))
            .map_err(io_context("write a picture"))
    }

    /// Lists Rustle and everything it started.
    ///
    /// # Returns
    /// The processes.
    ///
    /// # Errors
    /// Returns an error when Windows does not list them.
    pub fn family(&self) -> XResult<Vec<Process>> {
        family(self.process)
    }

    /// Restarts to update and waits for the window of the copy that starts by itself.
    ///
    /// # Errors
    /// Returns an error when the first copy leaves something running or no other one opens.
    pub fn restart_to_update(&mut self) -> XResult<()> {
        let before = self.family()?;
        self.press(Text::RestartToUpdate)?;
        self.follow(self.process)?;
        all_gone(&before)
    }

    /// Goes on with the copy of Rustle that started by itself.
    ///
    /// # Arguments
    /// * `other` - A copy that is not the one, besides the one in use until now.
    ///
    /// # Errors
    /// Returns an error when there is none or its window does not open.
    fn follow(&mut self, other: u32) -> XResult<()> {
        self.process = wait_for("starting again", LIMIT, || {
            running()
                .ok()?
                .into_iter()
                .filter(|(id, _)| ![self.process, other].contains(id))
                .find(|(_, (_, name))| name.eq_ignore_ascii_case(PROGRAM))
                .map(|(id, _)| id)
        })?;
        self.child = None;
        self.window = open_window(self.process)?;
        Ok(())
    }

    /// Closes the window and starts the same program again before the update is in, which then ends for the new version.
    ///
    /// # Arguments
    /// * `journal` - The file that is there while an update goes in.
    /// * `held` - A file it needs, let go once the other copy has started.
    ///
    /// # Errors
    /// Returns an error when the copy that started late stays or the new version does not open.
    pub fn close_and_start_late(&mut self, journal: &Path, held: File) -> XResult<()> {
        let before = self.family()?;
        self.ask_to_close();
        wait_for("beginning the update", LIMIT, || {
            journal.exists().then_some(())
        })?;
        let mut late = start(&self.program, &self.root, &self.feed)?;
        drop(held);
        all_gone(&before)?;
        self.follow(late.id())?;
        let ended = wait_for("ending the copy that started late", LIMIT, || {
            late.try_wait().ok()?
        })?;
        if ended.success() {
            Ok(())
        } else {
            Err(format!("the copy that started late ended with {ended}"))
        }
    }

    /// Reads what Rustle wrote in its log.
    ///
    /// # Errors
    /// Returns an error when it cannot be read.
    pub fn log(&self) -> XResult<String> {
        let folder = app_dirs().moved_to(&self.root).logs;
        fs::read_to_string(folder.join("rustle.log")).map_err(io_context("read the log"))
    }

    /// Asks the window to close, which is when an update is installed.
    pub fn ask_to_close(&self) {
        ask_to_close(self.window);
    }

    /// Closes the window and waits until nothing Rustle started is left.
    ///
    /// # Errors
    /// Returns an error when something stays.
    pub fn close(&mut self) -> XResult<()> {
        let started = self.family()?;
        self.ask_to_close();
        all_gone(&started)?;
        self.over = true;
        Ok(())
    }

    /// Deletes everything Rustle keeps, from its menu, and waits until nothing it started is left.
    ///
    /// # Errors
    /// Returns an error when the menu or the question does not appear, Rustle says that it could not or something stays.
    pub fn delete_everything(&mut self) -> XResult<()> {
        self.press(Text::AppMenu)?;
        self.press(Text::ResetAllData)?;
        let started = self.family()?;
        self.press(Text::ResetConfirm)?;
        let refusal = format::not_removed(self.language, "", "");
        let refusal = refusal.trim_end_matches([' ', ':']);
        all_gone_unless(&started, || {
            let said = self.shown(self.window, |name| name.contains(refusal));
            let message = said.ok()?.into_iter().next()?.name;
            let _ = self.picture("not-deleted");
            Some(message)
        })?;
        self.over = true;
        Ok(())
    }

    /// Ends the process without asking it, as a power cut would.
    pub fn kill(&mut self) {
        if std::mem::replace(&mut self.over, true) {
            return;
        }
        match &mut self.child {
            Some(child) => {
                let _ = child.kill();
                let _ = child.wait();
            }
            None => {
                let _ = Command::new(system_tool("taskkill.exe"))
                    .args(["/F", "/PID", &self.process.to_string()])
                    .output();
            }
        }
    }
}

impl Drop for Player<'_> {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Reads what a session answered.
///
/// # Arguments
/// * `root` - The data of that Rustle.
/// * `shell` - The id of the shell in that session.
/// * `step` - When it was asked.
///
/// # Returns
/// Its words, or `None` before it answers.
pub fn answer(root: &Path, shell: &str, step: &str) -> Option<String> {
    let said = fs::read(root.join(format!("{step}-{shell}.txt"))).ok()?;
    let said = readable(&said).trim().to_string();
    (!said.is_empty()).then_some(said)
}

/// Starts a copy of Rustle on data of its own.
///
/// # Arguments
/// * `program` - The program.
/// * `root` - Its data.
/// * `feed` - The address of the list of releases.
///
/// # Errors
/// Returns an error when it does not start.
fn start(program: &Path, root: &Path, feed: &str) -> XResult<Child> {
    Command::new(program)
        .env(DATA_ROOT_VARIABLE, root)
        .env(KEYCHAIN_VARIABLE, SECRETS)
        .env(TEST_SHELL_VARIABLE, "1")
        .env(FEED_VARIABLE, feed)
        .spawn()
        .map_err(io_context("start Rustle"))
}

/// Names a language as the settings file does.
///
/// # Arguments
/// * `language` - The language.
///
/// # Returns
/// Its two letters.
fn code(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::Es => "es",
    }
}

/// Waits for the main window of a process and puts it at a known place.
///
/// # Arguments
/// * `process` - The process.
///
/// # Returns
/// The window.
///
/// # Errors
/// Returns an error when it does not open.
fn open_window(process: u32) -> XResult<Shown> {
    let window = wait_for("opening the window", LIMIT, || {
        Shown::find(process, "Rustle")
    })?;
    window.place(AREA)?;
    Ok(window)
}

/// Clicks the middle of a control.
///
/// # Arguments
/// * `control` - The control.
///
/// # Errors
/// Returns an error when Windows refuses the click.
fn aim_and_click(control: &Control) -> XResult<()> {
    let area = control.area;
    point_at((area.left + area.right) / 2, (area.top + area.bottom) / 2)?;
    click()
}
