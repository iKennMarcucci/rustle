use rustle_core::platform::Platform;
use serde_json::Value;

use crate::channel::Channel;
use crate::problem::Problem;
use crate::version::Version;

pub const MAX_ASSET_BYTES: u64 = 200 * 1024 * 1024;
pub const MAX_FEED_BYTES: u64 = 1024 * 1024;

const GITHUB_FEED: &str = "https://api.github.com/repos/iKennMarcucci/rustle/releases?per_page=20";
const GITHUB_DOWNLOADS: &str = "https://github.com/iKennMarcucci/rustle/releases/download/";
const GITHUB_PAGES: &str = "https://github.com/iKennMarcucci/rustle/releases/tag/";
const CUSTOM_SCHEMES: [&str; 4] = [
    "https://",
    "http://127.0.0.1:",
    "http://localhost:",
    "file:///",
];
const DIGEST_PREFIX: &str = "sha256:";
const DIGEST_LENGTH: usize = 64;
const SIGNATURE_SUFFIX: &str = ".p7s";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub feed_url: String,
    pub download_prefix: String,
    pub page_prefix: String,
    pub platform: Platform,
}

impl Origin {
    /// Names Rustle's releases on GitHub.
    ///
    /// # Returns
    /// The feed, the download prefix and the release page prefix.
    pub fn github() -> Self {
        Self {
            feed_url: GITHUB_FEED.into(),
            download_prefix: GITHUB_DOWNLOADS.into(),
            page_prefix: GITHUB_PAGES.into(),
            platform: Platform::MacOs,
        }
    }

    /// Names another place that serves a feed with its downloads beside it, as tests do.
    ///
    /// # Arguments
    /// * `feed_url` - An `https://`, loopback `http://` or `file:///` address of the feed.
    ///
    /// # Returns
    /// The origin whose downloads and pages live in the feed's folder, or `None` for any other address.
    pub fn custom(feed_url: &str) -> Option<Self> {
        let plain = feed_url
            .bytes()
            .all(|byte| byte.is_ascii_graphic() && !b"\"'\\<>`{}|^".contains(&byte));
        let known = CUSTOM_SCHEMES
            .iter()
            .any(|scheme| feed_url.starts_with(scheme));
        if !plain || !known || feed_url.contains("..") {
            return None;
        }
        let path_end = feed_url.find(['?', '#']).unwrap_or(feed_url.len());
        let folder = &feed_url[..feed_url[..path_end].rfind('/')? + 1];
        Some(Self {
            feed_url: feed_url.into(),
            download_prefix: folder.into(),
            page_prefix: folder.into(),
            platform: Platform::MacOs,
        })
    }

