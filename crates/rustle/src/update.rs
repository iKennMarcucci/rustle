use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, Global, Task};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::platform::Platform;
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::UiExt;
use rustle_update::{
    BundleProbe, Channel, Downloader, Effect, Event, Install, Installer, LAUNCH_DELAY_SECS,
    MemoryRepo, Moment, Notice, Origin, Problem, Reason, Release, ReleaseFeed, Stage, TICK_SECS,
    UpdateMemory, UpdateState, Verifier, Version, check, decide, due, step,
};

use crate::logs;
use crate::platform::{self, PLATFORM, app_dirs};
use crate::settings::writer::Writer;
use crate::settings::{SettingsCenter, disk_config};
use crate::version::VERSION;
use crate::workspace::Workspace;

pub const FEED_VARIABLE: &str = "RUSTLE_UPDATE_FEED";
const PIN: &str = match option_env!("RUSTLE_UPDATE_PIN") {
    Some(pin) if !pin.is_empty() => pin,
    _ => include_str!("../../../packaging/signing-certificate.sha1").trim_ascii(),
};
const UPDATES_DIR: &str = "updates";
const MOUNTS_DIR: &str = "mounts";
const FEED_COPY: &str = "feed.json";
const PROGRESS_EVERY: Duration = Duration::from_millis(250);
const QUIT_GRACE: Duration = Duration::from_millis(150);

pub type ToastAction = (String, fn(&mut App));

struct Ports {
    feed: Box<dyn ReleaseFeed>,
    downloader: Box<dyn Downloader>,
    verifier: Option<Box<dyn Verifier>>,
    installer: Box<dyn Installer>,
    memory: Box<dyn MemoryRepo>,
    probe: Box<dyn BundleProbe>,
}

pub struct UpdateCenter {
    state: UpdateState,
    install: Option<Install>,
    running: Version,
    origin: Origin,
    memory: UpdateMemory,
    ports: Arc<Ports>,
    updates_dir: PathBuf,
    cancel: Arc<AtomicBool>,
    writer: Writer,
    auto_failed: bool,
    announced: Vec<Version>,
    restart: bool,
    _ticker: Option<Task<()>>,
}

impl Global for UpdateCenter {}

/// Reads the current time.
///
/// # Returns
/// Seconds since the Unix epoch.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// Tells which version this copy is.
///
/// # Returns
/// The version it was built as.
pub fn own_version() -> Version {
    Version::parse(VERSION).unwrap_or_default()
}

/// Picks where updates come from.
///
/// # Arguments
/// * `custom` - The `RUSTLE_UPDATE_FEED` value, when set.
///
/// # Returns
/// That address when it is one tests may use, else Rustle's releases on GitHub.
pub fn origin_from(custom: Option<String>) -> Origin {
    custom
        .and_then(|url| Origin::custom(&url))
        .unwrap_or_else(Origin::github)
}

/// Empties the updates folder of everything but the stored feed.
///
/// # Arguments
/// * `folder` - The updates folder.
pub fn clean_cache(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        if name == FEED_COPY || name == MOUNTS_DIR {
            continue;
        }
        let path = entry.path();
        if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
            let _ = fs::remove_dir_all(&path);
        } else {
            let _ = fs::remove_file(&path);
        }
    }
}

/// Hands over to the version an update installed while this copy waited for the older one to end.
///
/// # Arguments
/// * `leave` - Stops answering later copies, so that version takes this one's place.
///
/// # Returns
/// True when it starts and this copy must end.
pub fn gives_way(leave: impl FnOnce()) -> bool {
    let gives_way = platform::gives_way(&own_version(), leave);
    if gives_way {
        logs::note("an update went in meanwhile, so the installed version starts instead");
    }
    gives_way
}

/// Finds the main window.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// Its handle, when it is open.
fn main_window(cx: &App) -> Option<gpui::WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<Workspace>())
}

