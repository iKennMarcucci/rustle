#[cfg(windows)]
mod environment;
#[cfg(windows)]
mod purge;
#[cfg(windows)]
mod vt;

/// Does the one thing it was started for and ends with that thing's exit code.
#[cfg(windows)]
fn main() {
    const USAGE: &str = "usage: rustle-helper <--print-env | --purge-all-data | --vt [exit code]>";
    const BAD_USAGE: i32 = 64;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let code = rustle_remote::run_helper(rustle_windows::connect).unwrap_or_else(|| {
        match words.as_slice() {
            ["--print-env"] => environment::print(),
            ["--purge-all-data"] => purge::run(),
            ["--vt"] => vt::turn_on(None),
            ["--vt", code] => vt::turn_on(Some(code)),
            _ => {
                eprintln!("{USAGE}");
                BAD_USAGE
            }
        }
    });
    std::process::exit(code);
}

/// Does nothing: other systems need no helper program.
#[cfg(not(windows))]
fn main() {}
