use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use rustle_core::i18n::Language;
use rustle_shell::ShellKind;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_C, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_TAB, VK_UP,
};

use super::blocks::{prompt_after, prompt_count};
use super::desktop::{Desktop, strike, wait_for};
use super::hands::write;
use super::keyboard::{letter, stroke};
use super::live::{Session, readable};
use super::runner::only_on_a_runner;
use crate::util::{XResult, io_context};

const CMD: &str = "cmd";
const GIT_BASH: &str = "git-bash";
const COPY: &str = "got.exe";
const LIMIT: Duration = Duration::from_secs(60);
const SHOWN: Duration = Duration::from_millis(150);
const BRANCHES: Duration = Duration::from_millis(1_500);
const FRAMES: &str = "frames.txt";
const FRAME_MS: f64 = 1_000.0 / 60.0;
const BIG: &str = "Big Tools & 100%";
const IN_WORK: &str = "here-work.txt";
const IN_BIG: &str = "here-big.txt";
const IN_DRIVE: &str = "here-drive.txt";
const NOTHING: &str = "he";
const LONG: usize = 100_000;
const HANDS: usize = 8;
const SILENT: &str = r"\\192.0.2.1\tools\x";
const LINE: &str = "photo0999 ph01";
const RUNS_HERE: &str = "run (me) & go.exe";
const NAMES: [(&str, &str); 25] = [
    ("01", "01 my file.txt"),
    ("02", "02 a&b.txt"),
    ("03", "03 100%.txt"),
    ("04", "04 %PATH%.txt"),
    ("05", "05 it's.txt"),
    ("06", "06 [x].txt"),
    ("07", "07 (y).txt"),
    ("08", "08 a^b.txt"),
    ("09", "09 a`b.txt"),
    ("10", "10 $cash $HOME.txt"),
    ("11", "11 ñandú é.txt"),
    ("12", "12 😀.txt"),
    ("13", "13 a;b,c=d.txt"),
    ("14", "14 {b} @at #h.txt"),
    ("15", "15 a!b ~c.txt"),
    ("16", "16_a&b.txt"),
    ("17", "17_a^b.txt"),
    ("18", "18_%TEMP%.txt"),
    ("19", "19_(y).txt"),
    ("20", "20_$HOME.txt"),
    ("21", "21_it's[1].txt"),
    ("22", "22_a+b.txt"),
    ("-d", "-dash.txt"),
    ("[z", "[z] `first`.txt"),
    ("ña", "ñañ 漢字.txt"),
];
const TOGETHER: usize = 6;

struct Drive(char);

struct Typist<'a> {
    session: Session<'a>,
    kind: ShellKind,
    work: PathBuf,
    runs: usize,
}

impl Drive {
    /// Gives a folder a drive letter until this is dropped.
    ///
    /// # Arguments
    /// * `folder` - The folder.
    ///
    /// # Errors
    /// Returns an error when no letter is free.
    fn of(folder: &Path) -> XResult<Self> {
        ('G'..='Z')
            .rev()
            .find(|letter| {
                let mut subst = Command::new("subst.exe");
                subst.arg(format!("{letter}:")).arg(folder);
                subst.output().is_ok_and(|output| output.status.success())
            })
            .map(Self)
            .ok_or_else(|| "no drive letter is free".to_string())
    }
}

impl Drop for Drive {
    fn drop(&mut self) {
        let _ = Command::new("subst.exe")
            .args([&format!("{}:", self.0), "/D"])
            .status();
    }
}

/// Notes the arguments a shell gave to this program, one on each line, beside the program.
///
/// # Arguments
/// * `name` - The name of the note.
/// * `args` - What came after it.
///
/// # Errors
/// Returns an error when the note cannot be written.
pub fn got(name: &str, args: &[&str]) -> XResult<()> {
    let own = std::env::current_exe().map_err(io_context("find this program"))?;
    let note = own.with_file_name(format!("{name}.part"));
    fs::write(&note, args.join("\n")).map_err(io_context("write the arguments"))?;
    fs::rename(&note, note.with_extension("args")).map_err(io_context("name the arguments"))
}

