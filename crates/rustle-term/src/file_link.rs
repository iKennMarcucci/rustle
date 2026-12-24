use rustle_core::path_style::{is_absolute, separator};
use rustle_core::platform::Platform;

const FILE_SCHEME: &str = "file";
const LOCAL_HOST: &str = "localhost";
const VERBATIM: &str = "\\\\?\\";
const MIN_SCHEME: usize = 2;
const MAC_PROGRAMS: [&str; 35] = [
    "action",
    "afploc",
    "app",
    "appex",
    "bundle",
    "command",
    "component",
    "dylib",
    "fileloc",
    "ftploc",
    "inetloc",
    "jar",
    "jnlp",
    "kext",
    "mailloc",
    "mdimporter",
    "mobileconfig",
    "mpkg",
    "newsloc",
    "osax",
    "pkg",
    "plugin",
    "prefpane",
    "qlgenerator",
    "saver",
    "scptd",
    "service",
    "shortcut",
    "term",
    "terminal",
    "tool",
    "url",
    "vncloc",
    "webloc",
    "workflow",
];
const WINDOWS_PROGRAMS: [&str; 62] = [
    "appinstaller",
    "application",
    "appref-ms",
    "appx",
    "appxbundle",
    "bat",
    "chm",
    "cmd",
    "com",
    "cpl",
    "diagcab",
    "diagpkg",
    "exe",
    "gadget",
    "hta",
    "inf",
    "ins",
    "iso",
    "isp",
    "jar",
    "jnlp",
    "js",
    "jse",
    "library-ms",
    "lnk",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "pif",
    "pl",
    "ps1",
    "ps1xml",
    "psc1",
    "psd1",
    "psm1",
    "py",
    "pyc",
    "pyw",
    "pyz",
    "pyzw",
    "rb",
    "rdp",
    "reg",
    "scf",
    "scr",
    "search-ms",
    "searchconnector-ms",
    "settingcontent-ms",
    "sh",
    "theme",
    "url",
    "vb",
    "vbe",
    "vbs",
    "vhd",
    "vhdx",
    "website",
    "wsf",
    "wsh",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Address,
    File(String),
    Refused,
}

/// Decides what a link a program printed may open: web addresses go to the system, files only from this computer.
///
/// # Arguments
/// * `platform` - The system.
/// * `link` - The link's target, which any program can choose.
/// * `host` - This computer's name, which some tools write into their file links.
///
/// # Returns
/// `Address` to open the link as it is, the decoded path of a local file, or `Refused` for a network path or no scheme.
pub fn link_target(platform: Platform, link: &str, host: Option<&str>) -> LinkTarget {
    match link.split_once(':') {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case(FILE_SCHEME) => {
            local_path(platform, rest, host).map_or(LinkTarget::Refused, LinkTarget::File)
        }
        Some((scheme, _)) if is_scheme(scheme) => LinkTarget::Address,
        _ => LinkTarget::Refused,
    }
}

/// Tells whether a text before a colon is a scheme and not a drive letter.
///
/// # Arguments
/// * `text` - The text.
///
/// # Returns
/// True for a letter followed by letters, digits, `+`, `-` or `.`.
fn is_scheme(text: &str) -> bool {
    text.len() >= MIN_SCHEME
        && text.starts_with(|first: char| first.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// Reads the path of a file link.
///
/// # Arguments
/// * `platform` - The system.
/// * `rest` - The link after `file:`.
/// * `host` - This computer's name.
///
/// # Returns
/// The path as the system writes it, or `None` when it is relative, broken or on another computer.
fn local_path(platform: Platform, rest: &str, host: Option<&str>) -> Option<String> {
    let path = match rest.strip_prefix("//") {
        Some(rest) => {
            let (owner, _) = rest.split_once('/')?;
            let here = owner.is_empty()
                || owner.eq_ignore_ascii_case(LOCAL_HOST)
                || host.is_some_and(|host| owner.eq_ignore_ascii_case(host));
            here.then(|| &rest[owner.len()..])?
        }
        None => rest,
    };
    let path = decode(path.split(['?', '#']).next()?)?;
    let path = match platform {
        Platform::MacOs => path,
        Platform::Windows => path.strip_prefix('/')?.replace('/', "\\"),
    };
    is_local(platform, &path).then_some(path)
}

/// Replaces the `%xx` escapes of a link.
///
/// # Arguments
/// * `text` - The escaped text.
///
/// # Returns
/// The text, or `None` for a broken escape, a NUL or bytes that are not UTF-8.
fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        let (byte, after) = match (first, tail) {
            (b'%', [high, low, after @ ..]) => {
                let digit = |byte: &u8| char::from(*byte).to_digit(16);
                (u8::try_from(digit(high)? * 16 + digit(low)?).ok()?, after)
            }
            (b'%', _) => return None,
            _ => (*first, tail),
        };
        bytes.push(byte);
        rest = after;
    }
    String::from_utf8(bytes)
        .ok()
        .filter(|text| !text.contains('\0'))
}

/// Tells whether a path is on one of this computer's own drives.
///
/// # Arguments
/// * `platform` - The system.
/// * `path` - The path, also in the `\\?\` form Windows gives resolved paths.
///
/// # Returns
/// False for a relative path and for `\\server\share`.
pub fn is_local(platform: Platform, path: &str) -> bool {
    let plain = path.strip_prefix(VERBATIM).unwrap_or(path);
    let network = platform == Platform::Windows && plain.starts_with(['\\', '/']);
    is_absolute(platform, plain) && !network
}

