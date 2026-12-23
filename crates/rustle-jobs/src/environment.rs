use std::time::SystemTime;

pub trait BaseEnvironment {
    /// Stamps what the variables come from; a copy read before is good only while the stamps stay the same.
    ///
    /// # Returns
    /// One entry per source, `None` for one that does not exist.
    fn stamps(&self) -> Vec<Option<SystemTime>>;

    /// Reads the variables a step or a connection starts from.
    ///
    /// # Returns
    /// The variables, or `None` when they could not be read.
    fn read(&self) -> Option<Vec<(String, String)>>;
}
