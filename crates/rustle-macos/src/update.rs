mod download;
mod feed;
mod install;
mod probe;
mod sys;
mod tools;
mod verify;

pub use download::CurlDownloader;
pub use feed::CurlFeed;
pub use install::{BundleInstaller, Relaunch};
pub use probe::MacBundleProbe;
pub use verify::CodesignVerifier;

pub const INSTALL_COMMAND: &str = "curl -fsSL https://raw.githubusercontent.com/iKennMarcucci/rustle/main/packaging/install.sh | bash";
