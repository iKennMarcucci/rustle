mod app;
mod desktop;
mod guard;
mod measure;
mod no_display;
mod panes;
mod pictures;
mod png;
mod processes;
mod shells;

use std::path::Path;

use crate::util::XResult;

const USAGE: &str = "usage: xtask pc <suite>, where the suite is one of
  guard record <file>              notes the state of the places no test may change
  guard compare <file>             checks that they are as noted
  window <rustle.exe> <folder>     opens the window, uses its buttons and closes it
  start <rustle.exe>               measures how long the window takes
  idle <rustle.exe>                measures the processor time of a quiet session
  memory <rustle.exe>              measures the memory of a quiet session
  shells <rustle.exe> <folder>     types a command in every shell and closes them
  no-display <rustle.exe>          starts where no window can be shown and reads the message
  panes <rustle.exe> <folder>      uses vim, less, the wheel and the clipboard in Git Bash
  pictures <rustle.exe> <folder>   walks through every window in both languages";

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
        ["window", program, folder] => measure::window(Path::new(program), Path::new(folder)),
        ["start", program] => measure::start(Path::new(program)),
        ["idle", program] => measure::idle(Path::new(program)),
        ["memory", program] => measure::memory(Path::new(program)),
        ["shells", program, folder] => shells::check(Path::new(program), Path::new(folder)),
        ["no-display", program] => no_display::check(Path::new(program)),
        ["panes", program, folder] => panes::check(Path::new(program), Path::new(folder)),
        ["pictures", program, folder] => pictures::take(Path::new(program), Path::new(folder)),
        _ => Err(USAGE.to_string()),
    }
}
