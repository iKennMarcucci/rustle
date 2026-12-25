#![allow(unsafe_code)]

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenThread, THREAD_QUERY_LIMITED_INFORMATION};
use windows::Win32::System::WindowsProgramming::QueryThreadCycleTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VIRTUAL_KEY, VK_A, VK_BACK, VK_C, VK_CONTROL, VK_ESCAPE, VK_G, VK_H, VK_I, VK_RETURN, VK_SPACE,
    VK_T,
};
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use super::blocks::{prompt_after, prompt_count};
use super::desktop::{Desktop, Shown, failed, wait_for};
use super::keyboard::stroke;
use super::live::{App, Profile, Session};
use super::meter::{Clock, set_size, tap};
use super::processes::{cycles, private_memory, processor_time};
use crate::util::{XResult, io_context};

const SHELL: &str = "cmd";
const LIMIT: Duration = Duration::from_secs(60);
const STARTS: usize = 10;
const TAPS: usize = 80;
const REPEATS: usize = 8;
const STEPS: usize = 60;
const POURED: usize = 24;

struct Probe<'a> {
    name: String,
    session: Session<'a>,
    clock: Clock,
    process: u32,
}

/// Prints one figure of one program, for a table made elsewhere.
fn say(name: &str, figure: &str, value: f64) {
    println!("size: {name} {figure} {value:.4}");
}

/// Reads the cycles of the thread that owns a window.
fn window_cycles(window: Shown) -> XResult<u64> {
    let id = unsafe { GetWindowThreadProcessId(window.handle(), None) };
    let thread = unsafe { OpenThread(THREAD_QUERY_LIMITED_INFORMATION, false, id) }
        .map_err(failed("open the window's thread"))?;
    let mut cycles = 0;
    let read = unsafe { QueryThreadCycleTime(thread, &mut cycles) };
    let _ = unsafe { CloseHandle(thread) };
    read.map_err(failed("read the thread's cycles"))?;
    Ok(cycles)
}

/// Compares copies of Rustle in turns.
pub fn check(folder: &Path, rounds: &str, programs: &[&str]) -> XResult<()> {
    let rounds: usize = rounds.parse().map_err(|_| "rounds is no number")?;
    let desktop = Desktop::connect()?;
    for round in 0..rounds {
        for place in 0..programs.len() {
            let program = Path::new(programs[(round + place) % programs.len()]);
            let name = program
                .parent()
                .and_then(Path::file_name)
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            starts(program, &name)?;
            let probe = Probe::open(program, name, &desktop, folder)?;
            probe.rest()?;
            probe.complete()?;
            probe.taps()?;
            probe.lines()?;
            probe.pour("plain")?;
            probe.pour("colour")?;
            probe.resize()?;
            probe.session.close()?;
        }
    }
    Ok(())
}

/// Starts a program some times and notes when the window and the prompt came and what that took.
fn starts(program: &Path, name: &str) -> XResult<()> {
    for _ in 0..STARTS {
        let app = App::start(program, SHELL, Profile::None)?;
        let find = |event: &str| {
            wait_for(event, LIMIT, || {
                app.trace("starts.txt")
                    .into_iter()
                    .find(|(_, found)| found == event)
            })
        };
        let (window, prompt) = (find("window")?.0, find("prompt")?.0);
        thread::sleep(Duration::from_millis(1500));
        let process = app.family()?.first().ok_or("Rustle ended")?.id;
        say(name, "start_window_ms", window);
        say(name, "start_prompt_ms", prompt);
        say(
            name,
            "start_processor_ms",
            processor_time(process)?.as_secs_f64() * 1000.0,
        );
        say(name, "start_mcycles", cycles(process)? as f64 / 1e6);
        say(
            name,
            "start_main_mcycles",
            window_cycles(app.window()?)? as f64 / 1e6,
        );
    }
    Ok(())
}

