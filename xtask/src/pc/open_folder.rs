use std::cell::Cell;
use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

use rustle_core::dirs::CONFIG_DIR;
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::platform::Platform;
use rustle_windows::{Folder, known_folder, shells};
use windows::Win32::UI::Accessibility::UIA_ListItemControlTypeId;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_CONTROL, VK_RETURN};

use super::blocks::prompt_count;
use super::desktop::{Control, Desktop, click, point_at, strike, wait_for};
use super::hands::{ask_to_close, is_in_front, is_minimized, minimize, write};
use super::live::{App, Session, folders, variables};
use crate::util::{XResult, io_context, run};

const PLACE: &str = "%V";
const ASKED: &str = "RUSTLE_SUITE_FOLDER";
const CMD: &str = "cmd";
const GIT_BASH: &str = "git-bash";
const GIT_BASH_NAME: &str = "Git Bash";
const GIT_BASH_TITLE: &str = "64:/";
const WINDOWS_POWERSHELL: &str = "powershell";
const REPLY: Duration = Duration::from_secs(20);
const ANSWER: Duration = Duration::from_secs(45);
const MOMENT: Duration = Duration::from_millis(1);
const SHORTEST_STOP: Duration = Duration::from_secs(1);
const FIRST_NAME: &str = "año ñ 😀 100% %TEMP% & ^c^";
const SECOND_NAME: &str = "!b! it's (y) {z} $a; e,f=g";
const BRACKETS_NAME: &str = "[x] `d`";
const ROW_START: i32 = 40;
const QUICK: usize = 5;
const LONG: usize = 300;
const DEEP: usize = 240;
const SILENT_SERVER: &str = r"\\192.0.2.1\tools";

pub struct Verb {
    program: PathBuf,
    arguments: String,
    name: Option<&'static str>,
}

struct Run<'a> {
    verb: &'a Verb,
    session: Session<'a>,
    language: Language,
    shell: String,
    root: PathBuf,
    sessions: Cell<usize>,
    prompts: Cell<usize>,
}

impl Verb {
    /// Reads the command line that Explorer runs for a folder.
    ///
    /// # Arguments
    /// * `line` - The line, with `%V` where the folder goes.
    ///
    /// # Returns
    /// The program and its arguments, kept as they are written.
    ///
    /// # Errors
    /// Returns an error when the program is not between quotes or no folder is given.
    pub fn read(line: &str) -> XResult<Self> {
        let (program, arguments) = line
            .strip_prefix('"')
            .and_then(|rest| rest.split_once('"'))
            .filter(|(_, arguments)| arguments.contains(PLACE))
            .ok_or_else(|| format!("{line} opens no folder"))?;
        Ok(Self {
            program: program.into(),
            arguments: arguments.trim_start().to_string(),
            name: None,
        })
    }

    /// Notes that the line is in the registry, so that Windows itself can also be asked to run it.
    ///
    /// # Arguments
    /// * `name` - The name of the verb.
    ///
    /// # Returns
    /// The command.
    pub fn named(self, name: &'static str) -> Self {
        Self {
            name: Some(name),
            ..self
        }
    }

    /// Writes the line the installer would write for a program that is not installed.
    ///
    /// # Arguments
    /// * `program` - The program.
    ///
    /// # Returns
    /// The command.
    ///
    /// # Errors
    /// Returns an error when the program has no full path.
    pub fn of(program: &Path) -> XResult<Self> {
        let program = std::path::absolute(program).map_err(io_context("find the program"))?;
        Self::read(&format!("\"{}\" \"{PLACE}\\.\"", program.display()))
    }

    /// Starts the program as Explorer does for a folder.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    /// * `root` - The folders of the copy.
    ///
    /// # Returns
    /// The process.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    fn open(&self, folder: &Path, root: &Path) -> XResult<Child> {
        let folder = folder.to_string_lossy();
        self.start(&self.arguments.replace(PLACE, &folder), root)
    }

    /// Starts the program with arguments of any kind.
    ///
    /// # Arguments
    /// * `arguments` - The rest of the command line.
    /// * `root` - The folders of the copy, where it starts.
    ///
    /// # Returns
    /// The process.
    ///
    /// # Errors
    /// Returns an error when it cannot start.
    fn start(&self, arguments: &str, root: &Path) -> XResult<Child> {
        Command::new(&self.program)
            .raw_arg(arguments)
            .envs(variables(root))
            .current_dir(root)
            .spawn()
            .map_err(io_context(format!("start Rustle with {arguments}")))
    }
}

