pub const LAUNCH_DELAY_SECS: u64 = 10;
pub const TICK_SECS: u64 = 60 * 60;
pub const LAUNCH_GAP_SECS: u64 = 60 * 60;
pub const RUNNING_GAP_SECS: u64 = 24 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moment {
    Launch,
    Tick,
}

/// Tells whether an automatic check should run now.
///
/// # Arguments
/// * `now` - The time, in seconds since the Unix epoch.
/// * `last_check` - When the last successful check ended, if one ever did.
/// * `failed` - Whether the last automatic check of this run failed.
/// * `moment` - Whether Rustle has just started or has been running.
///
/// # Returns
/// True when no check ever succeeded, the last one failed, the clock went back, or the last success is over an hour old at launch or a day old while running.
pub fn due(now: u64, last_check: Option<u64>, failed: bool, moment: Moment) -> bool {
    let gap = match moment {
        Moment::Launch => LAUNCH_GAP_SECS,
        Moment::Tick => RUNNING_GAP_SECS,
    };
    match last_check {
        None => true,
        Some(_) if failed => true,
        Some(last) if last > now => true,
        Some(last) => now - last >= gap,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000;

    #[test]
    fn a_launch_checks_after_an_hour_and_a_running_app_after_a_day() {
        let ago = |seconds: u64| Some(NOW - seconds);
        assert!(due(NOW, None, false, Moment::Launch));
        assert!(due(NOW, None, false, Moment::Tick));
        assert!(!due(NOW, ago(59 * 60), false, Moment::Launch));
        assert!(due(NOW, ago(60 * 60), false, Moment::Launch));
        assert!(due(NOW, ago(61 * 60), false, Moment::Launch));
        assert!(!due(NOW, ago(61 * 60), false, Moment::Tick));
        assert!(!due(NOW, ago(23 * 60 * 60), false, Moment::Tick));
        assert!(due(NOW, ago(24 * 60 * 60), false, Moment::Tick));
        assert!(due(NOW, ago(25 * 60 * 60), false, Moment::Tick));
    }

    #[test]
    fn a_failed_check_or_a_clock_set_back_makes_the_next_one_due() {
        assert!(due(NOW, Some(NOW - 60), true, Moment::Tick));
        assert!(due(NOW, Some(NOW + 600), false, Moment::Tick));
        assert!(due(NOW, Some(NOW + 600), false, Moment::Launch));
        assert!(!due(NOW, Some(NOW), false, Moment::Launch));
    }
}
