use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::locked;

const PAUSE: Duration = Duration::from_millis(60);
const LONGEST_PAUSE: Duration = Duration::from_millis(400);
const PAUSE_PER_DELAY: u32 = 3;
const NUDGE_AGAIN: Duration = Duration::from_millis(250);
const NOBODY_ASKS: Duration = Duration::from_secs(1);
const LONGEST: Duration = Duration::from_secs(3);
const CLEAN_NUDGES: u32 = 2;
const READING: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Wait,
    Nudge,
    Finished,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settling {
    resized: Instant,
    began: Instant,
    nudged: Option<Instant>,
    asked: Option<Instant>,
    questions: u32,
    clean: u32,
    pause: Duration,
}

impl Settling {
    /// Starts when a program was given a new size, which leaves an MSYS2 program stuck now and then.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// What to follow until input may go to the program again.
    pub fn new(now: Instant) -> Self {
        Self {
            resized: now,
            began: now,
            nudged: None,
            asked: None,
            questions: 0,
            clean: 0,
            pause: PAUSE,
        }
    }

    /// Notes that the console host's question for the cursor was answered.
    ///
    /// # Arguments
    /// * `now` - The current time.
    pub fn answered(&mut self, now: Instant) {
        if self.nudged.is_some() && self.questions == 0 {
            let slow = PAUSE_PER_DELAY * now.saturating_duration_since(self.began);
            self.pause = self.pause.max(slow.min(LONGEST_PAUSE));
        }
        self.questions += 1;
        self.asked = Some(now);
    }

    /// Decides what to do once time has passed; a nudge that led to one question and no more is clean.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// Whether to nudge the program, or that it reads again or is not one that asks.
    pub fn step(&mut self, now: Instant) -> Step {
        if now < self.due() {
            return Step::Wait;
        }
        if now >= self.resized + LONGEST {
            return Step::Finished;
        }
        if self.questions == 0 {
            if now >= self.began + NOBODY_ASKS {
                return Step::Finished;
            }
        } else {
            let clean = self.nudged.is_some() && self.questions == 1;
            self.clean = if clean { self.clean + 1 } else { 0 };
            if self.clean == CLEAN_NUDGES {
                return Step::Finished;
            }
            self.began = now;
            self.questions = 0;
        }
        self.nudged = Some(now);
        Step::Nudge
    }

    /// Finds when to look again if no question comes.
    ///
    /// # Returns
    /// The time.
    pub fn due(&self) -> Instant {
        let silence = self.nudged.unwrap_or(self.began) + NUDGE_AGAIN;
        let next = match self.asked {
            Some(asked) if self.questions > 0 => asked + self.pause,
            _ => silence.min(self.began + NOBODY_ASKS),
        };
        next.min(self.resized + LONGEST)
    }
}

#[derive(Debug, Default)]
pub struct Unread(Mutex<Option<Instant>>);

impl Unread {
    /// Notes that input goes to the console, where the program still has to read it.
    ///
    /// # Arguments
    /// * `now` - The current time.
    pub fn sent(&self, now: Instant) {
        *locked(&self.0) = Some(now + READING);
    }

    /// Notes that input is kept back until a new size settles.
    ///
    /// # Arguments
    /// * `now` - The current time.
    pub fn kept(&self, now: Instant) {
        *locked(&self.0) = Some(now + LONGEST);
    }

    /// Tells whether an MSYS2 program may have input left, which some versions throw away when a new size comes.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// True until the program had the time to read.
    pub fn any(&self, now: Instant) -> bool {
        locked(&self.0).is_some_and(|until| now < until)
    }
}

