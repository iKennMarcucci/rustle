#![allow(unsafe_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};

use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadAffinityMask, SetThreadPriority, Sleep,
    THREAD_PRIORITY_TIME_CRITICAL,
};

use super::desktop::failed;
use super::figures::{Pause, merged};
use super::meter::Clock;
use crate::util::XResult;

const TICK: f64 = 15.625;
const LATE: f64 = 2.0 * TICK;

pub static LEVEL: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(2);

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
        let level = LEVEL.load(Ordering::Relaxed);
        let beats = (0..processors)
            .map(Some)
            .chain([None])
            .filter(|_| level > 0)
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

/// Sleeps until the next tick of Windows' clock again and again, which slows nobody down, and notes when it was woken late.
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
        let fast = LEVEL.load(Ordering::Relaxed) == 1;
        let (late, moment) = if fast { (25.0, 5.0) } else { (LATE, TICK) };
        if fast {
            thread::sleep(std::time::Duration::from_millis(5));
        } else {
            unsafe { Sleep(1) };
        }
        let now = clock.now();
        if now - last > late {
            pauses.push(Pause {
                from: last + moment,
                to: now,
            });
        }
        last = now;
    }
    Ok(pauses)
}
