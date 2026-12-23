use std::io::Result;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use crate::console::HostView;
use crate::emit;
use crate::host;
use crate::order::name;
use crate::pane::{LIMIT, Pane, Start, describe, fixture};
use crate::report::Report;
use crate::screen::{Family, Phase};
use crate::shells::Program;

const SIZE: (u16, u16) = (100, 24);
const SIZES: [(&str, (u16, u16)); 4] = [
    ("taller", (100, 40)),
    ("shorter", (100, 12)),
    ("wider", (140, 24)),
    ("narrower", (60, 24)),
];
const RESIZE_LINES: usize = 300;

struct Bench {
    exe: String,
    folder: PathBuf,
    python: bool,
    next: u32,
}

struct Expected {
    text: String,
    lines: Option<Vec<String>>,
    holds: Option<&'static str>,
    exit: Option<i32>,
}

impl Bench {
    /// Prepares the folder and the name of this program.
    ///
    /// # Arguments
    /// * `folder` - The folder's name.
    ///
    /// # Returns
    /// The bench.
    ///
    /// # Errors
    /// Returns the file or git error.
    fn new(folder: &str) -> Result<Self> {
        Ok(Self {
            exe: std::env::current_exe()?.display().to_string(),
            folder: fixture(folder)?,
            python: python_works(),
            next: 0,
        })
    }

    /// Writes a call to this program in a shell's own syntax.
    ///
    /// # Arguments
    /// * `shell` - The shell family.
    /// * `arguments` - The arguments, without spaces inside.
    ///
    /// # Returns
    /// The command text.
    fn call(&self, shell: Family, arguments: &str) -> String {
        let exe = &self.exe;
        match shell {
            Family::PowerShell => format!("& '{exe}' {arguments}"),
            Family::Cmd => format!("\"{exe}\" {arguments}"),
            Family::Bash => format!("'{}' {arguments}", exe.replace('\\', "/")),
        }
    }

    /// Runs a program inside the pane that saves the host's screen, and compares it with Rustle's.
    ///
    /// # Arguments
    /// * `pane` - The pane.
    /// * `mute` - True to compare the host's own cursor.
    ///
    /// # Returns
    /// `None` when both were equal while the command ran, else both.
    fn compare_inside(&mut self, pane: &mut Pane, mute: bool) -> Option<String> {
        self.next += 1;
        let id = self.next;
        let file = self.folder.join(format!("view-{id}"));
        let path = file.display().to_string().replace('\\', "/");
        let text = self.call(pane.screen.shell, &format!("probe {path} {id}"));
        pane.mute = mute;
        let ran = pane.run(&text);
        pane.mute = false;
        if let Err(error) = ran {
            return Some(error);
        }
        compare_file(pane, &file, id)
    }
}

/// Tells whether a real Python answers, not the Store's placeholder.
///
/// # Returns
/// True when `python --version` works.
pub fn python_works() -> bool {
    Command::new("python")
        .arg("--version")
        .output()
        .is_ok_and(|output| output.status.success())
}

/// Compares a saved host view with the picture taken at the same place of the stream.
///
/// # Arguments
/// * `pane` - The pane.
/// * `file` - The host's view.
/// * `id` - The picture's number.
///
/// # Returns
/// `None` when they are equal, else both.
fn compare_file(pane: &Pane, file: &Path, id: u32) -> Option<String> {
    let view = std::fs::read_to_string(file)
        .ok()
        .and_then(|text| HostView::decode(&text));
    let own = pane
        .screen
        .pictures
        .iter()
        .rev()
        .find(|(number, _)| *number == id)
        .map(|(_, picture)| picture);
    match (view, own) {
        (Some(view), Some(own)) if view.picture == *own => None,
        (Some(view), Some(own)) => Some(describe(own, &view)),
        (view, own) => Some(format!(
            "no picture, host {} terminal {}",
            view.is_some(),
            own.is_some()
        )),
    }
}