impl UpdateCenter {
    /// Sets the updater up, looks at the installed bundle and starts the automatic checks.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn start(cx: &mut App) {
        let dirs = app_dirs();
        let updates_dir = dirs.cache.join(UPDATES_DIR);
        let running = own_version();
        let origin = origin_from(std::env::var(FEED_VARIABLE).ok()).on(PLATFORM);
        let installer = platform::installer(&running, crate::starts_in_background());
        let ports = Arc::new(Ports {
            feed: Box::new(platform::Feed::new(&origin.feed_url, VERSION, &updates_dir)),
            downloader: Box::new(platform::Download),
            verifier: platform::Verify::new(PIN, &updates_dir.join(MOUNTS_DIR))
                .map(|verifier| Box::new(verifier) as Box<dyn Verifier>),
            installer: Box::new(installer),
            memory: Box::new(disk_config(&dirs)),
            probe: Box::new(platform::Probe::current(PIN)),
        });
        let memory = ports.memory.load();
        cx.set_global(Self {
            state: UpdateState::Idle,
            install: None,
            running,
            origin,
            memory,
            ports,
            updates_dir,
            cancel: Arc::new(AtomicBool::new(false)),
            writer: Writer::start(),
            auto_failed: false,
            announced: Vec::new(),
            restart: false,
            _ticker: None,
        });
        Self::look_around(cx);
    }

    /// Probes the bundle, tidies the cache and restores an update left ready by the last run, then starts the ticker.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    fn look_around(cx: &mut App) {
        let center = cx.global::<Self>();
        let ports = center.ports.clone();
        let updates_dir = center.updates_dir.clone();
        let remembered = center.memory.staged.clone();
        let running = center.running.clone();
        let found = cx.background_executor().spawn(async move {
            clean_cache(&updates_dir);
            if let Some(verifier) = &ports.verifier {
                verifier.sweep();
            }
            let install = decide(&ports.probe.facts());
            let mut called_off = None;
            let restored = match &install {
                Install::Allowed { bundle, staging } => {
                    called_off = ports.installer.settle(staging, bundle);
                    let staged = remembered
                        .and_then(|_| ports.verifier.as_ref()?.staged(staging))
                        .filter(|version| *version > running);
                    if staged.is_none() {
                        ports.installer.discard(staging);
                    }
                    staged
                }
                Install::Refused(_) => None,
            };
            (install, restored, called_off)
        });
        cx.spawn(async move |cx| {
            let (install, restored, called_off) = found.await;
            cx.update(|cx| {
                let center = cx.global_mut::<Self>();
                center.install = Some(install);
                let had = center.memory.staged.is_some();
                match restored {
                    Some(version) => Self::handle(cx, Event::Restored(version)),
                    None if had => Self::run(cx, Effect::StagedVersion(None)),
                    None => {}
                }
                if let Some(problem) = called_off {
                    logs::note(format_args!("update called off: {problem:?}"));
                    Self::announce(cx, Notice::Problem(Stage::Install, problem));
                }
                Self::start_ticker(cx);
            });
        })
        .detach();
    }

    /// Runs an automatic check shortly after launch and then every hour when one is due.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    fn start_ticker(cx: &mut App) {
        let ticker = cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_secs(LAUNCH_DELAY_SECS))
                .await;
            cx.update(|cx| Self::tick(cx, Moment::Launch));
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(TICK_SECS))
                    .await;
                cx.update(|cx| Self::tick(cx, Moment::Tick));
            }
        });
        cx.global_mut::<Self>()._ticker = Some(ticker);
    }

    /// Starts an automatic check when the user allows it, the build can update itself and one is due.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `moment` - Whether Rustle has just started or has been running.
    fn tick(cx: &mut App, moment: Moment) {
        let wanted = SettingsCenter::get(cx).updates.check;
        let center = cx.global::<Self>();
        let allowed = matches!(center.install, Some(Install::Allowed { .. }));
        let quiet = matches!(center.state, UpdateState::Available(_));
        if wanted
            && allowed
            && !quiet
            && !center.state.is_busy()
            && due(now(), center.memory.last_check, center.auto_failed, moment)
        {
            Self::handle(cx, Event::Check { manual: false });
        }
    }

    /// Moves the updater one step and carries out what that step asks for.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `event` - What happened.
    fn handle(cx: &mut App, event: Event) {
        match &event {
            Event::CheckFailed(problem) => {
                logs::note(format_args!("update check failed: {problem:?}"));
            }
            Event::Failed { stage, problem } => {
                logs::note(format_args!("update failed at {stage:?}: {problem:?}"));
            }
            _ => {}
        }
        let center = cx.global_mut::<Self>();
        let state = std::mem::replace(&mut center.state, UpdateState::Idle);
        let (next, effects) = step(state, event);
        center.state = next;
        for effect in effects {
            Self::run(cx, effect);
        }
    }

    /// Carries out one effect.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `effect` - What to do.
    fn run(cx: &mut App, effect: Effect) {
        match effect {
            Effect::Fetch { manual } => Self::fetch(cx, manual),
            Effect::Download(release) => Self::download(cx, release),
            Effect::Verify(release) => Self::verify(cx, release),
            Effect::Abort => cx.global::<Self>().cancel.store(true, Ordering::Relaxed),
            Effect::Clean => {
                let folder = cx.global::<Self>().updates_dir.clone();
                cx.background_executor()
                    .spawn(async move { clean_cache(&folder) })
                    .detach();
            }
            Effect::DiscardStaged => {
                if let Some(staging) = Self::staging(cx) {
                    let ports = cx.global::<Self>().ports.clone();
                    cx.background_executor()
                        .spawn(async move { ports.installer.discard(&staging) })
                        .detach();
                }
            }
            Effect::Checked(at) => Self::remember(cx, |memory| memory.last_check = Some(at)),
            Effect::Skipped(version) => Self::remember(cx, |memory| memory.skipped = Some(version)),
            Effect::StagedVersion(version) => Self::remember(cx, |memory| memory.staged = version),
            Effect::Announce(notice) => Self::announce(cx, notice),
        }
    }

    /// Changes what the updater remembers and saves it in order with earlier saves.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `change` - The change.
    fn remember(cx: &mut App, change: impl FnOnce(&mut UpdateMemory)) {
        let center = cx.global_mut::<Self>();
        change(&mut center.memory);
        let memory = center.memory.clone();
        let ports = center.ports.clone();
        drop(center.writer.run(move || ports.memory.save(&memory)));
    }

    /// Asks the feed for releases off the main thread.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `manual` - Whether the user asked.
    fn fetch(cx: &mut App, manual: bool) {
        let choice = SettingsCenter::get(cx).updates.channel;
        let center = cx.global::<Self>();
        let ports = center.ports.clone();
        let origin = center.origin.clone();
        let memory = center.memory.clone();
        let running = center.running.clone();
        let channel = Channel::resolve(choice, &running);
        let asked = cx
            .background_executor()
            .spawn(async move { check(&*ports.feed, &origin, &memory, &running, channel, manual) });
        cx.spawn(async move |cx| {
            let result = asked.await;
            cx.update(|cx| match result {
                Ok(checked) => {
                    let center = cx.global_mut::<Self>();
                    center.auto_failed = false;
                    center.memory.etag = checked.etag;
                    Self::handle(
                        cx,
                        Event::Found {
                            release: checked.release,
                            at: now(),
                        },
                    );
                }
                Err(problem) => {
                    if !manual {
                        cx.global_mut::<Self>().auto_failed = true;
                    }
                    Self::handle(cx, Event::CheckFailed(problem));
                }
            });
        })
        .detach();
    }

    /// Downloads a release's image, reporting progress while it arrives.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `release` - What to download.
    fn download(cx: &mut App, release: Release) {
        let center = cx.global::<Self>();
        let ports = center.ports.clone();
        let cancel = center.cancel.clone();
        cancel.store(false, Ordering::Relaxed);
        let dest = center.updates_dir.join(&release.asset.name);
        let asset = release.asset.clone();
        let target = dest.clone();
        let fetched = cx
            .background_executor()
            .spawn(async move { ports.downloader.download(&asset, &target, &cancel) });
        let ports = cx.global::<Self>().ports.clone();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(PROGRESS_EVERY).await;
                let received = ports.downloader.received(&dest);
                let downloading = cx.update(|cx| {
                    let busy = matches!(cx.global::<Self>().state, UpdateState::Downloading { .. });
                    if busy {
                        Self::handle(cx, Event::Progress(received));
                    }
                    busy
                });
                if !downloading {
                    break;
                }
            }
        })
        .detach();
        cx.spawn(async move |cx| {
            let outcome = fetched.await;
            cx.update(|cx| match outcome {
                Ok(()) => Self::handle(cx, Event::Downloaded),
                Err(problem) => Self::handle(
                    cx,
                    Event::Failed {
                        stage: Stage::Download,
                        problem,
                    },
                ),
            });
        })
        .detach();
    }

    /// Verifies a downloaded image and copies the app inside to the staging path.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `release` - The release that was downloaded.
    fn verify(cx: &mut App, release: Release) {
        let Some(staging) = Self::staging(cx) else {
            Self::handle(
                cx,
                Event::Failed {
                    stage: Stage::Verify,
                    problem: Problem::StageFailed,
                },
            );
            return;
        };
        let center = cx.global::<Self>();
        let ports = center.ports.clone();
        let image = center.updates_dir.join(&release.asset.name);
        let running = center.running.clone();
        let kept = staging.clone();
        let checked = cx.background_executor().spawn(async move {
            let verifier = ports.verifier.as_ref().ok_or(Problem::BadSignature)?;
            verifier.image(&image, &release.asset)?;
            verifier.stage(&image, &release.version, &running, &staging)
        });
        let ports = cx.global::<Self>().ports.clone();
        cx.spawn(async move |cx| {
            let outcome = checked.await;
            cx.update(|cx| match outcome {
                Ok(()) => {
                    let waiting = matches!(cx.global::<Self>().state, UpdateState::Verifying(_));
                    if waiting {
                        Self::handle(cx, Event::Staged);
                    } else {
                        ports.installer.discard(&kept);
                    }
                }
                Err(problem) => Self::handle(
                    cx,
                    Event::Failed {
                        stage: Stage::Verify,
                        problem,
                    },
                ),
            });
        })
        .detach();
    }

    /// Names where an update waits, when this copy may update itself.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The staging path, or `None`.
    fn staging(cx: &App) -> Option<PathBuf> {
        match &cx.global::<Self>().install {
            Some(Install::Allowed { staging, .. }) => Some(staging.clone()),
            _ => None,
        }
    }

    /// Shows what the updater has to say in the main window.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `notice` - What to say.
    fn announce(cx: &mut App, notice: Notice) {
        let language = cx.language();
        let toast: (ToastKind, String, Option<ToastAction>) = match notice {
            Notice::Available(version) => {
                let center = cx.global_mut::<Self>();
                if center.announced.contains(&version) {
                    return;
                }
                center.announced.push(version.clone());
                (
                    ToastKind::Info,
                    format::update_available(language, &version.to_string()),
                    Some((cx.tr(Text::UpdateNow).to_string(), Self::update)),
                )
            }
            Notice::Ready(version) => (
                ToastKind::Success,
                format::update_ready(language, &version.to_string()),
                Some((cx.tr(Text::RestartToUpdate).to_string(), Self::restart)),
            ),
            Notice::UpToDate => (ToastKind::Info, cx.tr(Text::UpToDate).to_string(), None),
            Notice::Problem(stage, problem) => (
                ToastKind::Error,
                format::update_problem(language, stage == Stage::Check, cx.tr(problem.text())),
                None,
            ),
        };
        cx.defer(move |cx| {
            let (kind, message, action) = toast;
            if let Some(main) = main_window(cx) {
                main.update(cx, |workspace, _, cx| {
                    workspace.toast_with(kind, message, action, cx)
                })
                .ok();
            }
        });
    }

    /// Looks for an update now because the user asked.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn check_now(cx: &mut App) {
        Self::handle(cx, Event::Check { manual: true });
    }

    /// Downloads the update on offer, or the one that failed, when this copy may update itself.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn update(cx: &mut App) {
        if Self::staging(cx).is_some() {
            Self::handle(cx, Event::Start);
        }
    }

    /// Stops the download or verification under way.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn cancel(cx: &mut App) {
        Self::handle(cx, Event::Cancel);
    }

    /// Hides the version on offer from automatic checks.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn skip(cx: &mut App) {
        Self::handle(cx, Event::Skip);
    }

    /// Quits Rustle to install the waiting update and starts it again.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn restart(cx: &mut App) {
        if cx.global::<Self>().state.ready_version().is_none() {
            return;
        }
        cx.global_mut::<Self>().restart = true;
        crate::actions::quit(cx);
    }

    /// Forgets a restart the user called off by keeping Rustle open.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn cancel_restart(cx: &mut App) {
        if let Some(center) = cx.try_global::<Self>()
            && center.restart
        {
            cx.global_mut::<Self>().restart = false;
        }
    }

    /// Opens the release page of the version on offer.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    pub fn whats_new(cx: &mut App) {
        let page = match &cx.global::<Self>().state {
            UpdateState::Available(release)
            | UpdateState::Downloading { release, .. }
            | UpdateState::Verifying(release)
            | UpdateState::Failed {
                release: Some(release),
                ..
            } => Some(release.page_url.clone()),
            _ => None,
        };
        if let Some(page) = page {
            cx.open_url(&page);
        }
    }

    /// Installs a waiting update while Rustle quits, and starts the new version when a restart was asked.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// A short wait that lets a cancelled download stop before the process ends, when one was running.
    pub fn on_quit(cx: &mut App) -> Option<Task<()>> {
        let center = cx.try_global::<Self>()?;
        center.cancel.store(true, Ordering::Relaxed);
        let downloading = matches!(center.state, UpdateState::Downloading { .. });
        if let (Some(_), Some(Install::Allowed { bundle, staging })) =
            (center.state.ready_version(), &center.install)
        {
            let ports = center.ports.clone();
            let swapped = ports.installer.swap(staging, bundle);
            if swapped.is_ok() {
                ports.installer.discard(staging);
                let mut memory = center.memory.clone();
                memory.staged = None;
                let _ = ports.memory.save(&memory);
            }
            if center.restart && (swapped.is_ok() || PLATFORM == Platform::Windows) {
                let _ = ports.installer.relaunch(bundle, staging);
            }
        }
        downloading.then(|| cx.background_executor().timer(QUIT_GRACE))
    }

    /// Reads the updater's state.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The state.
    pub fn state(cx: &App) -> &UpdateState {
        &cx.global::<Self>().state
    }

    /// Tells why this copy cannot update itself.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The reason, or `None` when it can or before the bundle has been looked at.
    pub fn refusal(cx: &App) -> Option<Reason> {
        match cx.global::<Self>().install {
            Some(Install::Refused(reason)) => Some(reason),
            _ => None,
        }
    }

    /// Gives the running version.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The version.
    pub fn running(cx: &App) -> &Version {
        &cx.global::<Self>().running
    }

    /// Tells when the last check succeeded.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// Seconds since the Unix epoch, if a check ever succeeded.
    pub fn last_check(cx: &App) -> Option<u64> {
        cx.global::<Self>().memory.last_check
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pin_is_a_certificate_hash() {
        assert_eq!(PIN.len(), 40);
        assert!(
            PIN.bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
    }

    #[test]
    fn a_test_feed_is_used_only_when_it_is_a_safe_address() {
        assert_eq!(origin_from(None), Origin::github());
        assert_eq!(
            origin_from(Some("http://example.org/feed".into())),
            Origin::github()
        );
        assert_eq!(
            origin_from(Some("file:///tmp/feed/releases.json".into())).download_prefix,
            "file:///tmp/feed/"
        );
    }

    #[test]
    fn cleaning_keeps_only_the_stored_feed_and_the_mounts_folder() {
        let root = std::env::temp_dir().join(format!("rustle-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("mounts/mount-1")).unwrap();
        fs::create_dir_all(root.join("leftover.app/Contents")).unwrap();
        fs::write(root.join("feed.json"), "[]").unwrap();
        fs::write(root.join("Rustle-0.5.1-arm64.dmg"), "x").unwrap();
        fs::write(root.join("Rustle-0.5.1-arm64.dmg.part"), "x").unwrap();
        clean_cache(&root);
        let mut left: Vec<String> = fs::read_dir(&root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, vec!["feed.json", "mounts"]);
        clean_cache(&root.join("missing"));
        fs::remove_dir_all(&root).unwrap();
    }
}