/// Types parts of names, takes the suggestions with Tab and the arrow keys and checks what the programs got.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
/// * `shell` - `pwsh`, `powershell`, `cmd` or `git-bash`.
///
/// # Errors
/// Returns the first thing that did not work.
pub fn check(program: &Path, folder: &Path, shell: &str) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let folder = folder.join(format!("names-{shell}"));
    let mut typist = Typist::open(program, shell, &desktop, &folder)?;
    let drive = Drive::of(&typist.work.join("drive"))?;
    typist.shown_by_the_shell()?;
    typist.names()?;
    typist.runs_here()?;
    typist.picked()?;
    typist.paths(&drive)?;
    typist.places(&drive)?;
    typist.programs()?;
    typist.branches()?;
    typist.session.in_spanish()?;
    typist.shown("spanish")?;
    typist.session.finish(Language::Es)?;
    println!("names: {shell}: everything worked");
    Ok(())
}

/// Types in a folder of a hundred thousand files and the name of a server that does not answer, and compares how long the keys take.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the pictures go.
///
/// # Errors
/// Returns an error when a key waits a frame longer than any does in a short folder.
pub fn long(program: &Path, folder: &Path) -> XResult<()> {
    only_on_a_runner()?;
    let desktop = Desktop::connect()?;
    let folder = folder.join("names-long");
    let mut typist = Typist::open(program, CMD, &desktop, &folder)?;
    let many = typist.work.join("many");
    fs::create_dir_all(&many).map_err(io_context("create the long folder"))?;
    let fill = |hand: usize| {
        (hand..LONG).step_by(HANDS).all(|file| {
            let place = many.join(format!("photo{file:06}.jpg"));
            File::create(place).is_ok()
        })
    };
    let filled = thread::scope(|scope| {
        let hands: Vec<_> = (0..HANDS)
            .map(|hand| scope.spawn(move || fill(hand)))
            .collect();
        hands
            .into_iter()
            .all(|hand| hand.join().is_ok_and(|filled| filled))
    });
    if !filled {
        return Err("the long folder could not be filled".to_string());
    }
    let short = [typist.keys("type ", LINE)?, typist.keys("type ", LINE)?];
    println!("names-long: from a key to its frame, median and worst in ms:");
    println!("names-long: short: {short:.1?}");
    let limit = short[0].1.min(short[1].1) + FRAME_MS;
    typist.run("cd many")?;
    typist.quick("long", limit, |typist, again| {
        if again {
            typist.run("cd ..")?;
            fs::rename(&many, typist.work.join("more")).map_err(io_context("rename a folder"))?;
            typist.run("cd more")?;
        }
        typist.keys("type ", LINE)
    })?;
    typist.quick("long again", limit, |typist, _| typist.keys("type ", LINE))?;
    typist.quick("long, for a program", limit, |typist, _| {
        typist.keys("", LINE)
    })?;
    let proved = typist.take(&["photo09999", "photo00000"])?;
    let wanted = ["photo099990.jpg", "photo000000.jpg"];
    if proved != wanted {
        return Err(format!("the long folder gave {proved:?}"));
    }
    let server = format!("type {SILENT}");
    typist.quick("server", limit, |typist, _| typist.keys(&server, LINE))?;
    typist.quick("server after Tab", limit, |typist, _| {
        write(&server)?;
        stroke(&[VK_TAB])?;
        typist.keys("", LINE)
    })?;
    typist.session.finish(Language::En)?;
    println!("names-long: everything worked");
    Ok(())
}

