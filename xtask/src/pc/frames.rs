use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::i18n::Text;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_BACK, VK_CONTROL, VK_RETURN};

use super::awake;
use super::blocks::{prompt_after, prompt_count};
use super::desktop::{Desktop, click, point_at, wait_for};
use super::figures::{
    Figure, Limit, Pause, Verdict, delays, longest_gap, messages, next_frames, per_repeat, table,
    without,
};
use super::hands::scale;
use super::keyboard::stroke;
use super::live::{Session, label};
use super::load::{DONE, KEY, LOUD, QUIET, READY, SIZE};
use super::measure;
use super::meter::{Clock, Effort, colours, drawn_area, hold, set_size, tap};
use super::pulse::Pulse;
use super::sight::{Look, Sight};
use super::speed::forget;
use crate::measure::write_step_summary;
use crate::util::{XResult, io_context};

pub const ROUNDS: usize = 2;
const SHELL: &str = "cmd";
const SHELL_PROGRAM: &str = "cmd.exe";
const LIMIT: Duration = Duration::from_secs(30);
const REST: Duration = Duration::from_secs(8);
const MOMENT: Duration = Duration::from_millis(500);
const WARM_UP: Duration = Duration::from_secs(2);
const WATCHED: Duration = Duration::from_secs(60);
const HELD: Duration = Duration::from_secs(15);
const LOUD_SECONDS: u64 = 22;
const QUIET_SECONDS: u64 = 16;
const EDITOR_WAIT: Duration = Duration::from_secs(10);
const TAPS: usize = 100;
const UNSEEN_TAPS: usize = 5;
const FEWEST_KEYS: usize = 400;
const LEAST_OUTPUT: f64 = 1.0;
const MOST_IDLE: f64 = 60.0;
const LONGEST_GAP: f64 = 100.0;
const GAP: Limit = Limit {
    target: LONGEST_GAP,
    runner: 200.0,
};
const TWO_REFRESHES: Limit = Limit {
    target: 33.3,
    runner: 120.0,
};
const STILL: &str =
    "key held 15 s with output: the text on the screen is never seen still for 100 ms";
const STEP: Duration = Duration::from_millis(12);
const STEPS_PER_LOOK: i32 = 5;
const SETTLED_SIZES: [[i32; 2]; 10] = [
    [660, 440],
    [830, 440],
    [830, 560],
    [660, 560],
    [660, 440],
    [900, 600],
    [700, 480],
    [966, 656],
    [660, 440],
    [800, 560],
];
const RESIZED_SECONDS: usize = 5;
const MOST_RESIZES: usize = 30 * RESIZED_SECONDS + 1;
const MAIN_AREA: [i32; 4] = [10, 10, 1000, 700];
const PANE_LEFT: i32 = 320;
const TITLE: i32 = 60;
const CORNER: i32 = 24;
const INSET: i32 = 3;
const BESIDE: i32 = 20;
const TEXT_LEFT: i32 = 340;
const TEXT_WIDTH: i32 = 160;
const TEXT_HEIGHT: i32 = 80;

type Taking = fn(&Path, &Desktop, &Path, &str) -> XResult<Vec<Figure>>;

struct Bench<'a> {
    session: Session<'a>,
    folder: &'a Path,
    clock: Clock,
}

struct Load {
    notes: PathBuf,
    prompts: usize,
}

struct Held {
    before: f64,
    from: f64,
    to: f64,
    sent: Vec<f64>,
    trace: Vec<(f64, String)>,
    pauses: Vec<Pause>,
}

impl Held {
    /// Says what the machine did meanwhile, so that its own pauses are not taken for Rustle's.
    ///
    /// # Returns
    /// How often it stood still itself and for how long at most.
    fn machine(&self) -> String {
        let during = |pause: &&Pause| pause.to > self.from && pause.from < self.to;
        let lengths: Vec<f64> = (self.pauses.iter().filter(during))
            .map(|pause| pause.to - pause.from)
            .collect();
        let longest = lengths.iter().copied().fold(0.0, f64::max);
        match lengths.len() {
            0 => "the machine itself never stood still".to_string(),
            1 => format!("the machine itself stood still once, for {longest:.1} ms"),
            times => {
                format!("the machine itself stood still {times} times, for {longest:.1} ms at most")
            }
        }
    }

    /// Picks when something happened.
    ///
    /// # Arguments
    /// * `event` - The first words of the wanted events.
    ///
    /// # Returns
    /// The moments, from shortly before the key on.
    fn times(&self, event: &str) -> Vec<f64> {
        since(&self.trace, event, self.before)
    }

    /// Finds the message that brought each repeat.
    ///
    /// # Returns
    /// The place of each repeat's message, or `None` when repeats got lost.
    fn messages(&self) -> Option<Vec<usize>> {
        messages(&self.sent, &self.times(KEY), &self.times("frame "))
    }

