use std::io::Result;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::host;
use crate::order::name;
use crate::pane::{LIMIT, Pane, Start, fixture};
use crate::report::Report;
use crate::screen::{Block, Phase};
use crate::screens::{Ran, sample, spread};
use crate::shells::{ESCAPE_KEY, Program};

const SHAPES: &str = include_str!("../shells/shapes.txt");
const BATCHES: [(&str, &str); 7] = [
    (
        "quiet.bat",
        "@echo off\r\necho quiet one\r\necho quiet two\r\n",
    ),
    ("loud.bat", "echo loud one\r\nset L=1\r\necho loud two\r\n"),
    ("errors.bat", "@echo off\r\necho failing\r\nexit /b 7\r\n"),
    (
        "waits.bat",
        "echo step 1\r\nping -n 2 127.0.0.1 >nul\r\necho step 2\r\npause\r\nset /p NAME=Your name: \r\nping -n 2 127.0.0.1 >nul\r\necho hello %NAME%\r\n",
    ),
    ("late.bat", "@ping -n 2 127.0.0.1 >nul\r\n@echo late\r\n"),
    ("inner.cmd", "call loud.bat\r\ncall quiet.bat\r\n"),
    (
        "asks.bat",
        "@echo off\r\nset /p A=Question? \r\necho got %A%\r\n",
    ),
];
const LONG_BATCH_LINES: usize = 190;

struct Lab<'a> {
    host: Option<&'a Path>,
    exe: String,
}

impl Lab<'_> {
    /// Opens cmd in a fresh folder that holds the batch files.
    ///
    /// # Arguments
    /// * `folder` - The folder's name.
    ///
    /// # Returns
    /// The pane at its first prompt, and the folder.
    ///
    /// # Errors
    /// Returns the system error, or what was on screen without a prompt.
    fn open(&self, folder: &str) -> Result<(Pane, PathBuf)> {
        let folder = fixture(folder)?;
        for (name, text) in BATCHES {
            std::fs::write(folder.join(name), text)?;
        }
        let long: String = (1..=LONG_BATCH_LINES)
            .map(|line| format!("echo {line}\r\n"))
            .collect();
        std::fs::write(folder.join("long.bat"), long)?;
        let pane = Start::new(self.host, Program::Cmd, &folder).open()?;
        Ok((pane, folder))
    }
}

/// S4: checks that cmd gives exact blocks with the prefix, the prompt markers and the hidden line.
///
/// # Arguments
/// * `host` - The bundled host's folder, or `None` for the inbox one.
/// * `part` - `shapes`, `prompts`, `ahead`, `answers` or `cases`.
/// * `count` - How many prompts for `prompts`; a tenth of it is the lines of `ahead`.
///
/// # Returns
/// The process exit code.
///
/// # Errors
/// Returns the system error.
pub fn run(host: Option<&Path>, part: &str, count: usize) -> Result<i32> {
    let mut report = Report::new(&format!("S4 cmd {part}, {}", name(host)));
    let lab = Lab {
        host,
        exe: std::env::current_exe()?.display().to_string(),
    };
    match part {
        "shapes" => {
            shapes(&mut report, &lab)?;
            syntax_errors(&mut report, &lab)?;
        }
        "prompts" => {
            let processors = std::thread::available_parallelism().map_or(4, usize::from);
            prompts(&mut report, &lab, count, 0, true)?;
            prompts(&mut report, &lab, count / 2, processors, true)?;
            prompts(&mut report, &lab, count, 0, false)?;
            waiting_batches(&mut report, &lab)?;
        }
        "ahead" => {
            let processors = std::thread::available_parallelism().map_or(4, usize::from);
            for load in [0, processors] {
                under_load(load, || lines_ahead(&mut report, &lab, count / 10, load))?;
            }
        }
        "answers" => {
            for delay in [Some(0), Some(300), Some(450), Some(600), None] {
                late_answers(&mut report, &lab, delay)?;
            }
        }
        _ => {
            typed_ahead(&mut report, &lab)?;
            background(&mut report, &lab)?;
            for hidden in [true, false] {
                killed_full_screen(&mut report, &lab, hidden)?;
                killed_vim(&mut report, &lab, hidden)?;
            }
            without_hidden_line(&mut report, &lab)?;
            interrupts(&mut report, &lab)?;
            small_cases(&mut report, &lab)?;
            function_key(&mut report, &lab)?;
            vt_output(&mut report, &lab)?;
        }
    }
    Ok(report.finish())
}

