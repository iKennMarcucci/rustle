use std::fs;
use std::path::Path;
use std::time::Duration;

use futures::future::{Either, select};
use gpui::{Context, Window};
use rustle_core::format;
use rustle_core::opening::Opening;
use rustle_core::platform::Platform;
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::UiExt;

use super::Workspace;
use crate::platform::PLATFORM;
use crate::shells::Shells;

const PATIENCE: Duration = Duration::from_secs(10);
const LONGEST_ON_WINDOWS: usize = 258;

impl Workspace {
    /// Opens the session Rustle starts with: in the folder it was asked for, or at home when it cannot be used.
    ///
    /// # Arguments
    /// * `opening` - What Rustle was started to open.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_first(
        &mut self,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if opening == Opening::Nothing {
            self.open_preferred(None, false, window, cx);
        } else {
            self.open_asked(opening, true, window, cx);
        }
    }

    /// Opens a session in the folder a later copy of Rustle was started for, which hands it over and ends.
    ///
    /// # Arguments
    /// * `opening` - What that copy was started to open.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// False for a folder while Rustle is ending, which would take the session with it.
    pub fn open_for_later_copy(
        &mut self,
        opening: Opening,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if opening == Opening::Nothing {
            return true;
        }
        if self.ending {
            return false;
        }
        Shells::refresh(cx);
        self.open_asked(opening, false, window, cx);
        true
    }

    /// Looks at a folder away from the main thread, since a server may not answer, and opens a session there.
    ///
    /// # Arguments
    /// * `opening` - What was asked for.
    /// * `first` - Whether a session has to open even when the folder cannot be used.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn open_asked(
        &mut self,
        opening: Opening,
        first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = match opening {
            Opening::Nothing => return,
            Opening::Folder(folder) => folder,
            Opening::Unusable(text) => return self.turn_down(&text, first, window, cx),
        };
        let looked_at = folder.clone();
        let executor = cx.background_executor();
        let usable = executor.spawn(async move { can_start_in(&looked_at) });
        let patience = executor.timer(PATIENCE);
        cx.spawn_in(window, async move |this, cx| {
            let usable = matches!(select(usable, patience).await, Either::Left((true, _)));
            this.update_in(cx, |this, window, cx| {
                if usable {
                    this.open_preferred(Some(folder), false, window, cx);
                } else {
                    this.turn_down(&folder.to_string_lossy(), first, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Says that something is not a folder Rustle can open.
    ///
    /// # Arguments
    /// * `asked` - What it was asked to open.
    /// * `first` - Whether a session at home has to open instead.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn turn_down(&mut self, asked: &str, first: bool, window: &mut Window, cx: &mut Context<Self>) {
        let notice = format::not_a_folder(cx.language(), asked);
        self.toast(ToastKind::Error, notice, cx);
        if first {
            self.open_preferred(None, false, window, cx);
        }
    }
}

/// Tells whether a shell can start in a folder; may wait for a server.
///
/// # Arguments
/// * `folder` - The full path.
///
/// # Returns
/// False for a file, a folder that is gone or closed to this user, and one whose path is longer than programs may start in.
fn can_start_in(folder: &Path) -> bool {
    let length = folder.to_string_lossy().encode_utf16().count();
    (PLATFORM == Platform::MacOs || length <= LONGEST_ON_WINDOWS) && fs::read_dir(folder).is_ok()
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    mod windows_tests;

    use super::*;

    #[test]
    fn a_shell_starts_only_in_a_folder_that_is_there() {
        let home = std::env::temp_dir().join(format!("rustle-opening-{}", std::process::id()));
        let folder = home.join("año 100% & ^c^ !b! it's [x] 😀");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("file.txt"), "").unwrap();
        assert!(can_start_in(&folder));
        assert!(!can_start_in(&folder.join("file.txt")));
        assert!(!can_start_in(&folder.join("gone")));
        fs::remove_dir_all(&home).unwrap();
        assert!(!can_start_in(&folder));
    }
}
