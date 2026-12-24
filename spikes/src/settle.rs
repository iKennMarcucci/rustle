use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(50);
const PAUSE: Duration = Duration::from_millis(5);
const PAIR: Duration = Duration::from_millis(20);
const SILENCE: Duration = Duration::from_millis(100);
const SILENT_NUDGES: u32 = 6;
const LONGEST: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Nudge,
    Finished,
}

#[derive(Debug, Clone)]
pub struct Settling {
    resized: Instant,
    first_answer: Option<Instant>,
    last_answer: Option<Instant>,
    nudged: Option<Instant>,
    nudge_answer: Option<Instant>,
    silent: u32,
}

impl Settling {
    /// Starts to watch how an MSYS2 program takes a new size.
    ///
    /// # Arguments
    /// * `now` - When the size changed.
    ///
    /// # Returns
    /// The state, which lasts until a step says that it is finished.
    pub fn new(now: Instant) -> Self {
        Self {
            resized: now,
            first_answer: None,
            last_answer: None,
            nudged: None,
            nudge_answer: None,
            silent: 0,
        }
    }

    /// Notes that a cursor question of the console host was answered.
    ///
    /// # Arguments
    /// * `now` - When the answer was written.
    ///
    /// # Returns
    /// True when the program surely reads again: two nudges were noticed sooner than its helper thread can.
    pub fn answered(&mut self, now: Instant) -> bool {
        self.first_answer.get_or_insert(now);
        self.last_answer = Some(now);
        self.silent = 0;
        let before = match self.nudged.take() {
            Some(_) => self.nudge_answer.replace(now),
            None => None,
        };
        before.is_some_and(|before| now.saturating_duration_since(before) < PAIR)
    }

    /// Decides what to do now.
    ///
    /// # Arguments
    /// * `now` - The time.
    ///
    /// # Returns
    /// The step; a nudge counts as sent.
    pub fn step(&mut self, now: Instant) -> Step {
        if self.next_step().is_none_or(|due| now < due) {
            return Step::Wait;
        }
        self.silent += u32::from(self.nudged.is_some());
        let late = self
            .first_answer
            .is_some_and(|first| now >= first + LONGEST);
        if self.silent >= SILENT_NUDGES || late {
            return Step::Finished;
        }
        self.nudged = Some(now);
        Step::Nudge
    }

    /// Finds when to act next.
    ///
    /// # Returns
    /// The time, or `None` as long as no question was answered.
    fn next_step(&self) -> Option<Instant> {
        match self.nudged {
            Some(at) => Some(at + SILENCE),
            None => self
                .last_answer
                .map(|last| (last + PAUSE).max(self.resized + QUIET)),
        }
    }

    /// Finds when to look again if nothing else happens.
    ///
    /// # Arguments
    /// * `input` - Whether input waits.
    ///
    /// # Returns
    /// The time, or `None` when only an answer can change anything.
    pub fn due(&self, input: bool) -> Option<Instant> {
        let release = input.then_some(self.resized + LONGEST);
        self.next_step().into_iter().chain(release).min()
    }

    /// Tells whether input still waits.
    ///
    /// # Arguments
    /// * `now` - The time.
    ///
    /// # Returns
    /// False once the longest wait since the resize is over.
    pub fn holds(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.resized) < LONGEST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLISECOND: Duration = Duration::from_millis(1);

    #[test]
    fn nothing_is_sent_before_the_program_noticed_the_size() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        assert_eq!(settling.step(start + 900 * MILLISECOND), Step::Wait);
        assert!(settling.holds(start + 900 * MILLISECOND));
        assert_eq!(settling.due(false), None);
        assert_eq!(settling.due(true), Some(start + LONGEST));
        assert!(!settling.holds(start + 1_000 * MILLISECOND));
    }

    #[test]
    fn two_quick_answers_to_nudges_settle_it() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        assert!(!settling.answered(start + 10 * MILLISECOND));
        assert_eq!(settling.step(start + 49 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + 50 * MILLISECOND), Step::Nudge);
        assert!(!settling.answered(start + 52 * MILLISECOND));
        assert_eq!(settling.step(start + 56 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + 57 * MILLISECOND), Step::Nudge);
        assert!(settling.answered(start + 67 * MILLISECOND));
    }

    #[test]
    fn answers_as_far_apart_as_those_of_the_helper_thread_do_not_settle_it() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        settling.answered(start);
        assert_eq!(settling.step(start + 50 * MILLISECOND), Step::Nudge);
        assert!(!settling.answered(start + 60 * MILLISECOND));
        assert_eq!(settling.step(start + 65 * MILLISECOND), Step::Nudge);
        assert!(!settling.answered(start + 91 * MILLISECOND));
    }

    #[test]
    fn a_nudge_without_a_question_is_repeated_and_then_given_up() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        settling.answered(start);
        for nudge in 0..SILENT_NUDGES {
            let due = start + QUIET + nudge * SILENCE;
            assert_eq!(settling.due(false), Some(due));
            assert_eq!(settling.step(due), Step::Nudge);
        }
        let end = start + QUIET + SILENT_NUDGES * SILENCE;
        assert_eq!(settling.step(end), Step::Finished);
    }
}