    /// Looks for the files of another system instead of the ones for macOS.
    ///
    /// # Arguments
    /// * `platform` - The system.
    ///
    /// # Returns
    /// The same origin for that system.
    pub fn on(self, platform: Platform) -> Self {
        Self { platform, ..self }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: Version,
    pub page_url: String,
    pub asset: Asset,
}

/// Names the disk image a version is published as.
///
/// # Arguments
/// * `version` - The version.
///
/// # Returns
/// The file name, such as `Rustle-0.5.0-arm64.dmg`.
pub fn asset_name(version: &Version) -> String {
    format!("Rustle-{version}-arm64.dmg")
}

/// Names the files a release needs for a system, the one to download first.
///
/// # Arguments
/// * `platform` - The system.
/// * `version` - The version.
///
/// # Returns
/// The disk image for macOS; for Windows the archive and the signature that travels beside it.
fn needed_files(platform: Platform, version: &Version) -> Vec<String> {
    match platform {
        Platform::MacOs => vec![asset_name(version)],
        Platform::Windows => {
            let archive = format!("Rustle-{version}-windows-x64.zip");
            let signature = format!("{archive}{SIGNATURE_SUFFIX}");
            vec![archive, signature]
        }
    }
}

/// Reads the releases a feed announces, leaving out every entry Rustle could not install.
///
/// # Arguments
/// * `body` - The feed's JSON text, shaped like GitHub's list of releases.
/// * `origin` - Where the feed came from; download and page addresses are built from it, never taken from the feed.
///
/// # Returns
/// The usable releases, in the feed's order.
///
/// # Errors
/// Returns `Problem::FeedUnreadable` when the text is not a JSON list.
pub fn parse(body: &str, origin: &Origin) -> Result<Vec<Release>, Problem> {
    let feed: Value = serde_json::from_str(body).map_err(|_| Problem::FeedUnreadable)?;
    let entries = feed.as_array().ok_or(Problem::FeedUnreadable)?;
    Ok(entries
        .iter()
        .filter_map(|entry| release(entry, origin))
        .collect())
}

/// Reads one feed entry.
///
/// # Arguments
/// * `entry` - The entry.
/// * `origin` - Where the feed came from.
///
/// # Returns
/// The release, or `None` for a draft, a tag that is not exactly a version, or an entry without usable files for the system.
fn release(entry: &Value, origin: &Origin) -> Option<Release> {
    if entry.get("draft").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let tag = entry.get("tag_name")?.as_str()?;
    let version = Version::parse(tag)?;
    if tag != format!("v{version}") && tag != version.to_string() {
        return None;
    }
    let assets = entry.get("assets")?.as_array()?;
    let mut needed = needed_files(origin.platform, &version)
        .into_iter()
        .map(|name| {
            let listed = |asset: &&Value| asset.get("name").and_then(Value::as_str) == Some(&name);
            Some((assets.iter().find(listed)?, name.clone()))
        })
        .collect::<Option<Vec<_>>>()?
        .into_iter();
    let (listed, name) = needed.next()?;
    let size = listed.get("size")?.as_u64()?;
    if size == 0 || size > MAX_ASSET_BYTES {
        return None;
    }
    let sha256 = match listed.get("digest") {
        None | Some(Value::Null) => None,
        Some(digest) => Some(digest_hex(digest.as_str()?)?),
    };
    Some(Release {
        page_url: format!("{}{tag}", origin.page_prefix),
        asset: Asset {
            url: format!("{}{tag}/{name}", origin.download_prefix),
            name,
            size,
            sha256,
        },
        version,
    })
}

/// Reads the hash out of an asset digest.
///
/// # Arguments
/// * `digest` - The text, such as `sha256:ab12…`.
///
/// # Returns
/// The 64 lowercase hexadecimal digits, or `None` for any other text.
fn digest_hex(digest: &str) -> Option<String> {
    let hex = digest.strip_prefix(DIGEST_PREFIX)?;
    let valid = hex.len() == DIGEST_LENGTH
        && hex
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
    valid.then(|| hex.to_string())
}

/// Picks the release to offer.
///
/// # Arguments
/// * `releases` - The releases a feed announced.
/// * `running` - The version that is running.
/// * `channel` - The channel followed.
/// * `skipped` - A version the user chose not to be told about.
/// * `manual` - Whether the user asked for this check, which shows a skipped version again.
///
/// # Returns
/// The newest release that is newer than the running version and on the channel, if any.
pub fn select(
    releases: &[Release],
    running: &Version,
    channel: Channel,
    skipped: Option<&Version>,
    manual: bool,
) -> Option<Release> {
    releases
        .iter()
        .filter(|release| channel.allows(&release.version) && release.version > *running)
        .filter(|release| manual || Some(&release.version) != skipped)
        .max_by(|left, right| left.version.cmp(&right.version))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HASH: &str = "932863ef0a6c0b5d6f1f4b1c2d3e4f5061728394a5b6c7d8e9f0a1b2c3d41f6b";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap_or_else(|| panic!("{text} should parse"))
    }

    fn entry(tag: &str, draft: bool, assets: &str) -> String {
        format!(
            "{{\"tag_name\":\"{tag}\",\"draft\":{draft},\"prerelease\":false,\"html_url\":\"https://evil.example/x\",\"body\":\"notes\",\"assets\":[{assets}]}}"
        )
    }

    fn asset(name: &str, size: &str, digest: &str) -> String {
        format!(
            "{{\"name\":\"{name}\",\"size\":{size},\"digest\":{digest},\"browser_download_url\":\"https://evil.example/{name}\"}}"
        )
    }

    fn good(tag: &str) -> String {
        let plain = tag.trim_start_matches('v');
        entry(
            tag,
            false,
            &format!(
                "{},{}",
                asset(&format!("Rustle-{plain}-arm64.dmg.sha256"), "97", "null"),
                asset(
                    &format!("Rustle-{plain}-arm64.dmg"),
                    "5236631",
                    &format!("\"sha256:{HASH}\"")
                )
            ),
        )
    }

    fn feed(entries: &[String]) -> String {
        format!("[{}]", entries.join(","))
    }

    #[test]
    fn a_release_is_read_with_addresses_built_from_the_origin() {
        let releases = parse(&feed(&[good("v0.5.1")]), &Origin::github()).unwrap();
        assert_eq!(
            releases,
            vec![Release {
                version: version("0.5.1"),
                page_url: "https://github.com/iKennMarcucci/rustle/releases/tag/v0.5.1".into(),
                asset: Asset {
                    name: "Rustle-0.5.1-arm64.dmg".into(),
                    url: "https://github.com/iKennMarcucci/rustle/releases/download/v0.5.1/Rustle-0.5.1-arm64.dmg".into(),
                    size: 5_236_631,
                    sha256: Some(HASH.into()),
                },
            }]
        );
    }

