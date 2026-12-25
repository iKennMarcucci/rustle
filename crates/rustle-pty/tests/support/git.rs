use std::path::PathBuf;

const FOLDER_VARIABLE: &str = "RUSTLE_TEST_GIT";

/// Finds the Git for Windows to test with: the one a variable names, or the installed one.
pub fn folder() -> PathBuf {
    let programs = || PathBuf::from(std::env::var_os("ProgramFiles").unwrap_or_default());
    std::env::var_os(FOLDER_VARIABLE).map_or_else(|| programs().join("Git"), PathBuf::from)
}
