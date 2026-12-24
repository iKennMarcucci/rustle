use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::RECT;

use super::desktop::capture;
use super::meter::Clock;
use crate::util::XResult;

const PAUSE: Duration = Duration::from_millis(4);

#[derive(Clone, Copy)]
pub struct Look {
    pub at: f64,
    pub changed: bool,
}

pub struct Sight {
    closed: Arc<AtomicBool>,
    eye: JoinHandle<XResult<Vec<Look>>>,
}

impl Sight {
    /// Looks at a part of the screen as often as Windows gives it, on a thread of its own.
    ///
    /// # Arguments
    /// * `area` - The part.
    /// * `clock` - Rustle's clock.
    ///
    /// # Returns
    /// The watch, which lasts until `end`.
    pub fn on(area: RECT, clock: Clock) -> Self {
        let closed = Arc::new(AtomicBool::new(false));
        let ending = Arc::clone(&closed);
        let eye = thread::spawn(move || {
            let mut looks = Vec::new();
            let (_, mut last) = capture(area)?;
            while !ending.load(Ordering::Relaxed) {
                thread::sleep(PAUSE);
                let (_, seen) = capture(area)?;
                looks.push(Look {
                    at: clock.now(),
                    changed: seen != last,
                });
                last = seen;
            }
            Ok(looks)
        });
        Self { closed, eye }
    }

    /// Stops looking.
    ///
    /// # Returns
    /// Every look, in order.
    ///
    /// # Errors
    /// Returns an error when Windows gave no picture.
    pub fn end(self) -> XResult<Vec<Look>> {
        self.closed.store(true, Ordering::Relaxed);
        self.eye
            .join()
            .map_err(|_| "looking at the screen failed")?
    }
}