/// S2: checks that Rustle's screen and the host's stay equal in one shell.
///
/// # Arguments
/// * `host` - The bundled host's folder, or `None` for the inbox one.
/// * `program` - The shell.
/// * `count` - How many commands.
///
/// # Returns
/// The process exit code.
///
/// # Errors
/// Returns the system error.
pub fn run(host: Option<&Path>, program: Program, count: usize) -> Result<i32> {
    let mut report = Report::new(&format!("S2 screens, {program:?}, {}", name(host)));
    let mut bench = Bench::new("screens")?;
    let mut pane = Start::new(host, program, &bench.folder.clone()).open()?;
    if let Some((image, memory)) = pane.pty.host() {
        report.note(
            "host",
            &format!(
                "{} with {:.1} MB",
                image.display(),
                memory as f64 / 1_048_576.0
            ),
        );
    }
    commands(&mut report, &mut bench, &mut pane, count);
    python(&mut report, &mut bench, &mut pane);
    drop(pane);
    vt_output(&mut report, &mut bench, host, program)?;
    if program.shell() != Family::Cmd {
        between_markers(&mut report, &mut bench, host, program)?;
    }
    resize_while_printing(&mut report, &mut bench, host, program)?;
    resize_at_prompt(&mut report, &mut bench, host, program)?;
    resize_in_full_screen(&mut report, &mut bench, host, program)?;
    if program == Program::GitBash {
        submit_at_once(&mut report, &bench, host)?;
    }
    Ok(report.finish())
}

/// Builds the next command of the corpus.
///
/// # Arguments
/// * `bench` - The bench.
/// * `shell` - The shell family.
/// * `number` - The command's number.
///
/// # Returns
/// The command and what its block must hold.
fn command(bench: &Bench, shell: Family, number: usize) -> Expected {
    let exact = |text: String, lines: Vec<String>, exit| Expected {
        text,
        lines: Some(lines),
        holds: None,
        exit: Some(exit),
    };
    let keeps = |text: String, lines: Vec<String>| Expected {
        text,
        lines: Some(lines),
        holds: None,
        exit: None,
    };
    let holds = |text: String, holds, exit| Expected {
        text,
        lines: None,
        holds: Some(holds),
        exit: Some(exit),
    };
    let rows = (1..=40).map(|row| format!("row {row}")).collect();
    match (number % 9, shell) {
        (0, Family::Cmd) => keeps(format!("echo line{number}"), vec![format!("line{number}")]),
        (0, _) => exact(
            format!("echo line{number}"),
            vec![format!("line{number}")],
            0,
        ),
        (1, _) => holds("git --version".to_string(), "git version", 0),
        (2, _) => holds(
            "git --no-pager -c color.ui=always log --oneline -n 3".to_string(),
            "commit 1",
            0,
        ),
        (3, Family::PowerShell) => {
            exact("1..40 | ForEach-Object { \"row $_\" }".to_string(), rows, 0)
        }
        (3, Family::Bash) => exact(
            "for i in $(seq 40); do echo \"row $i\"; done".to_string(),
            rows,
            0,
        ),
        (3, Family::Cmd) => keeps("for /l %i in (1,1,40) do @echo row %i".to_string(), rows),
        (4, Family::Bash) => exact("(exit 3)".to_string(), Vec::new(), 3),
        (4, _) => exact("cmd /c exit 3".to_string(), Vec::new(), 3),
        (5, Family::PowerShell) => holds(format!("Get-Item nofile{number}"), "nofile", 1),
        (5, Family::Bash) => holds(format!("ls nofile{number}"), "nofile", 2),
        (5, Family::Cmd) => holds(format!("dir nofile{number}"), "File Not Found", 1),
        (6, _) => exact(
            bench.call(shell, &format!("emit api {number}")),
            emit::api_lines(&number.to_string()),
            0,
        ),
        (7, Family::PowerShell) => exact(
            format!("Write-Host -ForegroundColor Red 'red {number}'"),
            vec![format!("red {number}")],
            0,
        ),
        (7, Family::Bash) => exact(
            format!("printf '\\033[31mred {number}\\033[m\\n'"),
            vec![format!("red {number}")],
            0,
        ),
        (7, Family::Cmd) => keeps(format!("echo red {number}"), vec![format!("red {number}")]),
        _ if bench.python => exact(
            format!("python -c \"print({number})\""),
            vec![number.to_string()],
            0,
        ),
        _ => exact(
            format!("cmd /d /c echo {number}"),
            vec![number.to_string()],
            0,
        ),
    }
}