    /// Judges the longest pause, which counts even when keys are missing, as a long one makes Windows join them.
    ///
    /// # Arguments
    /// * `name` - The figure's name.
    /// * `longest` - The longest pause in milliseconds.
    /// * `own` - The longest without the machine's own pauses.
    /// * `counts` - What else was found.
    ///
    /// # Returns
    /// The figure, not measured when only the machine's own pauses make it too long or a short one had too few keys.
    fn judge(&self, name: &str, longest: f64, own: f64, counts: &str) -> Figure {
        let text = format!(
            "{longest:.1} ms, {own:.1} without the machine's own pauses; {}; {} keys, {} arrived, {counts}",
            self.machine(),
            self.sent.len(),
            self.times(KEY).len()
        );
        let held = self.sent.len() >= FEWEST_KEYS && self.messages().is_some();
        if longest <= LONGEST_GAP && !held {
            return Figure::unmeasured(name, format!("keys got lost or were not sent; {text}"));
        }
        if longest > LONGEST_GAP && own <= LONGEST_GAP {
            return Figure::unmeasured(name, text);
        }
        GAP.judge(name, longest, text)
    }

    /// Looks for the longest time without a presented frame.
    ///
    /// # Arguments
    /// * `place` - Where the key went.
    ///
    /// # Returns
    /// The figure.
    fn gap(&self, place: &str) -> Figure {
        let frames = self.times("frame ");
        let longest = longest_gap(self.from, self.to, &frames, &[]);
        let own = longest_gap(self.from, self.to, &frames, &self.pauses);
        let during = self.from..self.to;
        let count = |event| {
            let times = self.times(event);
            times.iter().filter(|at| during.contains(at)).count()
        };
        let counts = format!(
            "{} frames presented, {} drawn and not presented",
            count("frame "),
            count("unseen frame ")
        );
        self.judge(&gap_in(place), longest, own, &counts)
    }

    /// Judges the longest gap between frames and how long the keys took.
    ///
    /// # Arguments
    /// * `place` - Where the key went.
    /// * `answer` - The event after which the next frame shows a key.
    ///
    /// # Returns
    /// Both figures.
    fn figures(&self, place: &str, answer: &str) -> Vec<Figure> {
        let case = format!("held {place}");
        let (sent, messages) = (&self.sent, self.messages());
        vec![
            self.gap(place),
            keys(&case, sent, messages, answer, &self.trace, self.before),
        ]
    }
}

/// Measures how each program rests, draws while a key is held, follows a resize and wakes up.
///
/// # Arguments
/// * `folder` - Where pictures go.
/// * `programs` - Copies of Rustle to compare, each in a folder that names it.
///
/// # Errors
/// Returns an error when a figure could not be taken or a window stayed asleep.
pub fn check(folder: &Path, programs: &[&str]) -> XResult<()> {
    for program in programs {
        println!("frames: {}", name_of(Path::new(program)));
        measure::start(Path::new(program))?;
        measure::memory(Path::new(program))?;
    }
    let missing = compare(folder, programs, measure_all)?;
    for program in programs {
        let program = Path::new(program);
        let name = name_of(program);
        println!("frames: {name}: waking up");
        awake::check(program, &folder.join(name))?;
    }
    complete(missing)
}

/// Measures only how each program draws while a key is held with output in the pane.
///
/// # Arguments
/// * `folder` - Where the traces go.
/// * `programs` - Copies of Rustle to compare, each in a folder that names it.
///
/// # Errors
/// Returns an error when a figure could not be taken.
pub fn check_held(folder: &Path, programs: &[&str]) -> XResult<()> {
    let missing = compare(folder, programs, |program, desktop, folder, title| {
        let bench = Bench::open(program, SHELL, desktop, folder)?;
        let mut figures = bench.held_with_output()?;
        figures.push(bench.seen_with_output()?);
        bench.keep_trace(title)?;
        bench.session.close()?;
        Ok(figures)
    })?;
    complete(missing)
}

/// Holds a key beside output and changes the window's size, once each, for a CI run.
///
/// # Arguments
/// * `program` - The program.
/// * `folder` - Where the trace goes.
///
/// # Errors
/// Returns an error when a figure misses its limit or could not be taken.
pub fn check_once(program: &Path, folder: &Path) -> XResult<()> {
    let desktop = Desktop::connect()?;
    let bench = Bench::open(program, SHELL, &desktop, folder)?;
    let mut figures = bench.held_with_output()?;
    figures.extend(bench.resize()?);
    bench.keep_trace(&name_of(program))?;
    bench.session.close()?;
    for figure in &figures {
        println!("frames: {}: {}", figure.name, figure.text());
    }
    let bad = |figure: &&Figure| matches!(figure.verdict, Verdict::Missed | Verdict::Unmeasured);
    match figures.iter().filter(bad).count() {
        0 => Ok(()),
        count => Err(format!(
            "frames: {count} figures miss their limit or were not taken"
        )),
    }
}

/// Turns figures that are missing into an error.
///
/// # Arguments
/// * `missing` - How many could not be taken.
///
/// # Errors
/// Returns an error unless there are none.
fn complete(missing: usize) -> XResult<()> {
    if missing == 0 {
        Ok(())
    } else {
        Err(format!("{missing} figures were not measured"))
    }
}

