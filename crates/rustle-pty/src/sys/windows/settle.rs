use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::locked;

const PAUSE: Duration = Duration::from_millis(60);
const LONGEST_PAUSE: Duration = Duration::from_millis(400);
const PAUSE_PER_DELAY: u32 = 3;
const NUDGE_AGAIN: Duration = Duration::from_millis(250);
const NOBODY_ASKS: Duration = Duration::from_millis(500);
pub const LONGEST: Duration = Duration::from_secs(3);
const CLEAN_NUDGES: u32 = 2;
const QUIET: Duration = Duration::from_millis(100);
const NOBODY_ANSWERS: Duration = Duration::from_secs(1);
const SIGNALS: [u8; 3] = [0x03, 0x1a, 0x1c];
pub const FLUSH: Duration = Duration::from_millis(300);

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
pub struct Unread(Mutex<Input>);

#[derive(Debug, Default)]
struct Input {
    sent: Option<Instant>,
    answered: Option<Instant>,
    slowest: Duration,
}

impl Unread {
    /// Notes that input goes to the console, where the program still has to read it.
    ///
    /// # Arguments
    /// * `at` - When it goes, at the latest.
    pub fn sent(&self, at: Instant) {
        *locked(&self.0) = Input {
            sent: Some(at),
            ..Input::default()
        };
    }

    /// Notes output, which a program that reads keys gives for each of them.
    ///
    /// # Arguments
    /// * `now` - The current time.
    pub fn answered(&self, now: Instant) {
        let mut input = locked(&self.0);
        if let Some(before) = input.answered.or(input.sent) {
            input.slowest = input.slowest.max(now.saturating_duration_since(before));
            input.answered = Some(now);
        }
    }

    /// Notes that the program said it has read everything.
    pub fn all_read(&self) {
        *locked(&self.0) = Input::default();
    }

    /// Tells whether an MSYS2 program may have input left, which some versions throw away when a new size comes.
    ///
    /// # Arguments
    /// * `now` - The current time.
    ///
    /// # Returns
    /// True until it answered and went quiet, or said nothing for a second.
    pub fn any(&self, now: Instant) -> bool {
        let input = locked(&self.0);
        let pause = (input.slowest * PAUSE_PER_DELAY).clamp(QUIET, LONGEST_PAUSE);
        input.sent.is_some_and(|sent| match input.answered {
            Some(last) => now < (last.max(sent) + pause).min(sent + LONGEST),
            None => now < sent + NOBODY_ANSWERS,
        })
    }
}

/// Tells whether bytes are input that a program would miss, which reports to the console host are not.
///
/// # Arguments
/// * `bytes` - One piece of input.
///
/// # Returns
/// False for the focus, `ESC[I` and `ESC[O`, and for answers to cursor questions alone.
pub fn needs_reading(bytes: &[u8]) -> bool {
    let answers = bytes.strip_prefix(b"\x1b").is_some_and(|rest| {
        let mut parts = rest.split(|byte| *byte == b'\x1b');
        parts.all(is_cursor_place)
    });
    !answers && !matches!(bytes, b"" | b"\x1b[I" | b"\x1b[O")
}

/// Tells whether bytes hold the answer to a cursor question, such as `ESC[12;40R`.
///
/// # Arguments
/// * `bytes` - The bytes on their way to the host.
///
/// # Returns
/// True for an answer, alone or among others.
pub fn answers_cursor(bytes: &[u8]) -> bool {
    let mut parts = bytes.split(|byte| *byte == b'\x1b').skip(1);
    parts.any(is_cursor_place)
}

/// Tells whether a sequence says where the cursor is.
///
/// # Arguments
/// * `sequence` - The sequence without its Escape.
///
/// # Returns
/// True for text such as `[12;40R`.
fn is_cursor_place(sequence: &[u8]) -> bool {
    let place = sequence
        .strip_prefix(b"[")
        .and_then(|rest| rest.strip_suffix(b"R"));
    place.is_some_and(|place| {
        let known = |byte: &u8| byte.is_ascii_digit() || *byte == b';';
        place.contains(&b';') && place.iter().all(known)
    })
}