/// Tells whether a command gave exactly one block with these lines and this code.
///
/// # Arguments
/// * `ran` - The blocks.
/// * `lines` - The lines.
/// * `exit` - The code.
///
/// # Returns
/// True when everything matches.
fn gave(ran: &Ran, lines: &[&str], exit: Option<i32>) -> bool {
    ran.as_ref().is_ok_and(
        |blocks| matches!(blocks.as_slice(), [block] if block.lines == lines && block.exit == exit),
    )
}

/// Runs a plain command and tells whether its block is whole, whatever the last code was.
///
/// # Arguments
/// * `pane` - The pane.
///
/// # Returns
/// `None` when it is, else what came.
fn unclean(pane: &mut Pane) -> Option<String> {
    let ran = pane.run("echo clean");
    let whole = ran.as_ref().is_ok_and(|blocks| {
        blocks.last().is_some_and(|block| {
            block.command.as_deref() == Some("echo clean") && block.lines == ["clean"]
        })
    });
    (!whole).then(|| format!("next command {ran:?}"))
}

/// Runs every command shape with the prefix and without it, and compares output and code.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn shapes(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut with, with_folder) = lab.open("a")?;
    let (mut without, without_folder) = lab.open("b")?;
    without.prefix = false;
    let mut wrong = Vec::new();
    let mut count = 0;
    for text in SHAPES.lines().filter(|line| !line.is_empty()) {
        count += 1;
        let start = with.record.len();
        let first = summary(&with.run(text), &with_folder);
        with.idle(Duration::from_millis(15));
        without.idle(Duration::from_millis(15));
        if ["echo hello", "loud.bat"].contains(&text) {
            let raw = String::from_utf8_lossy(&with.record[start..]).into_owned();
            report.note(&format!("the bytes of {text}"), &format!("{raw:?}"));
        }
        let mark = without.record.len();
        let second = summary(&without.run(text), &without_folder);
        if first != second {
            let raw = String::from_utf8_lossy(&without.record[mark..]).into_owned();
            wrong.push(format!(
                "{text}: with {first} without {second}, which arrived as {raw:?}"
            ));
        }
        if with.closed || without.closed {
            wrong.push(format!("{text}: the shell closed"));
            break;
        }
    }
    report.check(
        "command shapes give the same with and without the prefix",
        wrong.is_empty() && count >= 60,
        &format!("{count} shapes, {} differ", wrong.len()),
    );
    for problem in &wrong {
        report.note("shape", problem);
    }
    let codes: Vec<String> = with
        .screen
        .blocks
        .iter()
        .filter(|block| block.exit != Some(0))
        .map(|block| {
            format!(
                "{} = {:?}",
                block.command.as_deref().unwrap_or("background"),
                block.exit
            )
        })
        .collect();
    report.note("codes that are not 0", &codes.join(", "));
    Ok(())
}

/// Describes blocks without the parts that differ between two folders.
///
/// # Arguments
/// * `ran` - The blocks.
/// * `folder` - The pane's folder.
///
/// # Returns
/// Lines and codes.
fn summary(ran: &Ran, folder: &Path) -> String {
    let folder = folder.display().to_string();
    match ran {
        Ok(blocks) => blocks
            .iter()
            .map(|block| {
                format!("{:?} code {:?}", block.lines, block.exit)
                    .replace(&folder.replace('\\', "\\\\"), "FOLDER")
            })
            .collect::<Vec<_>>()
            .join(" then "),
        Err(error) => error.replace(&folder.replace('\\', "\\\\"), "FOLDER"),
    }
}

