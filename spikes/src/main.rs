#[cfg(windows)]
mod cmdline;
#[cfg(windows)]
mod console;
#[cfg(windows)]
mod emit;
#[cfg(windows)]
mod host;
mod log;
#[cfg(windows)]
mod order;
#[cfg(windows)]
mod pane;
#[cfg(windows)]
mod powershell;
mod report;
#[cfg(windows)]
mod resize;
#[cfg(windows)]
mod runtime;
#[cfg(any(windows, test))]
mod scanner;
#[cfg(any(windows, test))]
mod screen;
#[cfg(windows)]
mod screens;
#[cfg(any(windows, test))]
mod settle;
#[cfg(any(windows, test))]
mod shells;
mod sqlite;
#[cfg(any(windows, test))]
mod stream;
#[cfg(feature = "window")]
mod window;

/// Runs the check named on the command line; the window without one.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        #[cfg(feature = "window")]
        Some("window") | None => {
            window::run(option(&args, "--seconds").and_then(|text| text.parse().ok()));
            0
        }
        Some("sqlite") => sqlite::run(),
        #[cfg(windows)]
        Some(name) => terminal(name, &args),
        #[cfg(not(windows))]
        Some(name) => unknown(name),
        #[cfg(not(feature = "window"))]
        None => unknown("window"),
    };
    std::process::exit(code);
}

/// Finds the value that follows an option.
///
/// # Arguments
/// * `args` - The command line.
/// * `name` - The option.
///
/// # Returns
/// The next argument, or `None`.
#[cfg(any(windows, feature = "window"))]
fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let at = args.iter().position(|arg| arg == name)?;
    args.get(at + 1).map(String::as_str)
}

/// Says that a check does not exist.
///
/// # Arguments
/// * `name` - What was asked.
///
/// # Returns
/// The exit code for a wrong command line.
fn unknown(name: &str) -> i32 {
    log::line(&format!("unknown check {name}"));
    2
}

/// Runs a check that needs a console host, or one of the small programs those checks start.
///
/// # Arguments
/// * `name` - The check.
/// * `args` - The command line.
///
/// # Returns
/// The process exit code.
#[cfg(windows)]
fn terminal(name: &str, args: &[String]) -> i32 {
    use std::path::{Path, PathBuf};

    let host = match option(args, "--host") {
        Some("inbox") => None,
        Some(folder) => Some(PathBuf::from(folder)),
        None => std::env::current_exe().ok().and_then(|exe| {
            exe.parent()
                .map(|folder| folder.join("conpty\\1.25.261221001"))
        }),
    };
    let host = host.as_deref();
    let shell = option(args, "--shell").and_then(shells::Program::named);
    let count = |standard| {
        option(args, "--count")
            .and_then(|text| text.parse().ok())
            .unwrap_or(standard)
    };
    let part = option(args, "--part").unwrap_or("cases");
    let result = match (name, shell, args) {
        ("emit", _, [_, rest @ ..]) => emit::run(rest),
        ("probe", _, [_, path, id]) => console::probe(path, id).map(|()| 0),
        ("watch", _, [_, pid]) => console::serve(pid.parse().unwrap_or(0)).map(|()| 0),
        ("--rcfile", ..) => runtime::shell(true).map(|()| 0),
        ("--login", ..) => runtime::shell(false).map(|()| 0),
        ("order", ..) => order::run(host, count(10_000)),
        ("screens", Some(shell), _) => screens::run(host, shell, count(200)),
        ("powershell", Some(shell), _) => powershell::run(host, shell, count(500)),
        ("resize", Some(program), _) => resize::run(&resize::Options {
            host,
            program,
            path: option(args, "--path").map(Path::new),
            layer: option(args, "--layer")
                .and_then(resize::Layer::named)
                .unwrap_or(resize::Layer::Blocks),
            count: count(500),
            limit: std::time::Duration::from_secs(
                option(args, "--seconds")
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(600),
            ),
            load: match option(args, "--load") {
                Some("all") => std::thread::available_parallelism().map_or(4, usize::from),
                text => text.and_then(|text| text.parse().ok()).unwrap_or(0),
            },
            seed: option(args, "--seed")
                .and_then(|text| text.parse().ok())
                .unwrap_or(1),
            printing: option(args, "--after").map(|text| text == "program"),
            delay: option(args, "--delay").and_then(|text| text.parse().ok()),
            steps: option(args, "--steps").and_then(|text| text.parse().ok()),
            pause: option(args, "--pause").and_then(|text| text.parse().ok()),
            late: args.iter().any(|arg| arg == "--late"),
            near: option(args, "--near")
                .and_then(|text| text.split_once(".."))
                .and_then(|(first, last)| Some((first.parse().ok()?, last.parse().ok()?))),
            still: args.iter().any(|arg| arg == "--still"),
            storm: args.iter().any(|arg| arg == "--storm"),
            subshell: args.iter().any(|arg| arg == "--subshell"),
            stacks: args.iter().any(|arg| arg == "--stacks"),
            rest: option(args, "--rest").and_then(|text| text.parse().ok()),
            looks: option(args, "--looks")
                .and_then(|text| text.parse().ok())
                .unwrap_or(usize::MAX),
            patience: option(args, "--patience").and_then(|text| text.parse().ok()),
            repair: match option(args, "--repair") {
                Some("no") => pane::Repair::Nothing,
                Some("input") => pane::Repair::InputWaits,
                _ => pane::Repair::BothWait,
            },
        }),
        ("cmd", ..) => cmdline::run(host, part, count(1_000)),
        ("all", _, [_, rest @ ..]) => every_check(rest),
        _ => return unknown(name),
    };
    let folder = std::env::temp_dir().join(format!("rustle-check-{}", std::process::id()));
    if Path::new(&folder).exists() {
        let _ = std::fs::remove_dir_all(&folder);
    }
    result.unwrap_or_else(|error| {
        log::line(&format!("FAIL  {name}: {error}"));
        1
    })
}

/// Runs every check of the terminal one after the other, each in its own process.
///
/// # Arguments
/// * `options` - Options passed on to every check, such as `--host` or `--count`.
///
/// # Returns
/// The exit code: 0 when all of them passed.
///
/// # Errors
/// Returns the error of starting this program again.
#[cfg(windows)]
fn every_check(options: &[String]) -> std::io::Result<i32> {
    let exe = std::env::current_exe()?;
    let mut checks = vec![
        vec!["sqlite"],
        vec!["order"],
        vec!["cmd", "--part", "shapes"],
        vec!["cmd", "--part", "cases"],
        vec!["cmd", "--part", "prompts"],
        vec!["cmd", "--part", "ahead"],
        vec!["cmd", "--part", "answers"],
    ];
    for shell in ["powershell", "pwsh", "cmd", "bash"] {
        let Some(program) = shells::Program::named(shell) else {
            continue;
        };
        if !shells::present(&program.path()) {
            log::line(&format!("note  {shell} is not installed"));
            continue;
        }
        checks.push(vec!["screens", "--shell", shell]);
        if program.shell() == screen::Family::PowerShell {
            checks.push(vec!["powershell", "--shell", shell]);
        }
    }
    let mut failed = Vec::new();
    for check in checks {
        let status = std::process::Command::new(&exe)
            .args(&check)
            .args(options)
            .status()?;
        if !status.success() {
            failed.push(check.join(" "));
        }
    }
    log::line(&format!("== checks with a problem: {failed:?}"));
    Ok(i32::from(!failed.is_empty()))
}