/// Runs the corpus, comparing both screens after every command and, for some, while it runs.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `pane` - The pane.
/// * `count` - How many commands.
fn commands(report: &mut Report, bench: &mut Bench, pane: &mut Pane, count: usize) {
    let shell = pane.screen.shell;
    let clear = if shell == Family::Bash {
        "clear"
    } else {
        "cls"
    };
    let mut tally = Tally::default();
    let mut times = Vec::new();
    for number in 0..count {
        match number % 20 {
            10 => {
                let had = pane.screen.blocks.len();
                let cleared = pane.run(clear).is_ok() && pane.screen.blocks.is_empty() && had > 0;
                tally.block(cleared, || format!("{clear} left blocks"));
            }
            11 => {
                let difference = bench.compare_inside(pane, false);
                tally.screen(difference, "while a command runs");
            }
            12 => {
                let difference = bench.compare_inside(pane, true);
                tally.screen(difference, "while a command runs, host's own cursor");
            }
            13 => {
                let ended = kill_full_screen(bench, pane);
                tally.block(ended.is_ok(), || format!("{ended:?}"));
            }
            _ => {
                let expected = command(bench, shell, number);
                let begun = Instant::now();
                let ran = pane.run(&expected.text);
                times.push(begun.elapsed());
                let problem = mismatch(&expected, &ran);
                tally.block(problem.is_none(), || problem.unwrap_or_default());
            }
        }
        let leftovers = pane.screen.leftover_modes();
        tally.block(leftovers.is_empty(), || format!("left on: {leftovers:?}"));
        let difference = pane.difference(number % 5 == 0);
        tally.screen(difference, "at the prompt");
    }
    report.check(
        "blocks",
        tally.wrong_blocks.is_empty(),
        &format!(
            "{} of {count} commands with a problem {}",
            tally.wrong_blocks.len(),
            sample(&tally.wrong_blocks)
        ),
    );
    report.check(
        "screens equal without a resize",
        tally.differences.is_empty(),
        &format!(
            "{} of {} comparisons differ {}",
            tally.differences.len(),
            tally.compared,
            sample(&tally.differences)
        ),
    );
    report.note("time from submission to prompt", &spread(&mut times));
    report.note(
        "cursor questions answered",
        &pane.cursor_questions.to_string(),
    );
}

#[derive(Default)]
struct Tally {
    compared: usize,
    differences: Vec<String>,
    wrong_blocks: Vec<String>,
}

impl Tally {
    /// Counts one comparison of both screens.
    ///
    /// # Arguments
    /// * `difference` - What differed.
    /// * `moment` - When they were compared.
    fn screen(&mut self, difference: Option<String>, moment: &str) {
        self.compared += 1;
        if let Some(difference) = difference {
            self.differences.push(format!("{moment}: {difference}"));
        }
    }

    /// Counts one block.
    ///
    /// # Arguments
    /// * `right` - Whether it is as expected.
    /// * `problem` - What was wrong.
    fn block(&mut self, right: bool, problem: impl FnOnce() -> String) {
        if !right {
            self.wrong_blocks.push(problem());
        }
    }
}