/// Runs lines cmd cannot parse, which never reach the start marker.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn syntax_errors(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("syntax")?;
    for text in ["if", ")", "| dir", "for %i in", "echo a & & echo b"] {
        let ran = pane.run(text);
        let failed = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.command.as_deref() == Some(text) && (block.failed || text == ")"))
        });
        let unclean = unclean(&mut pane);
        report.check(
            &format!("syntax error: {text}"),
            failed && unclean.is_none(),
            &format!("{ran:?} {}", unclean.unwrap_or_default()),
        );
    }
    let before = pane.screen.blocks.len();
    pane.submit("for %i in (a b do echo %i");
    let asks = pane.wait(LIMIT, |screen| {
        let picture = screen.picture();
        picture.cursor.1 > 0 && picture.rows[picture.cursor.1].contains('?')
    });
    pane.idle(Duration::from_millis(500));
    let open = pane.screen.phase == Phase::Submitted;
    pane.press(b"\x03");
    let ran = pane.finish(before, LIMIT);
    let unclean = unclean(&mut pane);
    report.check(
        "an unfinished line asks for more and Ctrl+C ends it",
        asks && open && ran.is_ok() && unclean.is_none(),
        &format!("{ran:?} {}", unclean.unwrap_or_default()),
    );
    Ok(())
}

/// Runs batches that print a prompt before every line, looking for blocks that end too early.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `count` - How many prompts at least.
/// * `load` - How many threads keep the processor busy meanwhile.
/// * `trust` - Whether the host's cursor question tells that cmd is waiting, or only silence.
///
/// # Errors
/// Returns the system error.
fn prompts(
    report: &mut Report,
    lab: &Lab<'_>,
    count: usize,
    load: usize,
    trust: bool,
) -> Result<()> {
    under_load(load, || prompts_now(report, lab, count, load, trust))
}

/// Does some work while other threads keep the processor busy.
///
/// # Arguments
/// * `load` - How many threads.
/// * `work` - The work.
///
/// # Returns
/// What the work returns.
pub fn under_load<T>(load: usize, work: impl FnOnce() -> T) -> T {
    let busy = AtomicBool::new(true);
    std::thread::scope(|scope| {
        for _ in 0..load {
            scope.spawn(|| {
                while busy.load(Ordering::Relaxed) {
                    std::hint::spin_loop();
                }
            });
        }
        let result = work();
        busy.store(false, Ordering::Relaxed);
        result
    })
}

/// Types a whole line while a silent program runs; half of the lines start a batch that asks a question.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `count` - How many lines.
/// * `load` - The number of busy threads, for the report.
///
/// # Errors
/// Returns the system error.
fn lines_ahead(report: &mut Report, lab: &Lab<'_>, count: usize, load: usize) -> Result<()> {
    let (mut pane, _) = lab.open("lines")?;
    let mut wrong = Vec::new();
    let mut early = 0;
    for number in 0..count {
        let asks = number % 2 == 1;
        let before = pane.screen.blocks.len();
        let ends = pane.screen.prompts.ends;
        pane.submit(&format!("\"{}\" emit sleep 200", lab.exe));
        pane.wait(LIMIT, |screen| screen.phase == Phase::Running);
        pane.press(if asks { b"asks.bat\r" } else { b"echo ahead\r" });
        if asks {
            pane.wait(LIMIT, |screen| {
                screen.phase == Phase::Editing
                    || screen
                        .picture()
                        .rows
                        .iter()
                        .any(|row| row.contains("Question?"))
            });
            pane.press(b"yes\r");
        }
        let ran = pane.finish(before, LIMIT);
        early += usize::from(pane.screen.prompts.ends != ends + 1);
        let last = if asks { "got yes" } else { "ahead" };
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.lines.last().is_some_and(|line| line == last))
        });
        if !whole {
            wrong.push(format!("{ran:?}"));
        }
        if wrong.len() == 5 {
            break;
        }
    }
    let late = pane.screen.late_codes;
    let echoes = &mut pane.screen.prompts.echoes;
    report.check(
        &format!("{count} whole lines typed ahead, {load} busy threads"),
        wrong.is_empty() && early == 0 && late == 0 && echoes.len() >= count,
        &format!(
            "{early} hidden lines sent before the typed line ran, {} blocks not whole, {late} late codes {}",
            wrong.len(),
            sample(&wrong)
        ),
    );
    let over = echoes.iter().filter(|echo| echo.as_millis() >= 20).count();
    report.note(
        &format!("from the cursor answer to the echo of a typed line, {load} busy threads"),
        &format!(
            "{} lines, {over} took 20 ms or more, {}",
            echoes.len(),
            spread(echoes)
        ),
    );
    Ok(())
}

