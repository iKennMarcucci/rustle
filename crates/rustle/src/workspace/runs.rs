use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, FocusHandle, IntoElement, ParentElement, Styled, Task, Window,
    div, px,
};
use rustle_alias::cmd_aliases;
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::ids::SessionId;
use rustle_core::metrics::{font_size, size, spacing};
use rustle_core::secret::SecretError;
use rustle_jobs::{
    After, Budget, Job, JobStore, JobUid, Mode, NewRun, Outcome, RunStatus, RunSummary, RunUid,
    State, StepShell, Trigger, resolve,
};
use rustle_pty::can_pause;
use rustle_session::PaneTree;
use rustle_shell::ShellProfile;
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::Icon;
use rustle_ui::list::{ListRow, Status, StatusDot};
use rustle_ui::overlay::{Modal, ToastKind};
use rustle_ui::state::{ToHsla, UiExt};

use super::jobs::JobChange;
use super::play::PlayDialog;
use super::{Session, Workspace};
use crate::aliases::{AliasBook, alias_file};
use crate::jobs::center::JobCenter;
use crate::jobs::environment::{EnvCache, job_env, step_shell};
use crate::jobs::live::{NoticeReceiver, fit_frame, notices};
use crate::jobs::runner::{DEFAULT_SIZE, RunHandle, RunNotice, RunSpec, Timings};
use crate::jobs::secrets::{
    ReadFailure, SecretChanges, needed_secrets, on_keychain, read_secrets, write_secrets,
};
use crate::limits::run_retention;
use crate::platform::{PLATFORM, app_dirs, home_dir, random_bytes, shells, step_environment};
use crate::recorder::{Recorder, now_ms};
use crate::remote::center::SecretChange;
use crate::settings::SettingsCenter;
use crate::terminal::{TerminalPane, palette};