/// Compares the block of a command with what it must hold.
///
/// # Arguments
/// * `expected` - The expectation.
/// * `ran` - The blocks, or why there are none.
///
/// # Returns
/// The problem, or `None`.
fn mismatch(
    expected: &Expected,
    ran: &std::result::Result<Vec<crate::screen::Block>, String>,
) -> Option<String> {
    let blocks = match ran {
        Ok(blocks) => blocks,
        Err(error) => return Some(format!("{}: {error}", expected.text)),
    };
    let [block] = blocks.as_slice() else {
        return Some(format!("{}: blocks {blocks:?}", expected.text));
    };
    let right = block.command.as_deref() == Some(&expected.text)
        && expected
            .lines
            .as_ref()
            .is_none_or(|lines| *lines == block.lines)
        && expected
            .holds
            .is_none_or(|text| block.lines.iter().any(|line| line.contains(text)))
        && block.exit.is_some()
        && expected.exit.is_none_or(|exit| block.exit == Some(exit));
    (!right).then(|| format!("{}: {block:?}", expected.text))
}

/// Starts a full-screen program, ends it from outside, and waits for the prompt.
///
/// # Arguments
/// * `bench` - The bench.
/// * `pane` - The pane.
///
/// # Returns
/// Nothing, or what went wrong.
///
/// # Errors
/// Returns what was on screen when the program did not start or end.
fn kill_full_screen(bench: &Bench, pane: &mut Pane) -> std::result::Result<(), String> {
    let file = bench.folder.join("pid");
    let _ = std::fs::remove_file(&file);
    let path = file.display().to_string().replace('\\', "/");
    let before = pane.screen.blocks.len();
    pane.submit(&bench.call(pane.screen.shell, &format!("emit full {path}")));
    if !pane.wait(LIMIT, |screen| screen.alternate()) {
        return Err("the full screen never came".to_string());
    }
    let pid = std::fs::read_to_string(&file)
        .ok()
        .and_then(|pid| pid.parse().ok())
        .ok_or("no process id")?;
    if !host::kill(pid) {
        return Err("it could not be ended".to_string());
    }
    let blocks = pane.finish(before, LIMIT)?;
    match blocks.as_slice() {
        [block] if block.lines.is_empty() && block.exit.is_some_and(|code| code != 0) => Ok(()),
        _ => Err(format!("{blocks:?}")),
    }
}

/// Uses the Python prompt, which draws its own line, and compares both screens after it.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `pane` - The pane.
fn python(report: &mut Report, bench: &mut Bench, pane: &mut Pane) {
    if !bench.python {
        report.note("Python prompt", "not run, Python is missing");
        return;
    }
    let before = pane.screen.blocks.len();
    pane.submit("python -q");
    let shows = |text: &'static str| {
        move |screen: &crate::screen::Screen| {
            screen.picture().rows.iter().any(|row| row.contains(text))
        }
    };
    let mut asked = pane.wait(LIMIT, shows(">>>"));
    pane.press(b"6*7\r");
    asked &= pane.wait(LIMIT, shows("42"));
    pane.press(b"exit()\r");
    let ended = pane.finish(before, LIMIT);
    let holds = ended.as_ref().is_ok_and(|blocks| {
        matches!(blocks.as_slice(), [block] if block.lines.iter().any(|line| line == "42"))
    });
    let after = bench.compare_inside(pane, false);
    report.check(
        "Python prompt",
        asked && holds && after.is_none(),
        &format!("{ended:?} {}", after.unwrap_or_default()),
    );
}

