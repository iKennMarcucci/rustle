#[cfg(unix)]
mod bundle;
#[cfg(windows)]
mod conpty;
mod deps;
mod fig;
#[cfg(unix)]
mod image;
mod licenses;
mod measure;
#[cfg(windows)]
mod package;
#[cfg(unix)]
#[cfg(test)]
mod packaging_tests;
#[cfg(windows)]
mod pc;
#[cfg(unix)]
mod sign;
#[cfg(unix)]
mod size;
mod util;
#[cfg(windows)]
mod verify;
mod version;

use std::process::ExitCode;

#[cfg(unix)]
const USAGE: &str = "usage: cargo xtask <bundle | dmg [--prebuilt] | size-report [--gate] | check-deps | check-signature | licenses [macos | windows] | fig-import <package dir>>";
#[cfg(windows)]
const USAGE: &str = "usage: cargo xtask <check-deps | licenses [macos | windows] | fetch-conpty [program folder...] | package-windows [--test-copy] | release-windows [--test-copy] | verify-windows <folder> [--certificate <file.der>] | pc <suite> | fig-import <package dir>>";

/// Dispatches the xtask subcommand given on the command line.
///
/// # Returns
/// `ExitCode::SUCCESS` when the subcommand completes, `ExitCode::FAILURE` otherwise.
fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        #[cfg(unix)]
        Some("bundle") => bundle::bundle().map(|_| ()),
        #[cfg(unix)]
        Some("dmg") => bundle::dmg(args.iter().any(|arg| arg == "--prebuilt")).map(|_| ()),
        #[cfg(unix)]
        Some("size-report") => size::report(args.iter().any(|arg| arg == "--gate")),
        Some("check-deps") => deps::check(),
        Some("licenses") => licenses::print(&args[1..]),
        #[cfg(windows)]
        Some("fetch-conpty") => conpty::fetch(&args[1..]),
        #[cfg(windows)]
        Some("package-windows") => package::package(package::Edition::asked(&args[1..])),
        #[cfg(windows)]
        Some("release-windows") => package::release(package::Edition::asked(&args[1..])),
        #[cfg(windows)]
        Some("verify-windows") => verify::check(&args[1..]),
        #[cfg(windows)]
        Some("pc") => pc::run(&args[1..]),
        #[cfg(unix)]
        Some("check-signature") => sign::check(),
        Some("fig-import") => match args.get(1) {
            Some(package) => fig::import(std::path::Path::new(package)),
            None => Err(USAGE.to_string()),
        },
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