/// Tells whether bytes hold the answer to a cursor question, such as `ESC[12;40R`.
///
/// # Arguments
/// * `bytes` - The bytes on their way to the host.
///
/// # Returns
/// True for an answer, alone or among others.
pub fn answers_cursor(bytes: &[u8]) -> bool {
    bytes.split(|byte| *byte == b'\x1b').skip(1).any(|part| {
        part.strip_prefix(b"[")
            .and_then(|part| part.strip_suffix(b"R"))
            .is_some_and(|place| {
                place.contains(&b';')
                    && place
                        .iter()
                        .all(|byte| byte.is_ascii_digit() || *byte == b';')
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MILLISECOND: Duration = Duration::from_millis(1);

    fn nudged(start: Instant) -> Settling {
        let mut settling = Settling::new(start);
        settling.answered(start);
        assert_eq!(settling.step(start + 59 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + PAUSE), Step::Nudge);
        settling
    }

    #[test]
    fn a_program_that_never_asks_is_nudged_and_gets_its_input_after_a_second() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        for nudge in 1..4 {
            assert_eq!(settling.due(), start + nudge * NUDGE_AGAIN);
            assert_eq!(settling.step(start + nudge * NUDGE_AGAIN), Step::Nudge);
        }
        assert_eq!(settling.step(start + 999 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + NOBODY_ASKS), Step::Finished);
    }

    #[test]
    fn a_program_that_missed_the_new_size_asks_after_a_nudge() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        let mut now = start + NUDGE_AGAIN;
        for _ in 0..CLEAN_NUDGES {
            assert_eq!(settling.step(now), Step::Nudge);
            settling.answered(now);
            now += LONGEST_PAUSE;
        }
        assert_eq!(settling.step(now), Step::Finished);
    }

    #[test]
    fn two_nudges_with_one_question_each_settle_it() {
        let start = Instant::now();
        let mut settling = nudged(start);
        settling.answered(start + 61 * MILLISECOND);
        assert_eq!(settling.step(start + 121 * MILLISECOND), Step::Nudge);
        settling.answered(start + 122 * MILLISECOND);
        assert_eq!(settling.step(start + 181 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + 182 * MILLISECOND), Step::Finished);
    }

    #[test]
    fn a_second_question_means_that_the_size_between_was_seen() {
        let start = Instant::now();
        let mut settling = nudged(start);
        settling.answered(start + 61 * MILLISECOND);
        assert_eq!(settling.step(start + 121 * MILLISECOND), Step::Nudge);
        settling.answered(start + 122 * MILLISECOND);
        settling.answered(start + 138 * MILLISECOND);
        let mut now = start + 198 * MILLISECOND;
        for _ in 0..CLEAN_NUDGES {
            assert_eq!(settling.step(now), Step::Nudge);
            settling.answered(now);
            now += PAUSE;
        }
        assert_eq!(settling.step(now), Step::Finished);
    }

    #[test]
    fn a_slow_answer_to_a_nudge_makes_the_pauses_longer() {
        let start = Instant::now();
        let mut settling = nudged(start);
        let answer = start + PAUSE + 100 * MILLISECOND;
        settling.answered(answer);
        assert_eq!(settling.step(answer + 299 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(answer + 300 * MILLISECOND), Step::Nudge);
    }

    #[test]
    fn a_nudge_without_a_question_is_repeated_and_then_given_up() {
        let start = Instant::now();
        let mut settling = nudged(start);
        let first = start + PAUSE;
        for nudge in 1..4 {
            assert_eq!(settling.due(), first + nudge * NUDGE_AGAIN);
            assert_eq!(settling.step(first + nudge * NUDGE_AGAIN), Step::Nudge);
        }
        assert_eq!(settling.step(first + NOBODY_ASKS), Step::Finished);
    }

    #[test]
    fn nudges_never_come_closer_than_a_pause() {
        for delay in [0, 1, 20, 200] {
            let start = Instant::now();
            let mut settling = Settling::new(start);
            let mut question = Some(start);
            let mut nudges = Vec::new();
            for step in 0..5_000 {
                let now = start + step * MILLISECOND;
                if step % 97 == 0 {
                    settling = Settling::new(now);
                }
                if question.take_if(|due| *due <= now).is_some() {
                    settling.answered(now);
                }
                if settling.step(now) == Step::Nudge {
                    nudges.push(now);
                    question = Some(now + delay * MILLISECOND);
                }
            }
            assert!(!nudges.is_empty());
            assert!(nudges.windows(2).all(|pair| pair[1] - pair[0] >= PAUSE));
        }
    }

    #[test]
    fn endless_questions_hold_the_input_for_three_seconds_at_most() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        for step in 0..300 {
            let now = start + step * 10 * MILLISECOND;
            settling.answered(now);
            assert_eq!(settling.step(now), Step::Wait);
        }
        assert_eq!(settling.step(start + LONGEST), Step::Finished);
    }

    #[test]
    fn input_counts_as_unread_while_it_waits_and_a_moment_after_it_was_written() {
        let start = Instant::now();
        let unread = Unread::default();
        assert!(!unread.any(start));
        unread.kept(start);
        assert!(unread.any(start) && unread.any(start + 2 * READING));
        let written = start + 180 * MILLISECOND;
        unread.sent(written);
        assert!(unread.any(written + 99 * MILLISECOND));
        assert!(!unread.any(written + READING));
    }

    #[test]
    fn only_cursor_reports_count_as_answers() {
        assert!(answers_cursor(b"\x1b[12;40R"));
        assert!(answers_cursor(b"\x1b[?1;2c\x1b[1;1R"));
        for other in [&b"R"[..], b"[1;1R", b"\x1b[R", b"\x1b[1;1H", b"\x1b[1;2R x"] {
            assert!(!answers_cursor(other), "{other:?}");
        }
    }
}