/// Checks whether markers still arrive as markers after programs that turn VT output off.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
/// * `program` - The shell.
///
/// # Errors
/// Returns the system error.
fn vt_output(
    report: &mut Report,
    bench: &mut Bench,
    host: Option<&Path>,
    program: Program,
) -> Result<()> {
    let mut pane = Start::new(host, program, &bench.folder.clone()).open()?;
    let at_prompt = pane.host_view(false);
    report.note(
        "VT output at the first prompt",
        &format!("{:?}", at_prompt.map(|view| view.vt_output)),
    );
    for text in [
        "git --version".to_string(),
        bench.call(program.shell(), "emit vt off"),
    ] {
        let short = if text.starts_with("git") {
            "git"
        } else {
            "a program that turns it off"
        };
        let ran = pane.run_for(&text, Duration::from_secs(5));
        let view = pane.host_view(false);
        let shown = pane
            .screen
            .picture()
            .rows
            .iter()
            .any(|row| row.contains("]7777;"));
        let next = pane.run_for("echo after", Duration::from_secs(5));
        let whole = next
            .as_ref()
            .is_ok_and(|blocks| matches!(blocks.as_slice(), [block] if block.lines == ["after"]));
        report.check(
            &format!("markers after {short}"),
            ran.is_ok() && whole && !shown,
            &format!(
                "VT output at the prompt {:?}, marker shown as text {shown}, next command {}",
                view.map(|view| view.vt_output),
                if whole {
                    "whole".to_string()
                } else {
                    format!("{ran:?} then {next:?}")
                }
            ),
        );
    }
    Ok(())
}

/// Compares both screens between the end marker and the ready marker, where the user's prompt runs.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
/// * `program` - The shell.
///
/// # Errors
/// Returns the system error.
fn between_markers(
    report: &mut Report,
    bench: &mut Bench,
    host: Option<&Path>,
    program: Program,
) -> Result<()> {
    let folder = bench.folder.clone();
    let views = folder.join("between");
    std::fs::create_dir_all(&views)?;
    let slashed = views.display().to_string().replace('\\', "/");
    let exe = &bench.exe;
    let before = format!(
        "$Global:n = 9000; function Global:prompt {{ $Global:n++; & '{exe}' probe ('{slashed}/' + $Global:n) $Global:n; 'x' }}; "
    );
    let home = folder.join("home");
    std::fs::create_dir_all(&home)?;
    let slashed_exe = exe.replace('\\', "/");
    std::fs::write(
        home.join(".bash_profile"),
        format!(
            "n=9000\nPROMPT_COMMAND='n=$((n+1)); \"{slashed_exe}\" probe \"{slashed}/$n\" $n'\n"
        ),
    )?;
    let env = [("HOME".to_string(), home.display().to_string())];
    let mut start = Start::new(host, program, &folder);
    if program == Program::GitBash {
        start.env = &env;
    } else {
        start.before = &before;
    }
    let mut pane = start.open()?;
    for number in 0..30 {
        let expected = command(bench, program.shell(), number);
        let _ = pane.run(&expected.text);
    }
    let mut differences = Vec::new();
    let mut compared = 0;
    for (id, _) in &pane.screen.pictures {
        if let Some(difference) = compare_file(&pane, &views.join(id.to_string()), *id) {
            differences.push(difference);
        }
        compared += 1;
    }
    report.check(
        "screens equal between the end of a command and the prompt",
        differences.is_empty() && compared >= 30,
        &format!(
            "{} of {compared} comparisons differ {}",
            differences.len(),
            sample(&differences)
        ),
    );
    Ok(())
}