/// Takes the same figures of every program in turns and shows them side by side.
///
/// # Arguments
/// * `folder` - Where pictures and traces go.
/// * `programs` - The copies of Rustle.
/// * `take` - Takes the figures of one program.
///
/// # Returns
/// How many figures could not be taken.
///
/// # Errors
/// Returns an error when a program does not do what it is asked or loses the keyboard.
fn compare(folder: &Path, programs: &[&str], take: Taking) -> XResult<usize> {
    let desktop = Desktop::connect()?;
    let mut runs = Vec::new();
    for round in 1..=ROUNDS {
        for program in programs {
            let program = Path::new(program);
            let title = format!("{} {round}", name_of(program));
            println!("frames: {title}");
            let figures = take(program, &desktop, folder, &title)?;
            for figure in &figures {
                println!("frames: {title}: {}: {}", figure.name, figure.text());
            }
            runs.push((title, figures));
        }
    }
    let table = table(&runs);
    println!("{table}");
    write_step_summary("Rustle's frames", &table)?;
    Ok(runs
        .iter()
        .flat_map(|(_, figures)| figures)
        .filter(|figure| figure.verdict == Verdict::Unmeasured)
        .count())
}

/// Names a copy of Rustle after its folder.
///
/// # Arguments
/// * `program` - The program.
///
/// # Returns
/// The folder's name.
fn name_of(program: &Path) -> String {
    let folder = program.parent().and_then(Path::file_name);
    let name = folder.unwrap_or(program.as_os_str());
    name.to_string_lossy().into_owned()
}

/// Takes every figure of one program.
///
/// # Arguments
/// * `program` - The program.
/// * `desktop` - The connection to UI Automation.
/// * `folder` - Where the trace goes.
/// * `title` - The trace's name.
///
/// # Returns
/// The figures, always in the same order.
///
/// # Errors
/// Returns an error when the program does not do what it is asked.
fn measure_all(
    program: &Path,
    desktop: &Desktop,
    folder: &Path,
    title: &str,
) -> XResult<Vec<Figure>> {
    let bench = Bench::open(program, SHELL, desktop, folder)?;
    let mut figures = bench.idle()?;
    figures.push(bench.keys_at_rest()?);
    figures.extend(bench.held_with_output()?);
    figures.push(bench.seen_with_output()?);
    bench.session.press(label(Text::Search))?;
    let held = bench.hold()?;
    figures.extend(held.figures("in the search field", KEY));
    bench.leave_search()?;
    figures.extend(bench.resize()?);
    bench.keep_trace(title)?;
    bench.session.close()?;
    let bench = Bench::open(program, "", desktop, folder)?;
    figures.extend(bench.held_in_editor()?);
    bench.session.close()?;
    Ok(figures)
}

impl<'a> Bench<'a> {
    /// Opens a program with one session and takes the pointer off its window.
    ///
    /// # Arguments
    /// * `program` - The program.
    /// * `shell` - The id of the shell, empty for the best one.
    /// * `desktop` - The connection to UI Automation.
    /// * `folder` - Where pictures go.
    ///
    /// # Returns
    /// The program, at rest.
    ///
    /// # Errors
    /// Returns an error when the window does not open.
    fn open(program: &Path, shell: &str, desktop: &'a Desktop, folder: &'a Path) -> XResult<Self> {
        let session = Session::open(program, shell, desktop, folder)?;
        let clock = Clock::of(&session.app)?;
        let bench = Self {
            session,
            folder,
            clock,
        };
        bench.leave_pointer()?;
        thread::sleep(REST);
        Ok(bench)
    }

    /// Takes the pointer off the window, so that nothing under it changes.
    ///
    /// # Errors
    /// Returns an error when Windows does not move it.
    fn leave_pointer(&self) -> XResult<()> {
        let area = self.session.window.area()?;
        point_at(area.right + 4, area.bottom + 4)
    }

    /// Copies Rustle's frame trace out of the folders that go with it.
    ///
    /// # Arguments
    /// * `title` - The copy's name.
    ///
    /// # Errors
    /// Returns an error when it cannot be copied.
    fn keep_trace(&self, title: &str) -> XResult<()> {
        let trace = self.session.app.root().join("frames.txt");
        fs::copy(trace, self.folder.join(format!("{title}.txt")))
            .map(|_| ())
            .map_err(io_context("keep the trace"))
    }

    /// Lists when something happened, as Rustle's frame trace tells it.
    ///
    /// # Arguments
    /// * `event` - The event's first words.
    /// * `from` - Since when, on Rustle's clock.
    ///
    /// # Returns
    /// The moments, in order.
    fn times(&self, event: &str, from: f64) -> Vec<f64> {
        let trace = self.session.app.trace("frames.txt");
        since(&trace, event, from)
    }

    /// Runs this program in the pane, to get its keys and sizes.
    ///
    /// # Arguments
    /// * `manner` - Whether it prints meanwhile.
    /// * `seconds` - How long.
    ///
    /// # Returns
    /// The run, which ends by itself.
    ///
    /// # Errors
    /// Returns an error when it does not start.
    fn load(&self, manner: &str, seconds: u64) -> XResult<Load> {
        let notes = self.session.app.root().join(format!("{manner}.txt"));
        forget(&notes)?;
        let prompts = prompt_count(&self.session);
        let own = std::env::current_exe().map_err(io_context("find this program"))?;
        self.session.enter(&format!(
            "\"{}\" pc load \"{}\" {seconds} {manner}",
            own.display(),
            notes.display()
        ))?;
        wait_for("starting the program in the pane", LIMIT, || {
            self.notes(&notes)
                .iter()
                .any(|(_, note)| note == READY)
                .then_some(())
        })
        .inspect_err(|_| {
            let _ = self.session.picture("not-started");
        })?;
        Ok(Load { notes, prompts })
    }

