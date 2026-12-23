mod checks;
mod hooks;
mod screen;
mod system;

use std::cell::Cell;
use std::process::ExitCode;
use std::rc::Rc;
use std::time::Duration;

use checks::Options;
use gpui::App;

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
    let result = Rc::new(Cell::new(2));
    let code = Rc::clone(&result);
    gpui_platform::application().run(move |cx: &mut App| {
        cx.spawn(async move |cx| {
            match checks::run(options, cx.clone()).await {
                Ok(0) => code.set(0),
                Ok(_) => code.set(1),
                Err(error) => eprintln!("stopped: {error:#}"),
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    ExitCode::from(result.get())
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
