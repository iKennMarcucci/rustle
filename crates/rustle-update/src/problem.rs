use rustle_core::i18n::Text;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Stage {
    Check,
    Download,
    Verify,
    Install,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Problem {
    Offline,
    RateLimited,
    FeedUnreadable,
    DownloadFailed,
    SizeMismatch,
    ChecksumMismatch,
    BadSignature,
    WrongApp,
    WrongVersion,
    NotNewer,
    NoSpace,
    StageFailed,
    InstallFailed,
    FilesInUse,
}

impl Problem {
    pub const ALL: [Problem; 14] = [
        Problem::Offline,
        Problem::RateLimited,
        Problem::FeedUnreadable,
        Problem::DownloadFailed,
        Problem::SizeMismatch,
        Problem::ChecksumMismatch,
        Problem::BadSignature,
        Problem::WrongApp,
        Problem::WrongVersion,
        Problem::NotNewer,
        Problem::NoSpace,
        Problem::StageFailed,
        Problem::InstallFailed,
        Problem::FilesInUse,
    ];

    /// Names the text that explains the problem.
    ///
    /// # Returns
    /// The text key.
    pub fn text(self) -> Text {
        match self {
            Problem::Offline => Text::ProblemOffline,
            Problem::RateLimited => Text::ProblemRateLimited,
            Problem::FeedUnreadable => Text::ProblemFeedUnreadable,
            Problem::DownloadFailed => Text::ProblemDownloadFailed,
            Problem::SizeMismatch => Text::ProblemSizeMismatch,
            Problem::ChecksumMismatch => Text::ProblemChecksumMismatch,
            Problem::BadSignature => Text::ProblemBadSignature,
            Problem::WrongApp => Text::ProblemWrongApp,
            Problem::WrongVersion => Text::ProblemWrongVersion,
            Problem::NotNewer => Text::ProblemNotNewer,
            Problem::NoSpace => Text::ProblemNoSpace,
            Problem::StageFailed => Text::ProblemStageFailed,
            Problem::InstallFailed => Text::ProblemInstallFailed,
            Problem::FilesInUse => Text::ProblemFilesInUse,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use rustle_core::i18n::{Language, text};
    use rustle_core::platform::Platform;

    use super::*;
    use crate::eligibility::Reason;

    #[test]
    fn every_problem_and_reason_reads_differently_in_both_languages() {
        let keys: Vec<Text> = Problem::ALL
            .into_iter()
            .map(Problem::text)
            .chain(Reason::ALL.into_iter().map(Reason::text))
            .collect();
        for language in Language::ALL {
            let shown: HashSet<&str> = keys
                .iter()
                .map(|key| text(Platform::MacOs, language, *key))
                .collect();
            assert_eq!(shown.len(), keys.len(), "{language:?}");
        }
    }
}
