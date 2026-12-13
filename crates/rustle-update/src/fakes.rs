use std::sync::Mutex;

use crate::memory::UpdateMemory;
use crate::ports::{FeedReply, MemoryRepo, ReleaseFeed};
use crate::problem::Problem;

pub struct FakeFeed {
    reply: Mutex<Result<FeedReply, Problem>>,
    asked: Mutex<Vec<Option<String>>>,
}

impl FakeFeed {
    /// Makes a feed that always answers the same.
    ///
    /// # Arguments
    /// * `reply` - The answer.
    ///
    /// # Returns
    /// The feed.
    pub fn new(reply: Result<FeedReply, Problem>) -> Self {
        Self {
            reply: Mutex::new(reply),
            asked: Mutex::new(Vec::new()),
        }
    }

    /// Changes the answer.
    ///
    /// # Arguments
    /// * `reply` - The new answer.
    pub fn answer(&self, reply: Result<FeedReply, Problem>) {
        if let Ok(mut current) = self.reply.lock() {
            *current = reply;
        }
    }

    /// Lists the tag sent with each request so far.
    ///
    /// # Returns
    /// One entry per request, oldest first.
    pub fn asked(&self) -> Vec<Option<String>> {
        self.asked
            .lock()
            .map(|asked| asked.clone())
            .unwrap_or_default()
    }
}

impl ReleaseFeed for FakeFeed {
    fn fetch(&self, etag: Option<&str>) -> Result<FeedReply, Problem> {
        if let Ok(mut asked) = self.asked.lock() {
            asked.push(etag.map(str::to_string));
        }
        self.reply
            .lock()
            .map(|reply| reply.clone())
            .unwrap_or(Err(Problem::FeedUnreadable))
    }
}

#[derive(Default)]
pub struct FakeMemory {
    saved: Mutex<UpdateMemory>,
    failure: Mutex<Option<String>>,
}

impl FakeMemory {
    /// Makes a store that already holds a memory.
    ///
    /// # Arguments
    /// * `memory` - What it holds.
    ///
    /// # Returns
    /// The store.
    pub fn holding(memory: UpdateMemory) -> Self {
        Self {
            saved: Mutex::new(memory),
            failure: Mutex::new(None),
        }
    }

    /// Makes every later save fail, or work again.
    ///
    /// # Arguments
    /// * `failure` - The error text, or `None` to save normally.
    pub fn fail_with(&self, failure: Option<String>) {
        if let Ok(mut current) = self.failure.lock() {
            *current = failure;
        }
    }
}

impl MemoryRepo for FakeMemory {
    fn load(&self) -> UpdateMemory {
        self.saved
            .lock()
            .map(|saved| saved.clone())
            .unwrap_or_default()
    }

    fn save(&self, memory: &UpdateMemory) -> Result<(), String> {
        if let Some(failure) = self.failure.lock().ok().and_then(|failure| failure.clone()) {
            return Err(failure);
        }
        if let Ok(mut saved) = self.saved.lock() {
            *saved = memory.clone();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fake_memory_keeps_what_was_saved_unless_told_to_fail() {
        let store = FakeMemory::default();
        let memory = UpdateMemory {
            last_check: Some(9),
            ..UpdateMemory::default()
        };
        assert_eq!(store.save(&memory), Ok(()));
        assert_eq!(store.load(), memory);
        store.fail_with(Some("disk full".into()));
        assert_eq!(
            store.save(&UpdateMemory::default()),
            Err("disk full".to_string())
        );
        assert_eq!(store.load(), memory);
    }
}
