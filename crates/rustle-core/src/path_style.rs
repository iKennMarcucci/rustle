use crate::platform::Platform;

/// Returns the character this platform writes between folders.
///
/// # Arguments
/// * `platform` - Whose paths they are.
///
/// # Returns
/// A slash, or a backslash on Windows.
pub fn separator(platform: Platform) -> char {
    match platform {
        Platform::MacOs => '/',
        Platform::Windows => '\\',
    }
}

/// Tells whether a character separates folders; Windows reads both slashes.
///
/// # Arguments
/// * `platform` - Whose paths they are.
/// * `character` - The character.
///
/// # Returns
/// True for a separator.
pub fn is_separator(platform: Platform, character: char) -> bool {
    character == '/' || character == separator(platform)
}

/// Tells whether a path starts at a root.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - The path.
///
/// # Returns
/// True for `/x`, or on Windows for `C:\x` and `\\server\share`.
pub fn is_absolute(platform: Platform, path: &str) -> bool {
    let separates = |character: Option<char>| character.is_some_and(|c| is_separator(platform, c));
    let mut characters = path.chars();
    let first = characters.next();
    match platform {
        Platform::MacOs => separates(first),
        Platform::Windows if separates(first) => separates(characters.next()),
        Platform::Windows => {
            first.is_some_and(|drive| drive.is_ascii_alphabetic())
                && characters.next() == Some(':')
                && separates(characters.next())
        }
    }
}

/// Splits a path before its last name.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - The path.
///
/// # Returns
/// The folder with its separator, empty when there is none, and the name.
pub fn split(platform: Platform, path: &str) -> (&str, &str) {
    let name = path
        .rfind(|character| is_separator(platform, character))
        .map_or(0, |at| at + 1);
    path.split_at(name)
}

/// Puts a name inside a folder.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `folder` - The folder, with or without a separator at its end.
/// * `name` - The name.
///
/// # Returns
/// The path; just the name when the folder is empty.
pub fn join(platform: Platform, folder: &str, name: &str) -> String {
    if folder.is_empty() || folder.ends_with(|c| is_separator(platform, c)) {
        format!("{folder}{name}")
    } else {
        format!("{folder}{}{name}", separator(platform))
    }
}

/// Returns what follows the home folder in a path; Windows compares without case.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - An absolute path.
/// * `home` - The home folder.
///
/// # Returns
/// The rest with its separator, empty for the home folder itself, or `None` outside it.
pub fn after_home<'a>(platform: Platform, path: &'a str, home: &str) -> Option<&'a str> {
    let home = home.trim_end_matches(|c| is_separator(platform, c));
    if home.is_empty() {
        return None;
    }
    let (head, rest) = path.split_at_checked(home.len())?;
    let same = match platform {
        Platform::MacOs => head == home,
        Platform::Windows => head.to_lowercase() == home.to_lowercase(),
    };
    (same && (rest.is_empty() || rest.starts_with(|c| is_separator(platform, c)))).then_some(rest)
}