/// Resizes in every direction while numbered lines are printed.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
/// * `program` - The shell.
///
/// # Errors
/// Returns the system error.
fn resize_while_printing(
    report: &mut Report,
    bench: &mut Bench,
    host: Option<&Path>,
    program: Program,
) -> Result<()> {
    let shell = program.shell();
    let mut pane = Start::new(host, program, &bench.folder.clone()).open()?;
    let mut sources = vec![(
        "a program",
        bench.call(shell, &format!("emit lines 1 {RESIZE_LINES} 5")),
    )];
    if shell == Family::PowerShell {
        sources.push((
            "PowerShell itself",
            format!(
                "1..{RESIZE_LINES} | ForEach-Object {{ $t = 'line {{0:d5}}' -f $_; if ($_ % 3 -eq 0) {{ $t += ' '; while ($t.Length -lt {}) {{ $t += [char](97 + $t.Length % 26) }} }}; $t; Start-Sleep -Milliseconds 5 }}",
                emit::LONG_LINE
            ),
        ));
    }
    let wanted: Vec<String> = (1..=RESIZE_LINES).map(emit::numbered).collect();
    for (source, text) in sources {
        for (direction, size) in SIZES {
            pane.resize(SIZE);
            pane.idle(Duration::from_millis(50));
            let before = pane.screen.blocks.len();
            pane.submit(&text);
            let mut turns = 0;
            while pane.screen.phase != Phase::Editing && turns < 200 {
                pane.idle(Duration::from_millis(120));
                let size = if turns % 2 == 0 { size } else { SIZE };
                pane.resize(size);
                turns += 1;
            }
            let blocks = pane.finish(before, LIMIT);
            let problem = match &blocks {
                Ok(blocks) => match blocks.as_slice() {
                    [block] => first_difference(&wanted, &block.lines),
                    _ => Some(format!("{} blocks", blocks.len())),
                },
                Err(error) => Some(error.clone()),
            };
            let after = bench.compare_inside(&mut pane, false);
            report.check(
                &format!("resize while {source} prints, {direction}"),
                problem.is_none() && after.is_none(),
                &format!(
                    "{turns} resizes, lines {}, next command {}",
                    problem.unwrap_or_else(|| format!("{RESIZE_LINES} in order")),
                    after.unwrap_or_else(|| "equal".to_string())
                ),
            );
        }
    }
    Ok(())
}

/// Resizes in every direction at the prompt, then runs a command.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
/// * `program` - The shell.
///
/// # Errors
/// Returns the system error.
fn resize_at_prompt(
    report: &mut Report,
    bench: &mut Bench,
    host: Option<&Path>,
    program: Program,
) -> Result<()> {
    let mut pane = Start::new(host, program, &bench.folder.clone()).open()?;
    for (direction, size) in SIZES {
        let filled = pane.run(&command(bench, program.shell(), 3).text).is_ok();
        let mut problems = Vec::new();
        for size in [size, SIZE] {
            pane.resize(size);
            pane.idle(Duration::from_millis(150));
            let at_rest = pane.difference(true);
            let next = command(bench, program.shell(), 0);
            let ran = pane.run(&next.text);
            problems.extend(mismatch(&next, &ran));
            problems.extend(bench.compare_inside(&mut pane, true));
            if let Some(difference) = at_rest {
                report.note(
                    &format!("right after the resize, {direction}, before the next marker"),
                    &difference,
                );
            }
        }
        report.check(
            &format!("resize at the prompt, {direction} and back"),
            filled && problems.is_empty(),
            &if problems.is_empty() {
                "equal at the next marker".to_string()
            } else {
                problems.join(" | ")
            },
        );
    }
    Ok(())
}