impl<'a> Probe<'a> {
    /// Opens a program at its first prompt.
    fn open(program: &Path, name: String, desktop: &'a Desktop, folder: &'a Path) -> XResult<Self> {
        let session = Session::open(program, SHELL, desktop, folder)?;
        prompt_after(&session, 0, "the first prompt")?;
        thread::sleep(Duration::from_secs(4));
        let clock = Clock::of(&session.app)?;
        let process = session.app.family()?.first().ok_or("Rustle ended")?.id;
        Ok(Self {
            name,
            session,
            clock,
            process,
        })
    }

    /// Reads both counts of cycles, of the whole program and of the window's thread.
    fn spent(&self) -> XResult<[f64; 2]> {
        Ok([cycles(self.process)?, window_cycles(self.session.window)?]
            .map(|cycles| cycles as f64 / 1e6))
    }

    /// Says what some work took for each of its parts.
    fn cost(&self, figure: &str, before: [f64; 2], parts: usize) -> XResult<()> {
        let after = self.spent()?;
        for (index, whose) in ["all", "main"].iter().enumerate() {
            let used = (after[index] - before[index]) / parts.max(1) as f64;
            say(&self.name, &format!("{figure}_{whose}_mcycles"), used);
        }
        Ok(())
    }

    /// Lists when an event came.
    fn times(&self, event: &str, from: f64) -> Vec<f64> {
        let trace = self.session.app.trace("frames.txt");
        let fits = trace
            .iter()
            .filter(|(at, found)| *at >= from && found.starts_with(event));
        fits.map(|(at, _)| *at).collect()
    }

    /// Notes memory and the cost of doing nothing.
    fn rest(&self) -> XResult<()> {
        let [private, reserved] =
            private_memory(self.process)?.map(|bytes| bytes as f64 / 1_000_000.0);
        say(&self.name, "memory_mb", private);
        say(&self.name, "memory_reserved_mb", reserved);
        let before = self.spent()?;
        thread::sleep(Duration::from_secs(10));
        self.cost("idle_10s", before, 1)
    }

    /// Types one key and says how long its frame took.
    fn key(&self, figure: &str, key: VIRTUAL_KEY) -> XResult<()> {
        let sent = tap(self.session.window, key, &self.clock)?;
        thread::sleep(Duration::from_millis(400));
        let shown = self.times("frame ", sent);
        if let Some(first) = shown.first() {
            say(&self.name, figure, first - sent);
        }
        Ok(())
    }

    /// Types a command whose completions were never read before.
    fn complete(&self) -> XResult<()> {
        let before = self.spent()?;
        self.key("first_letter_ms", VK_G)?;
        self.key("second_letter_ms", VK_I)?;
        self.key("second_letter_ms", VK_T)?;
        self.key("first_completion_ms", VK_SPACE)?;
        self.key("next_completion_ms", VK_C)?;
        self.key("next_completion_ms", VK_H)?;
        self.cost("completion", before, 6)?;
        self.empty()
    }

    /// Empties the editor.
    fn empty(&self) -> XResult<()> {
        stroke(&[VK_ESCAPE])?;
        thread::sleep(Duration::from_millis(200));
        stroke(&[VK_CONTROL, VK_A])?;
        stroke(&[VK_BACK])?;
        thread::sleep(Duration::from_millis(500));
        Ok(())
    }

    /// Types single letters.
    fn taps(&self) -> XResult<()> {
        let from = self.clock.now();
        let before = self.spent()?;
        let mut sent = Vec::new();
        let mut pause = 7;
        for _ in 0..TAPS {
            sent.push(tap(self.session.window, VK_A, &self.clock)?);
            pause = (pause * 73 + 41) % 97;
            thread::sleep(Duration::from_millis(90 + pause));
        }
        thread::sleep(Duration::from_millis(500));
        self.cost("key", before, TAPS)?;
        let frames = self.times("frame ", from);
        for sent in sent {
            if let Some(shown) = frames.iter().find(|shown| **shown >= sent) {
                say(&self.name, "key_ms", shown - sent);
            }
        }
        self.empty()
    }

