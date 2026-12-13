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
}

impl Problem {
    pub const ALL: [Problem; 13] = [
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
    ];
}