    /// Reads what the program in the pane noted.
    ///
    /// # Arguments
    /// * `file` - Its notes.
    ///
    /// # Returns
    /// Each note with its moment on Rustle's clock.
    fn notes(&self, file: &Path) -> Vec<(f64, String)> {
        self.clock.notes(file)
    }

    /// Waits until the program in the pane has ended and the shell takes another line.
    ///
    /// # Arguments
    /// * `load` - The run.
    ///
    /// # Returns
    /// All it noted.
    ///
    /// # Errors
    /// Returns an error when it does not end or was stopped.
    fn finished(&self, load: &Load) -> XResult<Vec<(f64, String)>> {
        prompt_after(
            &self.session,
            load.prompts,
            "ending the program in the pane",
        )?;
        let notes = self.notes(&load.notes);
        if notes.iter().any(|(_, note)| note.starts_with(DONE)) {
            Ok(notes)
        } else {
            Err("the program in the pane was stopped".to_string())
        }
    }

    /// Leaves the window alone for a minute.
    ///
    /// # Returns
    /// The processor time and the frames drawn.
    ///
    /// # Errors
    /// Returns an error when a process is gone.
    fn idle(&self) -> XResult<Vec<Figure>> {
        let family = self.session.app.family()?;
        let from = self.clock.now();
        let effort = Effort::note(&family)?;
        thread::sleep(WATCHED);
        let used = effort.per_minute(&family)?;
        let trace = self.session.app.trace("frames.txt");
        let events = trace.iter().filter(|(at, _)| *at >= from).count();
        let shares: Vec<String> = family
            .iter()
            .zip(&used)
            .map(|(process, used)| format!("{} {used:.1}", process.name))
            .collect();
        let total: f64 = family
            .iter()
            .zip(&used)
            .filter(|(process, _)| !process.name.eq_ignore_ascii_case(SHELL_PROGRAM))
            .map(|(_, used)| used)
            .sum();
        Ok(vec![
            Figure::judged(
                "idle 60 s: at most 60 ms of processor without the shell",
                format!("{total:.1} ms ({})", shares.join(", ")),
                total <= MOST_IDLE,
            ),
            Figure::judged(
                "idle 60 s: no frame",
                format!("{events} frames"),
                events == 0,
            ),
        ])
    }

    /// Types single keys at the shell's prompt, which shows each of them.
    ///
    /// # Returns
    /// The time from a key to the frame that shows it.
    ///
    /// # Errors
    /// Returns an error when a key cannot be sent or the shell does not take the line.
    fn keys_at_rest(&self) -> XResult<Figure> {
        let from = self.clock.now();
        let mut sent = Vec::new();
        let mut pause = 7;
        for _ in 0..TAPS {
            sent.push(tap(self.session.window, VK_A, &self.clock)?);
            pause = (pause * 73 + 41) % 97;
            thread::sleep(Duration::from_millis(90 + pause));
        }
        thread::sleep(MOMENT);
        let frames = self.times("frame ", from).len();
        let figure = if frames > sent.len() + sent.len() / 20 {
            let doubt = format!(
                "{frames} frames for {} keys, so the first may not show it",
                sent.len()
            );
            Figure::unmeasured(&key_to_frame("from rest"), doubt)
        } else {
            let trace = self.session.app.trace("frames.txt");
            let messages = (0..sent.len()).collect();
            keys("from rest", &sent, Some(messages), KEY, &trace, from)
        };
        let before = prompt_count(&self.session);
        stroke(&[VK_RETURN])?;
        prompt_after(&self.session, before, "running what the keys wrote")?;
        Ok(figure)
    }

    /// Holds a key for 15 s and waits until its frames are over.
    ///
    /// # Returns
    /// When each repetition was sent.
    ///
    /// # Errors
    /// Returns an error when the window loses the keyboard.
    fn hold(&self) -> XResult<Held> {
        let before = self.clock.now();
        thread::sleep(MOMENT);
        let from = self.clock.now();
        let pulse = Pulse::beside(self.clock);
        let sent = hold(self.session.window, VK_A, HELD, &self.clock);
        let to = self.clock.now();
        let pauses = pulse.end()?;
        thread::sleep(WARM_UP);
        Ok(Held {
            before,
            from,
            to,
            sent: sent?,
            trace: self.session.app.trace("frames.txt"),
            pauses,
        })
    }