/// Answers the host's cursor questions late or never, and looks for output in the wrong place.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `delay` - Milliseconds until each answer, or `None` for no answer.
///
/// # Errors
/// Returns the system error.
fn late_answers(report: &mut Report, lab: &Lab<'_>, delay: Option<u64>) -> Result<()> {
    let (mut pane, _) = lab.open("answers")?;
    let label = delay.map_or("never answered".to_string(), |delay| {
        format!("answered after {delay} ms")
    });
    pane.mute = delay.is_none();
    pane.answer_after = Duration::from_millis(delay.unwrap_or(0));
    let asked = pane.cursor_questions;
    let mut wrong = Vec::new();
    for number in 0..20 {
        let ran = pane.run(&format!("echo first& \"{}\" emit api {number}", lab.exe));
        let mut wanted = vec!["first".to_string()];
        wanted.extend(crate::emit::api_lines(&number.to_string()));
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.lines == wanted && block.exit == Some(0))
        });
        if !whole {
            wrong.push(format!("{ran:?}"));
        }
        wrong.extend(unclean(&mut pane));
    }
    let detail = format!(
        "{} of 40 commands wrong, {} questions, {} codes came late {}",
        wrong.len(),
        pane.cursor_questions - asked,
        pane.screen.late_codes,
        sample(&wrong)
    );
    let what = format!("cursor questions {label}");
    if delay == Some(600) {
        report.note(&what, &detail);
    } else {
        report.check(&what, wrong.is_empty(), &detail);
    }
    Ok(())
}

/// Does the work of `prompts` once the load is running.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `count` - How many prompts at least.
/// * `load` - The number of busy threads, for the report.
/// * `trust` - Whether the host's cursor question tells that cmd is waiting, or only silence.
///
/// # Errors
/// Returns the system error.
fn prompts_now(
    report: &mut Report,
    lab: &Lab<'_>,
    count: usize,
    load: usize,
    trust: bool,
) -> Result<()> {
    let (mut pane, _) = lab.open("prompts")?;
    pane.screen.trust_question = trust;
    let mut wrong = Vec::new();
    let mut ends = Vec::new();
    let seen = |pane: &Pane| {
        pane.screen
            .markers
            .iter()
            .filter(|(kind, _)| *kind == b'b')
            .count()
    };
    let mut round = 0;
    while seen(&pane) < count && wrong.len() < 5 {
        let short = format!("echo short {round}");
        for (text, batch) in [
            ("long.bat", true),
            ("inner.cmd", false),
            (short.as_str(), false),
        ] {
            let ran = pane.run_for(text, Duration::from_secs(120));
            let whole = ran.as_ref().is_ok_and(|blocks| match blocks.as_slice() {
                [block] if batch => {
                    block
                        .lines
                        .iter()
                        .filter(|line| line.parse::<usize>().is_ok())
                        .count()
                        == LONG_BATCH_LINES
                }
                [_] => true,
                _ => false,
            });
            if !whole {
                wrong.push(format!("{text}: {ran:?}"));
            }
            if let [.., (b'b', candidate), (b'd', answer), (b'p', _), (b'b', _)] =
                pane.screen.markers.as_slice()
            {
                ends.push(answer.duration_since(*candidate));
            }
        }
        round += 1;
    }
    let late = pane.screen.late_codes;
    let rule = if trust {
        "ending on the cursor question"
    } else {
        "ending on silence"
    };
    report.check(
        &format!("{count} prompts, {load} busy threads, {rule}"),
        wrong.is_empty() && late == 0,
        &format!(
            "{} prompts, {} blocks not whole, {late} late codes {}",
            seen(&pane),
            wrong.len(),
            sample(&wrong)
        ),
    );
    report.note(
        &format!("from the prompt to the end of the block, {load} busy threads, {rule}"),
        &spread(&mut ends),
    );
    let prompts = &mut pane.screen.prompts;
    report.note(
        &format!("cursor questions after a prompt, {load} busy threads"),
        &format!(
            "{} of {} batch lines, {} of {} ends, {}",
            prompts.lines_asked,
            prompts.lines,
            prompts.ends_asked,
            prompts.ends,
            spread(&mut prompts.waits)
        ),
    );
    Ok(())
}

