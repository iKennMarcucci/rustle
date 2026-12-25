use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::{App, Global, Task};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::platform::Platform;
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::UiExt;
use rustle_update::{
    BundleProbe, Channel, Checked, Downloader, Effect, Event, Install, Installer,
    LAUNCH_DELAY_SECS, MemoryRepo, Moment, Notice, Origin, Problem, Reason, Release, ReleaseFeed,
    Stage, TICK_SECS, UpdateMemory, UpdateState, Verifier, Version, check, decide, due, step,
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
const LONGEST_WORK: Duration = Duration::from_secs(25);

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
    stop_checks: Arc<AtomicBool>,
    writer: Writer,
    auto_failed: bool,
    announced: Vec<Version>,
    restart: bool,
    halted: bool,
    work: Sender<()>,
    ended: Receiver<()>,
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
        cx.set_global(Self::new(running, origin, ports, updates_dir));
        Self::look_around(cx);
    }

    /// Makes an updater that has not looked at anything yet but what it remembers.
    ///
    /// # Arguments
    /// * `running` - The version that is running.
    /// * `origin` - Where updates come from.
    /// * `ports` - What it works with.
    /// * `updates_dir` - Where downloads go.
    ///
    /// # Returns
    /// The updater, idle.
    fn new(running: Version, origin: Origin, ports: Arc<Ports>, updates_dir: PathBuf) -> Self {
        let memory = ports.memory.load();
        let (work, ended) = mpsc::channel();
        Self {
            state: UpdateState::Idle,
            install: None,
            running,
            origin,
            memory,
            ports,
            updates_dir,
            cancel: Arc::default(),
            stop_checks: Arc::default(),
            writer: Writer::start(),
            auto_failed: false,
            announced: Vec::new(),
            restart: false,
            halted: false,
            work,
            ended,
            _ticker: None,
        }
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
        let work = center.work.clone();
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
            drop(work);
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
        for effect in cx.global_mut::<Self>().advance(event) {
            Self::run(cx, effect);
        }
    }

    /// Moves the state one step, unless a reset has stopped the updater.
    ///
    /// # Arguments
    /// * `event` - What happened.
    ///
    /// # Returns
    /// What has to be done.
    fn advance(&mut self, event: Event) -> Vec<Effect> {
        if self.halted {
            return Vec::new();
        }
        let state = std::mem::replace(&mut self.state, UpdateState::Idle);
        let (next, effects) = step(state, event);
        self.state = next;
        effects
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
                let center = cx.global::<Self>();
                let (folder, work) = (center.updates_dir.clone(), center.work.clone());
                cx.background_executor()
                    .spawn(async move {
                        clean_cache(&folder);
                        drop(work);
                    })
                    .detach();
            }
            Effect::DiscardStaged => {
                let center = cx.global::<Self>();
                if let Some(staging) = center.staging() {
                    let (ports, work) = (center.ports.clone(), center.work.clone());
                    cx.background_executor()
                        .spawn(async move {
                            ports.installer.discard(&staging);
                            drop(work);
                        })
                        .detach();
                }
            }
            Effect::Checked(at) => cx
                .global_mut::<Self>()
                .remember(|memory| memory.last_check = Some(at)),
            Effect::Skipped(version) => cx
                .global_mut::<Self>()
                .remember(|memory| memory.skipped = Some(version)),
            Effect::StagedVersion(version) => cx
                .global_mut::<Self>()
                .remember(|memory| memory.staged = version),
            Effect::Announce(notice) => Self::announce(cx, notice),
        }
    }

    /// Changes what the updater remembers and saves it in order with earlier saves, unless a reset has stopped it.
    ///
    /// # Arguments
    /// * `change` - The change.
    fn remember(&mut self, change: impl FnOnce(&mut UpdateMemory)) {
        if self.halted {
            return;
        }
        change(&mut self.memory);
        let (memory, ports, work) = (self.memory.clone(), self.ports.clone(), self.work.clone());
        drop(self.writer.run(move || {
            let _ = ports.memory.save(&memory);
            drop(work);
        }));
    }

    /// Prepares a check, which a reset stops.
    ///
    /// # Arguments
    /// * `channel` - The channel followed.
    /// * `manual` - Whether the user asked.
    ///
    /// # Returns
    /// What asks the feed for releases, to be called off the main thread.
    fn question(
        &self,
        channel: Channel,
        manual: bool,
    ) -> impl FnOnce() -> Result<Checked, Problem> + Send + use<> {
        let (ports, origin) = (self.ports.clone(), self.origin.clone());
        let (memory, running) = (self.memory.clone(), self.running.clone());
        let stop = self.stop_checks.clone();
        move || {
            let feed = &*ports.feed;
            check(feed, &origin, &memory, &running, channel, manual, &stop)
        }
    }

    /// Asks the feed for releases off the main thread.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `manual` - Whether the user asked.
    fn fetch(cx: &mut App, manual: bool) {
        let choice = SettingsCenter::get(cx).updates.channel;
        let center = cx.global::<Self>();
        let work = center.work.clone();
        let ask = center.question(Channel::resolve(choice, &center.running), manual);
        let asked = cx.background_executor().spawn(async move { ask() });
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
            drop(work);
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
        let work = center.work.clone();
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
            drop(work);
        })
        .detach();
    }

    /// Verifies a downloaded image and copies the app inside to the staging path.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    /// * `release` - The release that was downloaded.
    fn verify(cx: &mut App, release: Release) {
        let Some(staging) = cx.global::<Self>().staging() else {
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
        let work = center.work.clone();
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
            drop(work);
        })
        .detach();
    }

    /// Names where an update waits, when this copy may update itself.
    ///
    /// # Returns
    /// The staging path, or `None`.
    fn staging(&self) -> Option<PathBuf> {
        match &self.install {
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
        if cx.global::<Self>().staging().is_some() {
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
        center.install_waiting();
        downloading.then(|| cx.background_executor().timer(QUIT_GRACE))
    }

    /// Puts a waiting update in place, and starts the new version when a restart was asked.
    fn install_waiting(&self) {
        let (Some(_), Some(Install::Allowed { bundle, staging })) =
            (self.state.ready_version(), &self.install)
        else {
            return;
        };
        let swapped = self.ports.installer.swap(staging, bundle);
        if swapped.is_ok() {
            self.ports.installer.discard(staging);
            let mut memory = self.memory.clone();
            memory.staged = None;
            let _ = self.ports.memory.save(&memory);
        }
        if self.restart && (swapped.is_ok() || PLATFORM == Platform::Windows) {
            let _ = self.ports.installer.relaunch(bundle, staging);
        }
    }

    /// Stops the updater for a reset, after which it saves nothing, installs nothing and starts nothing.
    ///
    /// # Returns
    /// Waits, for a bounded time and off the main thread, until what was under way has ended, then removes the update that waits.
    pub fn halt(&mut self) -> impl FnOnce() + Send + use<> {
        self.cancel.store(true, Ordering::Relaxed);
        self.stop_checks.store(true, Ordering::Relaxed);
        self.halted = true;
        self.restart = false;
        self.state = UpdateState::Idle;
        let (work, ended) = mpsc::channel();
        self.work = work;
        let ended = std::mem::replace(&mut self.ended, ended);
        let (ports, staging) = (self.ports.clone(), self.staging());
        move || {
            let _ = ended.recv_timeout(LONGEST_WORK);
            if let Some(staging) = staging {
                ports.installer.discard(&staging);
            }
        }
    }

    /// Goes on after a reset that left something, as an updater that has never found an update.
    pub fn start_over(&mut self) {
        self.halted = false;
        self.stop_checks = Arc::default();
        self.memory = UpdateMemory::default();
        if self.ports.memory.load() != self.memory {
            self.remember(|_| {});
        }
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
    use std::sync::Mutex;
    use std::thread;
    use std::time::Instant;

    use futures::executor::block_on;
    use rustle_core::dirs::AppDirs;
    use rustle_core::secret::MemorySecrets;
    use rustle_store::PurgeReport;
    use rustle_update::fakes::FakeFeed;
    use rustle_update::{Asset, BundleFacts};

    use super::*;
    use crate::purge::{PurgeOutcome, purge_home_in};

    struct Tools {
        home: PathBuf,
        done: Arc<Mutex<Vec<&'static str>>>,
    }

    impl Tools {
        fn note(&self, what: &'static str) {
            self.done.lock().unwrap().push(what);
        }
    }

    impl Installer for Tools {
        fn swap(&self, _staging: &Path, _installed: &Path) -> Result<(), Problem> {
            self.note("swap");
            Ok(())
        }

        fn discard(&self, path: &Path) {
            self.note("discard");
            let _ = fs::remove_dir_all(path);
        }

        fn relaunch(&self, _bundle: &Path, _leftover: &Path) -> Result<(), Problem> {
            self.note("relaunch");
            Ok(())
        }
    }

    impl Downloader for Tools {
        fn download(&self, _: &Asset, _: &Path, _: &AtomicBool) -> Result<(), Problem> {
            Err(Problem::Offline)
        }

        fn received(&self, _dest: &Path) -> u64 {
            0
        }
    }

    impl BundleProbe for Tools {
        fn facts(&self) -> BundleFacts {
            BundleFacts {
                bundle: Some(self.home.join("Rustle.app")),
                read_only_volume: false,
                folder_writable: true,
                official: true,
            }
        }
    }

    struct Desk {
        dirs: AppDirs,
        staging: PathBuf,
        done: Arc<Mutex<Vec<&'static str>>>,
        center: UpdateCenter,
    }

    impl Desk {
        fn with_an_update_ready(name: &str) -> Self {
            let home = std::env::temp_dir().join(format!("rustle-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&home);
            let dirs = AppDirs::macos(&home);
            let done = Arc::new(Mutex::new(Vec::new()));
            let tools = || {
                let done = Arc::clone(&done);
                let home = home.clone();
                Box::new(Tools { home, done })
            };
            let ports = Arc::new(Ports {
                feed: Box::new(FakeFeed::silent()),
                downloader: tools(),
                verifier: None,
                installer: tools(),
                memory: Box::new(disk_config(&dirs)),
                probe: tools(),
            });
            let updates = dirs.cache.join(UPDATES_DIR);
            let version = Version::parse("9.0.0").unwrap();
            let install = decide(&ports.probe.facts());
            let mut center =
                UpdateCenter::new(Version::default(), Origin::github(), ports, updates);
            center.install = Some(install);
            let effects = center.advance(Event::Restored(version.clone()));
            assert!(effects.is_empty() && center.state.ready_version() == Some(&version));
            center.restart = true;
            center.remember(|memory| memory.staged = Some(version));
            let staging = center.staging().unwrap();
            fs::create_dir_all(&staging).unwrap();
            Self {
                dirs,
                staging,
                done,
                center,
            }
        }

        fn saved(&self) -> UpdateMemory {
            block_on(self.center.writer.run(|| ())).unwrap();
            self.center.ports.memory.load()
        }

        fn reset(&mut self) -> PurgeOutcome {
            let settle = self.center.halt();
            let secrets = MemorySecrets::new();
            purge_home_in(
                &self.dirs,
                Vec::new,
                settle,
                PurgeReport::default,
                &secrets,
                false,
            )
        }

        fn is_gone(&self) -> bool {
            let places = self.dirs.written();
            !self.staging.exists() && places.iter().all(|place| !place.exists())
        }

        fn done(&self) -> Vec<&'static str> {
            self.done.lock().unwrap().clone()
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dirs.home);
        }
    }

    #[test]
    fn an_update_that_waits_goes_in_at_quit_and_is_forgotten() {
        let desk = Desk::with_an_update_ready("quit");
        assert!(desk.saved().staged.is_some());
        desk.center.install_waiting();
        assert_eq!(desk.done(), ["swap", "discard", "relaunch"]);
        assert_eq!(desk.saved().staged, None);
    }

    #[test]
    fn nothing_is_installed_or_comes_back_after_a_reset_even_when_a_restart_was_asked() {
        let mut desk = Desk::with_an_update_ready("reset");
        let outcome = desk.reset();
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert!(desk.is_gone());
        desk.center.install_waiting();
        assert_eq!(desk.done(), ["discard"]);
        assert!(desk.is_gone());
    }

    #[test]
    fn a_reset_waits_for_a_download_that_is_ending() {
        let mut desk = Desk::with_an_update_ready("ending");
        let (work, cancel) = (desk.center.work.clone(), desk.center.cancel.clone());
        let places = [desk.center.updates_dir.clone(), desk.staging.clone()];
        let ending = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            assert!(cancel.load(Ordering::Relaxed));
            for place in places {
                fs::create_dir_all(place.join("late")).unwrap();
            }
            drop(work);
        });
        let outcome = desk.reset();
        ending.join().unwrap();
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert!(desk.is_gone());
    }

    #[test]
    fn a_reset_stops_a_check_that_nobody_answers_but_not_the_ones_after_it() {
        let mut desk = Desk::with_an_update_ready("silent");
        let ask = desk.center.question(Channel::Stable, false);
        let work = desk.center.work.clone();
        let asking = thread::spawn(move || {
            let answer = ask();
            drop(work);
            answer
        });
        let started = Instant::now();
        let outcome = desk.reset();
        assert!(started.elapsed() < LONGEST_WORK / 5);
        assert_eq!(asking.join().unwrap(), Err(Problem::FeedUnreadable));
        assert!(!outcome.failed(), "{:?}", outcome.files);
        assert!(desk.is_gone());
        desk.center.start_over();
        let ask = desk.center.question(Channel::Stable, false);
        let asking = thread::spawn(ask);
        thread::sleep(Duration::from_millis(100));
        assert!(!asking.is_finished());
        desk.reset();
        assert!(asking.join().unwrap().is_err());
    }

    #[test]
    fn what_ends_after_a_reset_changes_and_saves_nothing() {
        let mut desk = Desk::with_an_update_ready("over");
        desk.reset();
        for event in [
            Event::Check { manual: true },
            Event::Start,
            Event::Downloaded,
            Event::Staged,
            Event::Restored(Version::default()),
            Event::Found {
                release: None,
                at: 7,
            },
        ] {
            assert!(desk.center.advance(event).is_empty());
            assert_eq!(desk.center.state, UpdateState::Idle);
        }
        desk.center.remember(|memory| memory.last_check = Some(7));
        assert_eq!(desk.saved(), UpdateMemory::default());
        assert!(desk.is_gone());
    }

    #[test]
    fn after_a_reset_that_left_something_no_update_waits_and_checks_go_on() {
        let mut desk = Desk::with_an_update_ready("left");
        desk.center.halt()();
        assert!(desk.saved().staged.is_some());
        desk.center.start_over();
        assert_eq!(desk.saved(), UpdateMemory::default());
        desk.center.install_waiting();
        assert_eq!(desk.done(), ["discard"]);
        let effects = desk.center.advance(Event::Check { manual: true });
        assert_eq!(effects, [Effect::Fetch { manual: true }]);
        desk.reset();
        desk.center.start_over();
        assert_eq!(desk.saved(), UpdateMemory::default());
        assert!(desk.is_gone());
    }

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