/// Opens folders as Explorer does and asks the shells where they are.
///
/// # Arguments
/// * `verb` - What Explorer runs.
/// * `folder` - Where the pictures go.
/// * `language` - `en` or `es`.
/// * `part` - `shells` for each shell with Rustle closed and open, `quick` for several folders at once, `odd` for what is no folder and folders of an unusual kind.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(verb: &Verb, folder: &Path, language: &str, part: &str) -> XResult<()> {
    let language = match language {
        "en" => Language::En,
        "es" => Language::Es,
        _ => return Err(format!("{language} is not one of en and es")),
    };
    let desktop = Desktop::connect()?;
    match part {
        "shells" => in_every_shell(verb, &desktop, folder, language),
        "quick" => quickly(verb, &desktop, folder, language),
        "odd" => oddities(verb, &desktop, folder, language),
        _ => Err(format!("{part} is not one of shells, quick and odd")),
    }
}

/// Opens a folder with Rustle closed, with it open and minimised, and on a network path, for each shell of this PC as the default one.
///
/// # Arguments
/// * `verb` - What Explorer runs.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
/// * `language` - The language of the window.
///
/// # Errors
/// Returns an error when a shell is somewhere else.
fn in_every_shell(
    verb: &Verb,
    desktop: &Desktop,
    folder: &Path,
    language: Language,
) -> XResult<()> {
    for shell in shells() {
        let root = prepare(&shell.id, language)?;
        let first = make(&root.join(FIRST_NAME))?;
        let second = make(&root.join(SECOND_NAME))?;
        let child = verb.open(&first, &root)?;
        let mut run = Run::of(verb, child, root, desktop, folder, language, &shell.id)?;
        run.has_sessions(1)?;
        run.is_in("first", &first)?;
        let code = code_of(language);
        run.session
            .picture(&format!("open-{code}-{}-closed", shell.id))?;
        minimize(run.session.window);
        let took = run.hand_over(&verb.arguments.replace(PLACE, &second.to_string_lossy()))?;
        wait_for("bringing the window forward", REPLY, || {
            is_in_front(run.session.window).then_some(())
        })?;
        run.has_sessions(2)?;
        run.is_in("second", &second)?;
        run.session
            .picture(&format!("open-{code}-{}-open", shell.id))?;
        println!(
            "open-folder: {}: with Rustle closed and open it is where it was asked; the second copy ended with 0 after {} ms",
            shell.name,
            took.as_millis()
        );
        run.in_brackets(&shell.program)?;
        run.on_the_network(&second)?;
        run.session.finish(language)?;
    }
    Ok(())
}

/// Opens several folders at the same time with Rustle closed, with it open, while it closes and while it stops a job.
///
/// # Arguments
/// * `verb` - What Explorer runs.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
/// * `language` - The language of the window.
///
/// # Errors
/// Returns an error when a folder is lost or opens twice.
fn quickly(verb: &Verb, desktop: &Desktop, folder: &Path, language: Language) -> XResult<()> {
    let root = prepare(CMD, language)?;
    let folders: Vec<PathBuf> = (1..=QUICK * 2)
        .map(|number| make(&root.join(format!("folder {number}"))))
        .collect::<XResult<_>>()?;
    let (early, late) = folders.split_at(QUICK);
    let first = last_of(open_all(verb, early, &root)?)?;
    let mut run = Run::of(verb, first, root, desktop, folder, language, CMD)?;
    run.has_sessions(QUICK)?;
    run.session
        .picture(&format!("quick-{}-closed", code_of(language)))?;
    run.are_in(early)?;
    println!("open-folder: {QUICK} folders at once with Rustle closed gave {QUICK} sessions");
    for copy in open_all(verb, late, &run.root)? {
        ended_well(copy)?;
    }
    run.has_sessions(QUICK * 2)?;
    run.are_in(&folders)?;
    run.session
        .picture(&format!("quick-{}-open", code_of(language)))?;
    println!("open-folder: {QUICK} folders at once with Rustle open gave {QUICK} more");
    for (round, folder) in late.iter().enumerate() {
        ask_to_close(run.session.window);
        let next = verb.open(folder, &run.root)?;
        run.follow(next)?;
        run.has_sessions(1)?;
        run.is_in(&format!("closing-{round}"), folder)?;
    }
    println!(
        "open-folder: {QUICK} times, a folder chosen while Rustle closed opened in a new copy"
    );
    ask_to_close(run.session.window);
    let next = last_of(open_all(verb, early, &run.root)?)?;
    run.follow(next)?;
    run.has_sessions(QUICK)?;
    run.are_in(early)?;
    run.session
        .picture(&format!("quick-{}-closing", code_of(language)))?;
    println!("open-folder: {QUICK} folders at once while Rustle closed gave {QUICK} in a new copy");
    run.while_a_job_stops(late)?;
    run.session
        .picture(&format!("quick-{}-stopping", code_of(language)))?;
    run.session.finish(language)?;
    Ok(())
}

