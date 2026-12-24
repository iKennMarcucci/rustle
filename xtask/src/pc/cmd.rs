mod corpus;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_term::Block;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_C, VK_CONTROL, VK_ESCAPE, VK_F3, VK_OEM_COMMA, VK_RETURN, VK_SHIFT, VK_UP, VK_V,
};

use super::blocks::{Stored, blocks, prompt_after, prompt_count, speed, vim};
use super::desktop::{Desktop, wait_for};
use super::hands::write;
use super::keyboard::stroke;
use super::live::{Profile, Session};
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context, run};
use corpus::{Case, Code, FILES, FOLDER, INTERRUPTED, Output};

const SHELL: &str = "cmd";
const LIMIT: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_millis(700);
const LONGER_THAN_ANY_WAIT: Duration = Duration::from_millis(1_500);
const MANY_LIMIT: Duration = Duration::from_secs(240);
const MANY: usize = 1000;
const TOO_LONG: usize = 8300;
const MAIN_AREA: [i32; 4] = [10, 10, 1000, 700];
const SETTINGS_AREA: [i32; 4] = [120, 10, 800, 740];
const QUIET_WAIT: &str = "ping -n 3 127.0.0.1 >nul";
const SEVERAL: &str = "echo first\nif 1==1 (\n\techo inside\n)\necho last";
const AUTO_RUN_KEY: &str = r"HKCU\Software\Microsoft\Command Processor";
const AUTO_RUN: &str = "doskey swap=echo $2-$1$Techo $*&doskey lists=dir /b $*&doskey wipe=cls&prompt mine$G&ping -n 3 127.0.0.1>nul";
const SWAPPED: [Case; 4] = [
    ("swap a  b", Code::Is(0), Output::Lines("b-a\na  b")),
    ("lists sub", Code::Is(0), Output::Lines("words.txt")),
    ("echo swap a", Code::Is(0), Output::Lines("swap a")),
    (
        "SWAP one two",
        Code::Is(0),
        Output::Lines("two-one\none two"),
    ),
];

struct Step {
    line: String,
    code: Code,
    output: Output,
    asked: bool,
}

struct Prompt<'a> {
    session: Session<'a>,
    language: Language,
    work: PathBuf,
    english: bool,
    asks_codes: bool,
    steps: Vec<Step>,
}

struct AutoRun;

impl AutoRun {
    /// Makes every cmd of the user define macros, change its prompt and start slowly, until this is dropped.
    ///
    /// # Errors
    /// Returns an error when the registry does not take the value.
    fn set() -> XResult<Self> {
        run(Command::new("reg.exe").args([
            "add",
            AUTO_RUN_KEY,
            "/v",
            "AutoRun",
            "/d",
            AUTO_RUN,
            "/f",
        ]))?;
        Ok(Self)
    }
}

impl Drop for AutoRun {
    fn drop(&mut self) {
        let _ = Command::new("reg.exe")
            .args(["delete", AUTO_RUN_KEY, "/v", "AutoRun", "/f"])
            .status();
    }
}

/// Uses Command Prompt as people do, through the command editor, and checks every block that Rustle stored: in English with exit codes, in Spanish without them.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `language` - `en` or `es`.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path, language: &str) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = folder.join(format!("cmd-{language}"));
    let mut prompt = Prompt::open(program, Profile::None, &desktop, &folder)?;
    prompt.session.picture("01-first-prompt")?;
    match language {
        "en" => {}
        "es" => prompt.in_spanish()?,
        _ => return Err(format!("{language} is not one of en and es")),
    }
    prompt.follow(&corpus::MARKS)?;
    prompt.session.picture("02-marks")?;
    if language == "es" {
        prompt.without_codes()?;
    }
    let settled = format!("cd /d \"{}\"", prompt.work.display());
    prompt.run(&settled, Code::Is(0), Output::Lines(""))?;
    let system = r"path %SystemRoot%\System32;%SystemRoot%";
    prompt.run(system, Code::Is(0), Output::Lines(""))?;
    prompt.follow(&corpus::SHAPES)?;
    prompt.follow(&corpus::CONDITIONAL)?;
    prompt.session.picture("04-shapes")?;
    prompt.follow(&corpus::REFUSED)?;
    prompt.session.picture("05-mistakes")?;
    prompt.editor()?;
    prompt.answered()?;
    prompt.early()?;
    prompt.interrupted()?;
    prompt.follow(&corpus::PAGES)?;
    prompt.classic()?;
    prompt.carried()?;
    prompt.left()?;
    prompt.killed()?;
    prompt.cleared()?;
    prompt.several()?;
    prompt.too_long()?;
    prompt.follow(&corpus::NESTED)?;
    prompt.run("echo last one", Code::Is(0), Output::Lines("last one"))?;
    speed(&prompt.session)?;
    let stored = prompt.close()?;
    prompt.reopen(program, &stored)?;
    println!("cmd: {language}: everything worked");
    Ok(())
}