/// Grows the window while a full-screen program covers rows that had history above them.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
/// * `program` - The shell.
///
/// # Errors
/// Returns the system error.
fn resize_in_full_screen(
    report: &mut Report,
    bench: &mut Bench,
    host: Option<&Path>,
    program: Program,
) -> Result<()> {
    let shell = program.shell();
    let mut pane = Start::new(host, program, &bench.folder.clone()).open()?;
    let git = std::env::var("ProgramFiles").unwrap_or_default();
    let vim = format!("{git}\\Git\\usr\\bin\\vim.exe");
    let vim = match shell {
        Family::PowerShell => format!("& '{vim}' -u NONE -N three.txt"),
        Family::Cmd => format!("\"{vim}\" -u NONE -N three.txt"),
        Family::Bash => "vim -u NONE -N three.txt".to_string(),
    };
    let rows: Vec<String> = (1..=40).map(emit::numbered).collect();
    let programs = [
        ("a pager", bench.call(shell, "emit pager 40"), "q", rows),
        ("vim", vim, "\x1b:q!\r", Vec::new()),
    ];
    for (label, text, keys, wanted) in programs {
        for (direction, size) in SIZES {
            pane.resize(SIZE);
            pane.idle(Duration::from_millis(50));
            let before = pane.screen.blocks.len();
            pane.submit(&text);
            let shown = pane.wait(LIMIT, |screen| screen.alternate());
            pane.idle(Duration::from_millis(300));
            pane.resize(size);
            pane.idle(Duration::from_millis(300));
            pane.press(keys.as_bytes());
            let blocks = pane.finish(before, LIMIT);
            let problem = match &blocks {
                Ok(blocks) => match blocks.as_slice() {
                    [block] => first_difference(&wanted, &block.lines),
                    _ => Some(format!("{blocks:?}")),
                },
                Err(error) => Some(error.clone()),
            };
            let after = bench.compare_inside(&mut pane, true);
            report.check(
                &format!("{direction} inside {label}"),
                shown && problem.is_none() && after.is_none(),
                &format!(
                    "block {}, next command {}",
                    problem.unwrap_or_else(|| "whole".to_string()),
                    after.unwrap_or_else(|| "equal".to_string())
                ),
            );
        }
    }
    Ok(())
}

/// Sends 500 commands to Git Bash, each as soon as its prompt is ready.
///
/// # Arguments
/// * `report` - Where results go.
/// * `bench` - The bench.
/// * `host` - The host's folder.
///
/// # Errors
/// Returns the system error.
fn submit_at_once(report: &mut Report, bench: &Bench, host: Option<&Path>) -> Result<()> {
    let mut pane = Start::new(host, Program::GitBash, &bench.folder).open()?;
    let mut wrong = Vec::new();
    let mut times = Vec::new();
    for number in 0..500 {
        let begun = Instant::now();
        let text = format!("echo {number}");
        let ran = pane.run_for(&text, Duration::from_secs(5));
        times.push(begun.elapsed());
        match ran {
            Ok(blocks) if matches!(blocks.as_slice(), [block] if block.lines == [number.to_string()] && block.exit == Some(0)) =>
                {}
            Ok(blocks) => wrong.push(format!("{text}: {blocks:?}")),
            Err(error) => {
                wrong.push(format!("{text}: {error}"));
                break;
            }
        }
    }
    report.check(
        "500 submissions right after the prompt",
        wrong.is_empty() && times.len() == 500,
        &format!(
            "{} sent, {} wrong {}",
            times.len(),
            wrong.len(),
            sample(&wrong)
        ),
    );
    report.note("time from submission to prompt", &spread(&mut times));
    Ok(())
}

/// Finds the first line that is lost, repeated or foreign.
///
/// # Arguments
/// * `wanted` - The right lines.
/// * `found` - The block's lines.
///
/// # Returns
/// The difference, or `None`.
fn first_difference(wanted: &[String], found: &[String]) -> Option<String> {
    let at = (0..wanted.len().max(found.len())).find(|at| wanted.get(*at) != found.get(*at))?;
    Some(format!(
        "{} instead of {}, first difference at {at}: {:?} instead of {:?}",
        found.len(),
        wanted.len(),
        found.get(at),
        wanted.get(at)
    ))
}

/// Shows the first problems of a list.
///
/// # Arguments
/// * `problems` - The list.
///
/// # Returns
/// Up to three of them.
pub fn sample(problems: &[String]) -> String {
    problems
        .iter()
        .take(3)
        .cloned()
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Sums up a list of times.
///
/// # Arguments
/// * `times` - The times; they get sorted.
///
/// # Returns
/// Median, 95th percentile and maximum.
pub fn spread(times: &mut [Duration]) -> String {
    times.sort();
    let at = |part: usize| {
        times
            .get((times.len() * part / 100).min(times.len().saturating_sub(1)))
            .map_or(0, Duration::as_millis)
    };
    format!(
        "median {} ms, 95 % {} ms, longest {} ms",
        at(50),
        at(95),
        at(100)
    )
}