    #[test]
    fn windows_files_in_a_release_change_nothing_for_macos() {
        let digest = format!("\"sha256:{HASH}\"");
        let windows = |plain: &str| {
            [".zip", ".zip.p7s", "-setup.exe", "-setup.exe.p7s"]
                .map(|end| asset(&format!("Rustle-{plain}-windows-x64{end}"), "10", &digest))
                .join(",")
        };
        let mac = |plain: &str| asset(&format!("Rustle-{plain}-arm64.dmg"), "5236631", &digest);
        let both = entry(
            "v0.6.0",
            false,
            &format!("{},{}", windows("0.6.0"), mac("0.6.0")),
        );
        let only_windows = entry("v0.7.0-alpha.1", false, &windows("0.7.0-alpha.1"));
        let releases = parse(
            &feed(&[only_windows, both, good("v0.5.0")]),
            &Origin::github(),
        )
        .unwrap();
        let versions: Vec<&Version> = releases.iter().map(|release| &release.version).collect();
        assert_eq!(versions, [&version("0.6.0"), &version("0.5.0")]);
        assert_eq!(releases[0].asset.name, "Rustle-0.6.0-arm64.dmg");
        assert_eq!(releases[0].asset.size, 5_236_631);
        let offered = select(
            &releases,
            &version("0.5.0"),
            Channel::Prerelease,
            None,
            true,
        );
        assert_eq!(offered.unwrap().version, version("0.6.0"));
    }

    #[test]
    fn windows_takes_signed_archives_and_ignores_the_files_of_macos() {
        let digest = format!("\"sha256:{HASH}\"");
        let file = |name: String| asset(&name, "6000000", &digest);
        let archive = |plain: &str| file(format!("Rustle-{plain}-windows-x64.zip"));
        let signature = |plain: &str| file(format!("Rustle-{plain}-windows-x64.zip.p7s"));
        let both = |plain: &str| format!("{},{}", signature(plain), archive(plain));
        let body = feed(&[
            good("v0.9.0"),
            entry("v0.8.0", false, &archive("0.8.0")),
            entry("v0.7.0", false, &signature("0.7.0")),
            entry("v0.6.2", true, &both("0.6.2")),
            entry("v0.6.1", false, &both("0.6.1")),
        ]);
        let origin = Origin::github().on(Platform::Windows);
        let releases = parse(&body, &origin).unwrap();
        assert_eq!(
            releases,
            vec![Release {
                version: version("0.6.1"),
                page_url: "https://github.com/iKennMarcucci/rustle/releases/tag/v0.6.1".into(),
                asset: Asset {
                    name: "Rustle-0.6.1-windows-x64.zip".into(),
                    url: "https://github.com/iKennMarcucci/rustle/releases/download/v0.6.1/Rustle-0.6.1-windows-x64.zip".into(),
                    size: 6_000_000,
                    sha256: Some(HASH.into()),
                },
            }]
        );
        let on_macos = parse(&body, &Origin::github()).unwrap();
        assert_eq!(on_macos.len(), 1);
        assert_eq!(on_macos[0].version, version("0.9.0"));
    }

    #[test]
    fn entries_rustle_could_not_install_are_left_out() {
        let name = "Rustle-0.5.1-arm64.dmg";
        let digest = format!("\"sha256:{HASH}\"");
        let skipped = [
            entry("v0.5.1", true, &asset(name, "10", &digest)),
            entry("nightly", false, &asset(name, "10", &digest)),
            entry("v0.5.1+build", false, &asset(name, "10", &digest)),
            entry("V0.5.1", false, &asset(name, "10", &digest)),
            entry("v0.5.1/../x", false, &asset(name, "10", &digest)),
            entry("v0.5.1", false, ""),
            entry(
                "v0.5.1",
                false,
                &asset("Rustle-0.5.2-arm64.dmg", "10", &digest),
            ),
            entry(
                "v0.5.1",
                false,
                &asset("rustle-0.5.1-arm64.dmg", "10", &digest),
            ),
            entry("v0.5.1", false, &asset(name, "0", &digest)),
            entry("v0.5.1", false, &asset(name, "209715201", &digest)),
            entry("v0.5.1", false, &asset(name, "-5", &digest)),
            entry("v0.5.1", false, &asset(name, "\"10\"", &digest)),
            entry("v0.5.1", false, &asset(name, "10", "\"md5:abc\"")),
            entry(
                "v0.5.1",
                false,
                &asset(name, "10", &format!("\"sha256:{}\"", &HASH[1..])),
            ),
            entry(
                "v0.5.1",
                false,
                &asset(name, "10", &format!("\"sha256:{}\"", HASH.to_uppercase())),
            ),
            entry("v0.5.1", false, &asset(name, "10", "17")),
            "{\"tag_name\":\"v0.5.1\",\"assets\":[]}".to_string(),
            "{\"tag_name\":7,\"draft\":false,\"assets\":[]}".to_string(),
            "\"text\"".to_string(),
            "null".to_string(),
        ];
        for one in &skipped {
            assert_eq!(
                parse(&feed(std::slice::from_ref(one)), &Origin::github()),
                Ok(Vec::new()),
                "{one}"
            );
        }
        let mixed = parse(
            &feed(&[skipped[0].clone(), good("v0.5.2"), skipped[5].clone()]),
            &Origin::github(),
        )
        .unwrap();
        assert_eq!(mixed.len(), 1);
        assert_eq!(mixed[0].version, version("0.5.2"));
    }