impl<'a> Typist<'a> {
    /// Opens Rustle in a folder with the files whose names are typed.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the shell.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where the pictures go.
    ///
    /// # Returns
    /// The run, in the work folder.
    ///
    /// # Errors
    /// Returns an error when the shell does not get there.
    fn open(program: &Path, shell: &str, desktop: &'a Desktop, folder: &'a Path) -> XResult<Self> {
        let session = Session::open(program, shell, desktop, folder)?;
        let root = session.app.root().to_path_buf();
        let work = root.join("work");
        for inside in [BIG, "drive", "repository"] {
            fs::create_dir_all(work.join(inside)).map_err(io_context("create the folders"))?;
        }
        let places = [
            IN_WORK.to_string(),
            "pick-1.txt".to_string(),
            "pick-2.txt".to_string(),
            format!("{BIG}/{IN_BIG}"),
            format!("{BIG}/in side.txt"),
            format!("drive/{IN_DRIVE}"),
        ];
        let names = NAMES.iter().map(|(_, name)| (*name).to_string());
        for name in names.chain(places) {
            fs::write(work.join(name), "x\r\n").map_err(io_context("write a file"))?;
        }
        let own = std::env::current_exe().map_err(io_context("find this program"))?;
        let copy = root.join(COPY);
        for place in [&copy, &work.join(RUNS_HERE)] {
            fs::copy(&own, place).map_err(io_context("copy this program"))?;
        }
        prompt_after(&session, 0, "the first prompt")?;
        let kind = match shell {
            CMD => ShellKind::Cmd,
            GIT_BASH => ShellKind::Bash,
            _ => ShellKind::PowerShell,
        };
        let typist = Self {
            session,
            kind,
            work,
            runs: 0,
        };
        let (place, copy) = (typist.work.display(), copy.display());
        typist.run(&match kind {
            ShellKind::Cmd => format!("cd /d \"{place}\"& set \"got={copy}\""),
            ShellKind::Bash => format!("cd '{place}'; got='{copy}'"),
            _ => format!("cd '{place}'; $got = '{copy}'"),
        })?;
        Ok(typist)
    }

    /// Runs a command and waits for its end.
    ///
    /// # Arguments
    /// * `line` - The command.
    ///
    /// # Errors
    /// Returns an error when it does not end.
    fn run(&self, line: &str) -> XResult<()> {
        let before = prompt_count(&self.session);
        write(line)?;
        stroke(&[VK_RETURN])?;
        prompt_after(&self.session, before, &format!("ending `{line}`"))
    }