/// Runs batches that stop and wait: silent programs, `pause` and `set /p`.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn waiting_batches(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("waits")?;
    let mut wrong = Vec::new();
    for _ in 0..5 {
        let before = pane.screen.blocks.len();
        pane.submit("waits.bat");
        let shows = |text: &'static str| {
            move |screen: &crate::screen::Screen| {
                screen.picture().rows.iter().any(|row| row.contains(text))
            }
        };
        let paused = pane.wait(LIMIT, shows(">pause"));
        pane.idle(Duration::from_millis(700));
        pane.press(b" ");
        let asked = pane.wait(LIMIT, shows("Your name:"));
        pane.idle(Duration::from_millis(700));
        pane.press(b"kenn\r");
        let ran = pane.finish(before, LIMIT);
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.lines.last().is_some_and(|line| line == "hello kenn"))
        });
        if !(paused && asked && whole) {
            wrong.push(format!("{ran:?}"));
        }
        let before = pane.screen.blocks.len();
        pane.submit("asks.bat");
        pane.wait(LIMIT, shows("Question?"));
        pane.idle(Duration::from_millis(500));
        pane.press(b"yes\r");
        let ran = pane.finish(before, LIMIT);
        if !gave(&ran, &["Question? yes", "got yes"], Some(0)) {
            wrong.push(format!("{ran:?}"));
        }
        let ran = pane.run("late.bat");
        if !gave(&ran, &["late"], Some(0)) {
            wrong.push(format!("{ran:?}"));
        }
    }
    report.check(
        "batches with silent waits, pause and set /p, five rounds",
        wrong.is_empty() && pane.screen.late_codes == 0,
        &format!("{} wrong {}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}

/// Types while a program runs and in the gap after it ends.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn typed_ahead(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("ahead")?;
    let mut wrong = Vec::new();
    for _ in 0..5 {
        let before = pane.screen.blocks.len();
        pane.submit("ping -n 2 127.0.0.1");
        pane.idle(Duration::from_millis(400));
        pane.press(b"dir");
        let ran = pane.finish(before, LIMIT);
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.exit == Some(0) && !block.lines.iter().any(|line| line.contains("dir")))
        });
        let unclean = unclean(&mut pane);
        if !whole || unclean.is_some() {
            wrong.push(format!("{ran:?} {unclean:?}"));
        }
    }
    report.check(
        "text typed ahead without Enter, five times",
        wrong.is_empty(),
        &format!("{} wrong {}", wrong.len(), sample(&wrong)),
    );
    let mut returned = 0;
    let mut wrong = Vec::new();
    for _ in 0..20 {
        let before = pane.screen.blocks.len();
        pane.returned.clear();
        pane.submit("echo quick");
        pane.wait(LIMIT, |screen| screen.holds_keys());
        pane.press(b"next");
        let ran = pane.finish(before, LIMIT);
        returned += usize::from(pane.returned == b"next");
        let next = pane.run("echo clean");
        if !gave(&ran, &["quick"], Some(0)) || !gave(&next, &["clean"], Some(0)) {
            wrong.push(format!("{ran:?} next {next:?}"));
        }
    }
    report.check(
        "keys typed in the gap go to the editor, 20 times",
        returned == 20 && wrong.is_empty(),
        &format!(
            "{returned} of 20 returned, {} wrong {}",
            wrong.len(),
            sample(&wrong)
        ),
    );
    let before = pane.screen.blocks.len();
    pane.submit("ping -n 2 127.0.0.1");
    pane.idle(Duration::from_millis(400));
    pane.press(b"echo ahead\r");
    let ran = pane.finish(before, LIMIT);
    let next = pane.run("echo clean");
    report.check(
        "a whole line typed ahead runs inside the same block",
        gave(&next, &["clean"], Some(0))
            && ran.as_ref().is_ok_and(|blocks| {
                matches!(blocks.as_slice(), [block] if block.lines.iter().any(|line| line == "ahead"))
            }),
        &format!("{ran:?}"),
    );
    Ok(())
}