/// Runs a thousand commands in a row and checks that each left its block once and in order.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `codes` - `on` or `off`, for the hidden line that reads exit codes.
///
/// # Errors
/// Returns an error when a line is lost, repeated or out of order.
pub fn prompts(program: &Path, folder: &Path, codes: &str) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = folder.join(format!("cmd-prompts-{codes}"));
    let mut prompt = Prompt::open(program, Profile::None, &desktop, &folder)?;
    match codes {
        "on" => {}
        "off" => prompt.without_codes()?,
        _ => return Err(format!("{codes} is not one of on and off")),
    }
    let lines: Vec<String> = (1..=MANY).map(|line| format!("echo line {line}")).collect();
    prompt.paste(&lines.join("\n"))?;
    prompt.session.picture("pasted")?;
    let before = prompt_count(&prompt.session);
    let begun = Instant::now();
    stroke(&[VK_RETURN])?;
    wait_for("running every line", MANY_LIMIT, || {
        (prompt_count(&prompt.session) >= before + MANY).then_some(())
    })?;
    let took = begun.elapsed().as_millis();
    prompt.session.picture("ran")?;
    prompt.session.finish(prompt.language)?;
    let stored = blocks(prompt.session.app.root())?.blocks;
    let wanted = prompt.asks_codes.then_some(0);
    let wrong = (1..=MANY).zip(&stored).find(|(line, block)| {
        block.info.command != format!("echo line {line}")
            || shown(block) != format!("line {line}")
            || block.info.exit != wanted
    });
    if let Some((line, block)) = wrong {
        return Err(format!("line {line} left {block:?}"));
    }
    if stored.len() != MANY {
        return Err(format!("{MANY} lines left {} blocks", stored.len()));
    }
    println!("cmd-prompts: {codes}: {MANY} lines in {took} ms, each stored once and in order");
    Ok(())
}

/// Uses the macros that the user's own `AutoRun` defines, which also changes the prompt and is slow enough to type before it ends.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn macros(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let _auto_run = AutoRun::set()?;
    let desktop = Desktop::connect()?;
    let folder = folder.join("cmd-macros");
    let mut prompt = Prompt::open(program, Profile::User, &desktop, &folder)?;
    let settled = format!("cd /d \"{}\"", prompt.work.display());
    prompt.run(&settled, Code::Is(0), Output::Lines(""))?;
    prompt.follow(&SWAPPED)?;
    prompt.session.picture("macros")?;
    prompt.clears("wipe")?;
    prompt.run("echo wiped", Code::Is(0), Output::Lines("wiped"))?;
    prompt.session.picture("wiped")?;
    prompt.too_long_early()?;
    prompt.close()?;
    println!("cmd-macros: the macros of AutoRun ran and left the blocks of what was typed");
    Ok(())
}

/// Tells whether cmd's own messages are in English.
///
/// # Returns
/// True when they can be compared.
fn speaks_english() -> bool {
    Command::new("cmd.exe")
        .args(["/d", "/c", "ver"])
        .output()
        .is_ok_and(|said| String::from_utf8_lossy(&said.stdout).contains("[Version "))
}