/// Writes a path inside the home folder with `~`.
///
/// # Arguments
/// * `platform` - Whose path it is.
/// * `path` - An absolute path.
/// * `home` - The home folder.
///
/// # Returns
/// `~` and the rest, or the path as it is outside the home folder and for the folder itself.
pub fn shorten_home(platform: Platform, path: &str, home: &str) -> String {
    match after_home(platform, path, home) {
        Some(rest) if !rest.is_empty() => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// Turns a path reported by a Unix-style shell into one the system opens.
///
/// # Arguments
/// * `platform` - Where the shell runs.
/// * `path` - The path, such as `/c/Users` from Git Bash.
///
/// # Returns
/// `C:\Users` on Windows; any other path unchanged.
pub fn native(platform: Platform, path: &str) -> String {
    if platform == Platform::MacOs {
        return path.to_string();
    }
    let mut characters = path.strip_prefix('/').unwrap_or_default().chars();
    match (characters.next(), characters.next()) {
        (Some(drive), None | Some('/')) if drive.is_ascii_alphabetic() => format!(
            "{}:\\{}",
            drive.to_ascii_uppercase(),
            characters.as_str().replace('/', "\\")
        ),
        _ => path.to_string(),
    }
}

/// Turns a path of Git Bash into the one Windows opens.
///
/// # Arguments
/// * `path` - The path, such as `/c/Users` or `/usr/bin`.
/// * `root` - The folder Git Bash shows as `/`.
///
/// # Returns
/// A path of a drive or inside the root; one that does not start with `/` unchanged.
pub fn from_git_bash(path: &str, root: &str) -> String {
    let drive = native(Platform::Windows, path);
    if drive != path || path.starts_with("//") {
        return drive;
    }
    let Some(inside) = path.strip_prefix('/') else {
        return drive;
    };
    let inside = match inside.strip_prefix("bin") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("usr/bin{rest}"),
        _ => inside.to_string(),
    };
    join(Platform::Windows, root, &inside.replace('/', "\\"))
}

#[cfg(test)]
mod tests {
    use super::Platform::{MacOs, Windows};
    use super::*;

    #[test]
    fn absolute_paths_follow_each_system() {
        for path in ["/", "/usr/bin", "//x"] {
            assert!(is_absolute(MacOs, path), "{path}");
        }
        for path in ["", "x", "~/x", "C:\\x", "\\x"] {
            assert!(!is_absolute(MacOs, path), "{path}");
        }
        for path in ["C:\\", "c:/x", "\\\\server\\share", "//server/share"] {
            assert!(is_absolute(Windows, path), "{path}");
        }
        for path in ["", "x", "C:", "C:x", "\\x", "/c/x", "1:\\x", "~\\x"] {
            assert!(!is_absolute(Windows, path), "{path}");
        }
    }

    #[test]
    fn paths_split_and_join_on_their_own_separators() {
        assert_eq!(split(MacOs, "src/ma\\in"), ("src/", "ma\\in"));
        assert_eq!(split(MacOs, "main"), ("", "main"));
        assert_eq!(split(Windows, "src\\main"), ("src\\", "main"));
        assert_eq!(split(Windows, "C:\\a/b"), ("C:\\a/", "b"));
        assert_eq!(join(MacOs, "/usr", "bin"), "/usr/bin");
        assert_eq!(join(MacOs, "/", "bin"), "/bin");
        assert_eq!(join(Windows, "C:\\Users", "a"), "C:\\Users\\a");
        assert_eq!(join(Windows, "C:/Users/", "a"), "C:/Users/a");
        assert_eq!(join(Windows, "", "a"), "a");
    }

    #[test]
    fn the_home_folder_is_written_as_a_tilde() {
        let home = "/Users/a";
        assert_eq!(shorten_home(MacOs, "/Users/a/src", home), "~/src");
        assert_eq!(shorten_home(MacOs, "/Users/ab", home), "/Users/ab");
        assert_eq!(shorten_home(MacOs, "/users/a/src", home), "/users/a/src");
        assert_eq!(shorten_home(MacOs, home, home), home);
        assert_eq!(shorten_home(MacOs, "/x", ""), "/x");
        assert_eq!(shorten_home(MacOs, "/Users/a/src", "/Users/a/"), "~/src");
        assert_eq!(after_home(MacOs, home, home), Some(""));
        let home = "C:\\Users\\Ñandú";
        assert_eq!(
            shorten_home(Windows, "c:\\users\\ñandú\\src", home),
            "~\\src"
        );
        assert_eq!(
            shorten_home(Windows, "C:/Users/Ñandú/x", home),
            "C:/Users/Ñandú/x"
        );
        assert_eq!(after_home(Windows, "D:\\x", home), None);
        assert_eq!(after_home(Windows, "C:\\Users\\Ñandúes", home), None);
    }

    #[test]
    fn git_bash_paths_become_windows_paths() {
        assert_eq!(native(Windows, "/c/Users/a b"), "C:\\Users\\a b");
        assert_eq!(native(Windows, "/d"), "D:\\");
        assert_eq!(native(Windows, "/d/"), "D:\\");
        for path in ["/usr/bin", "C:\\x", "", "/", "c/x", "//server/share"] {
            assert_eq!(native(Windows, path), path);
        }
        assert_eq!(native(MacOs, "/c/Users"), "/c/Users");
    }

    #[test]
    fn git_bash_paths_become_paths_of_windows() {
        let root = r"C:\Program Files\Git";
        for (path, opened) in [
            ("/c/Users/Ana", r"C:\Users\Ana"),
            ("/d", r"D:\"),
            ("/", r"C:\Program Files\Git\"),
            ("/usr/bin", r"C:\Program Files\Git\usr\bin"),
            ("/bin/x", r"C:\Program Files\Git\usr\bin\x"),
            ("/binary", r"C:\Program Files\Git\binary"),
            ("//server/share", "//server/share"),
            ("C:/Users", "C:/Users"),
            ("src/lib", "src/lib"),
        ] {
            assert_eq!(from_git_bash(path, root), opened, "{path}");
        }
    }
}
