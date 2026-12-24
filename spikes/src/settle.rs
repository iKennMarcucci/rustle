use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_millis(50);
const CALM: Duration = Duration::from_millis(10);
const CALM_ANSWERS: u32 = 3;
const SILENCE: Duration = Duration::from_millis(100);
const SILENT_NUDGES: u32 = 6;
const LONGEST: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Nudge,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settling {
    resized: Instant,
    first_answer: Option<Instant>,
    last_answer: Option<Instant>,
    nudged: Option<Instant>,
    calm: u32,
    silent: u32,
}

impl Settling {
    /// Starts when a program was given a new size, which leaves an MSYS2 program stuck now and then.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// What to follow until the program reads its input again.
    pub fn new(now: Instant) -> Self {
        Self {
            resized: now,
            first_answer: None,
            last_answer: None,
            nudged: None,
            calm: 0,
            silent: 0,
        }
    }

    /// Notes that the console host's question for the cursor is about to be answered.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// True when a nudge must go out before the answer, so that whoever asked sees only the final size.
    pub fn answering(&mut self, now: Instant) -> bool {
        if self.nudged.take().is_none() {
            self.calm = self.calm.min(1);
        }
        self.last_answer = Some(now);
        self.silent = 0;
        let nudge = self.first_answer.is_some();
        self.first_answer.get_or_insert(now);
        nudge
    }

    /// Decides what to do once time has passed.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// Whether to nudge the program, or that it reads again or is not one that asks.
    pub fn step(&mut self, now: Instant) -> Step {
        if self.next_step().is_none_or(|due| now < due) {
            return Step::Wait;
        }
        if self.nudged.is_some() {
            self.silent += 1;
        } else {
            self.calm += 1;
        }
        let late = self
            .first_answer
            .is_some_and(|first| now >= first + LONGEST);
        if self.calm >= CALM_ANSWERS || self.silent >= SILENT_NUDGES || late {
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
                .map(|last| (last + CALM).max(self.resized + QUIET)),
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

    /// Tells whether input must still wait.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// False once it waited for the longest time.
    pub fn holds(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.resized) < LONGEST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLISECOND: Duration = Duration::from_millis(1);

    fn resized(start: Instant) -> Settling {
        let mut settling = Settling::new(start);
        assert!(!settling.answering(start + 10 * MILLISECOND));
        assert_eq!(settling.step(start + 49 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + QUIET), Step::Nudge);
        settling
    }

    #[test]
    fn nothing_is_sent_before_the_program_noticed_the_size() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        assert_eq!(settling.step(start + 900 * MILLISECOND), Step::Wait);
        assert!(settling.holds(start + 900 * MILLISECOND));
        assert_eq!(settling.due(false), None);
        assert_eq!(settling.due(true), Some(start + LONGEST));
        assert!(!settling.holds(start + LONGEST));
    }

    #[test]
    fn two_nudges_whose_answers_end_the_questions_settle_it() {
        let start = Instant::now();
        let mut settling = resized(start);
        assert!(settling.answering(start + 51 * MILLISECOND));
        assert_eq!(settling.step(start + 60 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + 61 * MILLISECOND), Step::Nudge);
        assert!(settling.answering(start + 62 * MILLISECOND));
        assert_eq!(settling.step(start + 72 * MILLISECOND), Step::Finished);
    }

    #[test]
    fn a_question_after_an_answer_starts_the_count_again() {
        let start = Instant::now();
        let mut settling = resized(start);
        assert!(settling.answering(start + 51 * MILLISECOND));
        assert_eq!(settling.step(start + 61 * MILLISECOND), Step::Nudge);
        assert!(settling.answering(start + 62 * MILLISECOND));
        assert!(settling.answering(start + 65 * MILLISECOND));
        assert_eq!(settling.step(start + 75 * MILLISECOND), Step::Nudge);
        assert!(settling.answering(start + 76 * MILLISECOND));
        assert_eq!(settling.step(start + 86 * MILLISECOND), Step::Finished);
    }

    #[test]
    fn a_nudge_without_a_question_is_repeated_and_then_given_up() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        settling.answering(start);
        for nudge in 0..SILENT_NUDGES {
            let due = start + QUIET + nudge * SILENCE;
            assert_eq!(settling.due(false), Some(due));
            assert_eq!(settling.step(due), Step::Nudge);
        }
        let end = start + QUIET + SILENT_NUDGES * SILENCE;
        assert_eq!(settling.step(end), Step::Finished);
    }
}