    #[test]
    fn a_missing_digest_is_allowed_and_a_tag_may_drop_the_v() {
        let body = feed(&[entry(
            "0.5.1-rc.1",
            false,
            &asset("Rustle-0.5.1-rc.1-arm64.dmg", "10", "null"),
        )]);
        let releases = parse(&body, &Origin::github()).unwrap();
        assert_eq!(releases[0].asset.sha256, None);
        assert!(
            releases[0]
                .asset
                .url
                .ends_with("/download/0.5.1-rc.1/Rustle-0.5.1-rc.1-arm64.dmg")
        );
    }

    #[test]
    fn a_body_that_is_not_a_list_is_unreadable() {
        for body in ["", "{}", "{\"message\":\"rate limit\"}", "<html>", "[", "7"] {
            assert_eq!(
                parse(body, &Origin::github()),
                Err(Problem::FeedUnreadable),
                "{body}"
            );
        }
        assert_eq!(parse("[]", &Origin::github()), Ok(Vec::new()));
    }

    #[test]
    fn another_origin_serves_downloads_beside_its_feed() {
        let origin = Origin::custom("file:///tmp/feed/releases.json").unwrap();
        assert_eq!(origin.download_prefix, "file:///tmp/feed/");
        let releases = parse(&feed(&[good("v0.5.1")]), &origin).unwrap();
        assert_eq!(
            releases[0].asset.url,
            "file:///tmp/feed/v0.5.1/Rustle-0.5.1-arm64.dmg"
        );
        assert_eq!(releases[0].page_url, "file:///tmp/feed/v0.5.1");
        assert_eq!(
            Origin::custom("http://127.0.0.1:8123/a/feed?per_page=20")
                .unwrap()
                .download_prefix,
            "http://127.0.0.1:8123/a/"
        );
        assert!(Origin::custom("https://example.org/feed.json").is_some());
        for refused in [
            "http://example.org/feed.json",
            "http://127.0.0.1.evil.org/feed",
            "ftp://127.0.0.1/feed",
            "file://host/feed.json",
            "file:///tmp/../etc/feed.json",
            "file:///tmp/fe ed.json",
            "file:///tmp/feed\".json",
            "feed.json",
            "",
        ] {
            assert_eq!(Origin::custom(refused), None, "{refused}");
        }
    }

    #[test]
    fn the_newest_release_on_the_channel_is_offered() {
        let origin = Origin::github();
        let releases = parse(
            &feed(&[
                good("v0.5.1"),
                good("v0.6.0-rc.1"),
                good("v0.5.2"),
                good("v0.4.0"),
                good("v0.5.0"),
            ]),
            &origin,
        )
        .unwrap();
        let running = version("0.5.0");
        let pick = |channel, skipped: Option<&str>, manual| {
            let skipped = skipped.map(version);
            select(&releases, &running, channel, skipped.as_ref(), manual)
                .map(|release| release.version.to_string())
        };
        assert_eq!(pick(Channel::Stable, None, false), Some("0.5.2".into()));
        assert_eq!(
            pick(Channel::Prerelease, None, false),
            Some("0.6.0-rc.1".into())
        );
        assert_eq!(
            pick(Channel::Stable, Some("0.5.2"), false),
            Some("0.5.1".into())
        );
        assert_eq!(
            pick(Channel::Stable, Some("0.5.2"), true),
            Some("0.5.2".into())
        );
        assert_eq!(
            select(&releases, &version("0.5.2"), Channel::Stable, None, true),
            None
        );
        assert_eq!(
            select(
                &releases,
                &version("0.6.0-rc.1"),
                Channel::Stable,
                None,
                true
            ),
            None
        );
        assert_eq!(select(&[], &running, Channel::Prerelease, None, true), None);
    }
}
