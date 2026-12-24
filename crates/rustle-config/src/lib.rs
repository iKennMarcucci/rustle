#![forbid(unsafe_code)]

mod alias_file;
mod disk;
mod doc;
mod fs;
mod keymap_file;
mod platform;
mod settings_file;
mod state_file;
mod theme_file;
mod update_file;
mod warp;

pub use alias_file::TomlAliases;
pub use disk::DiskConfig;
pub use fs::{ConfigFs, MemoryFs, RealFs};
pub use keymap_file::{read_keymap, write_keymap};
pub use settings_file::{read_settings, write_setting};
pub use state_file::{read_state, write_state};
pub use theme_file::{read_theme, write_theme};
pub use update_file::{read_update_memory, write_update_memory};
pub use warp::read_warp;
