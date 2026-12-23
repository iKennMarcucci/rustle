use crate::log;

pub struct Report {
    passed: usize,
    failed: usize,
}

impl Report {
    /// Opens the results of one check.
    ///
    /// # Arguments
    /// * `title` - What is checked, and with which host.
    ///
    /// # Returns
    /// The report, with nothing recorded.
    pub fn new(title: &str) -> Self {
        log::line(&format!("== {title}"));
        Self {
            passed: 0,
            failed: 0,
        }
    }

    /// Records one condition.
    ///
    /// # Arguments
    /// * `what` - The condition.
    /// * `holds` - Whether it was met.
    /// * `detail` - The numbers behind it.
    pub fn check(&mut self, what: &str, holds: bool, detail: &str) {
        let word = if holds {
            self.passed += 1;
            "PASS"
        } else {
            self.failed += 1;
            "FAIL"
        };
        log::line(&format!("{word}  {what}: {detail}"));
    }

    /// Records a measurement that is not a condition.
    ///
    /// # Arguments
    /// * `what` - What was measured.
    /// * `detail` - The numbers.
    pub fn note(&self, what: &str, detail: &str) {
        log::line(&format!("note  {what}: {detail}"));
    }

    /// Closes the results.
    ///
    /// # Returns
    /// The process exit code: 0 when every condition was met.
    pub fn finish(self) -> i32 {
        log::line(&format!(
            "== {} passed, {} failed",
            self.passed, self.failed
        ));
        i32::from(self.failed > 0)
    }
}
