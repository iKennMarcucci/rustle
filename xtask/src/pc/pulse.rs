#![allow(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, THREAD_PRIORITY_TIME_CRITICAL,
};

use super::desktop::failed;
use super::figures::{Pause, merged};
use super::meter::Clock;
use crate::util::XResult;

const BEAT: Duration = Duration::from_millis(5);
const LATE: f64 = 25.0;

pub struct Pulse {
    closed: Arc<AtomicBool>,
    beats: Vec<JoinHandle<XResult<Vec<Pause>>>>,
}

impl Pulse {
    /// Watches the machine beside Rustle: a thread on each processor, ahead of all programs, and one like any other.
    ///
    /// # Arguments
    /// * `clock` - Rustle's clock.
    ///
    /// # Returns
    /// The watch, which lasts until `end`.
    pub fn beside(clock: Clock) -> Self {
        let closed = Arc::new(AtomicBool::new(false));
        let processors = thread::available_parallelism().map_or(1, usize::from);
        let beats = (0..processors)
            .map(Some)
            .chain([None])
            .map(|processor| {
                let ending = Arc::clone(&closed);
                thread::spawn(move || beat(processor, clock, &ending))
            })
            .collect();
        Self { closed, beats }
    }

    /// Stops watching.
    ///
    /// # Returns
    /// When the machine did not serve a thread that only asked for a moment, in order and without overlaps.
    ///
    /// # Errors
    /// Returns an error when Windows did not keep a thread on its processor.
    pub fn end(self) -> XResult<Vec<Pause>> {
        self.closed.store(true, Ordering::Relaxed);
        let mut pauses = Vec::new();
        for beat in self.beats {
            pauses.extend(beat.join().map_err(|_| "watching the machine failed")??);
        }
        Ok(merged(pauses))
    }
}

/// Sleeps a moment again and again and notes when it was woken late.
///
/// # Arguments
/// * `processor` - The processor to stay on ahead of all programs, or none to be served like any program.
/// * `clock` - Rustle's clock.
/// * `ending` - Says when to stop.
///
/// # Returns
/// The pauses.
///
/// # Errors
/// Returns the Windows error.
fn beat(processor: Option<usize>, clock: Clock, ending: &AtomicBool) -> XResult<Vec<Pause>> {
    if let Some(processor) = processor {
        unsafe {
            let own = GetCurrentThread();
            if SetThreadAffinityMask(own, 1 << processor) == 0 {
                return Err(format!("could not stay on processor {processor}"));
            }
            SetThreadPriority(own, THREAD_PRIORITY_TIME_CRITICAL)
                .map_err(failed("go ahead of all programs"))?;
        }
    }
    let mut pauses = Vec::new();
    let mut last = clock.now();
    while !ending.load(Ordering::Relaxed) {
        thread::sleep(BEAT);
        let now = clock.now();
        if now - last > LATE {
            pauses.push(Pause {
                from: last,
                to: now,
            });
        }
        last = now;
    }
    Ok(pauses)
}
