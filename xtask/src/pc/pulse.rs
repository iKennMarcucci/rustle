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
        unsafe { Sleep(1) };
        let now = clock.now();
        if now - last > LATE {
            pauses.push(Pause {
                from: last + TICK,
                to: now,
            });
        }
        last = now;
    }
    Ok(pauses)
}

#[cfg(test)]
mod tests {
    use std::os::windows::io::AsRawHandle;
    use std::time::{Duration, SystemTime};

    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{ResumeThread, SuspendThread};

    use super::*;
    use crate::pc::figures::without;

    #[test]
    fn a_thread_that_is_not_served_is_a_pause_of_the_machine() {
        let clock = Clock(SystemTime::now());
        let pulse = Pulse::beside(clock);
        thread::sleep(Duration::from_millis(100));
        let own = HANDLE(pulse.beats[0].as_raw_handle());
        let from = clock.now();
        assert_eq!(unsafe { SuspendThread(own) }, 0);
        thread::sleep(Duration::from_millis(200));
        let to = clock.now();
        assert_eq!(unsafe { ResumeThread(own) }, 1);
        thread::sleep(Duration::from_millis(100));
        let pauses = pulse.end().unwrap();
        assert!(without(from, to, &pauses) <= TICK, "{pauses:?}");
        assert!(pauses.is_sorted_by(|one, next| one.to < next.from));
    }
}