/// Finds the input that an MSYS2 program loses if it comes together with the signal key before it.
///
/// # Arguments
/// * `input` - The input.
///
/// # Returns
/// Where it begins, right behind the first key that interrupts, suspends or quits; `None` without one.
pub fn behind_signal(input: &[u8]) -> Option<usize> {
    let at = input.iter().position(|byte| SIGNALS.contains(byte))?;
    Some(at + 1)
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
    fn a_program_that_never_asks_is_nudged_and_gets_its_input_after_half_a_second() {
        let start = Instant::now();
        let mut settling = Settling::new(start);
        assert_eq!(settling.due(), start + NUDGE_AGAIN);
        assert_eq!(settling.step(start + NUDGE_AGAIN), Step::Nudge);
        assert_eq!(settling.step(start + 499 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(start + 500 * MILLISECOND), Step::Finished);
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
        assert_eq!(settling.due(), first + NUDGE_AGAIN);
        assert_eq!(settling.step(first + NUDGE_AGAIN), Step::Nudge);
        assert_eq!(settling.step(first + 499 * MILLISECOND), Step::Wait);
        assert_eq!(settling.step(first + 500 * MILLISECOND), Step::Finished);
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
    fn input_counts_as_unread_until_the_program_answered_and_went_quiet() {
        let start = Instant::now();
        let at = |milliseconds: u32| start + milliseconds * MILLISECOND;
        let unread = Unread::default();
        unread.answered(start);
        assert!(!unread.any(start));
        unread.sent(at(3_000));
        unread.answered(at(20));
        assert!(unread.any(at(20)) && unread.any(at(2_999)));
        unread.sent(at(180));
        assert!(unread.any(at(180)) && unread.any(at(1_179)));
        assert!(!unread.any(at(1_180)));
        unread.answered(at(190));
        assert!(unread.any(at(289)) && !unread.any(at(290)));
        unread.sent(at(400));
        unread.all_read();
        assert!(!unread.any(at(400)));
    }

    #[test]
    fn a_program_that_reads_slowly_gets_longer_pauses_but_three_seconds_at_most() {
        let start = Instant::now();
        let at = |milliseconds: u32| start + milliseconds * MILLISECOND;
        let unread = Unread::default();
        unread.sent(start);
        unread.answered(at(60));
        assert!(unread.any(at(239)) && !unread.any(at(240)));
        for answer in 1..=14 {
            unread.answered(at(200 * answer));
        }
        assert!(unread.any(at(2_999)) && !unread.any(at(3_000)));
        unread.sent(at(5_000));
        unread.answered(at(5_010));
        assert!(!unread.any(at(5_110)));
    }

    #[test]
    fn reports_of_the_focus_and_the_cursor_are_no_input_to_wait_for() {
        for report in [
            &b""[..],
            b"\x1b[I",
            b"\x1b[O",
            b"\x1b[12;40R",
            b"\x1b[1;1R\x1b[2;1R",
        ] {
            assert!(!needs_reading(report), "{report:?}");
        }
        for input in [
            &b"I"[..],
            b"\x1b",
            b"\x1b[A",
            b"\x1bOA",
            b"\x1b[Ils\r",
            b"\x1b[1;1Rls\r",
            b"\x1b[?1;2c\x1b[1;1R",
        ] {
            assert!(needs_reading(input), "{input:?}");
        }
    }

    #[test]
    fn what_a_signal_key_takes_along_begins_right_behind_it() {
        assert_eq!(behind_signal(b"ls\r"), None);
        assert_eq!(behind_signal(b"\x03"), Some(1));
        assert_eq!(behind_signal(b"ab\x1als\x03"), Some(3));
        assert_eq!(behind_signal(b"\x1c\x03"), Some(1));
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
