use crate::version::Version;

pub const MAX_ETAG_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateMemory {
    pub last_check: Option<u64>,
    pub etag: Option<String>,
    pub skipped: Option<Version>,
    pub staged: Option<Version>,
}

impl UpdateMemory {
    /// Drops a tag that could not be sent back as a header.
    ///
    /// # Returns
    /// The memory with the tag kept only when it is short, printable ASCII.
    pub fn cleaned(mut self) -> Self {
        self.etag = self.etag.filter(|etag| usable_etag(etag));
        self
    }
}

/// Tells whether a feed tag is safe to send back in a request header.
///
/// # Arguments
/// * `etag` - The tag as the server gave it.
///
/// # Returns
/// True for a short text of printable ASCII.
pub fn usable_etag(etag: &str) -> bool {
    !etag.is_empty()
        && etag.len() <= MAX_ETAG_CHARS
        && etag
            .bytes()
            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_header_safe_tag_is_kept() {
        for good in ["W/\"abc123\"", "\"5d8c72a5edda8d6a:0\"", "x"] {
            assert!(usable_etag(good), "{good}");
        }
        let long = "a".repeat(MAX_ETAG_CHARS + 1);
        for bad in ["", "a\nInjected: 1", "tab\there", "ñ", long.as_str()] {
            assert!(!usable_etag(bad), "{bad}");
        }
        let memory = UpdateMemory {
            last_check: Some(5),
            etag: Some("bad\r\n".into()),
            skipped: None,
            staged: None,
        };
        assert_eq!(
            memory.cleaned(),
            UpdateMemory {
                last_check: Some(5),
                ..UpdateMemory::default()
            }
        );
    }
}
