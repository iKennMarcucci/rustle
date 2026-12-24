pub const OFFICIAL_BUILD: bool = is_marked(option_env!("RUSTLE_OFFICIAL_BUILD"));
pub const TEST_COPY: bool = is_marked(option_env!("RUSTLE_TEST_COPY"));
pub const TEST_COPY_NAME: &str = "Rustle Test";

/// Tells whether the build was started with a mark.
///
/// # Arguments
/// * `mark` - The value of the mark's variable at build time.
///
/// # Returns
/// True for `1` alone.
const fn is_marked(mark: Option<&str>) -> bool {
    match mark {
        Some(mark) => matches!(mark.as_bytes(), b"1"),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_one_marks_a_build() {
        assert!(is_marked(Some("1")));
        for mark in [None, Some(""), Some("0"), Some("true")] {
            assert!(!is_marked(mark), "{mark:?}");
        }
    }
}
