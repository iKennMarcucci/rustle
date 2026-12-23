#![windows_subsystem = "windows"]

/// Prints one line from a program without a console of its own.
#[cfg(windows)]
fn main() {
    let attached = rustle_windows::attach_parent_console();
    println!("windowed says {attached}");
}

/// Does nothing on other systems.
#[cfg(not(windows))]
fn main() {}
