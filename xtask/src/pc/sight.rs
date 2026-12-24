use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use windows::Win32::Foundation::RECT;

use super::meter::{Clock, colours};
use crate::util::XResult;

const PAUSE: Duration = Duration::from_millis(4);

pub struct Sight {
    closed: Arc<AtomicBool>,
    eye: JoinHandle<XResult<Vec<f64>>>,
}

impl Sight {
    /// Looks at a part of the screen each time Windows puts its windows together, on a thread of its own.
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
            let mut changes = Vec::new();
            let mut last = colours(&[area])?;
            while !ending.load(Ordering::Relaxed) {
                thread::sleep(PAUSE);
                let now = colours(&[area])?;
                if now != last {
                    changes.push(clock.now());
                    last = now;
                }
            }
            Ok(changes)
        });
        Self { closed, eye }
    }

    /// Stops looking.
    ///
    /// # Returns
    /// When the picture was seen to have changed, in order.
    ///
    /// # Errors
    /// Returns an error when Windows gave no picture.
    pub fn end(self) -> XResult<Vec<f64>> {
        self.closed.store(true, Ordering::Relaxed);
        self.eye
            .join()
            .map_err(|_| "looking at the screen failed")?
    }
}
