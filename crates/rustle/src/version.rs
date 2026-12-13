pub const VERSION: &str = chosen(option_env!("RUSTLE_BUILD_VERSION"));

/// Picks the version this build reports.
///
/// # Arguments
/// * `requested` - The packaging override, when the build set one.
///
/// # Returns
/// The override unless it is missing or empty, else the crate version.
const fn chosen(requested: Option<&'static str>) -> &'static str {
    match requested {
        Some(version) if !version.is_empty() => version,
        _ => env!("CARGO_PKG_VERSION"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_override_wins_unless_it_is_empty() {
        assert_eq!(chosen(Some("0.5.0-alpha.2")), "0.5.0-alpha.2");
        assert_eq!(chosen(Some("")), env!("CARGO_PKG_VERSION"));
        assert_eq!(chosen(None), env!("CARGO_PKG_VERSION"));
    }
}
