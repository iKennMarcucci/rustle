#[cfg(unix)]
mod unix;
#[cfg(windows)]
#[rustfmt::skip]
mod windows;

#[cfg(unix)]
pub use unix::*;
#[cfg(windows)]
pub use windows::*;
