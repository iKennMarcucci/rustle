use std::fmt::Write;
use std::iter;

const LATE: f64 = 0.95;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Met,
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

/// Measures the least time something can have taken when some starts share an end, as repeats that Windows joined.
///
/// # Arguments
/// * `starts` - When it started, in milliseconds.
/// * `ends` - When it ended, in the same order and not more often.
///
/// # Returns
/// The middle time and the one that 95 of 100 do not pass, or `None` without an end or with too many.
pub fn least_delays(starts: &[f64], ends: &[f64]) -> Option<(f64, f64)> {
    let first = *ends.first()?;
    let shared = starts.len().checked_sub(ends.len())?;
    let earliest: Vec<f64> = iter::repeat_n(first, shared)
        .chain(ends.iter().copied())
        .collect();
    delays(starts, &earliest)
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
    fn joined_repeats_took_at_least_as_long_as_the_earliest_end_they_can_have() {
        let sent = [0.0, 30.0, 60.0, 90.0];
        assert_eq!(delays(&sent, &[80.0, 110.0, 140.0]), None);
        let least = least_delays(&sent, &[80.0, 110.0, 140.0]);
        assert_eq!(least, delays(&sent, &[80.0, 80.0, 110.0, 140.0]));
        assert_eq!(least, Some((50.0, 80.0)));
        let ends = [10.0, 40.0, 70.0, 100.0];
        assert_eq!(least_delays(&sent, &ends), delays(&sent, &ends));
        assert_eq!(least_delays(&sent[..2], &ends), None);
        assert_eq!(least_delays(&sent, &[]), None);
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
}
