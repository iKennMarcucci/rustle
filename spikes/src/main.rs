mod log;
mod window;

/// Runs the check named on the command line; the window without one.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = args
        .iter()
        .position(|arg| arg == "--seconds")
        .and_then(|at| args.get(at + 1))
        .and_then(|text| text.parse().ok());
    match args.first().map(String::as_str) {
        Some("window") | None => window::run(seconds),
        Some(other) => {
            log::line(&format!("unknown check {other}"));
            std::process::exit(2);
        }
    }
}