pub(super) const FRAME: Duration = Duration::from_micros(3_333);
const TICK: Duration = Duration::from_secs(1);
const STOP_DEADLINE: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RunConfirm {
    Close(SessionId),
    Disconnect(SessionId),
    Quit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AfterStop {
    Quit,
    Reset,
}

struct RunStart {
    job: Job,
    values: Vec<(String, String)>,
    trigger: Trigger,
    remember: SecretChanges,
}

pub(super) struct LiveRun {
    uid: RunUid,
    job: Job,
    handle: Option<RunHandle>,
    state: State,
    started: Instant,
    changed: Instant,
    started_ms: i64,
    finished_ms: Option<i64>,
    secrets: Vec<String>,
    budget: Arc<Mutex<Budget>>,
    session: Option<SessionId>,
    cancelled: bool,
    _bridge: Option<Task<()>>,
}

pub(super) struct LogView {
    pub(super) summary: RunSummary,
    pub(super) session: SessionId,
}

pub(super) struct Runs {
    list: Vec<LiveRun>,
    pub(super) logs: Vec<LogView>,
    pub(super) opening: Option<RunUid>,
    pub(super) env: Arc<Mutex<EnvCache>>,
    confirm: Option<RunConfirm>,
    pub(super) modal_focus: FocusHandle,
    pub(super) play: Option<PlayDialog>,
    delete_after: Vec<JobUid>,
    after_stop: Option<AfterStop>,
    ticking: bool,
}

impl Runs {
    /// Creates the state of job runs, with none going.
    ///
    /// # Arguments
    /// * `modal_focus` - The handle run dialogs focus to receive Escape.
    ///
    /// # Returns
    /// No runs, dialogs or pending work.
    pub(super) fn new(modal_focus: FocusHandle) -> Self {
        Self {
            list: Vec::new(),
            logs: Vec::new(),
            opening: None,
            env: Arc::new(Mutex::new(EnvCache::default())),
            confirm: None,
            modal_focus,
            play: None,
            delete_after: Vec::new(),
            after_stop: None,
            ticking: false,
        }
    }
}

impl LiveRun {
    /// Returns the run's id.
    ///
    /// # Returns
    /// The id.
    pub(super) fn uid(&self) -> RunUid {
        self.uid
    }

    /// Returns when the run started.
    ///
    /// # Returns
    /// Unix milliseconds.
    pub(super) fn started_ms(&self) -> i64 {
        self.started_ms
    }

    /// Tells whether the run is still going, or about to start.
    ///
    /// # Returns
    /// True until it finished or was cancelled before it started.
    pub(super) fn is_live(&self) -> bool {
        !self.cancelled && !matches!(self.state, State::Finished(_))
    }

    /// Tells whether the run can be paused.
    ///
    /// # Returns
    /// True while a step or a retry delay is going.
    fn pausable(&self) -> bool {
        self.handle.is_some()
            && matches!(
                self.state,
                State::Starting { .. } | State::Running { .. } | State::WaitingRetry { .. }
            )
    }

    /// Tells whether the run is paused.
    ///
    /// # Returns
    /// True while paused, with or without a live step.
    fn paused(&self) -> bool {
        matches!(
            self.state,
            State::Paused { .. } | State::PausedBetween { .. }
        )
    }

    /// Describes where the run is.
    ///
    /// # Arguments
    /// * `language` - The display language.
    ///
    /// # Returns
    /// The run's state line.
    pub(super) fn line(&self, language: Language) -> String {
        if self.handle.is_none() && !matches!(self.state, State::Finished(_)) {
            return text(PLATFORM, language, Text::RunStarting).to_string();
        }
        run_line(
            language,
            &self.state,
            self.job.steps.len(),
            self.started.elapsed(),
            self.changed.elapsed(),
        )
    }

    /// Returns the dot that sums up the run.
    ///
    /// # Returns
    /// The status.
    pub(super) fn status(&self) -> Status {
        state_status(&self.state)
    }
}

/// Describes a run's state in one line.
///
/// # Arguments
/// * `language` - The display language.
/// * `state` - The run machine's state.
/// * `steps` - How many steps the run has.
/// * `elapsed` - Time since the run started.
/// * `since_change` - Time since the state last changed.
///
/// # Returns
/// Text such as `Step 2/5 · 00:34`, `Paused · step 2/5` or `Retrying in 1 s`.
pub(super) fn run_line(
    language: Language,
    state: &State,
    steps: usize,
    elapsed: Duration,
    since_change: Duration,
) -> String {
    match state {
        State::Starting { step, .. } | State::Running { step, .. } => format!(
            "{} · {}",
            format::step_progress(language, step + 1, steps),
            format::clock(elapsed.as_millis())
        ),
        State::Paused { step, .. } | State::PausedBetween { step, .. } => {
            format::paused_at(language, step + 1, steps)
        }
        State::WaitingRetry { .. } => {
            let left = Timings::default().retry.saturating_sub(since_change);
            format::retrying_in(
                language,
                left.as_secs() + u64::from(left.subsec_nanos() > 0),
            )
        }
        State::Stopping { .. } => text(PLATFORM, language, Text::RunStopping).to_string(),
        State::Finished(outcome) => outcome_text(language, outcome),
    }
}

/// Names how a run ended.
///
/// # Arguments
/// * `language` - The display language.
/// * `outcome` - The outcome.
///
/// # Returns
/// Text such as `Succeeded` or `Failed at step 3`.
pub(super) fn outcome_text(language: Language, outcome: &Outcome) -> String {
    match outcome {
        Outcome::Succeeded => text(PLATFORM, language, Text::Succeeded).to_string(),
        Outcome::CompletedWithFailures => text(PLATFORM, language, Text::WithFailures).to_string(),
        Outcome::Failed { step } => format::failed_at(language, step + 1),
        Outcome::Stopped { .. } => text(PLATFORM, language, Text::RunStopped).to_string(),
        Outcome::CouldNotStart { .. } => text(PLATFORM, language, Text::CouldNotStart).to_string(),
    }
}

/// Picks the dot for a run's state.
///
/// # Arguments
/// * `state` - The run machine's state.
///
/// # Returns
/// Running while it goes, warning while paused, else the outcome's dot.
pub(super) fn state_status(state: &State) -> Status {
    match state {
        State::Paused { .. } | State::PausedBetween { .. } => Status::Warning,
        State::Finished(outcome) => outcome_status(outcome),
        State::Starting { .. }
        | State::Running { .. }
        | State::WaitingRetry { .. }
        | State::Stopping { .. } => Status::Running,
    }
}

/// Picks the dot for how a run ended.
///
/// # Arguments
/// * `outcome` - The outcome.
///
/// # Returns
/// Green for success, amber for failures allowed to happen, red for a failure, grey when stopped.
pub(super) fn outcome_status(outcome: &Outcome) -> Status {
    match outcome {
        Outcome::Succeeded => Status::Connected,
        Outcome::CompletedWithFailures => Status::Warning,
        Outcome::Failed { .. } | Outcome::CouldNotStart { .. } => Status::Failed,
        Outcome::Stopped { .. } => Status::Stopped,
    }
}

/// Describes a job's newest stored run for its row.
///
/// # Arguments
/// * `language` - The display language.
/// * `summary` - The run, if the job ran.
/// * `now` - The current time in Unix milliseconds.
///
/// # Returns
/// Text such as `Succeeded · 2 h ago`, or `Never run`.
pub(super) fn last_result(language: Language, summary: Option<&RunSummary>, now: i64) -> String {
    let Some(summary) = summary else {
        return text(PLATFORM, language, Text::NeverRun).to_string();
    };
    let when = format::ago(
        language,
        now,
        summary.finished_ms.unwrap_or(summary.started_ms),
    );
    let what = match &summary.status {
        RunStatus::Finished(outcome) => outcome_text(language, outcome),
        RunStatus::Running | RunStatus::Interrupted => {
            text(PLATFORM, language, Text::Interrupted).to_string()
        }
        RunStatus::Skipped { .. } => text(PLATFORM, language, Text::Skipped).to_string(),
    };
    format!("{what} · {when}")
}

/// Picks the dot for a job's newest stored run.
///
/// # Arguments
/// * `summary` - The run, if the job ran.
///
/// # Returns
/// The dot, or `None` for a job that never ran.
pub(super) fn last_status(summary: Option<&RunSummary>) -> Option<Status> {
    summary.map(|summary| match &summary.status {
        RunStatus::Finished(outcome) => outcome_status(outcome),
        RunStatus::Running | RunStatus::Interrupted => Status::Warning,
        RunStatus::Skipped { .. } => Status::Stopped,
    })
}

/// Builds the notice shown when a run ends.
///
/// # Arguments
/// * `language` - The display language.
/// * `name` - The job's name.
/// * `outcome` - How the run ended.
///
/// # Returns
/// The toast kind and text.
pub(super) fn finish_toast(
    language: Language,
    name: &str,
    outcome: &Outcome,
) -> (ToastKind, String) {
    match outcome {
        Outcome::Succeeded => (ToastKind::Success, format::job_finished(language, name)),
        Outcome::CompletedWithFailures => (
            ToastKind::Error,
            format::job_finished_with_failures(language, name),
        ),
        Outcome::Failed { step } => (
            ToastKind::Error,
            format::job_failed_at(language, name, step + 1),
        ),
        Outcome::Stopped { .. } => (ToastKind::Info, format::job_stopped(language, name)),
        Outcome::CouldNotStart { .. } => {
            (ToastKind::Error, format::job_not_started(language, name))
        }
    }
}

/// Tells whether closing a live run's session may leave the run going.
///
/// # Arguments
/// * `mode` - The job's run mode.
///
/// # Returns
/// True for a background job.
pub(super) fn may_keep_running(mode: Mode) -> bool {
    mode == Mode::Background
}

impl Workspace {
    /// Finds a run kept in memory.
    ///
    /// # Arguments
    /// * `uid` - The run.
    ///
    /// # Returns
    /// The run, if Rustle still holds it.
    pub(super) fn run_of(&self, uid: RunUid) -> Option<&LiveRun> {
        self.runs.list.iter().find(|run| run.uid == uid)
    }

    /// Finds a run kept in memory to change it.
    ///
    /// # Arguments
    /// * `uid` - The run.
    ///
    /// # Returns
    /// The run, if Rustle still holds it.
    fn run_mut(&mut self, uid: RunUid) -> Option<&mut LiveRun> {
        self.runs.list.iter_mut().find(|run| run.uid == uid)
    }

    /// Finds a job's newest run kept in memory.
    ///
    /// # Arguments
    /// * `job` - The job.
    ///
    /// # Returns
    /// The live run, else the newest finished one.
    pub(super) fn job_run(&self, job: &JobUid) -> Option<&LiveRun> {
        let mut runs = self.runs.list.iter().filter(|run| run.job.uid == *job);
        let newest = runs.clone().max_by_key(|run| run.started);
        runs.find(|run| run.is_live()).or(newest)
    }

    /// Tells whether a job has a live run.
    ///
    /// # Arguments
    /// * `job` - The job.
    ///
    /// # Returns
    /// True while one runs or is about to.
    pub(super) fn job_busy(&self, job: &JobUid) -> bool {
        self.runs
            .list
            .iter()
            .any(|run| run.job.uid == *job && run.is_live())
    }

    /// Counts the live runs.
    ///
    /// # Returns
    /// How many runs go or are about to start.
    pub(super) fn live_runs(&self) -> usize {
        self.runs.list.iter().filter(|run| run.is_live()).count()
    }

    /// Returns the run a session shows.
    ///
    /// # Arguments
    /// * `session` - The session.
    ///
    /// # Returns
    /// The run, if the session is a run session.
    pub(super) fn session_run(&self, session: &Session) -> Option<&LiveRun> {
        session.run.and_then(|uid| self.run_of(uid))
    }

    /// Lists the finished runs of a job that Rustle still holds because their session is open.
    ///
    /// # Arguments
    /// * `job` - The job.
    ///
    /// # Returns
    /// The runs' ids.
    pub(super) fn finished_runs_of(&self, job: JobUid) -> Vec<RunUid> {
        self.runs
            .list
            .iter()
            .filter(|run| run.job.uid == job && !run.is_live())
            .map(|run| run.uid)
            .collect()
    }

    /// Starts a job: at once without variables, else after asking for their values.
    ///
    /// # Arguments
    /// * `uid` - The job.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn play_job(&mut self, uid: JobUid, window: &mut Window, cx: &mut Context<Self>) {
        self.jobs.row_menu = None;
        if let Some(run) = self.job_run(&uid).filter(|run| run.is_live()) {
            let run = run.uid;
            self.open_run_session(run, true, window, cx);
            return;
        }
        let Some(job) = JobCenter::job(cx, &uid) else {
            return;
        };
        let asks = job
            .variables()
            .iter()
            .any(|variable| !(variable.secret && variable.stored));
        if asks {
            self.open_play_dialog(job, Vec::new(), Vec::new(), Vec::new(), window, cx);
        } else {
            self.run_with_secrets(job, Vec::new(), Trigger::Manual, Vec::new(), window, cx);
        }
        cx.notify();
    }

    /// Reads a job's stored secrets, then starts it; a secret that cannot be read is asked again or fails the run.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `values` - The values it already has.
    /// * `trigger` - Manual or scheduled.
    /// * `remember` - Typed secrets to keep in the Keychain once the run has started.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn run_with_secrets(
        &mut self,
        job: Job,
        values: Vec<(String, String)>,
        trigger: Trigger,
        remember: SecretChanges,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.job_busy(&job.uid) {
            return;
        }
        let (stored, missing) = needed_secrets(&job, &values);
        let start = RunStart {
            job,
            values,
            trigger,
            remember,
        };
        if stored.is_empty() && missing.is_empty() {
            self.start_and_remember(start, window, cx);
            return;
        }
        let uid = start.job.uid;
        let fallback = (
            Vec::new(),
            stored
                .iter()
                .map(|name| (name.clone(), Some(SecretError::Unavailable)))
                .collect(),
        );
        let work = on_keychain(cx, fallback, move |store| {
            read_secrets(store, &uid, &stored)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (read, mut failures) = work.await;
            failures.extend(missing.into_iter().map(|name| (name, None)));
            this.update_in(cx, |this, window, cx| {
                this.secrets_read(start, read, failures, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Starts a run with the secrets read, or handles the ones that could not be read.
    ///
    /// # Arguments
    /// * `start` - The run to start.
    /// * `read` - The secrets read from the Keychain.
    /// * `failures` - The secrets that could not be read, with why.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn secrets_read(
        &mut self,
        mut start: RunStart,
        read: Vec<(String, String)>,
        failures: Vec<ReadFailure>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((name, error)) = failures.first() {
            let RunStart {
                job,
                values,
                trigger,
                remember,
            } = start;
            if trigger == Trigger::Manual {
                let remembered = remember.into_iter().map(|(name, _)| name).collect();
                self.open_play_dialog(job, values, failures, remembered, window, cx);
            } else {
                let reason = format::keychain_read_problem(PLATFORM, cx.language(), name, *error);
                self.fail_run_start(job, trigger, reason, window, cx);
            }
            return;
        }
        start.values.extend(read);
        self.start_and_remember(start, window, cx);
    }

    /// Starts a run, then keeps the typed secrets the user asked to remember.
    ///
    /// # Arguments
    /// * `start` - The run to start.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn start_and_remember(&mut self, start: RunStart, window: &mut Window, cx: &mut Context<Self>) {
        let RunStart {
            job,
            values,
            trigger,
            remember,
        } = start;
        let (uid, name) = (job.uid, job.name.clone());
        if !self.start_run(job, values, trigger, window, cx) || remember.is_empty() {
            return;
        }
        let fallback = remember
            .iter()
            .map(|(variable, change)| {
                (
                    variable.clone(),
                    change.clone(),
                    Err(SecretError::Unavailable),
                )
            })
            .collect();
        let work = on_keychain(cx, fallback, move |store| {
            write_secrets(store, &uid, &name, remember)
        });
        cx.spawn_in(window, async move |this, cx| {
            let outcomes = work.await;
            this.update(cx, |this, cx| this.secrets_remembered(uid, outcomes, cx))
                .ok();
        })
        .detach();
    }

    /// Marks the remembered secrets stored and says which could not be kept.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `outcomes` - Each write with its result.
    /// * `cx` - The view's context.
    fn secrets_remembered(
        &mut self,
        job: JobUid,
        outcomes: Vec<(String, SecretChange, Result<(), SecretError>)>,
        cx: &mut Context<Self>,
    ) {
        let language = cx.language();
        let mut written = Vec::new();
        for (name, _, result) in outcomes {
            match result {
                Ok(()) => written.push(name),
                Err(error) => {
                    let message = format::secret_not_saved(
                        language,
                        &name,
                        &error.message(PLATFORM, language),
                    );
                    self.toasts
                        .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
                }
            }
        }
        if written.is_empty() {
            return;
        }
        let task = JobCenter::mark_stored(cx, job, written, true);
        cx.spawn(async move |this, cx| {
            if let Err(message) = task.await {
                this.update(cx, |this, cx| {
                    this.toasts
                        .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
                })
                .ok();
            }
        })
        .detach();
    }

    /// Records a run that could not start, with the reason in its history.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `trigger` - Manual or scheduled.
    /// * `reason` - Why it could not start.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn fail_run_start(
        &mut self,
        job: Job,
        trigger: Trigger,
        reason: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(uid) = self.add_run(&job, Vec::new(), cx) else {
            return;
        };
        self.record_run_start(uid, trigger, cx);
        self.run_finished(uid, Outcome::CouldNotStart { step: 0, reason }, window, cx);
    }

    /// Adds a run that is starting to the live list.
    ///
    /// # Arguments
    /// * `job` - The job, as it is now.
    /// * `secrets` - The run's secret values, to mask in its output.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The run's id, or `None` when the random source cannot be read.
    fn add_run(
        &mut self,
        job: &Job,
        secrets: Vec<String>,
        cx: &mut Context<Self>,
    ) -> Option<RunUid> {
        let uid = RunUid::from_bytes(random_bytes().ok()?);
        let now = Instant::now();
        self.runs
            .list
            .retain(|run| run.job.uid != job.uid || run.session.is_some());
        self.runs.list.push(LiveRun {
            uid,
            job: job.clone(),
            handle: None,
            state: State::Starting {
                step: 0,
                attempt: 0,
                then: After::Run,
            },
            started: now,
            changed: now,
            started_ms: now_ms(),
            finished_ms: None,
            secrets,
            budget: Arc::new(Mutex::new(Budget::new(run_retention(cx).run_bytes))),
            session: None,
            cancelled: false,
            _bridge: None,
        });
        self.ensure_ticker(cx);
        Some(uid)
    }

    /// Writes a run's start to the history.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `trigger` - Manual or scheduled.
    /// * `cx` - The view's context.
    fn record_run_start(&self, uid: RunUid, trigger: Trigger, cx: &Context<Self>) {
        let Some(run) = self.run_of(uid) else {
            return;
        };
        let new = NewRun {
            uid,
            job: run.job.uid,
            trigger,
            started_ms: run.started_ms,
        };
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| {
                library.store_mut().start_run(&new).ok();
                Ok(())
            });
        }
    }

    /// Fills in a job and starts it once the login environment is known.
    ///
    /// # Arguments
    /// * `job` - The job, as it is now; later edits do not touch the run.
    /// * `values` - One value per variable.
    /// * `trigger` - Manual or scheduled.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// True when the run was added; false when the job is busy or could not be filled in.
    fn start_run(
        &mut self,
        job: Job,
        values: Vec<(String, String)>,
        trigger: Trigger,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.job_busy(&job.uid) {
            return false;
        }
        let home = home_dir();
        let resolved = resolve(&job, &values, &home.to_string_lossy());
        if let (Some(_), Err(errors)) = (job.shell, &resolved)
            && let Some(error) = errors.first()
        {
            let reason = error.message(PLATFORM, cx.language());
            self.fail_run_start(job, trigger, reason, window, cx);
            return false;
        }
        let added = resolved.ok().and_then(|resolved| {
            let uid = self.add_run(&job, resolved.secrets.clone(), cx)?;
            Some((uid, resolved))
        });
        let Some((uid, resolved)) = added else {
            let message = cx.tr(Text::RunStartFailed);
            self.toasts
                .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
            return false;
        };
        let size = self
            .active_pane()
            .and_then(|pane| pane.read(cx).grid_size())
            .unwrap_or(DEFAULT_SIZE);
        let palette = palette(cx.theme());
        let notice = cx.tr(Text::EnvNotCaptured).to_string();
        let show = (job.mode == Mode::Visible).then_some(trigger == Trigger::Manual);
        let env = Arc::clone(&self.runs.env);
        let first_words = match job.shell {
            Some(StepShell::CommandPrompt) => cmd_aliases(&AliasBook::aliases(cx)),
            _ => Vec::new(),
        };
        let (kind, name, language) = (job.shell, job.name, cx.language());
        cx.spawn_in(window, async move |this, cx| {
            let spec = cx
                .background_executor()
                .spawn(async move {
                    let shell = match kind {
                        None => ShellProfile::login(step_shell()),
                        Some(kind) => shells()
                            .into_iter()
                            .find(|shell| shell.id == kind.id())
                            .ok_or_else(|| kind.missing_message(language))?,
                    };
                    let login = env
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&*step_environment(&shell), Instant::now());
                    let cwd = PathBuf::from(&resolved.cwd);
                    let aliases = alias_file(&app_dirs(), &shell);
                    Ok(RunSpec {
                        env: job_env(PLATFORM, &login, &name, &cwd, &resolved.env),
                        steps: resolved.steps,
                        kind,
                        shell: shell.program,
                        cwd,
                        aliases,
                        first_words,
                        notice: (!login.captured).then_some(notice),
                        size,
                        palette,
                        timings: Timings::default(),
                    })
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.launch_run(uid, trigger, spec, show, window, cx)
            })
            .ok();
        })
        .detach();
        cx.notify();
        true
    }

    /// Records a run and starts its thread, unless it was cancelled while the environment was read.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `trigger` - Manual or scheduled.
    /// * `spec` - What to run, or why it cannot.
    /// * `show` - Opens the run's session, giving it the keyboard when true; `None` opens nothing.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn launch_run(
        &mut self,
        uid: RunUid,
        trigger: Trigger,
        spec: Result<RunSpec, String>,
        show: Option<bool>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.run_of(uid) else {
            return;
        };
        if run.cancelled {
            self.runs.list.retain(|run| run.uid != uid);
            self.check_after_stop(window, cx);
            cx.notify();
            return;
        }
        self.record_run_start(uid, trigger, cx);
        let (observer, receiver) = notices();
        let started = spec
            .and_then(|spec| RunHandle::start(spec, observer).map_err(|error| error.to_string()));
        match started {
            Ok(handle) => {
                let bridge = self.bridge(uid, receiver, window, cx);
                if let Some(run) = self.run_mut(uid) {
                    run.handle = Some(handle);
                    run._bridge = Some(bridge);
                }
                JobCenter::reload(cx);
                if let Some(activate) = show {
                    self.open_run_session(uid, activate, window, cx);
                }
            }
            Err(reason) => {
                let outcome = Outcome::CouldNotStart { step: 0, reason };
                self.run_finished(uid, outcome, window, cx);
            }
        }
        cx.notify();
    }

    /// Carries a run's notices to the main thread, at most once per frame.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `receiver` - The run's notices.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The task, which ends with the run's thread.
    fn bridge(
        &self,
        uid: RunUid,
        mut receiver: NoticeReceiver<RunNotice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let mut last = Instant::now() - FRAME;
            while let Some(first) = receiver.next().await {
                let elapsed = last.elapsed();
                if elapsed < FRAME {
                    cx.background_executor().timer(FRAME - elapsed).await;
                }
                let notices = receiver.drain(first);
                last = Instant::now();
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_run_notices(uid, notices, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Applies what a run reported.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `notices` - Its notices, oldest first.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn on_run_notices(
        &mut self,
        uid: RunUid,
        notices: Vec<RunNotice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut output = false;
        for notice in notices {
            match notice {
                RunNotice::Output => output = true,
                RunNotice::Changed(state) => {
                    if let Some(run) = self.run_mut(uid) {
                        run.state = state;
                        run.changed = Instant::now();
                    }
                }
                RunNotice::Step { record, block } => {
                    let (secrets, budget) = self
                        .run_of(uid)
                        .map(|run| (run.secrets.clone(), Arc::clone(&run.budget)))
                        .unwrap_or_default();
                    let notice = cx.tr(Text::OutputNotKept).to_string();
                    if let Some(recorder) = cx.try_global::<Recorder>() {
                        recorder.write(move |library| {
                            let mut budget = budget.lock().unwrap_or_else(PoisonError::into_inner);
                            let hidden = library.redactor().clone();
                            let frame = block.as_ref().map(|block| {
                                fit_frame(block, &hidden, &secrets, budget.allowance(), &notice)
                            });
                            if let Ok(stored) =
                                library
                                    .store_mut()
                                    .record_step(&uid, &record, frame.as_deref())
                            {
                                budget.restart(stored);
                            }
                            Ok(())
                        });
                    }
                }
                RunNotice::Finished(outcome) => {
                    output = true;
                    self.run_finished(uid, outcome, window, cx);
                }
            }
        }
        if output && let Some(pane) = self.run_pane(uid) {
            pane.update(cx, |pane, cx| pane.run_output(cx));
        }
        cx.notify();
    }

    /// Records how a run ended, tells the user and does what waited for it.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `outcome` - How it ended.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn run_finished(
        &mut self,
        uid: RunUid,
        outcome: Outcome,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let finished_ms = now_ms();
        let Some(run) = self.run_mut(uid) else {
            return;
        };
        run.state = State::Finished(outcome.clone());
        run.changed = Instant::now();
        run.finished_ms = Some(finished_ms);
        run.secrets.clear();
        let (job, name, session, shown) = (
            run.job.uid,
            run.job.name.clone(),
            run.session,
            run.handle.is_some(),
        );
        let stored = outcome.clone();
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| {
                library
                    .store_mut()
                    .finish_run(&uid, &stored, finished_ms)
                    .ok();
                Ok(())
            });
        }
        if session.is_none() || self.active != session {
            let (kind, message) = finish_toast(cx.language(), &name, &outcome);
            let label = cx.tr(Text::OpenRun);
            let entity = cx.entity().downgrade();
            self.toasts.update(cx, |toasts, cx| {
                if shown {
                    toasts.push_action(
                        kind,
                        message,
                        label,
                        move |window, cx| {
                            entity
                                .update(cx, |this, cx| this.open_run_session(uid, true, window, cx))
                                .ok();
                        },
                        cx,
                    );
                } else {
                    toasts.push(kind, message, cx);
                }
            });
        }
        if !shown {
            self.runs.list.retain(|run| run.uid != uid);
        }
        JobCenter::trim(cx);
        if let Some(index) = self.runs.delete_after.iter().position(|uid| *uid == job) {
            self.runs.delete_after.remove(index);
            if !self.job_busy(&job) {
                self.runs
                    .list
                    .retain(|run| run.job.uid != job || run.session.is_some());
                self.apply_job_change(JobChange::Delete(job), window, cx);
            }
        }
        self.drop_stale_run_confirm(window, cx);
        self.check_after_stop(window, cx);
        cx.notify();
    }

    /// Closes the run confirmation once the runs it asks about have ended.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn drop_stale_run_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let stale = match self.runs.confirm {
            Some(RunConfirm::Quit) => self.busy() == 0,
            Some(RunConfirm::Disconnect(id)) => !self
                .session(id)
                .and_then(|session| self.session_link(session))
                .is_some_and(|link| link.is_live()),
            Some(RunConfirm::Close(id)) => !self
                .session(id)
                .and_then(|session| self.session_run(session))
                .is_some_and(LiveRun::is_live),
            None => false,
        };
        if stale {
            self.dismiss_run_confirm(window, cx);
        }
    }

    /// Finds the pane that shows a run.
    ///
    /// # Arguments
    /// * `uid` - The run.
    ///
    /// # Returns
    /// The pane, if the run's session is open.
    fn run_pane(&self, uid: RunUid) -> Option<Entity<TerminalPane>> {
        self.sessions
            .iter()
            .find(|session| session.run == Some(uid))
            .and_then(|session| session.focused_pane().cloned())
    }

    /// Opens the session that shows a run, or shows it when it is open.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `activate` - True to show it and give it the keyboard.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn open_run_session(
        &mut self,
        uid: RunUid,
        activate: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.run_of(uid) else {
            return;
        };
        if let Some(id) = run.session.filter(|id| self.session(*id).is_some()) {
            if activate {
                self.activate(id, window, cx);
            }
            return;
        }
        let Some(handle) = run.handle.clone() else {
            return;
        };
        let name = run.job.name.clone();
        let title = name.clone();
        let id = self.add_run_session(
            uid,
            name,
            move |window, cx| TerminalPane::for_run(handle, &title, window, cx),
            window,
            cx,
        );
        if let Some(run) = self.run_mut(uid) {
            run.session = Some(id);
        }
        if activate {
            self.activate(id, window, cx);
        }
        cx.notify();
    }

    /// Adds a session that shows a run, live or stored, in one pane.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `name` - The job's name, used as the session's name.
    /// * `build` - Creates the pane.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The new session's id; it is not shown yet.
    pub(super) fn add_run_session(
        &mut self,
        uid: RunUid,
        name: String,
        build: impl FnOnce(&mut Window, &mut Context<TerminalPane>) -> TerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionId {
        let id = self.ids.next_session();
        let tree = PaneTree::new();
        let key = tree.leaves()[0];
        let slot = self.attach_pane(id, key, build, window, cx);
        self.sessions.push(Session {
            id,
            tree,
            panes: vec![slot],
            focused: key,
            tracker: None,
            layout_save: None,
            name: Some(name),
            pinned: false,
            incognito: false,
            run: Some(uid),
            remote: None,
        });
        id
    }

    /// Forgets a closed run session; a finished run goes with it.
    ///
    /// # Arguments
    /// * `uid` - The run the session showed.
    pub(super) fn run_session_closed(&mut self, uid: RunUid) {
        if let Some(run) = self.run_mut(uid) {
            run.session = None;
        }
        self.runs.list.retain(|run| run.uid != uid || run.is_live());
        self.runs.logs.retain(|log| log.summary.uid != uid);
    }

    /// Pauses or resumes a run.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `cx` - The view's context.
    pub(super) fn toggle_pause(&mut self, uid: RunUid, cx: &mut Context<Self>) {
        let Some(run) = self.run_of(uid) else {
            return;
        };
        if let Some(handle) = &run.handle {
            if run.paused() {
                handle.resume();
            } else if run.pausable() {
                handle.pause();
            }
        }
        cx.notify();
    }

    /// Stops a run, or cancels it while its environment is read.
    ///
    /// # Arguments
    /// * `uid` - The run.
    /// * `cx` - The view's context.
    pub(super) fn stop_run(&mut self, uid: RunUid, cx: &mut Context<Self>) {
        let Some(run) = self.run_mut(uid) else {
            return;
        };
        match &run.handle {
            Some(handle) => handle.stop(),
            None => run.cancelled = true,
        }
        cx.notify();
    }

    /// Stops every run of a job.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `cx` - The view's context.
    fn stop_job_runs(&mut self, job: JobUid, cx: &mut Context<Self>) {
        let uids: Vec<RunUid> = self
            .runs
            .list
            .iter()
            .filter(|run| run.job.uid == job && run.is_live())
            .map(|run| run.uid)
            .collect();
        for uid in uids {
            self.stop_run(uid, cx);
        }
    }

    /// Deletes a job, stopping its live run first.
    ///
    /// # Arguments
    /// * `job` - The job.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn delete_job(&mut self, job: JobUid, window: &mut Window, cx: &mut Context<Self>) {
        if self.job_busy(&job) {
            if !self.runs.delete_after.contains(&job) {
                self.runs.delete_after.push(job);
            }
            self.stop_job_runs(job, cx);
            if !self.job_busy(&job) {
                self.runs.delete_after.retain(|uid| *uid != job);
                self.apply_job_change(JobChange::Delete(job), window, cx);
            }
            return;
        }
        self.runs
            .list
            .retain(|run| run.job.uid != job || run.session.is_some());
        self.apply_job_change(JobChange::Delete(job), window, cx);
    }

    /// Stops every live run, then quits or resets once they ended.
    ///
    /// # Arguments
    /// * `after` - What to do once nothing runs.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn stop_all(
        &mut self,
        after: AfterStop,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.runs.after_stop = Some(after);
        self.ending = true;
        let uids: Vec<RunUid> = self
            .runs
            .list
            .iter()
            .filter(|run| run.is_live())
            .map(|run| run.uid)
            .collect();
        for uid in uids {
            self.stop_run(uid, cx);
        }
        self.disconnect_all(window, cx);
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(STOP_DEADLINE).await;
            this.update_in(cx, |this, window, cx| {
                if this.runs.after_stop.is_some() {
                    this.runs.list.clear();
                    this.forget_links();
                    this.check_after_stop(window, cx);
                }
            })
            .ok();
        })
        .detach();
        self.check_after_stop(window, cx);
    }

    /// Quits or resets once no run is live, if that was asked.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn check_after_stop(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() > 0 {
            return;
        }
        match self.runs.after_stop.take() {
            Some(AfterStop::Quit) => cx.quit(),
            Some(AfterStop::Reset) => {
                self.runs.list.clear();
                self.forget_links();
                self.reset_all(cx);
            }
            None => {}
        }
    }

    /// Counts what quitting would stop: live runs and live SSH connections.
    ///
    /// # Returns
    /// How many.
    pub(super) fn busy(&self) -> usize {
        self.live_runs() + self.live_links()
    }

    /// Quits, asking first when jobs run or SSH connections are open.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub fn request_quit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy() == 0 {
            self.ending = true;
            cx.quit();
        } else {
            self.ask_run(RunConfirm::Quit, window, cx);
        }
    }

    /// Closes the window, which quits Rustle, asking first when jobs are running.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.window_should_close(window, cx) {
            window.remove_window();
        }
    }

    /// Lets the window close when no job runs, saving its place; otherwise asks first.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// True when the window may close now.
    pub(super) fn window_should_close(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.busy() == 0 {
            SettingsCenter::save_window(cx, self.window_state.clone());
            return true;
        }
        self.ask_run(RunConfirm::Quit, window, cx);
        false
    }

    /// Opens a confirmation about runs.
    ///
    /// # Arguments
    /// * `confirm` - What would happen.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn ask_run(
        &mut self,
        confirm: RunConfirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.runs.confirm = Some(confirm);
        self.runs.modal_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the run confirmation without doing anything.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn dismiss_run_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.runs.confirm.take(), Some(RunConfirm::Quit)) {
            crate::update::UpdateCenter::cancel_restart(cx);
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Does what the run confirmation asked about.
    ///
    /// # Arguments
    /// * `stop` - True to stop the run; false keeps it going in the background.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn accept_run_confirm(&mut self, stop: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(confirm) = self.runs.confirm.take() else {
            return;
        };
        match confirm {
            RunConfirm::Close(id) => {
                if stop && let Some(uid) = self.session(id).and_then(|session| session.run) {
                    self.stop_run(uid, cx);
                }
                self.discard_session(id, window, cx);
            }
            RunConfirm::Disconnect(id) => self.discard_session(id, window, cx),
            RunConfirm::Quit => self.stop_all(AfterStop::Quit, window, cx),
        }
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Redraws every second while a run goes, so its clock moves.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.runs.ticking {
            return;
        }
        self.runs.ticking = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let going = this
                    .update(cx, |this, cx| {
                        let live = this.busy() > 0;
                        this.runs.ticking = live;
                        if live {
                            cx.notify();
                        }
                        live
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            }
        })
        .detach();
    }

    /// Renders the pause or resume and stop buttons of a run.
    ///
    /// # Arguments
    /// * `run` - The run.
    /// * `id` - A prefix that keeps the element ids apart.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The buttons.
    pub(super) fn render_run_controls(
        &self,
        run: &LiveRun,
        id: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let uid = run.uid;
        let (icon, label) = if run.paused() {
            (Icon::Play, Text::ResumeRun)
        } else {
            (Icon::Pause, Text::PauseRun)
        };
        let stoppable = run.is_live() && !matches!(run.state, State::Stopping { .. });
        div()
            .flex()
            .items_center()
            .gap(px(spacing::S2))
            .children(can_pause().then(|| {
                IconButton::new((id, 0usize), icon, cx.tr(label))
                    .size(ButtonSize::Small)
                    .disabled(!run.paused() && !run.pausable())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_pause(uid, cx);
                    }))
            }))
            .child(
                IconButton::new((id, 1usize), Icon::Stop, cx.tr(Text::StopRun))
                    .size(ButtonSize::Small)
                    .disabled(!stoppable)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.stop_run(uid, cx);
                    })),
            )
            .into_any_element()
    }

    /// Renders the rows of the runs that go now.
    ///
    /// # Arguments
    /// * `query` - The trimmed search text.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// One row per live run whose job matches.
    pub(super) fn render_running_rows(&self, query: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let language = cx.language();
        self.runs
            .list
            .iter()
            .filter(|run| run.is_live())
            .filter(|run| super::history::folded_contains(&run.job.name, query))
            .enumerate()
            .map(|(index, run)| {
                let uid = run.uid;
                ListRow::new(("running", index), run.job.name.clone())
                    .icon(Icon::Jobs)
                    .subtitle(run.line(language))
                    .trailing(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::S4))
                            .child(
                                div()
                                    .mr(px(spacing::S2))
                                    .child(StatusDot::new(run.status())),
                            )
                            .child(self.render_run_controls(run, "running-controls", cx)),
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_run_session(uid, true, window, cx)
                    }))
                    .into_any_element()
            })
            .collect()
    }

    /// Renders the strip above a run session's terminal: state, controls and Run again.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The strip, or `None` when the visible session is not a run.
    pub(super) fn render_run_header(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let session = self.active_session()?;
        if let Some(link) = self.session_link(session) {
            return Some(self.render_link_header(link, cx));
        }
        let Some(run) = self.session_run(session) else {
            return self
                .session_log(session)
                .map(|log| self.render_log_header(log, cx));
        };
        let job = run.job.uid;
        let again = JobCenter::job(cx, &job).is_some() && !self.job_busy(&job);
        let trailing = if run.is_live() {
            self.render_run_controls(run, "run-header-controls", cx)
        } else {
            Button::new("run-again", cx.tr(Text::RunAgain))
                .variant(ButtonVariant::Secondary)
                .size(ButtonSize::Small)
                .icon(Icon::Play)
                .disabled(!again)
                .on_click(cx.listener(move |this, _, window, cx| this.play_job(job, window, cx)))
                .into_any_element()
        };
        Some(self.run_strip(run.status(), run.line(cx.language()), trailing, cx))
    }

    /// Renders the strip above a run session's terminal.
    ///
    /// # Arguments
    /// * `status` - The run's dot.
    /// * `line` - The run's state line.
    /// * `trailing` - The controls on the right.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The strip.
    pub(super) fn run_strip(
        &self,
        status: Status,
        line: String,
        trailing: AnyElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(spacing::S8))
            .h(px(size::TAB_STRIP))
            .px(px(spacing::S12))
            .border_b_1()
            .border_color(theme.border.subtle.hsla())
            .bg(theme.surface[1].hsla())
            .child(StatusDot::new(status))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(px(font_size::SM))
                    .text_color(theme.text.secondary.hsla())
                    .child(line),
            )
            .child(trailing)
            .into_any_element()
    }

    /// Renders the run confirmation.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The dialog, or `None` when none is open.
    pub(super) fn render_run_confirm(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let confirm = self.runs.confirm?;
        let language = cx.language();
        let (title, body, keep, accept) = match confirm {
            RunConfirm::Close(id) => {
                let run = self
                    .session(id)
                    .and_then(|session| self.session_run(session));
                let name = run.map(|run| run.job.name.clone()).unwrap_or_default();
                let keep = run.is_some_and(|run| may_keep_running(run.job.mode));
                (
                    Text::StopJobTitle,
                    format::still_running(language, &name),
                    keep,
                    Text::StopAndClose,
                )
            }
            RunConfirm::Disconnect(id) => {
                let name = self
                    .session(id)
                    .and_then(|session| self.session_link(session))
                    .map(|link| link.target.name().to_string())
                    .unwrap_or_default();
                (
                    Text::DisconnectTitle,
                    format::ends_connection(language, &name),
                    false,
                    Text::DisconnectAndClose,
                )
            }
            RunConfirm::Quit => (
                if self.live_links() > 0 {
                    Text::QuitBusyTitle
                } else {
                    Text::QuitRunningTitle
                },
                format::running_work(language, self.live_runs(), self.live_links()),
                false,
                Text::StopAndQuit,
            ),
        };
        let entity = cx.entity().downgrade();
        let mut modal = Modal::new("run-confirm", cx.tr(title), body, move |window, cx| {
            entity
                .update(cx, |this, cx| this.dismiss_run_confirm(window, cx))
                .ok();
        })
        .focus(self.runs.modal_focus.clone())
        .action(
            Button::new("run-confirm-cancel", cx.tr(Text::Cancel))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_run_confirm(window, cx))),
        );
        if keep {
            modal = modal.action(
                Button::new("run-confirm-keep", cx.tr(Text::KeepRunning))
                    .variant(ButtonVariant::Secondary)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.accept_run_confirm(false, window, cx)
                    })),
            );
        }
        Some(
            modal
                .action(
                    Button::new("run-confirm-accept", cx.tr(accept))
                        .variant(ButtonVariant::Danger)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.accept_run_confirm(true, window, cx)
                        })),
                )
                .into_any_element(),
        )
    }
}