    /// Holds a key while the program in the pane prints without rest.
    ///
    /// # Returns
    /// The longest gap between frames, the time to a frame and the time until the program got each key.
    ///
    /// # Errors
    /// Returns an error when the program does not run or the window loses the keyboard.
    fn held_with_output(&self) -> XResult<Vec<Figure>> {
        let load = self.load(LOUD, LOUD_SECONDS)?;
        thread::sleep(WARM_UP);
        let held = self.hold()?;
        let mut figures = held.figures("with output", "title");
        let reached = held.times(KEY);
        let notes = self.finished(&load)?;
        let got = since(&notes, KEY, held.before);
        let printed: f64 = notes
            .iter()
            .find_map(|(_, note)| note.strip_prefix(DONE)?.parse().ok())
            .unwrap_or_default();
        let printed = printed / 1_000_000.0;
        let name = "key held 15 s with output: the program in the pane gets every key";
        let counts = format!(
            "{} of {} keys, {printed:.1} MB printed",
            got.len(),
            reached.len()
        );
        figures.push(match delays(&reached, &got) {
            Some((middle, late)) if printed >= LEAST_OUTPUT => {
                let text = format!("{counts}; {middle:.1} ms after Rustle, 95 % {late:.1}");
                Figure::plain(name, text)
            }
            _ => Figure::unmeasured(name, counts),
        });
        Ok(figures)
    }

    /// Does the same again and watches the screen, on its own because taking pictures slows the drawing.
    ///
    /// # Returns
    /// The longest time the text on the screen stood still.
    ///
    /// # Errors
    /// Returns an error when the program does not run or the window loses the keyboard.
    fn seen_with_output(&self) -> XResult<Figure> {
        let load = self.load(LOUD, LOUD_SECONDS)?;
        let sight = Sight::on(self.text()?, self.clock);
        thread::sleep(WARM_UP);
        let held = self.hold()?;
        let looks = sight.end()?;
        self.finished(&load)?;
        Ok(stillness(&looks, &held))
    }