/// Lets a background program print while cmd waits at the prompt.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn background(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("background")?;
    let started = pane.run("start /b cmd /c late.bat");
    pane.idle(Duration::from_millis(2_500));
    let next = pane.run("echo clean");
    let blocks: Vec<Block> = pane.screen.blocks.clone();
    let kept = blocks
        .iter()
        .any(|block| block.command.is_none() && block.lines.iter().any(|line| line == "late"));
    report.check(
        "start /b that prints at the prompt",
        started.is_ok()
            && kept
            && next
                .as_ref()
                .is_ok_and(|blocks| blocks.last().is_some_and(|block| block.lines == ["clean"])),
        &format!("{blocks:?}"),
    );
    let (mut pane, _) = lab.open("background2")?;
    let text = format!("start /b \"\" \"{}\" emit api console", lab.exe);
    let before = pane.screen.blocks.len();
    pane.submit(&text);
    let ended = pane.wait(Duration::from_secs(3), |screen| {
        screen.phase == Phase::Editing
    });
    if !ended {
        pane.press(b"\r");
    }
    let ran = pane.finish(before, LIMIT);
    let difference = pane.difference(true);
    let next = pane.run("echo clean");
    report.check(
        "start /b with console calls right after the prompt",
        ran.is_ok()
            && next
                .as_ref()
                .is_ok_and(|blocks| blocks.last().is_some_and(|block| block.lines == ["clean"])),
        &format!(
            "ended by itself {ended}, {ran:?}, next {next:?}, screens {}",
            difference.unwrap_or_else(|| "equal".to_string())
        ),
    );
    Ok(())
}