/// Describes a job's newest run for its row, preferring the one Rustle holds in memory.
///
/// # Arguments
/// * `language` - The display language.
/// * `run` - The run in memory, if any.
/// * `stored` - The newest stored run, if any.
/// * `now` - The current time in Unix milliseconds.
///
/// # Returns
/// The row's second line and its dot.
pub(super) fn job_line(
    language: Language,
    run: Option<&LiveRun>,
    stored: Option<&RunSummary>,
    now: i64,
) -> (String, Option<Status>) {
    match run {
        Some(run) if run.is_live() => (run.line(language), Some(run.status())),
        Some(LiveRun {
            state: State::Finished(outcome),
            finished_ms: Some(finished),
            ..
        }) => (
            format!(
                "{} · {}",
                outcome_text(language, outcome),
                format::ago(language, now, *finished)
            ),
            Some(outcome_status(outcome)),
        ),
        _ => (last_result(language, stored, now), last_status(stored)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_jobs::{SkipReason, Trigger};

    fn summary(status: RunStatus, started_ms: i64, finished_ms: Option<i64>) -> RunSummary {
        RunSummary {
            uid: RunUid::from_bytes([1; 16]),
            job: JobUid::from_bytes([2; 16]),
            trigger: Trigger::Manual,
            status,
            started_ms,
            finished_ms,
            bytes: 0,
        }
    }

    #[test]
    fn run_lines_follow_the_machine_state() {
        let second = Duration::from_secs(1);
        let line = |state: State| run_line(Language::En, &state, 5, second * 34, second / 4);
        assert_eq!(
            line(State::Running {
                step: 1,
                attempt: 0
            }),
            "Step 2/5 · 00:34"
        );
        assert_eq!(
            line(State::PausedBetween {
                step: 2,
                attempt: 1
            }),
            "Paused · step 3/5"
        );
        assert_eq!(
            line(State::WaitingRetry {
                step: 0,
                attempt: 1
            }),
            "Retrying in 1 s"
        );
        assert_eq!(
            line(State::Stopping {
                step: 0,
                attempt: 0,
                forced: false
            }),
            "Stopping…"
        );
        assert_eq!(
            run_line(
                Language::Es,
                &State::Finished(Outcome::Failed { step: 2 }),
                5,
                second,
                second
            ),
            "Falló en el paso 3"
        );
    }

    #[test]
    fn outcomes_have_a_text_a_dot_and_a_toast() {
        let outcomes = [
            (Outcome::Succeeded, Status::Connected, ToastKind::Success),
            (
                Outcome::CompletedWithFailures,
                Status::Warning,
                ToastKind::Error,
            ),
            (
                Outcome::Failed { step: 0 },
                Status::Failed,
                ToastKind::Error,
            ),
            (
                Outcome::Stopped { step: 1 },
                Status::Stopped,
                ToastKind::Info,
            ),
            (
                Outcome::CouldNotStart {
                    step: 0,
                    reason: "gone".to_string(),
                },
                Status::Failed,
                ToastKind::Error,
            ),
        ];
        for (outcome, status, kind) in outcomes {
            assert_eq!(outcome_status(&outcome), status);
            assert_eq!(finish_toast(Language::En, "Deploy", &outcome).0, kind);
            assert!(!outcome_text(Language::Es, &outcome).is_empty());
        }
        assert_eq!(
            finish_toast(Language::En, "Deploy", &Outcome::Failed { step: 2 }).1,
            "Deploy failed at step 3"
        );
        assert_eq!(
            finish_toast(Language::Es, "Backup", &Outcome::Succeeded).1,
            "Backup terminó"
        );
    }

    #[test]
    fn rows_describe_the_newest_stored_run() {
        let hour = 3_600_000;
        let now = 10 * hour;
        assert_eq!(last_result(Language::En, None, now), "Never run");
        assert_eq!(last_status(None), None);
        let ok = summary(
            RunStatus::Finished(Outcome::Succeeded),
            now - 3 * hour,
            Some(now - 2 * hour),
        );
        assert_eq!(
            last_result(Language::En, Some(&ok), now),
            "Succeeded · 2 h ago"
        );
        assert_eq!(last_status(Some(&ok)), Some(Status::Connected));
        let failed = summary(
            RunStatus::Finished(Outcome::Failed { step: 2 }),
            now - hour,
            Some(now - 5 * 60_000),
        );
        assert_eq!(
            last_result(Language::Es, Some(&failed), now),
            "Falló en el paso 3 · hace 5 min"
        );
        let crashed = summary(RunStatus::Running, now - hour, None);
        assert_eq!(
            last_result(Language::En, Some(&crashed), now),
            "Interrupted · 1 h ago"
        );
        let skipped = summary(
            RunStatus::Skipped {
                reason: SkipReason::Closed,
                count: 3,
            },
            now,
            None,
        );
        assert_eq!(
            last_result(Language::Es, Some(&skipped), now),
            "Omitida · ahora"
        );
        assert_eq!(last_status(Some(&skipped)), Some(Status::Stopped));
    }

    #[test]
    fn only_background_runs_may_keep_running_when_their_session_closes() {
        assert!(may_keep_running(Mode::Background));
        assert!(!may_keep_running(Mode::Visible));
    }
}