    /// Shows a text of a thousand lines again and again.
    fn lines(&self) -> XResult<()> {
        let file = self.session.app.root().join("lines.txt");
        let text: String = (0..1000)
            .map(|line| {
                format!("line {line} of a text that is long enough to look like output\r\n")
            })
            .collect();
        fs::write(&file, text).map_err(io_context("write the text"))?;
        let command = format!("type \"{}\"", file.display());
        for _ in 0..REPEATS {
            let from = self.clock.now();
            let before = self.spent()?;
            let prompts = prompt_count(&self.session);
            super::hands::write(&command)?;
            thread::sleep(Duration::from_millis(300));
            stroke(&[VK_RETURN])?;
            prompt_after(&self.session, prompts, "showing the text")?;
            thread::sleep(Duration::from_millis(500));
            let submitted = self.times("submit", from);
            let began = self.times("command", from);
            let prompts = self.session.app.trace("starts.txt");
            let ended = prompts.iter().rev().find(|(_, event)| event == "prompt");
            if let ([submitted, ..], [began, ..], Some((ended, _))) =
                (submitted.as_slice(), began.as_slice(), ended)
            {
                say(&self.name, "block_start_ms", began - submitted);
                say(&self.name, "thousand_lines_ms", ended - submitted);
            }
            self.cost("thousand_lines", before, 1)?;
        }
        Ok(())
    }

    /// Lets a program print many megabytes and waits for its end.
    fn pour(&self, manner: &str) -> XResult<()> {
        let note = self.session.app.root().join(format!("poured-{manner}.txt"));
        let own = std::env::current_exe().map_err(io_context("find this program"))?;
        let prompts = prompt_count(&self.session);
        let before = self.spent()?;
        self.session.enter(&format!(
            "\"{}\" pc pour \"{}\" {manner}",
            own.display(),
            note.display()
        ))?;
        prompt_after(&self.session, prompts, "ending the program that prints")?;
        let took: f64 = fs::read_to_string(&note)
            .map_err(io_context("read what the program noted"))?
            .trim()
            .parse()
            .map_err(|_| "the program noted no time")?;
        say(&self.name, &format!("pour_{manner}_ms"), took);
        thread::sleep(Duration::from_millis(500));
        self.cost(&format!("pour_{manner}"), before, 1)
    }

    /// Changes the size of the window step by step.
    fn resize(&self) -> XResult<()> {
        let from = self.clock.now();
        let before = self.spent()?;
        for step in 0..STEPS {
            let wide = 700 + (step as i32 * 37) % 300;
            set_size(self.session.window, wide, 480 + (step as i32 * 23) % 200)?;
            thread::sleep(Duration::from_millis(70));
        }
        thread::sleep(Duration::from_millis(500));
        let frames = self.times("frame ", from).len();
        say(&self.name, "resize_frames", frames as f64);
        self.cost("resize_frame", before, frames)
    }
}

/// Prints text as fast as the console takes it and notes how long that took.
pub fn pour(note: &Path, manner: &str) -> XResult<()> {
    let mut screen = File::options()
        .write(true)
        .open("CONOUT$")
        .map_err(io_context("open the console"))?;
    let page: String = (0..1000)
        .map(|line| match manner {
            "colour" => format!(
                "\x1b[{}m{line:06}\x1b[0m \x1b[1;3{}mthe quick\x1b[0m brown fox \x1b[4mjumps over\x1b[0m the lazy dog\r\n",
                31 + line % 6,
                line % 7
            ),
            _ => format!("{line:06} the quick brown fox jumps over the lazy dog again and again\r\n"),
        })
        .collect();
    let begun = Instant::now();
    let mut written = 0;
    while written < POURED * 1_000_000 {
        screen
            .write_all(page.as_bytes())
            .map_err(io_context("write to the console"))?;
        written += page.len();
    }
    fs::write(
        note,
        format!("{:.3}", begun.elapsed().as_secs_f64() * 1000.0),
    )
    .map_err(io_context("note the time"))
}
