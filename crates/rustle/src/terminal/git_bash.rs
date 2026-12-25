use std::path::Path;

use rustle_core::path_style::{from_git_bash, is_absolute, split};
use rustle_core::platform::Platform;
use rustle_shell::{
    Delivery, GIT_BASH_RUN, ShellKind, ShellMetadata, deliver, deliver_to_git_bash, run_file,
};

use crate::platform::PLATFORM;

const PROGRAMS: &str = "bin";
const SYSTEM: &str = "usr";
const ENDINGS: &str = ".EXE";
const FILE_LINK: &str = "file://";

/// Tells whether a shell is Git Bash, the only bash that runs on Windows here.
///
/// # Arguments
/// * `kind` - The shell family.
///
/// # Returns
/// False on every other system.
pub fn is_git_bash(kind: ShellKind) -> bool {
    kind == ShellKind::Bash && PLATFORM == Platform::Windows
}

/// Encodes a submission the way the line editor of this system's shell takes it.
///
/// # Arguments
/// * `text` - The editor text.
/// * `kind` - The shell family.
///
/// # Returns
/// The keys, or the text to save in a file for [`keys_that_run`].
pub fn delivery(text: &str, kind: ShellKind) -> Delivery {
    if is_git_bash(kind) {
        deliver_to_git_bash(text)
    } else {
        deliver(text, kind)
    }
}

/// Encodes the keys that make a shell run a submission saved to a file.
///
/// # Arguments
/// * `path` - The file; Git Bash and PowerShell know it since they started.
/// * `kind` - The shell family.
///
/// # Returns
/// The bytes for the terminal.
pub fn keys_that_run(path: &Path, kind: ShellKind) -> Vec<u8> {
    if is_git_bash(kind) {
        GIT_BASH_RUN.to_vec()
    } else {
        run_file(&path.to_string_lossy(), kind)
    }
}

/// Rewrites a file link of a program of Git Bash, such as `ls --hyperlink`, for Windows.
///
/// # Arguments
/// * `link` - The link.
/// * `root` - The folder Git Bash shows as `/`.
///
/// # Returns
/// The link with a path of Windows; one of another kind or that has such a path unchanged.
pub fn link(link: &str, root: &str) -> String {
    let Some((host, path)) = link
        .strip_prefix(FILE_LINK)
        .and_then(|rest| Some(rest.split_at(rest.find('/')?)))
    else {
        return link.to_string();
    };
    if path.starts_with("//") || is_absolute(Platform::Windows, &path[1..]) {
        return link.to_string();
    }
    let root = root.replace('%', "%25").replace('#', "%23");
    format!("{FILE_LINK}{host}/{}", from_git_bash(path, &root))
}

/// Finds the folder that Git Bash shows as `/`.
///
/// # Arguments
/// * `program` - Its bash, in the `bin` or the `usr\bin` folder of Git.
///
/// # Returns
/// The folder, or `None` for a bash that is somewhere else.
pub fn root(program: &str) -> Option<String> {
    let above = |path: &str| -> Option<(String, String)> {
        let (folder, name) = split(Platform::Windows, path);
        let folder = folder.trim_end_matches(['\\', '/']);
        (!folder.is_empty()).then(|| (folder.to_string(), name.to_string()))
    };
    let (programs, _) = above(program)?;
    let (root, name) = above(&programs)?;
    if !name.eq_ignore_ascii_case(PROGRAMS) {
        return None;
    }
    match above(&root) {
        Some((outer, name)) if name.eq_ignore_ascii_case(SYSTEM) => Some(outer),
        _ => Some(root),
    }
}

/// Turns the paths that Git Bash reported into the ones Windows opens.
///
/// # Arguments
/// * `metadata` - What it reported.
/// * `root` - The folder it shows as `/`.
///
/// # Returns
/// The same names with a history file and a search path of Windows, whose programs lose their ending.
pub fn on_windows(metadata: ShellMetadata, root: &str) -> ShellMetadata {
    let folders: Vec<String> = metadata
        .path
        .split(':')
        .filter(|folder| folder.starts_with('/'))
        .map(|folder| from_git_bash(folder, root).replace('/', "\\"))
        .collect();
    ShellMetadata {
        path: folders.join(";"),
        endings: ENDINGS.to_string(),
        history_file: from_git_bash(&metadata.history_file, root),
        ..metadata
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_of_git_is_above_its_programs() {
        for (program, found) in [
            (
                r"C:\Program Files\Git\bin\bash.exe",
                Some(r"C:\Program Files\Git"),
            ),
            (r"D:\Git\usr\bin\bash.exe", Some(r"D:\Git")),
            (r"D:/Git/BIN/bash.exe", Some("D:/Git")),
            (r"C:\tools\bash.exe", None),
            ("bash.exe", None),
            ("", None),
        ] {
            assert_eq!(root(program).as_deref(), found, "{program}");
        }
    }

    #[test]
    fn file_links_get_paths_of_windows() {
        for (printed, opened) in [
            (
                "file://PC/c/Users/Ana%20%C3%91/a%26b",
                r"file://PC/C:\Users\Ana%20%C3%91\a%26b",
            ),
            ("file:///usr/share", r"file:///C:\100%25 Git\usr\share"),
            ("file:///C:/Users", "file:///C:/Users"),
            ("file://PC//server/share", "file://PC//server/share"),
            ("file://PC", "file://PC"),
            ("https://rustle.dev/c/x", "https://rustle.dev/c/x"),
        ] {
            assert_eq!(link(printed, r"C:\100% Git"), opened);
        }
    }

    #[test]
    fn reported_paths_become_paths_of_windows() {
        let reported = ShellMetadata {
            path: "/c/Users/Ana Ñ/bin:/mingw64/bin:/usr/bin:relative:/bin:/d/x&y://server/tools"
                .to_string(),
            history_file: "/c/Users/Ana Ñ/.bash_history".to_string(),
            functions: vec!["mkcd".to_string()],
            ..ShellMetadata::default()
        };
        let found = on_windows(reported, r"C:\Git");
        assert_eq!(
            found.path,
            r"C:\Users\Ana Ñ\bin;C:\Git\mingw64\bin;C:\Git\usr\bin;C:\Git\usr\bin;D:\x&y;\\server\tools"
        );
        assert_eq!(found.history_file, r"C:\Users\Ana Ñ\.bash_history");
        assert_eq!(found.functions, ["mkcd"]);
        assert_eq!(found.endings, ".EXE");
    }
}
