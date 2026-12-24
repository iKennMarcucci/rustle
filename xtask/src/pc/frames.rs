use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use rustle_core::i18n::Text;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_A, VK_BACK, VK_CONTROL, VK_RETURN};

use super::awake;
use super::desktop::{Desktop, click, point_at, wait_for};
use super::figures::{Figure, Verdict, delays, longest_gap, next_frames, table};
use super::hands::scale;
use super::keyboard::stroke;
use super::live::{Session, label};
use super::load::{DONE, KEY, LOUD, QUIET, READY, SIZE};
use super::measure;
use super::meter::{Clock, Effort, colours, drawn_area, hold, set_size, tap};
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
const TWO_REFRESHES: f64 = 33.3;
const STEP: Duration = Duration::from_millis(12);
const STEPS_PER_LOOK: i32 = 5;
const SETTLED_SIZES: i32 = 10;
const RESIZED_SECONDS: usize = 5;
const MOST_RESIZES: usize = 30 * RESIZED_SECONDS + 1;
const MAIN_AREA: [i32; 4] = [10, 10, 1000, 700];
const PANE_LEFT: i32 = 320;
const TITLE: i32 = 60;
const CORNER: i32 = 24;
const INSET: i32 = 3;
const BESIDE: i32 = 20;

struct Bench<'a> {
    session: Session<'a>,
    clock: Clock,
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
    let desktop = Desktop::connect()?;
    let programs: Vec<(String, &Path)> = programs
        .iter()
        .map(|program| (name_of(Path::new(program)), Path::new(program)))
        .collect();
    let mut runs = Vec::new();
    for round in 1..=ROUNDS {
        for (name, program) in &programs {
            let title = format!("{name} {round}");
            println!("frames: {title}");
            if round == 1 {
                measure::start(program)?;
                measure::memory(program)?;
            }
            let figures = measure_all(program, &desktop, folder, &title)?;
            for figure in &figures {
                println!("frames: {title}: {}: {}", figure.name, figure.text());
            }
            runs.push((title, figures));
        }
    }
    let table = table(&runs);
    println!("{table}");
    write_step_summary("Rustle's frames", &table)?;
    for (name, program) in &programs {
        println!("frames: {name}: waking up");
        awake::check(program, &folder.join(name))?;
    }
    let missing = runs
        .iter()
        .flat_map(|(_, figures)| figures)
        .filter(|figure| figure.verdict == Verdict::Unmeasured)
        .count();
    if missing == 0 {
        Ok(())
    } else {
        Err(format!("{missing} figures were not measured"))
    }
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
    bench.session.press(label(Text::Search))?;
    figures.extend(bench.held("in the search field", KEY)?);
    bench.leave_search()?;
    figures.extend(bench.resize()?);
    let trace = bench.session.app.root().join("frames.txt");
    fs::copy(trace, folder.join(format!("{title}.txt"))).map_err(io_context("keep the trace"))?;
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
        let family = session.app.family()?;
        let own = family.first().ok_or("Rustle ended")?;
        let clock = Clock::of(own.id)?;
        let bench = Self { session, clock };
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
    /// The file with its notes.
    ///
    /// # Errors
    /// Returns an error when it does not start.
    fn load(&self, manner: &str, seconds: u64) -> XResult<PathBuf> {
        let notes = self.session.app.root().join(format!("{manner}.txt"));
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
        })?;
        Ok(notes)
    }

    /// Reads what the program in the pane noted.
    ///
    /// # Arguments
    /// * `file` - Its notes.
    ///
    /// # Returns
    /// Each note with its moment on Rustle's clock.
    fn notes(&self, file: &Path) -> Vec<(f64, String)> {
        let text = fs::read_to_string(file).unwrap_or_default();
        text.lines()
            .filter_map(|line| {
                let (time, note) = line.split_once(' ')?;
                Some((self.clock.at(time.parse().ok()?), note.to_string()))
            })
            .collect()
    }

    /// Waits until the program in the pane ends.
    ///
    /// # Arguments
    /// * `file` - Its notes.
    ///
    /// # Returns
    /// All it noted.
    ///
    /// # Errors
    /// Returns an error when it does not end.
    fn finished(&self, file: &Path) -> XResult<Vec<(f64, String)>> {
        wait_for("ending the program in the pane", LIMIT, || {
            let notes = self.notes(file);
            let ended = notes.iter().any(|(_, note)| note.starts_with(DONE));
            ended.then_some(notes)
        })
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
    /// Returns an error when a key cannot be sent.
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
            self.keys("from rest", &sent, KEY, from)
        };
        stroke(&[VK_RETURN])?;
        Ok(figure)
    }

    /// Judges how long keys took to reach the screen.
    ///
    /// # Arguments
    /// * `case` - What was going on.
    /// * `sent` - When each key was sent.
    /// * `answer` - The event after which the next frame shows a key.
    /// * `from` - Since when to look, on Rustle's clock.
    ///
    /// # Returns
    /// The figure, not measured unless every key was answered.
    fn keys(&self, case: &str, sent: &[f64], answer: &str, from: f64) -> Figure {
        let name = key_to_frame(case);
        let (arrived, answers) = (self.times(KEY, from), self.times(answer, from));
        let frames = self.times("frame ", from);
        let shown = next_frames(&answers, &frames).unwrap_or_default();
        let times = (|| {
            Some((
                delays(sent, &arrived)?,
                delays(sent, &answers)?,
                delays(sent, &shown)?,
            ))
        })();
        let Some(((_, arrival), (_, effect), (middle, late))) = times else {
            let counts = [arrived.len(), answers.len(), shown.len()];
            let text = format!(
                "{} keys sent; arrived, answered, shown: {counts:?}",
                sent.len()
            );
            return Figure::unmeasured(&name, text);
        };
        Figure::judged(
            &name,
            format!(
                "{late:.1} ms, median {middle:.1} (95 % arrive within {arrival:.1} and are answered within {effect:.1}); {} keys, {} frames",
                sent.len(),
                frames.len()
            ),
            late <= TWO_REFRESHES,
        )
    }

    /// Holds a key for 15 s and looks for the longest time without a frame.
    ///
    /// # Arguments
    /// * `place` - Where the key goes.
    /// * `answer` - The event after which the next frame shows a key.
    ///
    /// # Returns
    /// The gap and how long the keys took, not measured unless enough keys were sent and all arrived.
    ///
    /// # Errors
    /// Returns an error when the window loses the keyboard.
    fn held(&self, place: &str, answer: &str) -> XResult<Vec<Figure>> {
        let before = self.clock.now();
        thread::sleep(MOMENT);
        let from = self.clock.now();
        let sent = hold(self.session.window, VK_A, HELD, &self.clock)?;
        let to = self.clock.now();
        thread::sleep(WARM_UP);
        let name = gap_in(place);
        let arrived = self.times(KEY, before).len();
        let frames = self.times("frame ", before);
        let gap = if sent.len() < FEWEST_KEYS || arrived != sent.len() {
            Figure::unmeasured(
                &name,
                format!("{} keys sent, {arrived} arrived", sent.len()),
            )
        } else {
            let gap = longest_gap(from, to, &frames);
            let shown = frames.iter().filter(|at| (from..to).contains(at)).count();
            let text = format!("{gap:.1} ms; {} keys, {shown} frames", sent.len());
            Figure::judged(&name, text, gap <= LONGEST_GAP)
        };
        Ok(vec![
            gap,
            self.keys(&format!("held {place}"), &sent, answer, before),
        ])
    }

    /// Holds a key while the program in the pane prints without rest.
    ///
    /// # Returns
    /// The longest gap, the time to a frame and the time until the program got each key.
    ///
    /// # Errors
    /// Returns an error when the program does not run or the window loses the keyboard.
    fn held_with_output(&self) -> XResult<Vec<Figure>> {
        let notes = self.load(LOUD, LOUD_SECONDS)?;
        thread::sleep(WARM_UP);
        let from = self.clock.now();
        let mut figures = self.held("with output", "title")?;
        let reached = self.times(KEY, from);
        let notes = self.finished(&notes)?;
        let got = since(&notes, KEY, from);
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
            return self.held(place, KEY);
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
    /// Returns an error when the window or the program in the pane does not follow.
    fn resize(&self) -> XResult<Vec<Figure>> {
        let window = self.session.window;
        let notes = self.load(QUIET, QUIET_SECONDS)?;
        thread::sleep(MOMENT);
        let mut figures = vec![self.unseen_keys(&notes)?];
        let filled = colours(&self.edges(0)?[..1])?;
        let filled = *filled.first().ok_or("the window has no edge")?;
        let is_empty = |parts: &[RECT]| -> XResult<bool> {
            Ok(colours(parts)?.iter().any(|colour| *colour != filled))
        };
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
        figures.push(self.settled_sizes(&notes)?);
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

    /// Gives the window several sizes with a rest after each and counts the console resizes.
    ///
    /// # Arguments
    /// * `notes` - The notes of the program in the pane.
    ///
    /// # Returns
    /// The resizes Rustle made for each size, beside those the program saw.
    ///
    /// # Errors
    /// Returns an error when the window cannot change or the program does not end.
    fn settled_sizes(&self, notes: &Path) -> XResult<Figure> {
        let mut starts = Vec::new();
        for step in 0..SETTLED_SIZES {
            starts.push(self.clock.now());
            set_size(self.session.window, 660 + step * 34, 440 + step * 24)?;
            thread::sleep(MOMENT);
        }
        let made = self.times("resize ", starts.first().copied().unwrap_or_default());
        let seen = self.finished(notes)?;
        let seen = since(&seen, SIZE, starts.first().copied().unwrap_or_default());
        let per_size = |events: &[f64]| -> Vec<usize> {
            let ends = starts.iter().skip(1).copied().chain([f64::INFINITY]);
            starts
                .iter()
                .zip(ends)
                .map(|(start, end)| {
                    events
                        .iter()
                        .filter(|at| (*start..end).contains(at))
                        .count()
                })
                .collect()
        };
        let (made, seen) = (per_size(&made), per_size(&seen));
        Ok(Figure::judged(
            "settled size: one console resize each",
            format!("{made:?} for {SETTLED_SIZES} sizes; the program saw {seen:?}"),
            made.iter().all(|count| *count == 1),
        ))
    }

    /// Finds the thin strips along the right and lower edges of the pane, where there is never text.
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
fn since(events: &[(f64, String)], event: &str, from: f64) -> Vec<f64> {
    events
        .iter()
        .filter(|(at, name)| *at >= from && name.starts_with(event))
        .map(|(at, _)| *at)
        .collect()
}
