pub const OFFICIAL_BUILD: bool = is_marked(option_env!("RUSTLE_OFFICIAL_BUILD"));
pub const TEST_COPY: bool = is_marked(option_env!("RUSTLE_TEST_COPY"));
pub const TEST_COPY_NAME: &str = "Rustle Test";
pub const THROWAWAY_CERTIFICATE: &str = match option_env!("RUSTLE_UPDATE_CERTIFICATE") {
    Some(certificate) => certificate,
    None => "",
};
pub const UPDATES_ITSELF: bool =
    updates_itself(OFFICIAL_BUILD, TEST_COPY, !THROWAWAY_CERTIFICATE.is_empty());

/// Decides which builds replace themselves with a newer release.
///
/// # Arguments
/// * `official` - Whether the release workflow made the build.
/// * `test_copy` - Whether it is `Rustle Test`, which no release holds.
/// * `throwaway` - Whether it trusts a certificate made for tests instead of Rustle's.
///
/// # Returns
/// True for an official build and for one that tests the updater.
///
/// # Panics
/// Stops the compilation of an official build that would trust a throwaway certificate.
const fn updates_itself(official: bool, test_copy: bool, throwaway: bool) -> bool {
    assert!(
        !(official && throwaway),
        "an official build trusts Rustle's certificate alone"
    );
    (official || throwaway) && !test_copy
}

/// Tells whether the build was started with a mark.
///
/// # Arguments
/// * `mark` - The value of the mark's variable at build time.
///
/// # Returns
/// True for `1` alone.
const fn is_marked(mark: Option<&str>) -> bool {
    match mark {
        Some(mark) => matches!(mark.as_bytes(), b"1"),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_builds_and_those_that_test_updates_replace_themselves() {
        for (official, test_copy, throwaway, expected) in [
            (true, false, false, true),
            (false, false, true, true),
            (false, false, false, false),
            (true, true, false, false),
            (false, true, true, false),
            (false, true, false, false),
        ] {
            assert_eq!(updates_itself(official, test_copy, throwaway), expected);
        }
    }

    #[test]
    #[should_panic(expected = "Rustle's certificate alone")]
    fn an_official_build_never_trusts_a_throwaway_certificate() {
        updates_itself(true, false, true);
    }

    #[test]
    fn only_a_one_marks_a_build() {
        assert!(is_marked(Some("1")));
        for mark in [None, Some(""), Some("0"), Some("true")] {
            assert!(!is_marked(mark), "{mark:?}");
        }
    }
}