    /// Finds a part of the pane that is full of text once a program has printed enough.
    ///
    /// # Returns
    /// The part, some rows high.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    fn text(&self) -> XResult<RECT> {
        let area = drawn_area(self.session.window)?;
        let scaled = |length: i32| length * scale(self.session.window).cast_signed() / 100;
        let (left, top) = (area.left + scaled(TEXT_LEFT), (area.top + area.bottom) / 2);
        Ok(RECT {
            left,
            top,
            right: left + scaled(TEXT_WIDTH),
            bottom: top + scaled(TEXT_HEIGHT),
        })
    }

    /// Holds a key in the command editor when the shell announces one.
    ///
    /// # Returns
    /// The same figures as elsewhere, or that this build has no command editor.
    ///
    /// # Errors
    /// Returns an error when the window loses the keyboard.
    fn held_in_editor(&self) -> XResult<Vec<Figure>> {
        let place = "in the command editor";
        let announced = wait_for("showing the command editor", EDITOR_WAIT, || {
            let trace = self.session.app.trace("starts.txt");
            trace
                .iter()
                .any(|(_, event)| event == "prompt")
                .then_some(())
        });
        if announced.is_ok() {
            return Ok(self.hold()?.figures(place, KEY));
        }
        let missing = "no shell of this build has the command editor";
        Ok(vec![
            Figure::absent(&gap_in(place), missing),
            Figure::absent(&key_to_frame(&format!("held {place}")), missing),
        ])
    }

    /// Empties the search field and gives the keyboard back to the pane.
    ///
    /// # Errors
    /// Returns an error when Windows does not take the events.
    fn leave_search(&self) -> XResult<()> {
        stroke(&[VK_CONTROL, VK_A])?;
        stroke(&[VK_BACK])?;
        let area = self.session.window.area()?;
        point_at(
            (area.left + area.right) * 2 / 3,
            (area.top + area.bottom) / 2,
        )?;
        click()?;
        self.leave_pointer()
    }

    /// Changes the window's size, first without rest and then in steps with a rest after each.
    ///
    /// # Returns
    /// Whether the edges were ever empty and how often the console was resized.
    ///
    /// # Errors
    /// Returns an error when the window or the program in the pane does not follow or its edges show something else at rest.
    fn resize(&self) -> XResult<Vec<Figure>> {
        let window = self.session.window;
        let load = self.load(QUIET, QUIET_SECONDS)?;
        thread::sleep(MOMENT);
        let mut figures = vec![self.unseen_keys(&load.notes)?];
        let lower = colours(&self.edges(0)?[1..])?;
        let background = *lower.first().ok_or("the window has no edge")?;
        let is_empty = |parts: &[RECT]| mostly_other(parts, background);
        if is_empty(&self.edges(0)?)? {
            return Err("the edges of the pane do not show its background at rest".to_string());
        }
        let from = self.clock.now();
        let (mut step, mut looks, mut empty, mut noticed) = (0, 0, 0, 0);
        let mut set = Vec::new();
        let end = from + RESIZED_SECONDS as f64 * 1000.0;
        while self.clock.now() < end {
            let phase = (step * 6) % 600;
            let grown = phase.min(600 - phase);
            set_size(window, 640 + grown, 420 + grown * 2 / 3)?;
            let area = drawn_area(window)?;
            set.push(format!(
                "frame {}x{}",
                area.right - area.left,
                area.bottom - area.top
            ));
            step += 1;
            if step % STEPS_PER_LOOK == 0 {
                looks += 1;
                empty += usize::from(is_empty(&self.edges(0)?)?);
                noticed += usize::from(is_empty(&self.edges(BESIDE)?[..1])?);
            } else {
                thread::sleep(STEP);
            }
        }
        let to = self.clock.now();
        thread::sleep(MOMENT);
        let trace = self.session.app.trace("frames.txt");
        let drawn: Vec<&String> = trace
            .iter()
            .filter(|(at, event)| *at >= from && event.starts_with("frame "))
            .map(|(_, event)| event)
            .collect();
        let foreign = drawn.iter().filter(|size| !set.contains(size)).count();
        let ended = drawn.last().copied() == set.last();
        let resizes = since(&trace, "resize ", from);
        let during = resizes.iter().filter(|at| **at <= to).count();
        let facts = format!(
            "{empty} of {looks} pictures with an empty edge; {} sizes, {} frames, {foreign} of another size, the last size {}",
            set.len(),
            drawn.len(),
            if ended { "drawn" } else { "NOT drawn" }
        );
        let name = "resize 5 s: no frame with an empty part";
        figures.push(if looks > 0 && noticed == looks {
            Figure::judged(name, facts, empty == 0 && ended)
        } else {
            let blind =
                format!("the empty edge beside the window was seen in {noticed} of {looks}");
            Figure::unmeasured(name, blind)
        });
        figures.push(Figure::judged(
            "resize 5 s: at most 30 console resizes a second",
            format!("{during} in {RESIZED_SECONDS} s"),
            during <= MOST_RESIZES,
        ));
        figures.push(self.settled_sizes(&load)?);
        window.place(MAIN_AREA)?;
        Ok(figures)
    }

    /// Types keys the program in the pane does not show, to prove that a frame after a key is the key's own.
    ///
    /// # Arguments
    /// * `notes` - The program's notes.
    ///
    /// # Returns
    /// How many frames were drawn for keys that change nothing.
    ///
    /// # Errors
    /// Returns an error when a key cannot be sent.
    fn unseen_keys(&self, notes: &Path) -> XResult<Figure> {
        let from = self.clock.now();
        for _ in 0..UNSEEN_TAPS {
            tap(self.session.window, VK_A, &self.clock)?;
            thread::sleep(Duration::from_millis(100));
        }
        thread::sleep(MOMENT);
        let got = since(&self.notes(notes), KEY, from).len();
        let frames = self.times("frame ", from).len();
        let name = "keys that show nothing: no frame";
        Ok(if got == UNSEEN_TAPS {
            Figure::judged(name, format!("{got} keys, {frames} frames"), frames == 0)
        } else {
            Figure::unmeasured(name, format!("{got} of {UNSEEN_TAPS} keys arrived"))
        })
    }

    /// Makes the window larger and smaller with a rest after each size and counts the console resizes.
    ///
    /// # Arguments
    /// * `load` - The program in the pane, which notes its sizes.
    ///
    /// # Returns
    /// The resizes Rustle made for each size, beside the sizes the program was told.
    ///
    /// # Errors
    /// Returns an error when the window cannot change or the program does not end.
    fn settled_sizes(&self, load: &Load) -> XResult<Figure> {
        let mut starts = Vec::new();
        for [width, height] in SETTLED_SIZES {
            starts.push(self.clock.now());
            set_size(self.session.window, width, height)?;
            thread::sleep(MOMENT);
        }
        let told = self.finished(load)?;
        let trace = self.session.app.trace("frames.txt");
        let per_size = |events: &[(f64, String)], event: &str| -> Vec<String> {
            let ends = starts.iter().skip(1).copied().chain([f64::INFINITY]);
            let named = |(start, end): (&f64, f64)| {
                let sizes = events
                    .iter()
                    .filter(|(at, _)| (*start..end).contains(at))
                    .filter_map(|(_, name)| name.strip_prefix(event));
                sizes.collect::<Vec<_>>().join(" and ")
            };
            starts.iter().zip(ends).map(named).collect()
        };
        let made = per_size(&trace, "resize ");
        let one_each = made
            .iter()
            .all(|sizes| !sizes.is_empty() && !sizes.contains(' '));
        Ok(Figure::judged(
            "settled size: one console resize each",
            format!(
                "Rustle made {}; the program was told {}",
                made.join(", "),
                per_size(&told, SIZE).join(", ")
            ),
            one_each,
        ))
    }

    /// Finds the thin strips along the right and lower edges of the pane, where nothing but headers and the lines between blocks is.
    ///
    /// # Arguments
    /// * `shift` - How far to the right to look, to find what is beside the window.
    ///
    /// # Returns
    /// The right strip and the lower one.
    ///
    /// # Errors
    /// Returns an error when the window is gone.
    fn edges(&self, shift: i32) -> XResult<[RECT; 2]> {
        let area = drawn_area(self.session.window)?;
        let scaled = |length: i32| length * scale(self.session.window).cast_signed() / 100;
        Ok([
            RECT {
                left: area.right - INSET - 1 + shift,
                right: area.right - INSET + shift,
                top: area.top + scaled(TITLE),
                bottom: area.bottom - scaled(CORNER),
            },
            RECT {
                left: area.left + scaled(PANE_LEFT) + shift,
                right: area.right - scaled(CORNER) + shift,
                top: area.bottom - INSET - 1,
                bottom: area.bottom - INSET,
            },
        ])
    }
}

