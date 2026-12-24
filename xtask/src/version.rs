use crate::util::XResult;

pub const BUILD_VERSION_VARIABLE: &str = "RUSTLE_BUILD_VERSION";
const WORKSPACE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Finds what keeps a text from being a version Rustle can be packaged as.
///
/// # Arguments
/// * `version` - The text, such as `0.5.0` or `0.5.0-rc.1`.
///
/// # Returns
/// The problem, or `None` for three numbers and an optional dotted pre-release part.
pub fn version_problem(version: &str) -> Option<String> {
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (version, None),
    };
    let numbers: Vec<&str> = core.split('.').collect();
    let number = |part: &&str| {
        !part.is_empty()
            && part.chars().all(|digit| digit.is_ascii_digit())
            && (*part == "0" || !part.starts_with('0'))
    };
    let identifier = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|letter| letter.is_ascii_alphanumeric() || letter == '-')
    };
    let valid = numbers.len() == 3
        && numbers.iter().all(number)
        && pre.is_none_or(|pre| pre.split('.').all(identifier));
    (!valid).then(|| format!("`{version}` is not a version like 0.5.0 or 0.5.0-rc.1"))
}

/// Picks the version to package from an override and the workspace version.
///
/// # Arguments
/// * `requested` - The override, if one is set and not empty.
///
/// # Returns
/// The override when given, else the workspace version.
///
/// # Errors
/// Returns an error when the override is not a version.
pub fn chosen_version(requested: Option<String>) -> XResult<String> {
    match requested {
        Some(version) => match version_problem(&version) {
            Some(problem) => Err(format!("{BUILD_VERSION_VARIABLE}: {problem}")),
            None => Ok(version),
        },
        None => Ok(WORKSPACE_VERSION.to_string()),
    }
}

/// Returns the version being packaged: `RUSTLE_BUILD_VERSION` when set, else the workspace version.
///
/// # Returns
/// The version text.
///
/// # Errors
/// Returns an error when the variable holds something that is not a version.
pub fn version() -> XResult<String> {
    chosen_version(
        std::env::var(BUILD_VERSION_VARIABLE)
            .ok()
            .filter(|value| !value.is_empty()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_three_numbers_and_an_optional_pre_release() {
        for version in [
            "0.5.0",
            "1.20.3",
            "0.5.0-rc.1",
            "0.5.0-alpha.10",
            "2.0.0-x-y.7",
        ] {
            assert_eq!(version_problem(version), None, "{version}");
        }
        for version in [
            "",
            "0.5",
            "0.5.0.1",
            "v0.5.0",
            "0.05.0",
            "0.5.0-",
            "0.5.0-rc..1",
            "0.5.0+build",
            "0.5.0-rc_1",
            "a.b.c",
            "0.5.0 ",
        ] {
            assert!(version_problem(version).is_some(), "{version}");
        }
    }

    #[test]
    fn an_override_replaces_the_workspace_version_only_when_it_is_a_version() {
        assert_eq!(chosen_version(None), Ok(WORKSPACE_VERSION.to_string()));
        assert_eq!(
            chosen_version(Some("0.5.0-alpha.2".to_string())),
            Ok("0.5.0-alpha.2".to_string())
        );
        assert!(chosen_version(Some("latest".to_string())).is_err());
    }
}
