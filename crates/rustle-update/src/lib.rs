#![forbid(unsafe_code)]

mod channel;
mod check;
mod eligibility;
pub mod fakes;
mod feed;
mod machine;
mod memory;
mod ports;
mod problem;
mod schedule;
mod version;

pub use channel::Channel;
pub use check::{Checked, check, gate};
pub use eligibility::{
    BundleFacts, Install, Reason, bundle_of, decide, is_translocated, staging_path,
};
pub use feed::{
    Asset, MAX_ASSET_BYTES, MAX_FEED_BYTES, Origin, Release, asset_name, parse, select,
};
pub use machine::{Effect, Event, Notice, UpdateState, step};
pub use memory::{MAX_ETAG_CHARS, UpdateMemory, usable_etag};
pub use ports::{BundleProbe, Downloader, FeedReply, Installer, MemoryRepo, ReleaseFeed, Verifier};
pub use problem::{Problem, Stage};
pub use schedule::{LAUNCH_DELAY_SECS, LAUNCH_GAP_SECS, Moment, RUNNING_GAP_SECS, TICK_SECS, due};
pub use version::Version;
