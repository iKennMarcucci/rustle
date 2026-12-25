#![allow(unsafe_code, unused_imports, dead_code)]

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
            let probe = Probe::open(program, name, &desktop, folder)?;
            probe.complete()?;
            probe.session.close()?;
        }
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
}