    /// Types the start of a line that notes its arguments.
    ///
    /// # Returns
    /// The name of the note.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn begin(&mut self) -> XResult<String> {
        self.runs += 1;
        let note = format!("run-{}", self.runs);
        let program = match self.kind {
            ShellKind::Cmd => "\"%got%\"",
            ShellKind::Bash => "\"$got\"",
            _ => "& $got",
        };
        write(&format!("{program} pc got {note} "))?;
        Ok(note)
    }

    /// Runs the line and reads what the program got.
    ///
    /// # Arguments
    /// * `folder` - Where the program is.
    /// * `note` - The name of the note.
    ///
    /// # Returns
    /// The arguments.
    ///
    /// # Errors
    /// Returns an error when the program leaves no note.
    fn proved(&self, folder: &Path, note: &str) -> XResult<Vec<String>> {
        let before = prompt_count(&self.session);
        stroke(&[VK_RETURN])?;
        prompt_after(&self.session, before, &format!("ending {note}"))?;
        let file = folder.join(format!("{note}.args"));
        let text = wait_for(&format!("reading {note}"), LIMIT, || {
            fs::read_to_string(&file).ok()
        })?;
        Ok(text.split('\n').map(str::to_string).collect())
    }

    /// Types a part of a name and presses keys on its suggestions.
    ///
    /// # Arguments
    /// * `typed` - The part.
    /// * `keys` - The keys, one after another.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn pick(&self, typed: &str, keys: &[VIRTUAL_KEY]) -> XResult<()> {
        write(typed)?;
        thread::sleep(SHOWN);
        keys.iter().try_for_each(|key| stroke(&[*key]))
    }

    /// Completes parts of names with Tab in one line and runs it.
    ///
    /// # Arguments
    /// * `parts` - The parts.
    ///
    /// # Returns
    /// The arguments the program got.
    ///
    /// # Errors
    /// Returns an error when the program does not run.
    fn take(&mut self, parts: &[&str]) -> XResult<Vec<String>> {
        let note = self.begin()?;
        for part in parts {
            self.pick(part, &[VK_TAB])?;
        }
        self.proved(self.session.app.root(), &note)
    }

    /// Completes parts of names and compares what the program got.
    ///
    /// # Arguments
    /// * `cases` - The parts and the arguments they must become.
    ///
    /// # Errors
    /// Returns an error when an argument is another one.
    fn completes(&mut self, cases: &[(&str, String)]) -> XResult<()> {
        let parts: Vec<&str> = cases.iter().map(|(part, _)| *part).collect();
        let wanted: Vec<&str> = cases.iter().map(|(_, wanted)| wanted.as_str()).collect();
        let found = self.take(&parts)?;
        if found == wanted {
            return Ok(());
        }
        self.session.picture("wrong")?;
        Err(format!("{parts:?} became {found:?} and not {wanted:?}"))
    }

    /// Clears the line being typed.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn forget(&self) -> XResult<()> {
        stroke(&[VK_ESCAPE])?;
        stroke(&[VK_CONTROL, VK_C])
    }

    /// Completes every hard name with Tab.
    ///
    /// # Errors
    /// Returns an error when an argument is another one.
    fn names(&mut self) -> XResult<()> {
        for names in NAMES.chunks(TOGETHER) {
            let cases: Vec<(&str, String)> = names
                .iter()
                .map(|(part, name)| (*part, (*name).to_string()))
                .collect();
            self.completes(&cases)?;
        }
        self.session.picture("01-names").map(|_| ())
    }

    /// Completes names for a command of the shell itself, before PowerShell has told which ones it has.
    ///
    /// # Errors
    /// Returns an error when the command does not open the file.
    fn shown_by_the_shell(&self) -> XResult<()> {
        let (show, parts) = match self.kind {
            ShellKind::Bash => ("cat", vec!["06", "22"]),
            _ => ("type", vec!["06", "-d", "22"]),
        };
        for part in parts {
            self.pick(&format!("{show} {part}"), &[VK_TAB])?;
            self.run("> shown.txt")?;
            let shown = self.work.join("shown.txt");
            let text = fs::read(&shown).map_err(io_context("read the output"))?;
            if readable(&text).trim() != "x" {
                self.session.picture("wrong")?;
                return Err(format!("`{show} {part}` showed {:?}", readable(&text)));
            }
            fs::remove_file(shown).map_err(io_context("remove the output"))?;
        }
        Ok(())
    }

    /// Completes a program of this folder whose name needs quotes, behind `start` in cmd, and a name for it.
    ///
    /// # Errors
    /// Returns an error when it does not run with that name.
    fn runs_here(&mut self) -> XResult<()> {
        self.runs += 1;
        let note = format!("run-{}", self.runs);
        let typed = match self.kind {
            ShellKind::Cmd => "start /b /wait run",
            ShellKind::Bash => "./run",
            _ => ".\\run",
        };
        self.pick(typed, &[VK_TAB])?;
        self.pick(&format!("pc got {note} 01"), &[VK_TAB])?;
        let found = self.proved(&self.work, &note)?;
        if found != [NAMES[0].1] {
            self.session.picture("wrong")?;
            return Err(format!("`{RUNS_HERE}` got {found:?}"));
        }
        self.session.picture("00-runs-here").map(|_| ())
    }

    /// Picks suggestions with the arrow keys; there are two, so either direction leads to the other one.
    ///
    /// # Errors
    /// Returns an error when an argument is another one.
    fn picked(&mut self) -> XResult<()> {
        self.shown("english")?;
        let note = self.begin()?;
        self.pick("pick", &[VK_DOWN, VK_TAB])?;
        self.pick("pick", &[VK_UP, VK_TAB])?;
        self.pick("pick", &[VK_DOWN, VK_DOWN, VK_TAB])?;
        let found = self.proved(self.session.app.root(), &note)?;
        if found != ["pick-2.txt", "pick-2.txt", "pick-1.txt"] {
            return Err(format!("the arrow keys picked {found:?}"));
        }
        Ok(())
    }

    /// Keeps pictures of the suggestions for a file, a folder and a command.
    ///
    /// # Arguments
    /// * `language` - The language, for their names.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the keys.
    fn shown(&mut self, language: &str) -> XResult<()> {
        self.begin()?;
        self.pick("1", &[VK_DOWN])?;
        self.session.picture(&format!("{language}-files"))?;
        self.forget()?;
        self.pick("cd ", &[VK_TAB])?;
        self.session.picture(&format!("{language}-folders"))?;
        self.forget()?;
        self.pick("git ch", &[])?;
        self.session.picture(&format!("{language}-options"))?;
        self.forget()
    }

    /// Completes paths with folders, drives, both separators and variables.
    ///
    /// # Arguments
    /// * `drive` - A drive letter of the work folder.
    ///
    /// # Errors
    /// Returns an error when an argument is another one.
    fn paths(&mut self, drive: &Drive) -> XResult<()> {
        let letter = drive.0;
        let system = std::env::var("SystemRoot").map_err(|_| "SystemRoot is not set")?;
        let (up, variable) = match self.kind {
            ShellKind::Cmd => ("..\\", "%SystemRoot%\\explo"),
            _ => ("../", "$env:SystemRoot\\explo"),
        };
        let separator = match self.kind {
            ShellKind::Bash => "/",
            _ => "\\",
        };
        let root = match self.kind {
            ShellKind::Bash => format!("/{}/he", letter.to_ascii_lowercase()),
            _ => format!("{letter}:\\he"),
        };
        let here = format!(".{separator}05");
        let mut cases = vec![
            ("Big", format!("{BIG}{separator}")),
            (" ../work/01", format!("{up}work{}01 my file.txt", &up[2..])),
            (&here, format!(".{separator}05 it's.txt")),
            (&root, format!("{letter}:{separator}{IN_DRIVE}")),
        ];
        if self.kind != ShellKind::Bash {
            cases.push((variable, format!("{system}\\explorer.exe")));
        }
        self.completes(&cases)?;
        let note = self.begin()?;
        self.pick("Big", &[VK_TAB])?;
        self.pick("in", &[VK_TAB])?;
        self.session.picture("02-inside")?;
        let found = self.proved(self.session.app.root(), &note)?;
        if found != [format!("{BIG}{separator}in side.txt")] {
            return Err(format!("going on after a folder gave {found:?}"));
        }
        Ok(())
    }

    /// Changes the folder in every way the shell has and checks whose files are offered.
    ///
    /// # Arguments
    /// * `drive` - A drive letter of a folder of its own.
    ///
    /// # Errors
    /// Returns an error when the files of another folder are offered.
    fn places(&mut self, drive: &Drive) -> XResult<()> {
        let letter = drive.0;
        let work = self.work.display().to_string();
        let own = &work[..2];
        let (to_letter, to_root) = (format!("{letter}:"), format!("cd /d {letter}:\\"));
        let back = format!("cd /d \"{work}\"");
        let there = format!("Set-Location '{work}'");
        let quoted = format!("pushd \"{BIG}\"");
        let mounted = format!("cd /{}", letter.to_ascii_lowercase());
        let home = format!("cd '{work}'");
        let ways: Vec<(&str, &str)> = match self.kind {
            ShellKind::Bash => vec![
                ("cd ..", IN_WORK),
                (&quoted, IN_BIG),
                ("popd", IN_WORK),
                (&mounted, IN_DRIVE),
                ("cd -", IN_WORK),
                ("cd /etc/ssh", NOTHING),
                (&home, IN_WORK),
            ],
            ShellKind::Cmd => vec![
                ("cd ..", IN_WORK),
                (&quoted, IN_BIG),
                ("popd", IN_WORK),
                (&to_letter, IN_DRIVE),
                (own, IN_WORK),
                (&to_root, IN_DRIVE),
                (&back, IN_WORK),
            ],
            _ => vec![
                ("Set-Location ..", IN_WORK),
                (&quoted, IN_BIG),
                ("popd", IN_WORK),
                (&to_letter, IN_DRIVE),
                (own, IN_WORK),
                ("cd HKLM:\\Software", NOTHING),
                ("Set-Location Env:", NOTHING),
                (&there, IN_WORK),
            ],
        };
        self.pick("cd Big", &[VK_TAB])?;
        self.run("")?;
        self.completes(&[("he", IN_BIG.to_string())])?;
        for (way, wanted) in ways {
            self.run(way)?;
            self.completes(&[("he", wanted.to_string())])
                .map_err(|error| format!("after `{way}`: {error}"))?;
        }
        Ok(())
    }

    /// Completes the name of a program and runs it.
    ///
    /// # Errors
    /// Returns an error when it does not run.
    fn programs(&self) -> XResult<()> {
        self.pick("finds", &[VK_TAB])?;
        self.run(match self.kind {
            ShellKind::Bash => "//n x here-work.txt > found.txt",
            _ => "/n x here-work.txt > found.txt",
        })?;
        let found = fs::read(self.work.join("found.txt")).map_err(io_context("read the output"))?;
        let found = readable(&found);
        if found.trim() != "1:x" {
            return Err(format!("the completed program printed {found:?}"));
        }
        Ok(())
    }

    /// Completes a branch, which Rustle asks Git for.
    ///
    /// # Errors
    /// Returns an error when Git ends on another branch.
    fn branches(&self) -> XResult<()> {
        let place = self.work.join("repository");
        let git = |words: &str| {
            Command::new("git")
                .args(words.split(' '))
                .current_dir(&place)
                .status()
                .is_ok_and(|status| status.success())
        };
        let ready = git("init -q")
            && git(
                "-c user.name=x -c user.email=x -c commit.gpgsign=false commit -q --allow-empty -m x",
            )
            && git("branch feature/names");
        if !ready {
            println!("names: branches: not run, Git is not installed");
            return Ok(());
        }
        self.run("cd repository")?;
        write("git switch fea")?;
        thread::sleep(BRANCHES);
        self.session.picture("03-branches")?;
        self.pick("", &[VK_TAB])?;
        self.run("")?;
        let head = fs::read_to_string(place.join(".git").join("HEAD"))
            .map_err(io_context("read the branch"))?;
        if head.trim() != "ref: refs/heads/feature/names" {
            return Err(format!("the completed branch left {head:?}"));
        }
        self.run("cd ..")
    }

    /// Checks that no key waits too long, measuring twice where the first time one did, as on a busy machine.
    ///
    /// # Arguments
    /// * `kind` - Where the keys are typed, for the messages.
    /// * `limit` - The longest wait in milliseconds.
    /// * `measure` - Types and gives the median and the longest wait; gets true the second time.
    ///
    /// # Errors
    /// Returns an error when a key waited too long both times.
    fn quick(
        &self,
        kind: &str,
        limit: f64,
        measure: impl Fn(&Self, bool) -> XResult<(f64, f64)>,
    ) -> XResult<()> {
        for again in [false, true] {
            let (median, worst) = measure(self, again)?;
            println!("names-long: {kind}: {median:.1} and {worst:.1}");
            if worst <= limit {
                return Ok(());
            }
        }
        Err(format!(
            "{kind}: a key waited more than {limit:.1} ms, twice"
        ))
    }

    /// Types a line and measures how long each of its last keys waits for its frame.
    ///
    /// # Arguments
    /// * `start` - How the line starts.
    /// * `rest` - The letters, digits and blanks that are measured; the line is not run.
    ///
    /// # Returns
    /// The median and the longest wait in milliseconds.
    ///
    /// # Errors
    /// Returns an error when no key was drawn.
    fn keys(&self, start: &str, rest: &str) -> XResult<(f64, f64)> {
        write(start)?;
        thread::sleep(BRANCHES);
        let before = self.session.app.trace(FRAMES).len();
        for key in rest.to_ascii_uppercase().bytes() {
            strike(&[letter(key)])?;
        }
        self.session.picture(&format!("keys-{before}"))?;
        let mut pressed = None;
        let mut waits = Vec::new();
        for (time, event) in self.session.app.trace(FRAMES).into_iter().skip(before) {
            if event == "key" {
                pressed = pressed.or(Some(time));
            } else if event.starts_with("frame") {
                waits.extend(pressed.take().map(|pressed| time - pressed));
            }
        }
        waits.sort_by(f64::total_cmp);
        self.forget()?;
        match (waits.get(waits.len() / 2), waits.last()) {
            (Some(median), Some(worst)) => Ok((*median, *worst)),
            _ => Err(format!("no key of `{start}{rest}` was drawn")),
        }
    }
}