/// Joins the output of a block.
///
/// # Arguments
/// * `block` - The block.
///
/// # Returns
/// Its lines without the blanks at their ends.
fn shown(block: &Block) -> String {
    let lines: Vec<&str> = block
        .lines
        .iter()
        .map(|line| line.text().trim_end())
        .collect();
    lines.join("\n")
}

impl<'a> Prompt<'a> {
    /// Opens Rustle with Command Prompt and writes the files the commands use.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `profile` - Whether cmd runs the user's `AutoRun`.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    ///
    /// # Returns
    /// The run, at the first prompt.
    ///
    /// # Errors
    /// Returns an error when the window or the prompt does not come.
    fn open(
        program: &Path,
        profile: Profile,
        desktop: &'a Desktop,
        folder: &'a Path,
    ) -> XResult<Self> {
        let session = Session::open_with(program, SHELL, profile, desktop, folder)?;
        let work = session.app.root().join("work");
        fs::create_dir_all(work.join("sub")).map_err(io_context("create the work folder"))?;
        for (name, text) in FILES {
            fs::write(work.join(name), text).map_err(io_context("write a batch file"))?;
        }
        prompt_after(&session, 0, "the first prompt")?;
        let events = session.app.trace("starts.txt");
        let first = |name: &str| events.iter().find(|(_, event)| event == name);
        if let (Some((window, _)), Some((prompt, _))) = (first("window"), first("prompt")) {
            println!("cmd: window after {window:.0} ms, first prompt after {prompt:.0} ms");
        }
        Ok(Self {
            session,
            language: Language::En,
            work,
            english: speaks_english(),
            asks_codes: true,
            steps: Vec::new(),
        })
    }

