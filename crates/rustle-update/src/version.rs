use std::cmp::Ordering;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Identifier {
    Number(u64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pre: Vec<Identifier>,
}

impl Version {
    /// Reads a SemVer 2.0 version, with an optional leading `v`; build metadata is dropped.
    ///
    /// # Arguments
    /// * `text` - The text, such as `0.5.0`, `v0.5.0-rc.1` or `1.0.0+build.7`.
    ///
    /// # Returns
    /// The version, or `None` when the text is not one.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let (text, build) = match text.split_once('+') {
            Some((text, build)) => (text, Some(build)),
            None => (text, None),
        };
        if build.is_some_and(|build| !build.split('.').all(is_identifier)) {
            return None;
        }
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };
        let mut numbers = core.split('.').map(number);
        let (major, minor, patch) = (numbers.next()??, numbers.next()??, numbers.next()??);
        if numbers.next().is_some() {
            return None;
        }
        let pre = match pre {
            Some(pre) => pre.split('.').map(identifier).collect::<Option<Vec<_>>>()?,
            None => Vec::new(),
        };
        Some(Self {
            major,
            minor,
            patch,
            pre,
        })
    }

    /// Tells whether the version is a pre-release, such as `0.5.0-rc.1`.
    ///
    /// # Returns
    /// True when it has a pre-release part.
    pub fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

/// Reads a number with no sign and no leading zero.
///
/// # Arguments
/// * `text` - The digits.
///
/// # Returns
/// The number, or `None` for anything else.
fn number(text: &str) -> Option<u64> {
    let plain = !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok()).flatten()
}

/// Tells whether a text is made of letters, digits and hyphens only.
///
/// # Arguments
/// * `text` - One dot-separated part.
///
/// # Returns
/// True when it is not empty and has no other character.
fn is_identifier(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

/// Reads one pre-release identifier.
///
/// # Arguments
/// * `text` - One dot-separated part of the pre-release.
///
/// # Returns
/// A number when it is all digits, a text otherwise; `None` when it is empty, has other characters or is a number with a leading zero.
fn identifier(text: &str) -> Option<Identifier> {
    if !is_identifier(text) {
        return None;
    }
    if text.bytes().all(|byte| byte.is_ascii_digit()) {
        number(text).map(Identifier::Number)
    } else {
        Some(Identifier::Text(text.to_string()))
    }
}

impl Ord for Identifier {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Identifier::Number(left), Identifier::Number(right)) => left.cmp(right),
            (Identifier::Number(_), Identifier::Text(_)) => Ordering::Less,
            (Identifier::Text(_), Identifier::Number(_)) => Ordering::Greater,
            (Identifier::Text(left), Identifier::Text(right)) => left.cmp(right),
        }
    }
}

impl PartialOrd for Identifier {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)?;
        for (index, part) in self.pre.iter().enumerate() {
            formatter.write_str(if index == 0 { "-" } else { "." })?;
            match part {
                Identifier::Number(number) => write!(formatter, "{number}")?,
                Identifier::Text(text) => formatter.write_str(text)?,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    #[test]
    fn versions_parse_and_print_back() {
        for text in [
            "0.5.0",
            "1.20.3",
            "0.5.0-rc.1",
            "0.5.0-alpha.10",
            "2.0.0-x-y.7",
            "1.0.0-0.3.7",
        ] {
            assert_eq!(version(text).to_string(), text);
        }
        assert_eq!(version("v0.5.0-rc.1").to_string(), "0.5.0-rc.1");
        assert_eq!(version("1.0.0+build.7").to_string(), "1.0.0");
        assert_eq!(version("1.0.0-rc.1+sha.abc"), version("1.0.0-rc.1"));
    }

    #[test]
    fn anything_else_is_not_a_version() {
        for text in [
            "",
            "v",
            "0.5",
            "0.5.0.1",
            "vv0.5.0",
            "0.05.0",
            "0.5.0-",
            "0.5.0-rc..1",
            "0.5.0-rc_1",
            "a.b.c",
            "0.5.0 ",
            " 0.5.0",
            "0.5.0-01",
            "0.5.0+",
            "0.5.0+a..b",
            "-1.0.0",
            "1.0.0-é",
            "99999999999999999999.0.0",
            "latest",
        ] {
            assert_eq!(Version::parse(text), None, "{text}");
        }
    }

    #[test]
    fn order_follows_semver_precedence() {
        let ordered = [
            "0.4.9",
            "0.5.0-alpha",
            "0.5.0-alpha.1",
            "0.5.0-alpha.2",
            "0.5.0-alpha.10",
            "0.5.0-alpha.beta",
            "0.5.0-beta",
            "0.5.0-rc.1",
            "0.5.0-rc.9",
            "0.5.0-rc.10",
            "0.5.0",
            "0.5.1",
            "0.10.0",
            "1.0.0-0",
            "1.0.0",
        ];
        for pair in ordered.windows(2) {
            assert!(
                version(pair[0]) < version(pair[1]),
                "{} < {}",
                pair[0],
                pair[1]
            );
            assert!(
                version(pair[1]) > version(pair[0]),
                "{} > {}",
                pair[1],
                pair[0]
            );
        }
        assert_eq!(version("1.0.0").cmp(&version("v1.0.0+x")), Ordering::Equal);
    }

    #[test]
    fn only_versions_with_a_pre_release_part_are_pre_releases() {
        assert!(version("0.5.0-rc.1").is_prerelease());
        assert!(!version("0.5.0").is_prerelease());
        assert!(!version("0.5.0+build").is_prerelease());
    }
}