/// Tells from its name whether opening a file or a folder starts something instead of showing it.
///
/// # Arguments
/// * `platform` - The system.
/// * `path` - The path.
///
/// # Returns
/// True for programs, scripts the system runs, installers and shortcuts, and for names Windows would read differently.
pub fn starts_program(platform: Platform, path: &str) -> bool {
    let path = path.trim_end_matches(['/', separator(platform)]);
    let name = path
        .rsplit(['/', separator(platform)])
        .next()
        .unwrap_or(path);
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    let known: &[&str] = match platform {
        Platform::MacOs => &MAC_PROGRAMS,
        Platform::Windows => &WINDOWS_PROGRAMS,
    };
    let disguised = platform == Platform::Windows
        && path.len() > name.len()
        && (name.ends_with(['.', ' ']) || name.contains(':'));
    disguised || extension.is_some_and(|extension| known.contains(&extension.as_str()))
}

#[cfg(test)]
mod tests {
    use super::Platform::{MacOs, Windows};
    use super::*;

    fn file(platform: Platform, link: &str) -> Option<String> {
        match link_target(platform, link, Some("My-Mac.local")) {
            LinkTarget::File(path) => Some(path),
            LinkTarget::Address | LinkTarget::Refused => None,
        }
    }

    #[test]
    fn web_addresses_pass_and_bare_paths_do_not() {
        for link in ["https://a.io", "mailto:x@a.io", "vscode://file/x"] {
            assert_eq!(link_target(MacOs, link, None), LinkTarget::Address);
            assert_eq!(link_target(Windows, link, None), LinkTarget::Address);
        }
        for link in [
            "",
            "/bin/ls",
            "C:\\Windows\\notepad.exe",
            "c:/x.exe",
            "\\\\server\\share\\x.exe",
            "//server/share",
            ":x",
            "1a://x",
        ] {
            assert_eq!(link_target(Windows, link, None), LinkTarget::Refused);
            assert_eq!(link_target(MacOs, link, None), LinkTarget::Refused);
        }
    }

    #[test]
    fn local_files_are_read_with_or_without_this_computers_name() {
        for link in [
            "file:///Users/a/my%20file.txt",
            "FILE://localhost/Users/a/my%20file.txt",
            "file://my-mac.local/Users/a/my file.txt#L3",
            "file:/Users/a/my%20file.txt?x=1",
        ] {
            assert_eq!(
                file(MacOs, link).as_deref(),
                Some("/Users/a/my file.txt"),
                "{link}"
            );
        }
        assert_eq!(
            file(Windows, "file:///C:/Users/a%20b/%C3%B1.txt").as_deref(),
            Some("C:\\Users\\a b\\ñ.txt")
        );
        assert_eq!(
            file(Windows, "file://my-mac.local/c:/x").as_deref(),
            Some("c:\\x")
        );
    }

    #[test]
    fn network_paths_and_broken_links_are_refused() {
        for link in [
            "file://server/share/x.txt",
            "file://10.0.0.1/x",
            "file:x.txt",
            "file://",
            "file:///x%00.txt",
            "file:///x%2",
            "file:///x%zz",
            "file:///%FF",
        ] {
            assert_eq!(file(MacOs, link), None, "{link}");
            assert_eq!(file(Windows, link), None, "{link}");
        }
        for link in [
            "file://server/share/x.exe",
            "file://///server/share/x.txt",
            "file:////server/share/x.txt",
            "file:///%5C%5Cserver%5Cshare%5Cx.txt",
            "file:///\\\\server\\share",
            "file:///%2F%2Fserver/x",
            "file:///Users/a",
            "file:///C:x.txt",
        ] {
            assert_eq!(file(Windows, link), None, "{link}");
        }
        assert!(is_local(Windows, "\\\\?\\C:\\x"));
        assert!(!is_local(Windows, "\\\\?\\UNC\\server\\x"));
        assert!(!is_local(Windows, "\\\\.\\pipe\\x"));
        assert!(!is_local(MacOs, "x"));
    }

    #[test]
    fn programs_are_told_by_name_on_each_system() {
        for path in [
            "/Applications/Calculator.app",
            "/Applications/Calculator.APP/",
            "/x/run.command",
            "/x/a.term",
            "/x/a.terminal",
            "/x/a.pkg",
            "/x/a.dylib",
            "/x/a.webloc",
            "/x/a.vncloc",
            "/x/a.mailloc",
            "/x/a.newsloc",
        ] {
            assert!(starts_program(MacOs, path), "{path}");
        }
        for path in ["/x/a.txt", "/x/app", "/x/a.exe", "/x.app/readme.md", "/"] {
            assert!(!starts_program(MacOs, path), "{path}");
        }
        for path in [
            "C:\\x\\a.EXE",
            "C:\\x\\a.exe.",
            "C:\\x\\a.exe ",
            "C:\\x\\a.txt:b.exe",
            "C:\\x\\a.txt:b",
            "C:\\x\\a.lnk",
            "C:\\x\\a.ps1",
            "C:/x/a.bat",
        ] {
            assert!(starts_program(Windows, path), "{path}");
        }
        for path in ["C:\\x\\a.txt", "C:\\x.exe\\readme", "C:\\", "C:\\x\\exe"] {
            assert!(!starts_program(Windows, path), "{path}");
        }
        assert!(MAC_PROGRAMS.is_sorted() && WINDOWS_PROGRAMS.is_sorted());
    }
}
