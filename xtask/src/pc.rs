mod awake;
mod desktop;
mod figures;
mod frames;
mod guard;
mod hands;
mod keyboard;
mod live;
mod load;
mod measure;
mod meter;
mod no_display;
mod panes;
mod pictures;
mod png;
mod processes;
mod quit;
mod runner;
mod sessions;
mod shells;
mod sight;
mod typing;

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::util::XResult;
use live::Profile;

const PATIENCE: Duration = Duration::from_secs(300);

const USAGE: &str = "usage: xtask pc <suite>, where the suite is one of
  guard record <file>              notes the state of the places no test may change
  guard compare <file>             checks that they are as noted
  window <rustle.exe> <folder>     opens the window, uses its buttons and closes it
  start <rustle.exe>               measures how long the window takes
  idle <rustle.exe>                measures the processor time of a quiet session
  memory <rustle.exe>              measures the memory of a quiet session
  frames <folder> <rustle.exe>...  compares copies of Rustle: rest, held key, resize and waking up
  held <folder> <rustle.exe>...    compares only how they draw while a key is held with output
  awake <rustle.exe> <folder>      hides, covers and leaves the window and checks that it draws again
  load <file> <seconds> <manner>   runs inside a pane for the suite frames: loud, steady or quiet
  shells <rustle.exe> <folder>     types a command in every shell and closes them
  sessions <rustle.exe> <folder>   splits, closes and reopens a session and changes the default shell
  quit <rustle.exe> <folder>       closes and starts again at once, with Settings open, and purges
  no-display <rustle.exe>          starts where no window can be shown and reads the message
  panes <rustle.exe> <folder>      uses vim, less, the wheel and the clipboard in Git Bash
  pictures <rustle.exe> <folder>   walks through every window in both languages
  keyboard <rustle.exe>            types with Spanish and international keyboards
these change the PC, so they only run on a CI runner:
  as-user <rustle.exe> <folder>    does what shells does with the user's own profile and history
  broken <rustle.exe> <folder>     takes Git Bash away and puts a dead server on the search path";

/// Runs one of the suites of the Windows test PC.
///
/// # Arguments
/// * `args` - The suite and its arguments.
///
/// # Errors
/// Returns an error for an unknown suite or when the suite fails.
pub fn run(args: &[String]) -> XResult<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let patience = match words.as_slice() {
        ["frames" | "held", _, programs @ ..] => {
            PATIENCE * (frames::ROUNDS * programs.len()) as u32
        }
        _ => PATIENCE,
    };
    thread::spawn(move || give_up(patience));
    match words.as_slice() {
        ["guard", "record", file] => guard::record(Path::new(file)),
        ["guard", "compare", file] => guard::compare(Path::new(file)),
        ["window", program, folder] => measure::window(Path::new(program), Path::new(folder)),
        ["start", program] => measure::start(Path::new(program)),
        ["idle", program] => measure::idle(Path::new(program)),
        ["memory", program] => measure::memory(Path::new(program)),
        ["frames", folder, programs @ ..] if !programs.is_empty() => {
            frames::check(Path::new(folder), programs)
        }
        ["held", folder, programs @ ..] if !programs.is_empty() => {
            frames::check_held(Path::new(folder), programs)
        }
        ["awake", program, folder] => awake::check(Path::new(program), Path::new(folder)),
        ["load", notes, seconds, manner] => load::run(Path::new(notes), seconds, manner),
        ["shells", program, folder] => {
            shells::check(Path::new(program), Path::new(folder), Profile::None)
        }
        ["sessions", program, folder] => sessions::check(Path::new(program), Path::new(folder)),
        ["quit", program, folder] => quit::check(Path::new(program), Path::new(folder)),
        ["as-user", program, folder] => runner::as_user(Path::new(program), Path::new(folder)),
        ["broken", program, folder] => runner::broken(Path::new(program), Path::new(folder)),
        ["no-display", program] => no_display::check(Path::new(program)),
        ["panes", program, folder] => panes::check(Path::new(program), Path::new(folder)),
        ["pictures", program, folder] => pictures::take(Path::new(program), Path::new(folder)),
        ["keyboard", program] => typing::check(Path::new(program)),
        _ => Err(USAGE.to_string()),
    }
}

/// Ends this suite and everything it started when it takes too long, as it does when Rustle stops answering.
///
/// # Arguments
/// * `patience` - The longest it may take.
fn give_up(patience: Duration) {
    thread::sleep(patience);
    eprintln!("error: the suite took more than {patience:?}, so Rustle may have stopped answering");
    let own = std::process::id().to_string();
    let _ = Command::new("taskkill.exe")
        .args(["/F", "/T", "/PID", &own])
        .status();
}
