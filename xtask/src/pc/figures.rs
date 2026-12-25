use std::fmt::Write;
use std::iter;
use std::time::Duration;

use super::runner::on_a_runner;

pub const REPEAT: Duration = Duration::from_millis(33);
const LATE: f64 = 0.95;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Met,
    Allowed,
    Missed,
    Unmeasured,
    Absent,
    Untargeted,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Figure {
    pub name: String,
    pub found: String,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pause {
    pub from: f64,
    pub to: f64,
}

#[derive(Clone, Copy)]
pub struct Limit {
    pub target: f64,
    pub runner: f64,
}

impl Limit {
    /// Judges a figure by the target, and one that only misses it on a runner by the wider limit.
    ///
    /// # Arguments
    /// * `name` - What it measures, with the target.
    /// * `value` - The value to judge.
    /// * `found` - What was found.
    ///
    /// # Returns
    /// The figure.
    pub fn judge(self, name: &str, value: f64, found: String) -> Figure {
        if value > self.target && value <= self.runner && on_a_runner() {
            return Figure::allowed(name, format!("{found}, up to {} on a runner", self.runner));
        }
        Figure::judged(name, found, value <= self.target)
    }
}

impl Figure {
    /// Judges a figure that has a target.
    ///
    /// # Arguments
    /// * `name` - What it measures, with the target.
    /// * `found` - What was found.
    /// * `met` - Whether that meets the target.
    ///
    /// # Returns
    /// The figure.
    pub fn judged(name: &str, found: String, met: bool) -> Self {
        let verdict = if met { Verdict::Met } else { Verdict::Missed };
        Self::new(name, found, verdict)
    }

    /// Reports a figure that misses its target only as far as a machine without a graphics card needs.
    ///
    /// # Arguments
    /// * `name` - What it measures, with the target.
    /// * `found` - What was found.
    ///
    /// # Returns
    /// The figure, which does not count as a failure.
    pub fn allowed(name: &str, found: String) -> Self {
        Self::new(name, found, Verdict::Allowed)
    }

    /// Reports a figure without a target of its own.
    ///
    /// # Arguments
    /// * `name` - What it measures.
    /// * `found` - What was found.
    ///
    /// # Returns
    /// The figure.
    pub fn plain(name: &str, found: String) -> Self {
        Self::new(name, found, Verdict::Untargeted)
    }

    /// Reports a figure that could not be taken.
    ///
    /// # Arguments
    /// * `name` - What it measures, with the target.
    /// * `reason` - Why not.
    ///
    /// # Returns
    /// The figure.
    pub fn unmeasured(name: &str, reason: String) -> Self {
        Self::new(name, reason, Verdict::Unmeasured)
    }

    /// Reports a figure of something this build does not have.
    ///
    /// # Arguments
    /// * `name` - What it would measure, with the target.
    /// * `missing` - What is not there.
    ///
    /// # Returns
    /// The figure, which counts as not measured and not as a failure.
    pub fn absent(name: &str, missing: &str) -> Self {
        Self::new(name, missing.to_string(), Verdict::Absent)
    }

    /// Puts a figure together.
    ///
    /// # Arguments
    /// * `name` - What it measures.
    /// * `found` - What was found.
    /// * `verdict` - What it says about the target.
    ///
    /// # Returns
    /// The figure.
    fn new(name: &str, found: String, verdict: Verdict) -> Self {
        Self {
            name: name.to_string(),
            found,
            verdict,
        }
    }

    /// Writes what was found with its verdict.
    ///
    /// # Returns
    /// The text.
    pub fn text(&self) -> String {
        let found = &self.found;
        match self.verdict {
            Verdict::Met => format!("{found} [met]"),
            Verdict::Allowed => format!("{found} [not met, allowed on this machine]"),
            Verdict::Missed => format!("{found} [not met]"),
            Verdict::Unmeasured | Verdict::Absent => format!("[not measured] {found}"),
            Verdict::Untargeted => found.clone(),
        }
    }
}

/// Puts the figures of several runs side by side, as a Markdown table.
///
/// # Arguments
/// * `runs` - Each run's title and figures, all in the same order.
///
/// # Returns
/// The table, with one row per figure.
pub fn table(runs: &[(String, Vec<Figure>)]) -> String {
    let mut text = String::from("| Figure |");
    for (title, _) in runs {
        let _ = write!(text, " {title} |");
    }
    text.push_str("\n|---|");
    text.push_str(&"---|".repeat(runs.len()));
    let rows = runs.first().map(|(_, figures)| figures.as_slice());
    for (row, figure) in rows.unwrap_or_default().iter().enumerate() {
        let _ = write!(text, "\n| {} |", figure.name);
        for (_, figures) in runs {
            let found = figures.get(row).map(Figure::text).unwrap_or_default();
            let _ = write!(text, " {found} |");
        }
    }
    text
}

/// Joins the pauses that overlap.
///
/// # Arguments
/// * `pauses` - The pauses, in any order.
///
/// # Returns
/// Pauses apart from each other, in order.
pub fn merged(mut pauses: Vec<Pause>) -> Vec<Pause> {
    pauses.sort_by(|one, other| one.from.total_cmp(&other.from));
    let mut joined: Vec<Pause> = Vec::new();
    for pause in pauses {
        match joined.last_mut() {
            Some(last) if pause.from <= last.to => last.to = last.to.max(pause.to),
            _ => joined.push(pause),
        }
    }
    joined
}

/// Measures the time between two moments without the pauses in it.
///
/// # Arguments
/// * `from` - The first moment, in milliseconds.
/// * `to` - The second.
/// * `pauses` - The pauses, apart from each other.
///
/// # Returns
/// The milliseconds left.
pub fn without(from: f64, to: f64, pauses: &[Pause]) -> f64 {
    let within = |pause: &Pause| (pause.to.min(to) - pause.from.max(from)).max(0.0);
    to - from - pauses.iter().map(within).sum::<f64>()
}

/// Finds the longest time without a frame.
///
/// # Arguments
/// * `from` - When the watch began, in milliseconds.
/// * `to` - When it ended.
/// * `frames` - When each frame was presented, in order.
/// * `pauses` - Times that do not count.
///
/// # Returns
/// The gap in milliseconds, counting the ones at both ends.
pub fn longest_gap(from: f64, to: f64, frames: &[f64], pauses: &[Pause]) -> f64 {
    let within = frames.iter().copied().filter(|at| (from..to).contains(at));
    let ends: Vec<f64> = within.chain([to]).collect();
    let starts = [from].into_iter().chain(ends.iter().copied());
    ends.iter()
        .zip(starts)
        .map(|(end, start)| without(start, *end, pauses))
        .fold(0.0, f64::max)
}

/// Finds the frame that shows each key.
///
/// # Arguments
/// * `answered` - When each key had its effect, in milliseconds.
/// * `frames` - When each frame was presented, in order.
///
/// # Returns
/// The first frame after each, or `None` unless all are followed by one.
pub fn next_frames(answered: &[f64], frames: &[f64]) -> Option<Vec<f64>> {
    let next = |at: &f64| frames.get(frames.partition_point(|frame| frame <= at));
    answered.iter().map(|at| next(at).copied()).collect()
}

/// Measures how long something took each time.
///
/// # Arguments
/// * `starts` - When it started, in milliseconds.
/// * `ends` - When it ended, in the same order.
///
/// # Returns
/// The middle time and the one that 95 of 100 do not pass, or `None` unless every start has its end.
pub fn delays(starts: &[f64], ends: &[f64]) -> Option<(f64, f64)> {
    if starts.is_empty() || starts.len() != ends.len() {
        return None;
    }
    let mut delays: Vec<f64> = starts
        .iter()
        .zip(ends)
        .map(|(start, end)| end - start)
        .collect();
    delays.sort_by(f64::total_cmp);
    Some(middle_and_late(&delays))
}

/// Finds the message that brought each repeat of a held key, as Windows joins the repeats a window leaves waiting.
///
/// # Arguments
/// * `sent` - When each repeat was sent, in milliseconds.
/// * `arrived` - When each message arrived, in order.
/// * `frames` - When each frame was presented, in order.
///
/// # Returns
/// The place of the latest message each can have come with, or `None` when no standstill explains the missing ones.
pub fn messages(sent: &[f64], arrived: &[f64], frames: &[f64]) -> Option<Vec<usize>> {
    let starts = sent.first().into_iter().chain(arrived);
    let joinable: Vec<usize> = starts
        .zip(arrived)
        .map(|(from, to)| {
            let waited = sent.iter().filter(|at| (from..=to).contains(at)).count();
            let still = longest_gap(*from, *to, frames, &[]) / (REPEAT.as_secs_f64() * 1000.0);
            waited.saturating_sub(1).min(still as usize)
        })
        .collect();
    let mut missing = sent.len().checked_sub(arrived.len())?;
    let mut later: usize = joinable.iter().sum();
    if missing > later {
        return None;
    }
    let mut messages = Vec::new();
    for (message, joinable) in joinable.iter().enumerate() {
        later -= joinable;
        let joined = missing.saturating_sub(later);
        missing -= joined;
        messages.extend(iter::repeat_n(message, joined + 1));
    }
    let mut pairs = sent.iter().zip(per_repeat(arrived, &messages)?);
    pairs
        .all(|(sent, arrived)| *sent <= arrived)
        .then_some(messages)
}

/// Gives each repeat of a held key what its message has.
///
/// # Arguments
/// * `values` - What each message has, in order.
/// * `messages` - The place of each repeat's message.
///
/// # Returns
/// The value of each repeat, or `None` unless every message has one.
pub fn per_repeat(values: &[f64], messages: &[usize]) -> Option<Vec<f64>> {
    let count = messages.last().map_or(0, |last| last + 1);
    let of = |message: &usize| values.get(*message).copied();
    let found = messages.iter().map(of).collect();
    if values.len() == count { found } else { None }
}

/// Picks the middle value and the one that 95 of 100 do not pass.
///
/// # Arguments
/// * `sorted` - The values in order of size, at least one.
///
/// # Returns
/// Both.
fn middle_and_late(sorted: &[f64]) -> (f64, f64) {
    let last = sorted.len().saturating_sub(1);
    let at = |place: usize| sorted.get(place.min(last)).copied().unwrap_or_default();
    let late = (sorted.len() as f64 * LATE).ceil() as usize;
    (at(sorted.len() / 2), at(late.saturating_sub(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_counts_at_both_ends_and_a_window_without_frames_is_one_gap() {
        let gap = |frames: &[f64]| longest_gap(100.0, 200.0, frames, &[]);
        assert_eq!(gap(&[]), 100.0);
        assert_eq!(gap(&[90.0, 110.0, 150.0, 210.0]), 50.0);
        assert_eq!(gap(&[160.0, 170.0]), 60.0);
        assert_eq!(gap(&[120.0, 190.0]), 70.0);
    }

    #[test]
    fn repeats_that_waited_while_the_window_stood_still_came_with_one_message() {
        let sent = [0.0, 33.0, 66.0, 99.0, 132.0, 165.0];
        let every = [2.0, 35.0, 68.0, 101.0, 134.0, 167.0];
        assert_eq!(messages(&sent, &every, &[]), Some(vec![0, 1, 2, 3, 4, 5]));
        let joined = [2.0, 101.0, 134.0, 167.0];
        let brought = messages(&sent, &joined, &[20.0, 100.0, 120.0]).unwrap();
        assert_eq!(brought, [0, 1, 1, 1, 2, 3]);
        assert_eq!(
            per_repeat(&joined, &brought),
            Some(vec![2.0, 101.0, 101.0, 101.0, 134.0, 167.0])
        );
        assert_eq!(per_repeat(&joined[..3], &brought), None);
        assert_eq!(per_repeat(&every, &brought), None);
        assert_eq!(messages(&[], &[], &[]), Some(Vec::new()));
    }

    #[test]
    fn a_repeat_takes_the_latest_message_it_can_have_come_with() {
        let sent = [0.0, 33.0, 66.0, 99.0, 132.0, 165.0, 198.0];
        let arrived = [2.0, 70.0, 71.0, 134.0, 167.0, 200.0];
        assert_eq!(
            messages(&sent, &arrived, &[]),
            Some(vec![0, 1, 2, 3, 3, 4, 5])
        );
    }

    #[test]
    fn a_missing_repeat_that_no_standstill_explains_got_lost() {
        let sent = [0.0, 33.0, 66.0, 99.0, 132.0];
        let frames = [10.0, 27.0, 43.0, 60.0, 77.0, 93.0, 110.0, 127.0];
        let without = |lost: usize| -> Vec<f64> {
            let kept = sent.iter().enumerate().filter(|(place, _)| *place != lost);
            kept.map(|(_, at)| at + 2.0).collect()
        };
        assert_eq!(messages(&sent, &without(2), &frames), None);
        assert_eq!(messages(&sent, &without(4), &[]), None);
        assert_eq!(messages(&sent, &[2.0, 90.0, 91.0, 101.0], &[]), None);
        assert_eq!(messages(&sent, &[], &[]), None);
        assert_eq!(messages(&sent[..1], &[1.0, 2.0], &[]), None);
    }

    #[test]
    fn a_gap_does_not_count_the_time_the_machine_itself_stood_still() {
        let pause = |from, to| Pause { from, to };
        let pauses = merged(vec![
            pause(400.0, 520.0),
            pause(150.0, 170.0),
            pause(500.0, 530.0),
        ]);
        assert_eq!(pauses, [pause(150.0, 170.0), pause(400.0, 530.0)]);
        let frames = [140.0, 380.0, 540.0];
        assert_eq!(longest_gap(100.0, 600.0, &frames, &[]), 240.0);
        assert_eq!(longest_gap(100.0, 600.0, &frames, &pauses), 220.0);
        assert_eq!(without(380.0, 540.0, &pauses), 30.0);
        assert_eq!(without(160.0, 165.0, &pauses), 0.0);
        assert_eq!(without(200.0, 300.0, &pauses), 100.0);
    }

    #[test]
    fn a_key_waits_for_the_first_frame_after_it_arrived() {
        let frames = [5.0, 12.0, 30.0];
        assert_eq!(next_frames(&[6.0, 11.0], &frames), Some(vec![12.0, 12.0]));
        assert_eq!(next_frames(&[6.0, 12.0], &frames), Some(vec![12.0, 30.0]));
        assert_eq!(next_frames(&[6.0, 30.0], &frames), None);
    }

    #[test]
    fn a_delay_needs_an_end_for_every_start() {
        assert_eq!(delays(&[1.0, 10.0], &[12.0, 12.0]), Some((11.0, 11.0)));
        assert_eq!(delays(&[1.0, 10.0], &[12.0]), None);
        assert_eq!(delays(&[], &[]), None);
    }

    #[test]
    fn five_of_a_hundred_values_may_pass_the_late_one() {
        let values: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(middle_and_late(&values), (51.0, 95.0));
        assert_eq!(middle_and_late(&[7.0]), (7.0, 7.0));
    }

    #[test]
    fn the_table_has_a_column_per_run_and_says_what_was_not_measured() {
        let run = |title: &str, met| {
            let figures = vec![
                Figure::judged("idle", "5 ms".to_string(), met),
                Figure::unmeasured("editor", "no editor".to_string()),
                Figure::plain("frames", "3".to_string()),
            ];
            (title.to_string(), figures)
        };
        assert_eq!(
            table(&[run("plain 1", false), run("patched 1", true)]),
            concat!(
                "| Figure | plain 1 | patched 1 |\n",
                "|---|---|---|\n",
                "| idle | 5 ms [not met] | 5 ms [met] |\n",
                "| editor | [not measured] no editor | [not measured] no editor |\n",
                "| frames | 3 | 3 |",
            )
        );
    }

    #[test]
    fn a_figure_over_its_target_passes_on_a_runner_alone_and_only_up_to_the_limit() {
        let limit = Limit {
            target: 1.3,
            runner: 2.0,
        };
        let verdict = |value: f64| limit.judge("name", value, String::new()).verdict;
        let between = if on_a_runner() {
            Verdict::Allowed
        } else {
            Verdict::Missed
        };
        assert_eq!(verdict(1.3), Verdict::Met);
        assert_eq!(verdict(1.9), between);
        assert_eq!(verdict(2.1), Verdict::Missed);
    }
}
