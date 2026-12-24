mod guard;

use std::path::Path;

use crate::util::XResult;

const USAGE: &str = "usage: xtask pc guard <record | compare> <file>";

/// Runs one of the suites of the Windows test PC.
///
/// # Arguments
/// * `args` - The suite and its arguments.
///
/// # Errors
/// Returns an error for an unknown suite or when the suite fails.
pub fn run(args: &[String]) -> XResult<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["guard", "record", file] => guard::record(Path::new(file)),
        ["guard", "compare", file] => guard::compare(Path::new(file)),
        _ => Err(USAGE.to_string()),
    }
}