/// Tells whether the greater part of a strip shows something else than the pane's background, as a part that was never drawn does.
///
/// # Arguments
/// * `strips` - The strips.
/// * `background` - The background, which headers and lines cover only in places.
///
/// # Returns
/// True for one strip at least.
///
/// # Errors
/// Returns an error when Windows gives no pixels.
fn mostly_other(strips: &[RECT], background: [u8; 4]) -> XResult<bool> {
    let found = colours(strips)?;
    let mut rest = found.as_slice();
    Ok(strips.iter().any(|strip| {
        let count = (strip.right - strip.left) * (strip.bottom - strip.top);
        let (own, others) = rest.split_at(rest.len().min(count.max(0) as usize));
        rest = others;
        own.iter().filter(|colour| **colour != background).count() * 2 > own.len()
    }))
}

/// Judges how long keys took to reach the screen.
///
/// # Arguments
/// * `case` - What was going on.
/// * `sent` - When each key was sent.
/// * `messages` - The place of the message that brought each key, or `None` when keys got lost.
/// * `answer` - The event after which the next frame shows a key.
/// * `trace` - Rustle's frame trace.
/// * `from` - Since when to look, on Rustle's clock.
///
/// # Returns
/// The figure, not measured when keys or their frames are missing.
fn keys(
    case: &str,
    sent: &[f64],
    messages: Option<Vec<usize>>,
    answer: &str,
    trace: &[(f64, String)],
    from: f64,
) -> Figure {
    let name = key_to_frame(case);
    let (arrived, answers) = (since(trace, KEY, from), since(trace, answer, from));
    let frames = since(trace, "frame ", from);
    let shown = next_frames(&answers, &frames).unwrap_or_default();
    let took = |ends: &[f64]| delays(sent, &per_repeat(ends, messages.as_ref()?)?);
    let times = (|| Some((took(&arrived)?, took(&answers)?, took(&shown)?)))();
    let Some(((_, arrival), (_, effect), (middle, late))) = times else {
        let counts = [arrived.len(), answers.len(), shown.len()];
        return Figure::unmeasured(
            &name,
            format!(
                "{} keys sent; arrived, answered, shown: {counts:?}",
                sent.len()
            ),
        );
    };
    let found = format!(
        "{late:.1} ms, median {middle:.1} (95 % arrive within {arrival:.1} and are answered within {effect:.1}); {} keys, {} arrived, {} frames",
        sent.len(),
        arrived.len(),
        frames.len()
    );
    TWO_REFRESHES.judge(&name, late, found)
}

/// Looks for the longest time the text on the screen stood still while a key was held.
///
/// # Arguments
/// * `looks` - The looks at the screen, from before the key on.
/// * `held` - When the key was held.
///
/// # Returns
/// The longest time the same text was seen, not measured when looks are too far apart or nothing moved before the key.
fn stillness(looks: &[Look], held: &Held) -> Figure {
    if !looks.iter().any(|look| look.changed && look.at < held.from) {
        let blind = "no change was seen before the key was held";
        return Figure::unmeasured(STILL, blind.to_string());
    }
    let during = held.from..held.to;
    let looks: Vec<&Look> = looks
        .iter()
        .filter(|look| during.contains(&look.at))
        .collect();
    let (mut since, mut longest, mut own, mut changes) = (held.from, 0.0_f64, 0.0_f64, 0);
    for look in &looks {
        if look.changed {
            since = look.at;
            changes += 1;
        } else {
            longest = longest.max(look.at - since);
            own = own.max(without(since, look.at, &held.pauses));
        }
    }
    let times: Vec<f64> = looks.iter().map(|look| look.at).collect();
    let apart = longest_gap(held.from, held.to, &times, &[]);
    let counts = format!(
        "{changes} changes in {} looks, at most {apart:.1} ms apart",
        looks.len()
    );
    if longest <= LONGEST_GAP && apart > LONGEST_GAP {
        return Figure::unmeasured(STILL, counts);
    }
    held.judge(STILL, longest, own, &counts)
}

/// Names the figure of the longest gap with a key held.
///
/// # Arguments
/// * `place` - Where the key goes.
///
/// # Returns
/// The name.
fn gap_in(place: &str) -> String {
    format!("key held 15 s {place}: no gap over 100 ms")
}

/// Names the figure of the time a key takes.
///
/// # Arguments
/// * `case` - What was going on.
///
/// # Returns
/// The name.
fn key_to_frame(case: &str) -> String {
    format!("key to frame {case}: 95 % within 33 ms")
}