    /// Gives a text as this copy of Rustle shows it.
    ///
    /// # Arguments
    /// * `key` - The text.
    ///
    /// # Returns
    /// The text in the language of the run.
    fn said(&self, key: Text) -> &'static str {
        text(Platform::Windows, self.language, key)
    }

    /// Changes the language of the window to Spanish.
    ///
    /// # Errors
    /// Returns an error when the menu does not open.
    fn in_spanish(&mut self) -> XResult<()> {
        for key in [Text::AppMenu, Text::LanguageMenu] {
            self.session.press(self.said(key))?;
        }
        self.session.press(Language::Es.native_name())?;
        self.language = Language::Es;
        Ok(())
    }

    /// Turns the hidden line that reads exit codes off in Settings.
    ///
    /// # Errors
    /// Returns an error when the settings file does not say so.
    fn without_codes(&mut self) -> XResult<()> {
        let main = self.session.window;
        stroke(&[VK_CONTROL, VK_OEM_COMMA])?;
        let title = self.said(Text::SettingsWindowTitle);
        self.session.window = self.session.app.window_titled(title)?;
        self.session.window.place(SETTINGS_AREA)?;
        self.session.press(self.said(Text::CmdExitCodes))?;
        let settings = self.session.app.root().join(CONFIG_DIR).join("config.toml");
        wait_for("saving the switch for exit codes", LIMIT, || {
            let text = fs::read_to_string(&settings).ok()?;
            text.contains("cmd_exit_codes = false").then_some(())
        })?;
        self.session.picture("03-settings")?;
        self.session.press(self.said(Text::Close))?;
        self.session.window = main;
        self.asks_codes = false;
        main.place(MAIN_AREA)
    }

    /// Types a line and presses Enter.
    ///
    /// # Arguments
    /// * `line` - The line.
    ///
    /// # Returns
    /// The prompts seen before.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn begin(&self, line: &str) -> XResult<usize> {
        let before = prompt_count(&self.session);
        write(line)?;
        stroke(&[VK_RETURN])?;
        Ok(before)
    }

    /// Waits for the end of a command and notes what it must have left.
    ///
    /// # Arguments
    /// * `before` - The prompts seen before.
    /// * `line` - The command.
    /// * `code` - Its exit code.
    /// * `output` - What it printed.
    ///
    /// # Errors
    /// Returns an error when it does not end.
    fn ended(&mut self, before: usize, line: &str, code: Code, output: Output) -> XResult<()> {
        prompt_after(&self.session, before, &format!("ending `{line}`"))?;
        self.steps.push(Step {
            line: line.to_string(),
            code,
            output,
            asked: self.asks_codes,
        });
        Ok(())
    }

    /// Runs a command.
    ///
    /// # Arguments
    /// * `line` - The command.
    /// * `code` - Its exit code.
    /// * `output` - What it prints.
    ///
    /// # Errors
    /// Returns an error when it does not end.
    fn run(&mut self, line: &str, code: Code, output: Output) -> XResult<()> {
        let before = self.begin(line)?;
        self.ended(before, line, code, output)
    }

    /// Runs several commands, one after another.
    ///
    /// # Arguments
    /// * `cases` - The commands with their exit codes and output.
    ///
    /// # Errors
    /// Returns an error when one does not end.
    fn follow(&mut self, cases: &[Case]) -> XResult<()> {
        for (line, code, output) in cases {
            self.run(line, *code, *output)?;
        }
        Ok(())
    }

    /// Checks that a command goes on although nothing was printed for longer than Rustle waits for a prompt.
    ///
    /// # Arguments
    /// * `before` - The prompts seen before it.
    /// * `picture` - The name of the picture.
    ///
    /// # Errors
    /// Returns an error when Rustle ended its block.
    fn stays_open(&self, before: usize, picture: &str) -> XResult<()> {
        thread::sleep(LONGER_THAN_ANY_WAIT);
        self.session.picture(picture)?;
        if prompt_count(&self.session) > before {
            return Err(format!("the command of {picture} ended too early"));
        }
        Ok(())
    }

    /// Waits for a file that a batch file leaves.
    ///
    /// # Arguments
    /// * `name` - The file, in the work folder.
    ///
    /// # Errors
    /// Returns an error when it does not come.
    fn leaves(&self, name: &str) -> XResult<()> {
        let file = self.work.join(name);
        wait_for(&format!("leaving {name}"), LIMIT, || {
            file.exists().then_some(())
        })
    }

    /// Waits until a file has a number of lines.
    ///
    /// # Arguments
    /// * `name` - The file, in the work folder.
    /// * `wanted` - The lines.
    ///
    /// # Errors
    /// Returns an error when it does not get there.
    fn holds(&self, name: &str, wanted: usize) -> XResult<()> {
        let file = self.work.join(name);
        wait_for(&format!("writing {wanted} lines to {name}"), LIMIT, || {
            let text = fs::read_to_string(&file).ok()?;
            (text.lines().count() == wanted).then_some(())
        })
    }

    /// Keeps a picture of the editor with a wrong name and with suggestions.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn editor(&self) -> XResult<()> {
        write("dir /b \"a b\" | nosuchname & echo %PATH% & whoa")?;
        self.session.picture("06-editor")?;
        stroke(&[VK_ESCAPE])?;
        stroke(&[VK_CONTROL, VK_C])
    }

    /// Answers batch files that wait for a key and for a line.
    ///
    /// # Errors
    /// Returns an error when a block ends before its answer.
    fn answered(&mut self) -> XResult<()> {
        let before = self.begin("waits.bat")?;
        self.leaves(r"sub\pausing")?;
        self.stays_open(before, "07-pause")?;
        write(" ")?;
        self.leaves(r"sub\asking")?;
        self.stays_open(before, "08-question")?;
        self.session.enter("Ana")?;
        self.ended(
            before,
            "waits.bat",
            Code::Is(0),
            Output::Has("Your name: Ana\n\n{here}>echo hello Ana\nhello Ana"),
        )?;
        let before = self.begin("asks.bat")?;
        self.stays_open(before, "09-asks")?;
        self.session.enter("yes")?;
        self.ended(
            before,
            "asks.bat",
            Code::Is(0),
            Output::Lines("Question? yes\ngot yes"),
        )
    }

    /// Types while a program runs, first some letters and then a whole line.
    ///
    /// # Errors
    /// Returns an error when a command does not end.
    fn early(&mut self) -> XResult<()> {
        let before = self.begin(QUIET_WAIT)?;
        thread::sleep(PAUSE);
        write("dir")?;
        self.ended(before, QUIET_WAIT, Code::Is(0), Output::Lines(""))?;
        self.run("echo clean", Code::Is(0), Output::Lines("clean"))?;
        let before = self.begin(QUIET_WAIT)?;
        thread::sleep(PAUSE);
        self.session.enter("echo ahead")?;
        self.ended(
            before,
            QUIET_WAIT,
            Code::Is(0),
            Output::Lines("\n{here}>echo ahead\nahead"),
        )?;
        self.run("echo clean too", Code::Is(0), Output::Lines("clean too"))?;
        self.session.picture("10-typed-early").map(|_| ())
    }

    /// Interrupts a program, and a batch file that asks before it ends.
    ///
    /// # Errors
    /// Returns an error when one goes on.
    fn interrupted(&mut self) -> XResult<()> {
        let line = "ping -t 127.0.0.1";
        let before = self.begin(line)?;
        thread::sleep(PAUSE * 3);
        self.session.picture("11-running")?;
        stroke(&[VK_CONTROL, VK_C])?;
        let replied = Output::Has("127.0.0.1");
        self.ended(before, line, Code::Is(INTERRUPTED), replied)?;
        let before = self.begin("loops.bat")?;
        thread::sleep(PAUSE * 3);
        stroke(&[VK_CONTROL, VK_C])?;
        self.stays_open(before, "12-terminate")?;
        self.session.enter(if self.english { "y" } else { "s" })?;
        self.ended(before, "loops.bat", Code::Any, replied)?;
        self.session.picture("13-interrupted").map(|_| ())
    }

    /// Ends a full-screen program from outside, which leaves the console in its state.
    ///
    /// # Errors
    /// Returns an error when the prompt does not come back.
    fn killed(&mut self) -> XResult<()> {
        let Some(vim) = vim() else {
            println!("cmd: vim: not run, Git Bash is not installed");
            return Ok(());
        };
        let line = format!("echo above& \"{}\" -u NONE -n", vim.display());
        let before = self.begin(&line)?;
        let id = wait_for("starting vim", LIMIT, || {
            let family = self.session.app.family().ok()?;
            let vim = family
                .iter()
                .find(|process| process.name.eq_ignore_ascii_case("vim.exe"));
            vim.map(|process| process.id)
        })?;
        thread::sleep(PAUSE * 3);
        self.session.picture("26-vim")?;
        run(Command::new("taskkill.exe").args(["/F", "/PID", &id.to_string()]))?;
        self.ended(before, &line, Code::Is(1), Output::Lines("above"))?;
        self.run("echo alive", Code::Unknown, Output::Lines("alive"))?;
        self.session.picture("27-vim-killed")?;
        self.run("ver", Code::Is(0), Output::Has("Microsoft Windows ["))
    }

    /// Runs a command that clears the screen and leaves no block.
    ///
    /// # Arguments
    /// * `line` - The command.
    ///
    /// # Errors
    /// Returns an error when it does not end.
    fn clears(&self, line: &str) -> XResult<()> {
        let before = self.begin(line)?;
        prompt_after(&self.session, before, &format!("ending `{line}`"))
    }

    /// Clears the screen and goes on.
    ///
    /// # Errors
    /// Returns an error when a command does not end.
    fn cleared(&mut self) -> XResult<()> {
        self.clears("cls")?;
        self.session.picture("28-cls")?;
        self.run("echo only this", Code::Is(0), Output::Lines("only this"))?;
        self.session.picture("29-after-cls").map(|_| ())
    }

    /// Puts text on the clipboard.
    ///
    /// # Arguments
    /// * `text` - The text, in ASCII.
    ///
    /// # Errors
    /// Returns an error when the clipboard does not take it.
    fn copy(&self, text: &str) -> XResult<()> {
        let path = self.work.join("clip.txt");
        fs::write(&path, text).map_err(io_context("write what to paste"))?;
        let file = File::open(&path).map_err(io_context("read what to paste"))?;
        run(Command::new("clip.exe").stdin(file))?;
        fs::remove_file(&path).map_err(io_context("remove the text"))
    }

    /// Pastes text.
    ///
    /// # Arguments
    /// * `text` - The text, in ASCII.
    ///
    /// # Errors
    /// Returns an error when the clipboard does not take it.
    fn paste(&self, text: &str) -> XResult<()> {
        self.copy(text)?;
        stroke(&[VK_CONTROL, VK_V])?;
        thread::sleep(PAUSE);
        Ok(())
    }

    /// Runs several commands pasted at once, one of them on several lines and with a tab.
    ///
    /// # Errors
    /// Returns an error when one does not end.
    fn several(&mut self) -> XResult<()> {
        self.paste(SEVERAL)?;
        self.session.picture("30-several-lines")?;
        let before = prompt_count(&self.session);
        stroke(&[VK_RETURN])?;
        for (done, line, said) in [
            (0, "echo first", "first"),
            (1, "if 1==1 (\n echo inside\n)", "inside"),
            (2, "echo last", "last"),
        ] {
            self.ended(before + done, line, Code::Is(0), Output::Lines(said))?;
        }
        self.session.picture("31-several-blocks").map(|_| ())
    }

    /// Tries a line longer than cmd takes, which must not run and must stay in the editor.
    ///
    /// # Errors
    /// Returns an error when something ran.
    fn too_long(&mut self) -> XResult<()> {
        let before = prompt_count(&self.session);
        self.paste(&format!("echo {}", "x".repeat(TOO_LONG)))?;
        stroke(&[VK_RETURN])?;
        self.stays_open(before, "32-too-long")?;
        stroke(&[VK_CONTROL, VK_C])?;
        self.run("echo short", Code::Is(0), Output::Lines("short"))
    }

    /// Pastes lines after one that hides Rustle's marks, which run at once and never again when the marks come back.
    ///
    /// # Errors
    /// Returns an error when a line does not run, or runs twice.
    fn carried(&mut self) -> XResult<()> {
        for (ran, first, back, picture) in [
            (1, "@echo off", "echo on", "20-carried-by-echo"),
            (2, "prompt mine$G", "%=RUSTLE_R%", "21-carried-by-prompt"),
        ] {
            let text = format!("{first}\nset AHEAD=one\necho %AHEAD%>>ahead.txt");
            self.paste(&text)?;
            let before = prompt_count(&self.session);
            stroke(&[VK_RETURN])?;
            self.holds("ahead.txt", ran)?;
            self.stays_open(before, picture)?;
            self.session.enter("cd sub")?;
            self.session.enter(back)?;
            self.ended(before, &text, Code::Any, Output::Has("cd sub"))?;
            self.run("cd ..", Code::Is(0), Output::Lines(""))?;
            self.holds("ahead.txt", ran)?;
        }
        Ok(())
    }

    /// Pastes lines after a batch file that hides Rustle's marks, which must wait in the editor, and after one that asks, which must run.
    ///
    /// # Errors
    /// Returns an error when a line runs somewhere else or does not run after the answer.
    fn left(&mut self) -> XResult<()> {
        fs::write(self.work.join("own.bat"), "@prompt mine$G\r\n")
            .map_err(io_context("write a batch file"))?;
        let late = "echo late>>late.txt";
        self.paste(&format!("own.bat\n{late}"))?;
        let before = prompt_count(&self.session);
        stroke(&[VK_RETURN])?;
        self.stays_open(before, "22-waiting")?;
        self.session.enter("cd sub")?;
        self.session.picture("23-left")?;
        self.session.enter("%=RUSTLE_R%")?;
        let typed = Output::Has("mine>cd sub");
        self.ended(before, "own.bat", Code::Any, typed)?;
        self.stays_open(before + 1, "24-back-in-the-editor")?;
        if [r"late.txt", r"sub\late.txt"].map(|name| self.work.join(name).exists()) != [false; 2] {
            return Err("a line that waited ran without anybody asking".to_string());
        }
        stroke(&[VK_RETURN])?;
        self.ended(before + 1, late, Code::Is(0), Output::Lines(""))?;
        self.holds(r"sub\late.txt", 1)?;
        self.run("cd ..", Code::Is(0), Output::Lines(""))?;
        self.paste("asks.bat\necho after the answer")?;
        let before = prompt_count(&self.session);
        stroke(&[VK_RETURN])?;
        self.stays_open(before, "25-asks-first")?;
        self.session.enter("yes")?;
        let answered = Output::Lines("Question? yes\ngot yes");
        self.ended(before, "asks.bat", Code::Is(0), answered)?;
        let after = Output::Lines("after the answer");
        self.ended(before + 1, "echo after the answer", Code::Is(0), after)
    }

    /// Types a line longer than cmd takes and another one as soon as a session opens: none may run.
    ///
    /// # Errors
    /// Returns an error when the second line ran without the first, or the prompt came too soon to tell.
    fn too_long_early(&self) -> XResult<()> {
        let loose = self.session.app.root().join("loose.txt");
        self.copy(&format!("echo {}", "x".repeat(TOO_LONG)))?;
        let before = prompt_count(&self.session);
        self.session.press(self.said(Text::NewSession))?;
        stroke(&[VK_CONTROL, VK_V])?;
        stroke(&[VK_RETURN])?;
        write(&format!("echo loose>\"{}\"", loose.display()))?;
        stroke(&[VK_RETURN])?;
        if prompt_count(&self.session) != before {
            return Err("the first prompt came before the lines were typed".to_string());
        }
        prompt_after(&self.session, before, "a prompt after the long line")?;
        thread::sleep(LONGER_THAN_ANY_WAIT);
        self.session.picture("too-long-early")?;
        stroke(&[VK_CONTROL, VK_C])?;
        if loose.exists() {
            return Err("a line ran although the one before it was given back".to_string());
        }
        println!(
            "cmd: a line too long, typed before the first prompt, took the next one to the editor"
        );
        Ok(())
    }

    /// Hides Rustle's marks from it, uses the terminal by hand and brings them back, first by the prompt and then by `echo`.
    ///
    /// # Errors
    /// Returns an error when the terminal does not answer or the editor does not return.
    fn classic(&mut self) -> XResult<()> {
        let line = "prompt mine$G";
        let before = self.begin(line)?;
        self.stays_open(before, "14-own-prompt")?;
        self.session.enter("echo again>>count.txt")?;
        self.holds("count.txt", 1)?;
        stroke(&[VK_F3])?;
        self.session.picture("15-f3")?;
        stroke(&[VK_RETURN])?;
        self.holds("count.txt", 2)?;
        stroke(&[VK_SHIFT, VK_F3])?;
        stroke(&[VK_RETURN])?;
        self.holds("count.txt", 3)?;
        self.stays_open(before, "16-typed-by-hand")?;
        self.session.enter("%=RUSTLE_R%")?;
        self.ended(
            before,
            line,
            Code::Any,
            Output::Has("mine>echo again>>count.txt"),
        )?;
        self.run("echo back", Code::Is(0), Output::Lines("back"))?;
        let line = "echo off";
        let before = self.begin(line)?;
        self.stays_open(before, "17-echo-off")?;
        self.session.enter("echo blind>blind.txt")?;
        self.holds("blind.txt", 1)?;
        self.stays_open(before, "18-still-off")?;
        self.session.enter("echo on")?;
        self.ended(before, line, Code::Any, Output::Anything)?;
        self.run("echo back again", Code::Is(0), Output::Lines("back again"))?;
        self.session.picture("19-back").map(|_| ())
    }

    /// Closes Rustle and compares what was typed with what it stored.
    ///
    /// # Returns
    /// The stored session.
    ///
    /// # Errors
    /// Returns every difference.
    fn close(&mut self) -> XResult<Stored> {
        self.session.finish(self.language)?;
        let stored = blocks(self.session.app.root())?;
        let typed: Vec<&str> = self.steps.iter().map(|step| step.line.as_str()).collect();
        let kept: Vec<&str> = stored
            .blocks
            .iter()
            .map(|block| block.info.command.as_str())
            .collect();
        if typed != kept {
            return Err(format!(
                "{} commands were typed and {} stored: {kept:#?}",
                typed.len(),
                kept.len()
            ));
        }
        let pairs = self.steps.iter().zip(&stored.blocks);
        let wrong: Vec<String> = pairs
            .filter_map(|(step, block)| self.difference(step, block))
            .collect();
        if !wrong.is_empty() {
            return Err(wrong.join("\n"));
        }
        println!(
            "cmd: {} commands, each stored once with its output, exit codes {}",
            self.steps.len(),
            if self.asks_codes { "on" } else { "off" }
        );
        Ok(stored)
    }

    /// Finds what is wrong with a stored block.
    ///
    /// # Arguments
    /// * `step` - The command typed.
    /// * `block` - Its block.
    ///
    /// # Returns
    /// The difference, or `None` when the block is right.
    fn difference(&self, step: &Step, block: &Block) -> Option<String> {
        let code = match step.code {
            Code::Is(code) if step.asked => Some(code),
            Code::Refused => Some(1),
            Code::Any => block.info.exit,
            Code::Is(_) | Code::Unknown => None,
        };
        let text = shown(block).replace(&self.work.display().to_string(), FOLDER);
        let right = match step.output {
            Output::Lines(lines) => text == lines,
            Output::Said(lines) if self.english => text == lines,
            Output::Said(_) => !text.is_empty(),
            Output::Has(part) => text.contains(part),
            Output::Anything => true,
        };
        (block.info.exit != code || !right).then(|| {
            format!(
                "`{}` ended with {:?} instead of {code:?} and left {text:?}",
                step.line, block.info.exit
            )
        })
    }

    /// Opens Rustle again, types two lines before a first prompt, continues the stored session and runs its last command from the history.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `stored` - The session.
    ///
    /// # Errors
    /// Returns an error when the session does not come back whole.
    fn reopen(&mut self, program: &Path, stored: &Stored) -> XResult<()> {
        let before = prompt_count(&self.session);
        self.session.open_again(program)?;
        prompt_after(&self.session, before, "a prompt after coming back")?;
        self.session.press(self.said(Text::NewSession))?;
        self.session.enter("set FIRST=one")?;
        let proof = self.session.app.root().join("early.txt");
        let line = format!("echo %FIRST%, two>\"{}\"", proof.display());
        let said = self.session.prove(&line, &proof, LIMIT)?;
        println!("cmd: two lines typed before the first prompt gave \"{said}\"");
        if said != "one, two" {
            return Err("the lines typed early ran out of order".to_string());
        }
        prompt_after(&self.session, before + 3, "a prompt after the early lines")?;
        self.session.press(&stored.title)?;
        prompt_after(&self.session, before + 4, "a prompt of the stored session")?;
        self.session.picture("33-reopened")?;
        let ready = prompt_count(&self.session);
        stroke(&[VK_UP])?;
        self.session.picture("34-history")?;
        stroke(&[VK_RETURN])?;
        prompt_after(&self.session, ready, "a command from the history")?;
        self.session.picture("35-continued")?;
        self.session.finish(self.language)?;
        let after = blocks(self.session.app.root())?.blocks;
        let last = |blocks: &[Block]| blocks.last().map(|block| block.info.command.clone());
        let grown = after.len() == stored.blocks.len() + 1;
        if !grown || last(&after) != last(&stored.blocks) {
            return Err(format!(
                "{} blocks before and {} after coming back",
                stored.blocks.len(),
                after.len()
            ));
        }
        println!("cmd: the session came back whole and went on");
        Ok(())
    }
}
