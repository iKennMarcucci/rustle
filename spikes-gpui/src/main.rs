mod checks;
mod hooks;
mod screen;
mod system;

use std::cell::Cell;
use std::process::{self, ExitCode};
use std::rc::Rc;
use std::thread;
use std::time::Duration;

use checks::Options;
use gpui::App;

const LONGEST_RUN: Duration = Duration::from_secs(360);

/// Measures how GPUI draws on this PC and exits by itself.
fn main() -> ExitCode {
    let options = match options(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(2);
        }
    };
    if let Err(error) = hooks::install() {
        eprintln!("cannot count frames: {error:#}");
        return ExitCode::from(2);
    }
    stop_after(options.idle + LONGEST_RUN);
    let result = Rc::new(Cell::new(2));
    let code = Rc::clone(&result);
    gpui_platform::application().run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            match checks::run(options, cx.clone()).await {
                Ok(0) => {
                    println!("finished: every situation correct");
                    code.set(0);
                }
                Ok(failures) => {
                    println!("finished: {failures} situations failed");
                    code.set(1);
                }
                Err(error) => println!("stopped: {error:#}"),
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    ExitCode::from(result.get())
}

/// Ends the program with code 2 if it still runs after a time, whatever holds it.
///
/// # Arguments
/// * `limit` - The time.
fn stop_after(limit: Duration) {
    thread::spawn(move || {
        thread::sleep(limit);
        println!("stopped: not finished after {} s", limit.as_secs());
        process::exit(2);
    });
}

/// Reads the command line.
///
/// # Arguments
/// * `args` - `--idle SECONDS` and `--only NAME,NAME`, both optional.
///
/// # Errors
/// Returns what to tell the user when an argument is not understood.
fn options(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        idle: Duration::from_secs(20),
        only: Vec::new(),
    };
    while let Some(name) = args.next() {
        let value = args.next().unwrap_or_default();
        match (name.as_str(), value.parse()) {
            ("--idle", Ok(seconds)) => options.idle = Duration::from_secs(seconds),
            ("--only", _) if !value.is_empty() => {
                options.only = value.split(',').map(str::to_owned).collect();
            }
            _ => return Err(format!("not understood: {name} {value}")),
        }
    }
    Ok(options)
}