/// Ends a full-screen program from outside, with the hidden line on and off.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `hidden` - Whether the hidden line is used.
///
/// # Errors
/// Returns the system error.
fn killed_full_screen(report: &mut Report, lab: &Lab<'_>, hidden: bool) -> Result<()> {
    let (mut pane, folder) = lab.open("killed")?;
    pane.screen.hidden_line = hidden;
    let file = folder.join("pid");
    let mut wrong = Vec::new();
    for _ in 0..5 {
        let _ = std::fs::remove_file(&file);
        let before = pane.screen.blocks.len();
        let text = format!(
            "echo above& \"{}\" emit full \"{}\"",
            lab.exe,
            file.display()
        );
        pane.submit(&text);
        let shown = pane.wait(LIMIT, |screen| screen.alternate());
        let killed = std::fs::read_to_string(&file)
            .ok()
            .and_then(|pid| pid.parse().ok())
            .is_some_and(host::kill);
        let ran = pane.finish(before, LIMIT);
        let leftovers = pane.screen.leftover_modes();
        let unclean = unclean(&mut pane);
        let after = pane.screen.leftover_modes();
        let difference = pane.difference(true);
        let code = hidden.then_some(1);
        let right = gave(&ran, &["above"], code)
            && unclean.is_none()
            && leftovers.is_empty()
            && after.is_empty()
            && difference.is_none();
        if !(shown && killed && right) {
            wrong.push(format!(
                "{ran:?} left on {leftovers:?}, {unclean:?}, screens {difference:?}"
            ));
        }
    }
    let word = if hidden { "on" } else { "off" };
    report.check(
        &format!("a full-screen program ended from outside, hidden line {word}, five times"),
        wrong.is_empty(),
        &format!("{} wrong {}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}

/// Ends vim itself from outside, with the hidden line on and off.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
/// * `hidden` - Whether the hidden line is used.
///
/// # Errors
/// Returns the system error.
fn killed_vim(report: &mut Report, lab: &Lab<'_>, hidden: bool) -> Result<()> {
    let (mut pane, _) = lab.open("vim")?;
    pane.screen.hidden_line = hidden;
    let programs = std::env::var("ProgramFiles").unwrap_or_default();
    let text =
        format!("echo above& \"{programs}\\Git\\usr\\bin\\vim.exe\" -u NONE -n -N three.txt");
    let mut wrong = Vec::new();
    for _ in 0..5 {
        let before = pane.screen.blocks.len();
        pane.submit(&text);
        let shown = pane.wait(LIMIT, |screen| {
            screen.alternate() && screen.picture().rows.iter().any(|row| row == "three")
        });
        let programs = pane.programs();
        let killed = !programs.is_empty() && programs.into_iter().all(host::kill);
        let ran = pane.finish(before, LIMIT);
        let leftovers = pane.screen.leftover_modes();
        let unclean = unclean(&mut pane);
        let difference = pane.difference(true);
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.lines == ["above"] && block.exit.is_some() == hidden && block.exit != Some(0))
        });
        let right = whole && leftovers.is_empty() && unclean.is_none() && difference.is_none();
        if !(shown && killed && right) {
            wrong.push(format!(
                "shown {shown}, killed {killed}, {ran:?} left on {leftovers:?}, {unclean:?}, screens {difference:?}"
            ));
        }
    }
    let word = if hidden { "on" } else { "off" };
    report.check(
        &format!("vim ended from outside, hidden line {word}, five times"),
        wrong.is_empty(),
        &format!("{} wrong {}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}

/// Runs plain commands with the hidden line turned off.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn without_hidden_line(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("plain")?;
    pane.screen.hidden_line = false;
    let mut wrong = Vec::new();
    for round in 0..20 {
        let text = format!("echo plain {round}");
        let ran = pane.run(&text);
        if !gave(&ran, &[&format!("plain {round}")], None) {
            wrong.push(format!("{ran:?}"));
        }
        let ran = pane.run("loud.bat");
        let whole = ran.as_ref().is_ok_and(|blocks| {
            matches!(blocks.as_slice(), [block] if block.lines.last().is_some_and(|line| line == "loud two"))
        });
        if !whole {
            wrong.push(format!("{ran:?}"));
        }
        if let Some(difference) = pane.difference(true) {
            wrong.push(difference);
        }
    }
    let ran = pane.run("if");
    let failed = ran.as_ref().is_ok_and(
        |blocks| matches!(blocks.as_slice(), [block] if block.failed && !block.lines.is_empty()),
    );
    report.check(
        "hidden line off: 40 commands and a syntax error",
        wrong.is_empty() && failed,
        &format!("{} wrong {}, syntax {ran:?}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}

/// Interrupts a program and a batch file.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn interrupts(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("interrupts")?;
    let before = pane.screen.blocks.len();
    pane.submit("ping -n 30 127.0.0.1");
    pane.idle(Duration::from_millis(800));
    let begun = Instant::now();
    pane.press(b"\x03");
    let ran = pane.finish(before, LIMIT);
    let took = begun.elapsed();
    let next = unclean(&mut pane);
    let code = ran
        .as_ref()
        .ok()
        .and_then(|blocks| blocks.last())
        .and_then(|block| block.exit);
    report.check(
        "Ctrl+C in a program",
        code == Some(-1_073_741_510) && next.is_none(),
        &format!("code {code:?} after {} ms {next:?}", took.as_millis()),
    );
    let before = pane.screen.blocks.len();
    pane.submit("waits.bat");
    pane.wait(LIMIT, |screen| {
        screen.picture().rows.iter().any(|row| row.contains("ping"))
    });
    pane.idle(Duration::from_millis(200));
    pane.press(b"\x03");
    let shows = |screen: &crate::screen::Screen, text: &str| {
        screen.picture().rows.iter().any(|row| row.contains(text))
    };
    let asked = pane.wait(LIMIT, |screen| shows(screen, "/N)"));
    pane.idle(Duration::from_millis(400));
    let open = pane.screen.phase == Phase::Running;
    let yes = if shows(&pane.screen, "(S/N)") {
        b"s\r"
    } else {
        b"y\r"
    };
    pane.press(yes);
    let ran = pane.finish(before, LIMIT);
    let next = unclean(&mut pane);
    report.check(
        "Ctrl+C in a batch file",
        asked && open && ran.is_ok() && next.is_none(),
        &format!("{ran:?} {next:?}"),
    );
    let (mut pane, _) = lab.open("interrupts2")?;
    pane.press(b"\x03");
    pane.idle(Duration::from_millis(300));
    let next = pane.run("echo clean");
    report.check(
        "Ctrl+C at the prompt",
        gave(&next, &["clean"], Some(0)),
        &format!("{:?}", pane.screen.blocks),
    );
    Ok(())
}

/// Runs the cases that need one command each: `cls`, a nested cmd and very long lines.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn small_cases(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("small")?;
    let _ = pane.run("echo one");
    let cleared = pane.run("cls").is_ok() && pane.screen.blocks.is_empty();
    let next = pane.run("echo clean");
    let difference = pane.difference(true);
    report.check(
        "cls clears the blocks",
        cleared && gave(&next, &["clean"], Some(0)) && difference.is_none(),
        &format!("{next:?} {difference:?}"),
    );
    let mut nested = Vec::new();
    for text in [
        "cmd",
        "echo inside",
        "cmd /c exit 4",
        "exit",
        "echo outside",
    ] {
        nested.push(
            pane.run(text)
                .map(|blocks| blocks.last().map(|block| (block.lines.clone(), block.exit))),
        );
    }
    let right = nested.iter().all(std::result::Result::is_ok)
        && nested[1] == Ok(Some((vec!["inside".to_string()], Some(0))))
        && nested[4] == Ok(Some((vec!["outside".to_string()], Some(4))));
    report.check("a cmd inside cmd", right, &format!("{nested:?}"));
    let long = "y".repeat(7_000);
    let ran = pane.run(&format!("echo {long}"));
    report.check(
        "a line of 7,000 characters",
        gave(&ran, &[&long], Some(4)),
        &ran.map_or_else(
            |error| error,
            |blocks| {
                format!(
                    "{:?}",
                    blocks
                        .iter()
                        .map(|block| block.lines.iter().map(String::len).collect::<Vec<_>>())
                        .collect::<Vec<_>>()
                )
            },
        ),
    );
    let mut resized = Vec::new();
    for size in [(60, 24), (140, 40), (100, 24)] {
        pane.resize(size);
        pane.idle(Duration::from_millis(100));
        let ran = pane.run("cmd /c exit 5");
        if !gave(&ran, &[], Some(5)) {
            resized.push(format!("{ran:?}"));
        }
    }
    report.check(
        "commands after resizes at the prompt",
        resized.is_empty(),
        &sample(&resized),
    );
    Ok(())
}

/// Checks that F3 still means F3 after the Escape was sent as a win32 key.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn function_key(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("f3")?;
    for (label, bytes, modifiers) in [
        ("F3 sent as SS3 R", b"\x1bOR".as_slice(), 0),
        (
            "Shift+F3 sent as a win32 key",
            b"\x1b[114;61;0;1;16;1_\x1b[114;61;0;0;16;1_",
            16,
        ),
    ] {
        let before = pane.screen.blocks.len();
        pane.press(ESCAPE_KEY);
        pane.submit(&format!("\"{}\" emit key 1500 1", lab.exe));
        pane.idle(Duration::from_millis(500));
        pane.press(bytes);
        let ran = pane.finish(before, LIMIT);
        report.check(
            label,
            gave(
                &ran,
                &[&format!("key 114 unit 0 modifiers {modifiers}")],
                Some(0),
            ),
            &format!("{ran:?}"),
        );
    }
    Ok(())
}

/// Runs programs that leave VT output off and checks that the next markers still arrive as markers.
///
/// # Arguments
/// * `report` - Where results go.
/// * `lab` - The lab.
///
/// # Errors
/// Returns the system error.
fn vt_output(report: &mut Report, lab: &Lab<'_>) -> Result<()> {
    let (mut pane, _) = lab.open("vt")?;
    let mut wrong = Vec::new();
    for _ in 0..10 {
        let ran = pane.run_for(
            &format!("\"{}\" emit vt off", lab.exe),
            Duration::from_secs(5),
        );
        let next = pane.run_for("cmd /c exit 6", Duration::from_secs(5));
        if !gave(&ran, &[], Some(0)) || !gave(&next, &[], Some(6)) {
            wrong.push(format!("{ran:?} next {next:?}"));
        }
    }
    report.check(
        "ten programs that turn VT output off",
        wrong.is_empty(),
        &format!("{} wrong {}", wrong.len(), sample(&wrong)),
    );
    Ok(())
}