/// Opens folders of an unusual kind and what is no folder, with Rustle open and then closed.
///
/// # Arguments
/// * `verb` - What Explorer runs.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the pictures go.
/// * `language` - The language of the window.
///
/// # Errors
/// Returns an error when a shell is somewhere else, or when Rustle says nothing of what it did not open.
fn oddities(verb: &Verb, desktop: &Desktop, folder: &Path, language: Language) -> XResult<()> {
    let shell = shells().swap_remove(0).id;
    let root = prepare(&shell, language)?;
    let plain = make(&root.join("plain"))?;
    let deep = make(&of_length(&root, "d", DEEP))?;
    let long = make(&of_length(&root, "l", LONG))?;
    let file = root.join("file.txt");
    fs::write(&file, "text").map_err(io_context("write a file"))?;
    let child = verb.start("", &root)?;
    let mut run = Run::of(verb, child, root, desktop, folder, language, &shell)?;
    run.has_sessions(1)?;
    let explorer = |folder: &Path| verb.arguments.replace(PLACE, &folder.to_string_lossy());
    let root = run.root.clone();
    let good = [
        ("drive", explorer(Path::new(r"C:\")), PathBuf::from(r"C:\")),
        ("relative", "plain".to_string(), plain.clone()),
        ("without-dot", format!("\"{}\"", plain.display()), plain),
        ("deep", explorer(&deep), deep),
    ];
    for (index, (name, arguments, expected)) in good.iter().enumerate() {
        run.hand_over(arguments)?;
        run.has_sessions(index + 2)?;
        run.is_in(name, expected)?;
        println!(
            "open-folder: {name}: the session is in {}",
            expected.display()
        );
    }
    let mut sessions = good.len() + 1;
    if let Some(name) = verb.name {
        let special = make(&root.join(FIRST_NAME))?;
        through_windows(name, &special, &root)?;
        sessions += 1;
        run.has_sessions(sessions)?;
        run.is_in("through-windows", &special)?;
        println!(
            "open-folder: Windows runs its verb \"{name}\" for {}",
            special.display()
        );
    }
    let gone = root.join("gone");
    let shown = |path: &Path| path.to_string_lossy().into_owned();
    let bad = [
        ("gone", explorer(&gone), shown(&gone)),
        ("file", explorer(&file), shown(&file)),
        (
            "missing",
            "nowhere".to_string(),
            shown(&root.join("nowhere")),
        ),
        ("empty", "\"\"".to_string(), String::new()),
        (
            "two",
            r"C:\Windows C:\Users".to_string(),
            r"C:\Windows C:\Users".to_string(),
        ),
        (
            "option",
            "--open-folder".to_string(),
            "--open-folder".to_string(),
        ),
        ("long", explorer(&long), shown(&long)),
        (
            "server",
            explorer(Path::new(SILENT_SERVER)),
            SILENT_SERVER.to_string(),
        ),
    ];
    for (name, arguments, asked) in &bad {
        let took = run.hand_over(arguments)?;
        let notice = format::not_a_folder(language, asked);
        run.says(&notice)?;
        run.session
            .picture(&format!("bad-{}-{name}", code_of(language)))?;
        run.has_sessions(sessions)?;
        println!(
            "open-folder: {name}: \"{notice}\", no new session; the second copy ended with 0 after {} ms",
            took.as_millis()
        );
    }
    let home = known_folder(Folder::Profile).ok_or("the user's folder is unknown")?;
    for (name, arguments, asked) in [&bad[0], &bad[3], &bad[4], &bad[5]] {
        run.session.finish(language)?;
        let next = verb.start(arguments, &root)?;
        run.follow(next)?;
        run.says(&format::not_a_folder(language, asked))?;
        run.session
            .picture(&format!("bad-{}-{name}-closed", code_of(language)))?;
        run.has_sessions(1)?;
        run.is_in(&format!("{name}-closed"), &home)?;
        println!("open-folder: {name}: with Rustle closed it says so and opens at home");
    }
    run.session.finish(language)?;
    Ok(())
}

impl<'a> Run<'a> {
    /// Waits for the window of the first copy.
    ///
    /// # Arguments
    /// * `verb` - What Explorer runs.
    /// * `child` - The copy.
    /// * `root` - Its folders.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    /// * `language` - The language of the window.
    /// * `shell` - The id of the default shell.
    ///
    /// # Returns
    /// The run.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    fn of(
        verb: &'a Verb,
        child: Child,
        root: PathBuf,
        desktop: &'a Desktop,
        folder: &'a Path,
        language: Language,
        shell: &str,
    ) -> XResult<Self> {
        Ok(Self {
            verb,
            session: Session::of(App::of(child, root.clone()), desktop, folder)?,
            language,
            shell: shell.to_string(),
            root,
            sessions: Cell::new(0),
            prompts: Cell::new(0),
        })
    }

    /// Starts one more copy and waits until it ends.
    ///
    /// # Arguments
    /// * `arguments` - The rest of its command line.
    ///
    /// # Returns
    /// How long it took.
    ///
    /// # Errors
    /// Returns an error when it stays or fails.
    fn hand_over(&self, arguments: &str) -> XResult<Duration> {
        let begun = Instant::now();
        ended_well(self.verb.start(arguments, &self.root)?)?;
        Ok(begun.elapsed())
    }

    /// Waits until the session list has a number of open sessions.
    ///
    /// # Arguments
    /// * `count` - How many.
    ///
    /// # Errors
    /// Returns an error when there are fewer or more.
    fn has_sessions(&self, count: usize) -> XResult<()> {
        let close = text(Platform::Windows, self.language, Text::CloseSession);
        let mut found = 0;
        wait_for("", REPLY, || {
            found = self.session.named(close).ok()?.len();
            (found == count).then_some(())
        })
        .map_err(|_| format!("the list has {found} sessions instead of {count}"))?;
        let new = count.saturating_sub(self.sessions.replace(count));
        self.prompts.set(self.prompts.get() + new);
        Ok(())
    }

    /// Finds sessions in the list.
    ///
    /// # Arguments
    /// * `fits` - Tells whether a title is wanted.
    ///
    /// # Returns
    /// Their rows, from the top.
    ///
    /// # Errors
    /// Returns an error when nothing in the window has such a name.
    fn rows(&self, fits: impl Fn(&str) -> bool) -> XResult<Vec<Control>> {
        let mut rows = self.session.matching("the session list", fits)?;
        rows.retain(|row| row.kind == UIA_ListItemControlTypeId);
        Ok(rows)
    }

    /// Waits until every shell has shown the prompt it owes, which Git Bash tells only by the title it sets.
    ///
    /// # Errors
    /// Returns an error when one does not come.
    fn settle(&self) -> XResult<()> {
        wait_for("showing the prompt", ANSWER, || {
            let ready = if self.shell == GIT_BASH {
                self.rows(|name| name.contains(GIT_BASH_TITLE)).ok()?.len() >= self.sessions.get()
            } else {
                prompt_count(&self.session) >= self.prompts.get()
            };
            ready.then_some(())
        })
    }

    /// Goes on with the copy that takes the place of the one that is ending.
    ///
    /// # Arguments
    /// * `next` - The new copy.
    ///
    /// # Errors
    /// Returns an error when the first copy stays or the new one opens no window.
    fn follow(&mut self, next: Child) -> XResult<()> {
        self.sessions.set(0);
        self.session.follow(next)
    }

    /// Quits while a job that ignores the end of its console still runs, and opens several folders meanwhile.
    ///
    /// # Arguments
    /// * `folders` - The folders.
    ///
    /// # Errors
    /// Returns an error when one is lost or when the window that is ending comes back.
    fn while_a_job_stops(&mut self, folders: &[PathBuf]) -> XResult<()> {
        let press = |key| {
            self.session
                .press(text(Platform::Windows, self.language, key))
        };
        let proof = self.root.join("job.txt");
        press(Text::TabJobs)?;
        press(Text::NewJob)?;
        write("Stubborn")?;
        press(Text::JobShell)?;
        self.session.press(GIT_BASH_NAME)?;
        press(Text::StepPlaceholder)?;
        write(&format!(
            "trap '' HUP TERM INT; echo up > '{}'; while :; do sleep 0.2; done",
            proof.to_string_lossy().replace('\\', "/")
        ))?;
        strike(&[VK_CONTROL, VK_RETURN])?;
        press(Text::RunJob)?;
        wait_for("starting the job", ANSWER, || proof.exists().then_some(()))?;
        let window = self.session.window;
        ask_to_close(window);
        press(Text::StopAndQuit)?;
        minimize(window);
        let copies = open_all(self.verb, folders, &self.root)?;
        let begun = Instant::now();
        let mut came_back = false;
        while window.is_open() && begun.elapsed() < REPLY {
            came_back |= !is_minimized(window) && window.is_open();
            thread::sleep(MOMENT);
        }
        let took = begun.elapsed();
        self.follow(last_of(copies)?)?;
        if came_back {
            return Err("the window came back while Rustle was ending".to_string());
        }
        if took < SHORTEST_STOP {
            return Err("the job stopped at once, so this proves nothing".to_string());
        }
        self.has_sessions(folders.len())?;
        self.are_in(folders)?;
        println!(
            "open-folder: {} folders at once while Rustle stopped a job for {} ms gave as many in a new copy, and the old window stayed minimised",
            folders.len(),
            took.as_millis()
        );
        Ok(())
    }

    /// Types a line that leaves a file and waits for the file and for the next prompt.
    ///
    /// # Arguments
    /// * `line` - The line.
    /// * `proof` - The file.
    ///
    /// # Returns
    /// What the file says.
    ///
    /// # Errors
    /// Returns an error when the file or the prompt does not come.
    fn answer(&self, line: &str, proof: &Path) -> XResult<String> {
        self.settle()?;
        let _ = fs::remove_file(proof);
        let said = self.session.prove(line, proof, ANSWER)?;
        self.prompts.set(self.prompts.get() + 1);
        self.settle()?;
        Ok(said)
    }

    /// Asks the shell in front where it is, through a file it writes.
    ///
    /// # Arguments
    /// * `name` - A name for the file.
    ///
    /// # Returns
    /// The folder.
    ///
    /// # Errors
    /// Returns an error when no answer comes.
    fn place(&self, name: &str) -> XResult<PathBuf> {
        let proof = self.root.join(format!("answer-{name}.txt"));
        let file = proof.display();
        if self.shell == CMD {
            let page = proof.with_extension("page");
            self.answer(&format!("chcp 65001>\"{}\"", page.display()), &page)?;
        }
        let line = match self.shell.as_str() {
            CMD => format!("cd>\"{file}\""),
            GIT_BASH => format!("pwd -W > '{}'", file.to_string().replace('\\', "/")),
            _ => format!("[IO.File]::WriteAllText('{file}', $PWD.ProviderPath)"),
        };
        let said = self.answer(&line, &proof)?;
        Ok(if self.shell == GIT_BASH {
            said.replace('/', "\\").into()
        } else {
            said.into()
        })
    }

    /// Checks where the shell in front is.
    ///
    /// # Arguments
    /// * `name` - A name for the file of its answer.
    /// * `folder` - Where it should be.
    ///
    /// # Errors
    /// Returns an error when it is somewhere else.
    fn is_in(&self, name: &str, folder: &Path) -> XResult<()> {
        let place = self.place(name)?;
        if place.as_os_str().eq_ignore_ascii_case(folder) {
            Ok(())
        } else {
            Err(format!("{}: {place:?} instead of {folder:?}", self.shell))
        }
    }

    /// Goes through every open session and checks that each is in a folder of its own.
    ///
    /// # Arguments
    /// * `folders` - The folders, one for each session.
    ///
    /// # Errors
    /// Returns an error when one is missing or there twice.
    fn are_in(&self, folders: &[PathBuf]) -> XResult<()> {
        let rows = self.rows(|_| true)?;
        let mut places = Vec::new();
        for (index, row) in rows.iter().take(folders.len()).enumerate() {
            let area = row.area;
            point_at(area.left + ROW_START, (area.top + area.bottom) / 2)?;
            click()?;
            places.push(self.place(&format!("{}-of-{}", index, folders.len()))?);
        }
        let mut expected = folders.to_vec();
        expected.sort();
        places.sort();
        if places == expected {
            Ok(())
        } else {
            Err(format!("the sessions are in {places:?}"))
        }
    }

    /// Waits until a notice shows.
    ///
    /// # Arguments
    /// * `notice` - Its text.
    ///
    /// # Errors
    /// Returns an error when it does not.
    fn says(&self, notice: &str) -> XResult<()> {
        wait_for(&format!("saying {notice}"), REPLY, || {
            self.session.named(notice).ok().map(|_| ())
        })
    }

    /// Opens a folder with brackets in its name, and warns while Windows PowerShell starts in its own folder instead.
    ///
    /// # Arguments
    /// * `program` - The shell's program.
    ///
    /// # Errors
    /// Returns an error when the shell is somewhere else.
    fn in_brackets(&self, program: &Path) -> XResult<()> {
        let folder = make(&self.root.join(BRACKETS_NAME))?;
        self.hand_over(
            &self
                .verb
                .arguments
                .replace(PLACE, &folder.to_string_lossy()),
        )?;
        self.has_sessions(self.sessions.get() + 1)?;
        if self.shell != WINDOWS_POWERSHELL {
            return self.is_in("brackets", &folder);
        }
        let place = self.place("brackets")?;
        let own = program.parent().unwrap_or(program);
        if place == folder {
            println!("open-folder: {}: a name with brackets works", self.shell);
            return Ok(());
        }
        let wrong = format!("{}: {place:?} instead of {folder:?}", self.shell);
        if !place.as_os_str().eq_ignore_ascii_case(own) {
            return Err(wrong);
        }
        println!("::warning title=open-folder::{wrong}");
        Ok(())
    }

    /// Opens a folder of this PC by its network path, where Command Prompt cannot start.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Errors
    /// Returns an error when the shell is somewhere else.
    fn on_the_network(&self, folder: &Path) -> XResult<()> {
        let path = folder.to_string_lossy().replacen(':', "$", 1);
        let shared = PathBuf::from(format!(r"\\localhost\{path}"));
        if fs::read_dir(&shared).is_err() {
            println!("open-folder: this user may not use {}", shared.display());
            return Ok(());
        }
        let line = self
            .verb
            .arguments
            .replace(PLACE, &shared.to_string_lossy());
        self.hand_over(&line)?;
        self.has_sessions(self.sessions.get() + 1)?;
        let expected = if self.shell == CMD {
            known_folder(Folder::System)
                .and_then(|system| system.parent().map(PathBuf::from))
                .ok_or("the folder of Windows is unknown")?
        } else {
            shared
        };
        self.is_in("network", &expected)?;
        println!(
            "open-folder: {}: a network path starts in {}",
            self.shell,
            expected.display()
        );
        Ok(())
    }
}

/// Starts a copy for each of several folders at the same time.
///
/// # Arguments
/// * `verb` - What Explorer runs.
/// * `folders` - The folders.
/// * `root` - The folders of the copy.
///
/// # Returns
/// The processes.
///
/// # Errors
/// Returns an error when one cannot start.
fn open_all(verb: &Verb, folders: &[PathBuf], root: &Path) -> XResult<Vec<Child>> {
    folders
        .iter()
        .map(|folder| verb.open(folder, root))
        .collect()
}

/// Waits until every copy but one has handed its folder over and ended with 0.
///
/// # Arguments
/// * `copies` - The processes.
///
/// # Returns
/// The one that stays.
///
/// # Errors
/// Returns an error when none or more than one stays.
fn last_of(mut copies: Vec<Child>) -> XResult<Child> {
    let ended = wait_for("leaving one copy", ANSWER, || {
        copies.retain_mut(|copy| !matches!(copy.try_wait(), Ok(Some(code)) if code.success()));
        (copies.len() <= 1).then_some(())
    });
    if ended.is_err() {
        copies.iter_mut().for_each(|copy| {
            let _ = copy.kill();
        });
    }
    ended?;
    copies
        .pop()
        .ok_or_else(|| "every copy ended, so their folders are lost".to_string())
}

/// Asks Windows to run a verb of a folder, as its menu in Explorer does.
///
/// # Arguments
/// * `verb` - The verb's name.
/// * `folder` - The folder.
/// * `root` - The folders of the copy.
///
/// # Errors
/// Returns an error when Windows does not start it.
fn through_windows(verb: &str, folder: &Path, root: &Path) -> XResult<()> {
    let script = format!(
        "$start = New-Object Diagnostics.ProcessStartInfo $env:{ASKED}; $start.Verb = '{verb}'; $start.UseShellExecute = $true; [void][Diagnostics.Process]::Start($start)"
    );
    run(Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", &script])
        .envs(variables(root))
        .env(ASKED, folder))
}

/// Names a language as the settings do.
///
/// # Arguments
/// * `language` - The language.
///
/// # Returns
/// `en` or `es`.
fn code_of(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::Es => "es",
    }
}

/// Waits for the end of a copy that had to hand its folder over.
///
/// # Arguments
/// * `copy` - The process.
///
/// # Errors
/// Returns an error when it stays or fails.
fn ended_well(mut copy: Child) -> XResult<()> {
    let begun = Instant::now();
    while begun.elapsed() < REPLY {
        match copy.try_wait().map_err(io_context("wait for a copy"))? {
            Some(code) if code.success() => return Ok(()),
            Some(code) => return Err(format!("a second copy ended with {code}")),
            None => thread::sleep(MOMENT),
        }
    }
    let _ = copy.kill();
    Err("a second copy did not end".to_string())
}

/// Makes the folders of a copy with a default shell and a language.
///
/// # Arguments
/// * `shell` - The id of the shell.
/// * `language` - The language.
///
/// # Returns
/// Their folder, by its long name.
///
/// # Errors
/// Returns an error when they cannot be written.
fn prepare(shell: &str, language: Language) -> XResult<PathBuf> {
    let root = folders(shell)?;
    let code = code_of(language);
    fs::write(
        root.join(CONFIG_DIR).join("config.toml"),
        format!("[general]\nlanguage = \"{code}\"\n\n[shell]\ndefault = \"{shell}\"\n"),
    )
    .map_err(io_context("write the settings"))?;
    let long = root
        .canonicalize()
        .map_err(io_context("find the folders of the copy"))?;
    let long = long.to_string_lossy();
    Ok(long.strip_prefix(r"\\?\").unwrap_or(&long).into())
}

/// Makes a folder.
///
/// # Arguments
/// * `folder` - The folder.
///
/// # Returns
/// The same path.
///
/// # Errors
/// Returns an error when it cannot be made.
fn make(folder: &Path) -> XResult<PathBuf> {
    fs::create_dir_all(folder).map_err(io_context("make a folder"))?;
    Ok(folder.to_path_buf())
}

/// Names a folder whose whole path has a length.
///
/// # Arguments
/// * `root` - The folder it is in.
/// * `letter` - What its name is made of.
/// * `length` - The length.
///
/// # Returns
/// The path.
fn of_length(root: &Path, letter: &str, length: usize) -> PathBuf {
    let mut folder = root.to_path_buf();
    while folder.as_os_str().len() + 1 < length {
        let missing = length - folder.as_os_str().len() - 1;
        let part = if missing > 100 { 90 } else { missing };
        folder.push(letter.repeat(part));
    }
    folder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_of_the_installer_is_kept_as_it_is_written() {
        let verb = Verb::read(r#""C:\a b\rustle.exe" "%V\.""#).unwrap();
        assert_eq!(verb.program, Path::new(r"C:\a b\rustle.exe"));
        assert_eq!(verb.arguments, r#""%V\.""#);
        assert!(Verb::read(r#""C:\a b\rustle.exe""#).is_err());
        assert!(Verb::read(r"C:\rustle.exe %V").is_err());
    }

    #[test]
    fn a_long_folder_has_the_length_asked_for() {
        for length in [DEEP, LONG] {
            let folder = of_length(Path::new(r"C:\Users\x"), "l", length);
            assert_eq!(folder.as_os_str().len(), length);
        }
    }
}
