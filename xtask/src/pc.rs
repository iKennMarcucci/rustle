mod aliases;
mod awake;
mod blocks;
mod cmd;
mod contrast;
mod desktop;
mod figures;
mod frames;
mod front;
mod guard;
mod hands;
mod install;
mod jobs;
mod keyboard;
mod live;
mod load;
mod measure;
mod meter;
mod names;
mod no_display;
mod open_folder;
mod panes;
mod pictures;
mod plain;
mod png;
mod processes;
mod pulse;
mod quit;
mod resize;
mod rounds;
mod runner;
mod sessions;
mod shells;
mod sight;
mod speed;
mod ssh;
mod typing;
mod update;

use std::path::Path;
use std::process::Command;
use std::thread;
use std::time::Duration;

use crate::util::XResult;
use live::Profile;
use open_folder::Verb;

const PATIENCE: Duration = Duration::from_secs(300);

const USAGE: &str = "usage: xtask pc <suite>, where the suite is one of
  guard record <file>              notes the state of the places no test may change
  guard compare <file>             checks that they are as noted
  window <rustle.exe> <folder>     opens the window, uses its buttons and closes it
  start <rustle.exe>               measures how long the window takes
  idle <rustle.exe>                measures the processor time of a quiet session
  memory <rustle.exe>              measures the memory of a quiet session
  frames <folder> <rustle.exe>...  compares copies of Rustle: rest, held key, resize and waking up
  held <folder> <rustle.exe>...    watches the screen itself while a key is held with output
  steady <rustle.exe> <folder>     holds a key beside output and changes the window's size, once each
  speed <rustle.exe> <folder> <short|flood|interrupt|prompts|ends>  measures output, Ctrl+C, first prompts and ends of blocks against their targets, beside Windows Terminal
  inside <part>...                 runs inside a pane for the suite speed
  awake <rustle.exe> <folder>      hides, covers and leaves the window and checks that it draws again
  load <file> <seconds> <manner>   runs inside a pane for the suite frames, loud or quiet
  shells <rustle.exe> <folder>     types a command in every shell and closes them
  sessions <rustle.exe> <folder>   splits, closes and reopens a session and changes the default shell
  blocks <rustle.exe> <folder> <shell>  uses the pwsh, powershell or git-bash of this PC through the command editor
  cmd <rustle.exe> <folder> <language>  uses Command Prompt through the command editor, with exit codes in en and without in es
  cmd-prompts <rustle.exe> <folder> <on|off>  runs a thousand commands in a row, with exit codes or without
  names <rustle.exe> <folder> <shell>  completes names in pwsh, powershell, cmd or git-bash and checks what programs get
  got <note> <argument>...         runs inside a pane for the suite names and notes its arguments
  plain <rustle.exe> <folder>      turns blocks off in Settings and types in plain terminals
  no-host <rustle.exe> <folder>    types in each shell of a copy without its conpty folder
  limited <rustle.exe> <folder>    types in each PowerShell while a policy limits it
  resize <rustle.exe> <folder>     types in every shell after each of many changes of size
  resize-lines <rustle.exe> <folder> <shell>  runs a thousand lines in pwsh, powershell or git-bash, each beside a change of size
  jobs <rustle.exe> <folder>       makes jobs by keyboard and mouse, runs, pauses and stops them
  job-secret <rustle.exe> <folder> runs a job with a saved secret and looks for traces of it
  job-clock <rustle.exe> <folder>  waits in Spanish for a scheduled run and opens its history
  aliases <rustle.exe> <folder> <shell>  makes, edits and removes aliases and uses them in the pwsh, powershell or git-bash of this PC
  alias-pictures <rustle.exe> <folder>  shows the Alias tab in Spanish and uses an alias in Command Prompt
  open-folder <rustle.exe> <folder> <language> <shells|quick|odd>  opens folders as Explorer does: in every shell, several at once, and what is no folder
  no-display <rustle.exe>          starts where no window can be shown and reads the message
  panes <rustle.exe> <folder>      uses vim, less, the wheel and the clipboard in Git Bash
  pictures <rustle.exe> <folder>   walks through every window in both languages
  keyboard <rustle.exe>            types with Spanish and international keyboards
