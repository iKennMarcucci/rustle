use std::fs;
use std::path::{Path, PathBuf};

use gpui::App;
use rustle_core::path_style::join;
use rustle_term::{LinkTarget, is_local, link_target, starts_program};

use crate::platform::{PLATFORM, command_name, host_name};

/// Opens a link a program printed; a file opens only when it is a local folder or document.
///
/// # Arguments
/// * `link` - The link's target.
/// * `cx` - Application context.
pub fn open_link(link: &str, cx: &App) {
    match link_target(PLATFORM, link, host_name().as_deref()) {
        LinkTarget::Address => cx.open_url(link),
        LinkTarget::File(path) => {
            let checked = cx
                .background_executor()
                .spawn(async move { shown_file(&path) });
            cx.spawn(async move |cx| {
                if let Some(path) = checked.await {
                    cx.update(|cx| cx.open_with_system(&path));
                }
            })
            .detach();
        }
        LinkTarget::Refused => {}
    }
}

/// Checks that opening a file shows it instead of running something, wherever its symbolic links lead.
///
/// # Arguments
/// * `path` - The path of a file link.
///
/// # Returns
/// The path to open, or `None` for a program, a missing file or one on another computer.
fn shown_file(path: &str) -> Option<PathBuf> {
    let real = fs::canonicalize(path).ok()?;
    let name = real.to_string_lossy();
    if !is_local(PLATFORM, &name)
        || [path, &name]
            .iter()
            .any(|name| starts_program(PLATFORM, name))
    {
        return None;
    }
    if real.is_dir() {
        return Some(PathBuf::from(join(PLATFORM, path, "")));
    }
    (real.is_file() && command_name(&real).is_none()).then(|| Path::new(path).to_path_buf())
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests;
}