/// Picks when something happened.
///
/// # Arguments
/// * `events` - What happened and when, in order.
/// * `event` - The first words of the wanted events.
/// * `from` - Since when.
///
/// # Returns
/// The moments.
pub fn since(events: &[(f64, String)], event: &str, from: f64) -> Vec<f64> {
    events
        .iter()
        .filter(|(at, name)| *at >= from && name.starts_with(event))
        .map(|(at, _)| *at)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EVERY: f64 = 33.0;
    const FIRST: f64 = 500.0;
    const LAST: f64 = FIRST + 454.0 * EVERY;

    /// Makes a trace in which every key arrives 3 ms after it was sent and a frame follows every 16.5 ms.
    ///
    /// # Arguments
    /// * `still` - Meanwhile the window takes no key and shows no frame, so that Windows joins the repeats.
    ///
    /// # Returns
    /// The hold of 15 s it belongs to.
    fn held_with(still: Pause) -> Held {
        let sent: Vec<f64> = (0..455).map(|key| FIRST + EVERY * f64::from(key)).collect();
        let mut trace: Vec<(f64, String)> = Vec::new();
        for at in &sent {
            let events = [(3.0, KEY), (10.0, "frame"), (26.5, "frame")];
            trace.extend(events.map(|(after, event)| (at + after, format!("{event} "))));
        }
        trace.retain(|(at, _)| !(still.from..still.to).contains(at));
        if still.to > still.from {
            trace.push((still.to, KEY.to_string()));
        }
        trace.sort_by(|one, other| one.0.total_cmp(&other.0));
        Held {
            before: 0.0,
            from: FIRST,
            to: LAST + EVERY,
            sent,
            trace,
            pauses: Vec::new(),
        }
    }

    #[test]
    fn a_screen_that_stands_still_while_a_key_is_held_is_a_miss() {
        let sent: Vec<f64> = (0..400).map(|key| 500.0 + f64::from(key)).collect();
        let arrived = |at: &f64| (at + 0.5, KEY.to_string());
        let steady = Held {
            before: 0.0,
            from: 500.0,
            to: 900.0,
            trace: sent.iter().map(arrived).collect(),
            sent,
            pauses: Vec::new(),
        };
        let judged = |looks: &[(f64, bool)], held: &Held| {
            let looks: Vec<Look> = looks
                .iter()
                .map(|(at, changed)| Look {
                    at: *at,
                    changed: *changed,
                })
                .collect();
            let figure = stillness(&looks, held);
            (figure.found, figure.verdict)
        };
        let moving = [
            (400.0, true),
            (550.0, true),
            (600.0, false),
            (640.0, false),
            (690.0, true),
            (780.0, true),
            (860.0, true),
        ];
        assert_eq!(
            judged(&moving, &steady),
            (
                "90.0 ms, 90.0 without the machine's own pauses; the machine itself never stood still; 400 keys, 400 arrived, 4 changes in 6 looks, at most 90.0 ms apart".to_string(),
                Verdict::Met
            )
        );
        let frozen = [(400.0, true), (550.0, true), (700.0, false), (860.0, false)];
        assert_eq!(
            judged(&frozen, &steady),
            (
                "310.0 ms, 310.0 without the machine's own pauses; the machine itself never stood still; 400 keys, 400 arrived, 1 changes in 3 looks, at most 160.0 ms apart".to_string(),
                Verdict::Missed
            )
        );
        assert_eq!(judged(&[(400.0, false)], &steady).1, Verdict::Unmeasured);
        let blind = [(400.0, true), (550.0, true), (860.0, true)];
        assert_eq!(judged(&blind, &steady).1, Verdict::Unmeasured);
        let mut joined = Held {
            sent: steady.sent.clone(),
            trace: steady.trace.clone(),
            pauses: Vec::new(),
            ..steady
        };
        joined.trace.retain(|(at, _)| !(560.0..850.0).contains(at));
        assert_eq!(
            judged(&frozen, &joined),
            (
                "310.0 ms, 310.0 without the machine's own pauses; the machine itself never stood still; 400 keys, 110 arrived, 1 changes in 3 looks, at most 160.0 ms apart".to_string(),
                Verdict::Missed
            )
        );
        assert_eq!(judged(&moving, &joined).1, Verdict::Unmeasured);
        let stopped = Held {
            pauses: vec![Pause {
                from: 560.0,
                to: 850.0,
            }],
            ..steady
        };
        assert_eq!(
            judged(&frozen, &stopped),
            (
                "310.0 ms, 20.0 without the machine's own pauses; the machine itself stood still once, for 290.0 ms; 400 keys, 400 arrived, 1 changes in 3 looks, at most 160.0 ms apart".to_string(),
                Verdict::Unmeasured
            )
        );
    }

    #[test]
    fn repeats_that_windows_joined_leave_the_figures_of_a_held_key_measured() {
        let verdicts = |held: &Held| -> Vec<Verdict> {
            let figures = held.figures("somewhere", KEY);
            figures.iter().map(|figure| figure.verdict).collect()
        };
        let whole = held_with(Pause { from: 0.0, to: 0.0 });
        assert_eq!(verdicts(&whole), [Verdict::Met, Verdict::Met]);
        let short = held_with(Pause {
            from: 5_800.0,
            to: 5_888.0,
        });
        assert_eq!((short.times(KEY).len(), short.sent.len()), (453, 455));
        assert_eq!(verdicts(&short), [Verdict::Met, Verdict::Met]);
        let long = held_with(Pause {
            from: 5_800.0,
            to: 6_898.0,
        });
        assert_eq!(long.times(KEY).len(), 423);
        assert_eq!(verdicts(&long), [Verdict::Missed, Verdict::Missed]);
    }

    #[test]
    fn a_key_that_gets_lost_while_the_window_draws_leaves_both_figures_not_measured() {
        let mut held = held_with(Pause { from: 0.0, to: 0.0 });
        let lost = held
            .trace
            .iter()
            .rposition(|(_, event)| event.starts_with(KEY));
        held.trace.remove(lost.unwrap() - 300);
        assert_eq!(held.times(KEY).len(), 454);
        for figure in held.figures("somewhere", KEY) {
            assert_eq!(figure.verdict, Verdict::Unmeasured, "{}", figure.found);
        }
    }
}
