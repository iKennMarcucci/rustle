use std::ops::DerefMut;
use std::sync::Arc;
use std::time::{Duration, Instant};

use alacritty_terminal::sync::FairMutex;

use crate::terminal::Terminal;

const WAITED: Duration = Duration::from_millis(2);

#[derive(Clone)]
pub struct SharedTerminal(Arc<FairMutex<Terminal>>);

impl SharedTerminal {
    /// Wraps a terminal for use by the PTY reader thread and the UI.
    ///
    /// # Arguments
    /// * `terminal` - The terminal to share.
    ///
    /// # Returns
    /// A cloneable handle.
    pub fn new(terminal: Terminal) -> Self {
        Self(Arc::new(FairMutex::new(terminal)))
    }

    /// Locks the terminal; waiters are served in arrival order so neither side starves.
    ///
    /// # Returns
    /// A guard giving mutable access.
    pub fn lock(&self) -> impl DerefMut<Target = Terminal> + '_ {
        self.0.lock()
    }
}

pub struct OutputFeed {
    terminal: SharedTerminal,
    began: Instant,
    ended: Instant,
}

impl OutputFeed {
    /// Prepares the reader thread's side of a terminal.
    ///
    /// # Arguments
    /// * `terminal` - The terminal that shows the output.
    ///
    /// # Returns
    /// The feed, for one PTY.
    pub fn new(terminal: SharedTerminal) -> Self {
        let now = Instant::now();
        Self {
            terminal,
            began: now,
            ended: now,
        }
    }

    /// Feeds bytes just read, knowing that they may have waited in the pipe while the last ones were handled.
    ///
    /// # Arguments
    /// * `bytes` - Bytes read from the PTY.
    ///
    /// # Returns
    /// What the program or its console host must be answered at once.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        let now = Instant::now();
        let arrived = if now.duration_since(self.ended) < WAITED {
            self.began
        } else {
            now
        };
        self.began = now;
        let mut terminal = self.terminal.lock();
        terminal.feed_since(bytes, arrived);
        let replies = terminal.take_replies();
        drop(terminal);
        self.ended = Instant::now();
        replies
    }
}