these change the PC or delete everything of a copy, so they only run on a CI runner:
  quit <rustle.exe> <folder>       closes and starts again at once, with Settings open, and purges
  as-user <rustle.exe> <folder>    does what shells does with the user's own profile and history
  blocked <rustle.exe> <folder>    uses aliases while a policy stops the profile of Windows PowerShell
  cmd-macros <rustle.exe> <folder> uses doskey macros that an AutoRun of the user defines
  names-long <rustle.exe> <folder> types in a folder of 100,000 files and the name of a dead server
  contrast <rustle.exe> <folder> [here]  uses the window while Windows is in high contrast; with the word here also on a PC that somebody uses
  broken <rustle.exe> <folder>     takes Git Bash away and puts a dead server on the search path
  ssh <rustle.exe> <folder> <language>  adds hosts and logs in with a password, a passphrase and a jump host";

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
        ["contrast", _, _, contrast::SEEN] => PATIENCE * 2,
        ["contrast", ..] => PATIENCE * 3,
        ["names-long" | "resize-lines", ..] => PATIENCE * 2,
        ["speed", ..] => PATIENCE * 4,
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
        ["steady", program, folder] => frames::check_once(Path::new(program), Path::new(folder)),
        ["awake", program, folder] => awake::check(Path::new(program), Path::new(folder)),
        ["contrast", program, folder, contrast::SEEN] => {
            contrast::seen(Path::new(program), Path::new(folder))
        }
        ["contrast", program, folder, word @ ..] => {
            contrast::check(Path::new(program), Path::new(folder), word.first().copied())
        }
        ["speed", program, folder, part] => {
            speed::check(Path::new(program), Path::new(folder), part)
        }
        ["inside", part @ ..] => speed::inside(part),
        ["load", notes, seconds, manner] => load::run(Path::new(notes), seconds, manner),
        ["shells", program, folder] => {
            shells::check(Path::new(program), Path::new(folder), Profile::None)
        }
        ["sessions", program, folder] => sessions::check(Path::new(program), Path::new(folder)),
        ["resize", program, folder] => resize::check(Path::new(program), Path::new(folder)),
        ["resize-lines", program, folder, shell] => {
            resize::lines(Path::new(program), Path::new(folder), shell)
        }
        ["quit", program, folder] => quit::check(Path::new(program), Path::new(folder)),
        ["blocks", program, folder, shell] => {
            blocks::check(Path::new(program), Path::new(folder), shell)
        }
        ["cmd", program, folder, language] => {
            cmd::check(Path::new(program), Path::new(folder), language)
        }
        ["cmd-prompts", program, folder, codes] => {
            cmd::prompts(Path::new(program), Path::new(folder), codes)
        }
        ["cmd-macros", program, folder] => cmd::macros(Path::new(program), Path::new(folder)),
        ["names", program, folder, shell] => {
            names::check(Path::new(program), Path::new(folder), shell)
        }
        ["names-long", program, folder] => names::long(Path::new(program), Path::new(folder)),
        ["got", note, args @ ..] => names::got(note, args),
        ["plain", program, folder] => plain::chosen(Path::new(program), Path::new(folder)),
        ["no-host", program, folder] => plain::without_host(Path::new(program), Path::new(folder)),
        ["limited", program, folder] => plain::limited(Path::new(program), Path::new(folder)),
        ["as-user", program, folder] => runner::as_user(Path::new(program), Path::new(folder)),
        ["broken", program, folder] => runner::broken(Path::new(program), Path::new(folder)),
        ["jobs", program, folder] => jobs::check(Path::new(program), Path::new(folder)),
        ["job-secret", program, folder] => jobs::secret(Path::new(program), Path::new(folder)),
        ["job-clock", program, folder] => jobs::clock(Path::new(program), Path::new(folder)),
        ["aliases", program, folder, shell] => {
            aliases::check(Path::new(program), Path::new(folder), shell)
        }
        ["alias-pictures", program, folder] => {
            aliases::spanish(Path::new(program), Path::new(folder))
        }
        ["blocked", program, folder] => aliases::blocked(Path::new(program), Path::new(folder)),
        ["open-folder", program, folder, language, part] => open_folder::check(
            &Verb::of(Path::new(program))?,
            Path::new(folder),
            language,
            part,
        ),
        ["no-display", program] => no_display::check(Path::new(program)),
        ["panes", program, folder] => panes::check(Path::new(program), Path::new(folder)),
        ["pictures", program, folder] => pictures::take(Path::new(program), Path::new(folder)),
        ["keyboard", program] => typing::check(Path::new(program)),
        ["ssh", program, folder, language] => {
            ssh::check(Path::new(program), Path::new(folder), language)
        }
        ["install", part @ ..] => install::run(part),
        ["update", part @ ..] => update::run(part),
        ["ordinary-user", folder, suite @ ..] => install::account::run(Path::new(folder), suite),
        _ => Err(format!("{USAGE}\n{}\n{}", install::USAGE, update::USAGE)),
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
