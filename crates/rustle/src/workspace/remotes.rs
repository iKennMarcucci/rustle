use std::collections::HashSet;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    AnyElement, Context, FocusHandle, IntoElement, ParentElement, Styled, Task, Window, div,
    prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text, text};
use rustle_core::ids::SessionId;
use rustle_core::metrics::spacing;
use rustle_core::secret::SecretError;
use rustle_core::shell::encode_hex;
use rustle_remote::{
    Broker, BrokerConfig, BrokerEvent, ConfigHost, ConnectionId, DialogAnswer, Host, HostUid,
    Phase, Problem, Registration, Token, chain,
};
use rustle_session::{
    PaneTree, RESTORED_LINES, RestoredSession, SessionState, Tracker, pane_blocks,
};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::Icon;
use rustle_ui::list::{ListRow, Status, StatusDot};
use rustle_ui::overlay::ToastKind;
use rustle_ui::state::UiExt;

use super::connect::Pending;
use super::runs::{FRAME, RunConfirm};
use super::{Session, Workspace, recording_uid};
use crate::SSH_CONFIG_VARIABLE;
use crate::jobs::center::Load;
use crate::jobs::environment::set_var;
use crate::jobs::live::{NoticeReceiver, notices};
use crate::jobs::runner::DEFAULT_SIZE;
use crate::platform::{
    AskpassEndpoint, PLATFORM, askpass_helper, base_environment, home_dir, members_of,
    random_bytes, ssh_program,
};
use crate::recorder::{Recorder, now_ms};
use crate::remote::center::{HostCenter, Keychain};
use crate::remote::connection::{Attempt, ConnectionHandle, ConnectionNotice, FAILED_TO_START};
use crate::remote::plan::{
    ConfigInputs, Inputs, Plan, config_title, connection_title, local_user, plan, plan_config,
    resolve_effective,
};
use crate::terminal::{TerminalPane, palette};

const SSH_FAILED: i32 = 255;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct LinkKey(u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Target {
    Saved(Host),
    Config(ConfigHost),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinkState {
    Connecting,
    Connected,
    Ended(i32),
}

pub(super) struct LiveLink {
    pub(super) key: LinkKey,
    pub(super) target: Target,
    names: Vec<(HostUid, String)>,
    pub(super) broker: Option<ConnectionId>,
    handle: ConnectionHandle,
    pub(super) state: LinkState,
    started: bool,
    pub(super) asked: bool,
    pub(super) connected: Option<Instant>,
    stored_at: Option<i64>,
    pub(super) session: SessionId,
    _bridge: Task<()>,
}

pub(super) struct Links {
    pub(super) list: Vec<LiveLink>,
    next: u64,
    broker: Option<Arc<Broker>>,
    pub(super) dialogs: Vec<Pending>,
    suspects: HashSet<HostUid>,
    pub(super) modal_focus: FocusHandle,
    _events: Option<Task<()>>,
}

impl Links {
    /// Creates the state of SSH connections, with none open.
    ///
    /// # Arguments
    /// * `modal_focus` - The handle connect dialogs focus to receive Escape.
    ///
    /// # Returns
    /// No connections, dialogs or broker.
    pub(super) fn new(modal_focus: FocusHandle) -> Self {
        Self {
            list: Vec::new(),
            next: 1,
            broker: None,
            dialogs: Vec::new(),
            suspects: HashSet::new(),
            modal_focus,
            _events: None,
        }
    }

    /// Asks the broker where a connection's authentication is.
    ///
    /// # Arguments
    /// * `id` - The broker's id for the attempt.
    ///
    /// # Returns
    /// The phase, or `None` when no broker runs or the attempt ended.
    pub(super) fn phase(&self, id: ConnectionId) -> Option<Phase> {
        self.broker.as_ref().and_then(|broker| broker.phase(id))
    }

    /// Stops the askpass broker, which removes its socket folder.
    pub(super) fn stop_broker(&mut self) {
        self._events = None;
        self.broker = None;
    }
}

impl Target {
    /// Names the host the connection goes to.
    ///
    /// # Returns
    /// The saved host's name or the config entry's alias.
    pub(super) fn name(&self) -> &str {
        match self {
            Target::Saved(host) => &host.name,
            Target::Config(entry) => &entry.alias,
        }
    }

    /// Returns the saved host's id.
    ///
    /// # Returns
    /// The id, or `None` for a config entry.
    pub(super) fn uid(&self) -> Option<HostUid> {
        match self {
            Target::Saved(host) => Some(host.uid),
            Target::Config(_) => None,
        }
    }
}

impl LiveLink {
    /// Tells whether ssh runs or is being prepared.
    ///
    /// # Returns
    /// True until the attempt ended.
    pub(super) fn is_live(&self) -> bool {
        !matches!(self.state, LinkState::Ended(_))
    }

    /// Finds the name of a host of this connection's chain.
    ///
    /// # Arguments
    /// * `uid` - The host.
    ///
    /// # Returns
    /// The name it had when the attempt started, or the target's name.
    pub(super) fn name_of(&self, uid: Option<HostUid>) -> String {
        uid.and_then(|uid| self.names.iter().find(|(host, _)| *host == uid))
            .map_or_else(|| self.target.name().to_string(), |(_, name)| name.clone())
    }
}

/// Describes where a connection is.
///
/// # Arguments
/// * `language` - The display language.
/// * `state` - The connection's state.
/// * `waiting` - True while a dialog of the connection is open.
/// * `connected_for` - How long it has been connected, when it is.
///
/// # Returns
/// Text such as `Connected · 01:23` or `Connection failed · exit code 255`.
pub(super) fn link_line(
    language: Language,
    state: LinkState,
    waiting: bool,
    connected_for: Option<Duration>,
) -> String {
    let tr = |key| text(PLATFORM, language, key).to_string();
    match state {
        LinkState::Connecting if waiting => tr(Text::WaitingForYou),
        LinkState::Connecting => tr(Text::Connecting),
        LinkState::Connected => match connected_for {
            Some(elapsed) => format!(
                "{} · {}",
                tr(Text::Connected),
                format::clock(elapsed.as_millis())
            ),
            None => tr(Text::Connected),
        },
        LinkState::Ended(0) => tr(Text::Disconnected),
        LinkState::Ended(FAILED_TO_START) => tr(Text::SshNotStarted),
        LinkState::Ended(SSH_FAILED) => format!(
            "{} · {} {SSH_FAILED}",
            tr(Text::ConnectionFailed),
            tr(Text::ExitCode)
        ),
        LinkState::Ended(code) => format!(
            "{} · {} {code}",
            tr(Text::ConnectionEnded),
            tr(Text::ExitCode)
        ),
    }
}

/// Picks the dot of a connection.
///
/// # Arguments
/// * `state` - The connection's state.
/// * `waiting` - True while a dialog of the connection is open.
///
/// # Returns
/// Warning while it waits for the user, connected, stopped after a clean end, failed otherwise.
pub(super) fn link_status(state: LinkState, waiting: bool) -> Status {
    match state {
        LinkState::Connecting if waiting => Status::Warning,
        LinkState::Connecting => Status::Running,
        LinkState::Connected => Status::Connected,
        LinkState::Ended(0) => Status::Stopped,
        LinkState::Ended(_) => Status::Failed,
    }
}

/// Lists the names of the hosts a connection goes through, then the target.
///
/// # Arguments
/// * `host` - The target.
/// * `all` - Every saved host.
///
/// # Returns
/// Each host's id and name, outermost hop first.
fn chain_names(host: &Host, all: &[Host]) -> Vec<(HostUid, String)> {
    chain(host, all)
        .unwrap_or_default()
        .into_iter()
        .chain(std::iter::once(host))
        .map(|host| (host.uid, host.name.clone()))
        .collect()
}

impl Workspace {
    /// Finds a connection.
    ///
    /// # Arguments
    /// * `key` - The connection.
    ///
    /// # Returns
    /// The connection, if its session is open.
    pub(super) fn link(&self, key: LinkKey) -> Option<&LiveLink> {
        self.links.list.iter().find(|link| link.key == key)
    }

    pub(super) fn link_mut(&mut self, key: LinkKey) -> Option<&mut LiveLink> {
        self.links.list.iter_mut().find(|link| link.key == key)
    }

    pub(super) fn link_by_broker(&mut self, id: ConnectionId) -> Option<&mut LiveLink> {
        self.links
            .list
            .iter_mut()
            .find(|link| link.broker == Some(id))
    }

    /// Returns the connection a session shows.
    ///
    /// # Arguments
    /// * `session` - The session.
    ///
    /// # Returns
    /// The connection, if the session is a host session.
    pub(super) fn session_link(&self, session: &Session) -> Option<&LiveLink> {
        session.remote.and_then(|key| self.link(key))
    }

    /// Counts the connections whose ssh runs or is being prepared.
    ///
    /// # Returns
    /// How many.
    pub(super) fn live_links(&self) -> usize {
        self.links.list.iter().filter(|link| link.is_live()).count()
    }

    /// Counts the live connections to a host.
    ///
    /// # Arguments
    /// * `uid` - The host.
    ///
    /// # Returns
    /// How many.
    pub(super) fn host_links(&self, uid: HostUid) -> usize {
        self.links
            .list
            .iter()
            .filter(|link| link.target.uid() == Some(uid) && link.is_live())
            .count()
    }

    /// Tells whether a dialog of the connection is open.
    ///
    /// # Arguments
    /// * `key` - The connection.
    ///
    /// # Returns
    /// True while one waits for the user.
    pub(super) fn link_waiting(&self, key: LinkKey) -> bool {
        self.links.dialogs.iter().any(|pending| pending.key == key)
    }

    /// Describes a connection for its rows and strip.
    ///
    /// # Arguments
    /// * `link` - The connection.
    /// * `language` - The display language.
    ///
    /// # Returns
    /// The state line and the dot.
    pub(super) fn link_view(&self, link: &LiveLink, language: Language) -> (String, Status) {
        let waiting = self.link_waiting(link.key);
        let since = link.connected.map(|at| at.elapsed());
        let line = link_line(language, link.state, waiting, since);
        let line = match link.stored_at {
            Some(at) => format!("{line} · {}", format::ago(language, now_ms(), at)),
            None => line,
        };
        (line, link_status(link.state, waiting))
    }

    /// Opens a new session that connects to a saved host.
    ///
    /// # Arguments
    /// * `uid` - The host.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn connect_host(
        &mut self,
        uid: HostUid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(host) = HostCenter::host(cx, &uid) else {
            return;
        };
        let language = cx.language();
        if let Err(problem) = chain(&host, &HostCenter::hosts(cx)) {
            self.link_problem(&host.name, &problem.message(language), cx);
            return;
        }
        self.open_link(Target::Saved(host), window, cx);
    }

    /// Opens a new session that runs plain `ssh <alias>` for an entry of the user's ssh config.
    ///
    /// # Arguments
    /// * `alias` - The entry's alias.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn connect_config(
        &mut self,
        alias: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = HostCenter::config_host(cx, alias) else {
            return;
        };
        if let Some(problem) = entry.problem() {
            self.link_problem(&entry.alias, &problem.message(cx.language()), cx);
            return;
        }
        self.open_link(Target::Config(entry), window, cx);
    }

    /// Opens the session of a new connection and starts preparing ssh.
    ///
    /// # Arguments
    /// * `target` - The saved host or config entry.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn open_link(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        let name = target.name().to_string();
        let record = match &target {
            Target::Saved(host) if host.save_output => {
                recording_uid(cx).map(|uid| (uid, host.uid.to_string()))
            }
            _ => None,
        };
        let recording = record.is_some();
        let size = self
            .active_pane()
            .and_then(|pane| pane.read(cx).grid_size())
            .unwrap_or(DEFAULT_SIZE);
        let (observer, receiver) = notices();
        let handle = match ConnectionHandle::start(size, palette(cx.theme()), observer) {
            Ok(handle) => handle,
            Err(error) => {
                self.link_problem(&name, &error.to_string(), cx);
                return;
            }
        };
        let key = LinkKey(self.links.next);
        self.links.next += 1;
        let bridge = self.link_bridge(key, receiver, window, cx);
        let (pane_name, pane_handle) = (name.clone(), handle.clone());
        let session = self.add_link_session(
            key,
            name,
            move |window, cx| {
                let mut pane = TerminalPane::for_host(pane_handle, &pane_name, window, cx);
                pane.set_recording(recording);
                pane
            },
            window,
            cx,
        );
        self.links.list.push(LiveLink {
            key,
            target,
            names: Vec::new(),
            broker: None,
            handle,
            state: LinkState::Connecting,
            started: false,
            asked: false,
            connected: None,
            stored_at: None,
            session,
            _bridge: bridge,
        });
        if let Some((uid, host)) = record {
            self.start_record(session, uid, Some(host), cx);
        }
        self.activate(session, window, cx);
        self.ensure_ticker(cx);
        self.dial(key, window, cx);
        cx.notify();
    }

    /// Starts ssh again in an ended connection's session, with the host as saved now.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn reconnect_link(
        &mut self,
        key: LinkKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target) = self
            .link(key)
            .filter(|link| !link.is_live())
            .map(|link| link.target.clone())
        else {
            return;
        };
        let target = match target {
            Target::Saved(host) => match HostCenter::host(cx, &host.uid) {
                Some(host) => Target::Saved(host),
                None => return,
            },
            Target::Config(entry) => {
                Target::Config(HostCenter::config_host(cx, &entry.alias).unwrap_or(entry))
            }
        };
        if let Some(link) = self.link_mut(key) {
            link.target = target;
            link.state = LinkState::Connecting;
            link.connected = None;
            link.stored_at = None;
            link.asked = false;
        }
        self.ensure_ticker(cx);
        self.dial(key, window, cx);
        cx.notify();
    }

    /// Hangs up a connection, or stops it while it is being prepared.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn disconnect_link(
        &mut self,
        key: LinkKey,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(link) = self.link_mut(key).filter(|link| link.is_live()) else {
            return;
        };
        if link.started {
            link.handle.disconnect();
        } else {
            link.state = LinkState::Ended(0);
            self.check_after_stop(window, cx);
        }
        cx.notify();
    }

    /// Hangs up every live connection.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn disconnect_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<LinkKey> = self
            .links
            .list
            .iter()
            .filter(|link| link.is_live())
            .map(|link| link.key)
            .collect();
        for key in keys {
            self.disconnect_link(key, window, cx);
        }
    }

    /// Hangs up the live connections to a host.
    ///
    /// # Arguments
    /// * `uid` - The host.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn disconnect_host(
        &mut self,
        uid: HostUid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let keys: Vec<LinkKey> = self
            .links
            .list
            .iter()
            .filter(|link| link.target.uid() == Some(uid) && link.is_live())
            .map(|link| link.key)
            .collect();
        for key in keys {
            self.disconnect_link(key, window, cx);
        }
    }

    /// Forgets every connection without waiting for ssh, before a reset or a forced quit.
    pub(super) fn forget_links(&mut self) {
        for link in self.links.list.drain(..) {
            link.handle.close();
        }
        for pending in self.links.dialogs.drain(..) {
            pending.dialog.answer(DialogAnswer::Cancel);
        }
    }

    /// Opens a stored ssh session again: its blocks read-only above a connection that waits for Reconnect.
    ///
    /// # Arguments
    /// * `restored` - The stored session.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn resume_link(
        &mut self,
        restored: RestoredSession,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let RestoredSession {
            summary,
            tree,
            blocks,
            ..
        } = restored;
        let uid = summary
            .host
            .as_deref()
            .and_then(HostUid::parse)
            .unwrap_or(HostUid::from_bytes([0; 16]));
        if HostCenter::load(cx) != Load::Ready {
            HostCenter::reload(cx);
        }
        let host =
            HostCenter::host(cx, &uid).unwrap_or_else(|| Host::new(uid, &summary.title, "", 0));
        let (observer, receiver) = notices();
        let size = self
            .active_pane()
            .and_then(|pane| pane.read(cx).grid_size())
            .unwrap_or(DEFAULT_SIZE);
        let handle = match ConnectionHandle::start(size, palette(cx.theme()), observer) {
            Ok(handle) => handle,
            Err(error) => {
                self.link_problem(&host.name, &error.to_string(), cx);
                return;
            }
        };
        let stored = pane_blocks(&tree, blocks, RESTORED_LINES)
            .into_iter()
            .flat_map(|(_, blocks)| blocks)
            .collect();
        handle.terminal().lock().show_stored_blocks(stored);
        let key = LinkKey(self.links.next);
        self.links.next += 1;
        let bridge = self.link_bridge(key, receiver, window, cx);
        let (pane_name, pane_handle) = (host.name.clone(), handle.clone());
        let session = self.add_link_session(
            key,
            host.name.clone(),
            move |window, cx| {
                let mut pane = TerminalPane::for_host(pane_handle, &pane_name, window, cx);
                pane.set_recording(true);
                pane
            },
            window,
            cx,
        );
        self.links.list.push(LiveLink {
            key,
            target: Target::Saved(host),
            names: Vec::new(),
            broker: None,
            handle,
            state: LinkState::Ended(0),
            started: false,
            asked: false,
            connected: None,
            stored_at: Some(summary.last_active_ms),
            session,
            _bridge: bridge,
        });
        let stored = summary.uid;
        if let Some(session) = self.session_mut(session) {
            session.tracker = Some(Tracker::resume(stored));
        }
        if let Some(recorder) = cx.try_global::<Recorder>() {
            recorder.write(move |library| library.set_state(&stored, SessionState::Open, now_ms()));
        }
        self.sync_record(session, cx);
        self.reload_history(cx);
        self.activate(session, window, cx);
        cx.notify();
    }

    /// Freezes the running block of a recorded ssh session and stores it before the session goes.
    ///
    /// # Arguments
    /// * `id` - The session.
    /// * `cx` - The view's context.
    pub(super) fn seal_link_record(&mut self, id: SessionId, cx: &mut Context<Self>) {
        let Some(session) = self.session(id).filter(|session| session.tracker.is_some()) else {
            return;
        };
        let Some(link) = session
            .remote
            .and_then(|key| self.link(key))
            .filter(|link| link.started)
        else {
            return;
        };
        link.handle.seal();
        let panes: Vec<_> = session
            .panes
            .iter()
            .map(|slot| (slot.key, slot.view.clone()))
            .collect();
        for (key, view) in panes {
            view.update(cx, |pane, cx| pane.run_output(cx));
            self.record_blocks(id, key, &view, cx);
        }
    }

    /// Stores the running block of every recorded ssh session, before the app quits.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    pub(super) fn seal_link_records(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<_> = self
            .sessions
            .iter()
            .filter(|session| session.remote.is_some())
            .map(|session| session.id)
            .collect();
        for id in ids {
            self.seal_link_record(id, cx);
        }
    }

    /// Ends a closed host session's connection.
    ///
    /// # Arguments
    /// * `key` - The connection the session showed.
    pub(super) fn link_session_closed(&mut self, key: LinkKey) {
        if let Some(index) = self.links.list.iter().position(|link| link.key == key) {
            self.links.list.remove(index).handle.close();
        }
        let (closed, kept) = std::mem::take(&mut self.links.dialogs)
            .into_iter()
            .partition(|pending| pending.key == key);
        self.links.dialogs = kept;
        for pending in closed {
            pending.dialog.answer(DialogAnswer::Cancel);
        }
    }

    /// Adds a session that shows a connection in one pane.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `name` - The host's name, used as the session's name.
    /// * `build` - Creates the pane.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The new session's id; it is not shown yet.
    fn add_link_session(
        &mut self,
        key: LinkKey,
        name: String,
        build: impl FnOnce(&mut Window, &mut Context<TerminalPane>) -> TerminalPane,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SessionId {
        let id = self.ids.next_session();
        let tree = PaneTree::new();
        let pane = tree.leaves()[0];
        let slot = self.attach_pane(id, pane, build, window, cx);
        self.sessions.push(Session {
            id,
            tree,
            panes: vec![slot],
            focused: pane,
            tracker: None,
            layout_save: None,
            name: Some(name),
            pinned: false,
            incognito: false,
            run: None,
            remote: Some(key),
        });
        id
    }

    /// Shows a connection problem that stopped it before a session opened.
    ///
    /// # Arguments
    /// * `name` - The host's name.
    /// * `reason` - Why.
    /// * `cx` - The view's context.
    fn link_problem(&mut self, name: &str, reason: &str, cx: &mut Context<Self>) {
        let message = format!(
            "{}: {reason}",
            format::connection_failed(cx.language(), name)
        );
        self.toasts
            .update(cx, |toasts, cx| toasts.push(ToastKind::Error, message, cx));
    }

    /// Works out the ssh command off the main thread, then starts it.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn dial(&mut self, key: LinkKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.link(key).map(|link| link.target.clone()) else {
            return;
        };
        let host = match target {
            Target::Saved(host) => host,
            Target::Config(entry) => return self.dial_config(key, entry, window, cx),
        };
        let all: Vec<Host> = HostCenter::hosts(cx).to_vec();
        let stored: HashSet<HostUid> = all
            .iter()
            .filter(|host| HostCenter::stored(cx, &host.uid))
            .map(|host| host.uid)
            .collect();
        let suspects = self.links.suspects.clone();
        let names = chain_names(&host, &all);
        let env = Arc::clone(&self.runs.env);
        let home = home_dir().to_string_lossy().into_owned();
        let config_file = std::env::var(SSH_CONFIG_VARIABLE)
            .ok()
            .filter(|path| !path.is_empty());
        let local_user = local_user(PLATFORM);
        let title = connection_title(&host, &local_user);
        let Some(ssh) = ssh_program() else {
            return self.ssh_missing(key, &title, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let planned = cx
                .background_executor()
                .spawn(async move {
                    let login = env
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&base_environment(), Instant::now());
                    let inputs = Inputs {
                        platform: PLATFORM,
                        ssh: &ssh.to_string_lossy(),
                        host: &host,
                        all: &all,
                        home: &home,
                        config_file: config_file.as_deref(),
                        local_user: &local_user,
                        stored: &stored,
                        suspects: &suspects,
                        login: &login,
                    };
                    plan(&inputs, resolve_effective)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.dialed(key, &title, names, planned, window, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Works out plain `ssh <alias>` off the main thread, then starts it with no askpass.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `entry` - The config entry.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn dial_config(
        &mut self,
        key: LinkKey,
        entry: ConfigHost,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let env = Arc::clone(&self.runs.env);
        let home = home_dir().to_string_lossy().into_owned();
        let config_file = std::env::var(SSH_CONFIG_VARIABLE)
            .ok()
            .filter(|path| !path.is_empty());
        let local_user = local_user(PLATFORM);
        let title = config_title(&entry, &local_user);
        let Some(ssh) = ssh_program() else {
            return self.ssh_missing(key, &title, cx);
        };
        cx.spawn_in(window, async move |this, cx| {
            let planned = cx
                .background_executor()
                .spawn(async move {
                    let login = env
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(&base_environment(), Instant::now());
                    plan_config(&ConfigInputs {
                        platform: PLATFORM,
                        ssh: &ssh.to_string_lossy(),
                        entry: &entry,
                        home: &home,
                        config_file: config_file.as_deref(),
                        local_user: &local_user,
                        login: &login,
                    })
                })
                .await;
            this.update_in(cx, |this, _, cx| {
                this.dialed_config(key, &title, planned, cx)
            })
            .ok();
        })
        .detach();
    }

    /// Says in the connection's block that this system has no ssh, and where to add it.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `title` - The block's title.
    /// * `cx` - The view's context.
    fn ssh_missing(&mut self, key: LinkKey, title: &str, cx: &mut Context<Self>) {
        let reason = cx.tr(Text::SshMissing);
        if let Some(link) = self.link_mut(key) {
            link.handle.fail(title, reason);
        }
        cx.notify();
    }

    /// Hands plain ssh to the connection's thread.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `title` - The block's title, for a failure.
    /// * `planned` - The ssh command, or why there is none.
    /// * `cx` - The view's context.
    fn dialed_config(
        &mut self,
        key: LinkKey,
        title: &str,
        planned: Result<Plan, Problem>,
        cx: &mut Context<Self>,
    ) {
        let language = cx.language();
        let Some(link) = self
            .link_mut(key)
            .filter(|link| link.state == LinkState::Connecting && !link.started)
        else {
            return;
        };
        match planned {
            Ok(plan) => {
                link.started = true;
                link.handle.connect(Attempt {
                    program: plan.program,
                    args: plan.args,
                    env: plan.env,
                    cwd: plan.cwd,
                    title: plan.title,
                    spawned: Box::new(|_| {}),
                    ended: Box::new(|_| {}),
                });
            }
            Err(problem) => link.handle.fail(title, &problem.message(language)),
        }
        cx.notify();
    }

    /// Registers the planned connection with the broker and starts ssh.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `title` - The block's title, for a failure.
    /// * `names` - The names of the chain's hosts.
    /// * `planned` - The ssh command, or why there is none.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn dialed(
        &mut self,
        key: LinkKey,
        title: &str,
        names: Vec<(HostUid, String)>,
        planned: Result<Plan, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waiting = self
            .link(key)
            .is_some_and(|link| link.state == LinkState::Connecting && !link.started);
        if !waiting {
            return;
        }
        let language = cx.language();
        let started = planned
            .map_err(|problem| problem.message(language))
            .and_then(|plan| self.start_ssh(key, plan, window, cx));
        match started {
            Ok(id) => {
                if let Some(link) = self.link_mut(key) {
                    link.broker = Some(id);
                    link.started = true;
                    link.names = names;
                }
            }
            Err(reason) => {
                if let Some(link) = self.link_mut(key) {
                    link.names = names;
                    link.handle.fail(title, &reason);
                }
            }
        }
        cx.notify();
    }

    /// Registers a connection with the broker and hands ssh to the connection's thread.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `plan` - The ssh command and what each host expects.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The broker's id for the attempt.
    ///
    /// # Errors
    /// Why the broker or the token could not be made.
    fn start_ssh(
        &mut self,
        key: LinkKey,
        plan: Plan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<ConnectionId, String> {
        let broker = self.ensure_broker(window, cx)?;
        let token = random_bytes()
            .map(Token::from_bytes)
            .map_err(|error| error.to_string())?;
        let mut env = plan.env;
        for (name, value) in broker.askpass_env(&token) {
            set_var(&mut env, &name, &value);
        }
        let id = broker.register(Registration {
            token,
            expected: plan.expected,
            labels: plan.labels,
        });
        let (attach, end) = (Arc::downgrade(&broker), Arc::downgrade(&broker));
        let attempt = Attempt {
            program: plan.program,
            args: plan.args,
            env,
            cwd: plan.cwd,
            title: plan.title,
            spawned: Box::new(move |ssh| {
                if let Some(broker) = attach.upgrade() {
                    broker.attach(id, members_of(ssh));
                }
            }),
            ended: Box::new(move |code| {
                if let Some(broker) = end.upgrade() {
                    broker.ended(id, code);
                }
            }),
        };
        if let Some(link) = self.link(key) {
            link.handle.connect(attempt);
        }
        Ok(id)
    }

    /// Starts the askpass broker on first use and carries its events to the window.
    ///
    /// # Arguments
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The running broker.
    ///
    /// # Errors
    /// Why it could not start.
    fn ensure_broker(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Arc<Broker>, String> {
        if let Some(broker) = &self.links.broker {
            return Ok(Arc::clone(broker));
        }
        let language = cx.language();
        let worker = Keychain::worker(cx)
            .ok_or_else(|| SecretError::Unavailable.message(PLATFORM, language))?;
        let helper = askpass_helper().map_err(|error| error.to_string())?;
        let endpoint = random_bytes::<8>()
            .and_then(|bytes| AskpassEndpoint::bind(&encode_hex(&bytes)))
            .map_err(|error| error.to_string())?;
        let (sender, mut receiver) = mpsc::unbounded();
        let config = BrokerConfig {
            helper,
            clock: Arc::new(now_ms),
            on_event: Arc::new(move |event| {
                sender.unbounded_send(event).ok();
            }),
        };
        let broker = Broker::start(config, Box::new(endpoint), worker)
            .map(Arc::new)
            .map_err(|error| error.to_string())?;
        self.links._events = Some(cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this
                    .update_in(cx, |this, window, cx| {
                        this.on_broker_event(event, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
        self.links.broker = Some(Arc::clone(&broker));
        Ok(broker)
    }

    /// Applies what the broker reported.
    ///
    /// # Arguments
    /// * `event` - The event.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn on_broker_event(&mut self, event: BrokerEvent, window: &mut Window, cx: &mut Context<Self>) {
        let language = cx.language();
        match event {
            BrokerEvent::Dialog(dialog) => self.dialog_arrived(dialog, window, cx),
            BrokerEvent::DialogClosed { connection, id } => {
                self.dialog_closed(connection, id, window, cx)
            }
            BrokerEvent::Notice { connection, text } => {
                if self.link_by_broker(connection).is_some() {
                    self.toasts
                        .update(cx, |toasts, cx| toasts.push(ToastKind::Info, text, cx));
                }
            }
            BrokerEvent::Released { connection, .. } => {
                if let Some(link) = self.link_by_broker(connection) {
                    link.asked = true;
                }
            }
            BrokerEvent::Phase {
                connection,
                phase: Phase::Connected,
            } => {
                if let Some(link) = self.link_by_broker(connection)
                    && link.state == LinkState::Connecting
                {
                    link.state = LinkState::Connected;
                    link.connected = Some(Instant::now());
                }
            }
            BrokerEvent::Saved { host, result, .. } => {
                let name = HostCenter::host(cx, &host).map(|host| host.name);
                let (kind, message) = match result {
                    Ok(()) => {
                        HostCenter::mark(cx, host, true);
                        self.links.suspects.remove(&host);
                        (
                            ToastKind::Success,
                            name.map(|name| format::secret_saved(PLATFORM, language, &name)),
                        )
                    }
                    Err(error) => (
                        ToastKind::Error,
                        name.map(|name| {
                            format::secret_not_saved(
                                language,
                                &name,
                                &error.message(PLATFORM, language),
                            )
                        }),
                    ),
                };
                if let Some(message) = message {
                    self.toasts
                        .update(cx, |toasts, cx| toasts.push(kind, message, cx));
                }
            }
            BrokerEvent::Suspect { host, .. } => {
                self.links.suspects.insert(host);
                if let Some(host) = HostCenter::host(cx, &host) {
                    let message = format::secret_refused(language, &host.name);
                    self.toasts
                        .update(cx, |toasts, cx| toasts.push(ToastKind::Info, message, cx));
                }
            }
            BrokerEvent::Phase { .. } | BrokerEvent::Refused(_) => {}
        }
        cx.notify();
    }

    /// Carries a connection's notices to the main thread, at most once per frame.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `receiver` - Its notices.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The task, which ends with the connection's thread.
    fn link_bridge(
        &self,
        key: LinkKey,
        mut receiver: NoticeReceiver<ConnectionNotice>,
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
                        this.on_link_notices(key, notices, window, cx)
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Applies what a connection's thread reported.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `notices` - Its notices, oldest first.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn on_link_notices(
        &mut self,
        key: LinkKey,
        notices: Vec<ConnectionNotice>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut output = false;
        for notice in notices {
            match notice {
                ConnectionNotice::Output => {
                    output = true;
                    if let Some(link) = self.link_mut(key)
                        && link.state == LinkState::Connecting
                        && link.broker.is_some()
                        && !link.asked
                    {
                        link.state = LinkState::Connected;
                        link.connected = Some(Instant::now());
                    }
                }
                ConnectionNotice::Started => {
                    if let Some(link) = self.link_mut(key)
                        && link.state == LinkState::Connecting
                        && matches!(link.target, Target::Config(_))
                    {
                        link.state = LinkState::Connected;
                        link.connected = Some(Instant::now());
                    }
                }
                ConnectionNotice::Ended(code) => {
                    output = true;
                    self.link_ended(key, code, window, cx);
                }
            }
        }
        if output
            && let Some(pane) = self
                .link(key)
                .and_then(|link| self.session(link.session))
                .and_then(Session::focused_pane)
                .cloned()
        {
            pane.update(cx, |pane, cx| pane.run_output(cx));
        }
        cx.notify();
    }

    /// Records how a connection's attempt ended and tells the user when they are elsewhere.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `code` - ssh's exit status, or [`FAILED_TO_START`].
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    fn link_ended(&mut self, key: LinkKey, code: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(link) = self.link_mut(key) else {
            return;
        };
        link.state = LinkState::Ended(code);
        link.broker = None;
        link.started = false;
        link.connected = None;
        let (session, name) = (link.session, link.target.name().to_string());
        let had_dialog = self.links.dialogs.iter().any(|pending| pending.key == key);
        let (closed, kept) = std::mem::take(&mut self.links.dialogs)
            .into_iter()
            .partition(|pending| pending.key == key);
        self.links.dialogs = kept;
        for pending in closed {
            pending.dialog.answer(DialogAnswer::Cancel);
        }
        if had_dialog && self.active == Some(session) {
            self.focus_active(window, cx);
        }
        if code != 0 && self.active != Some(session) {
            let message = format::connection_failed(cx.language(), &name);
            let label = cx.tr(Text::OpenRun);
            let entity = cx.entity().downgrade();
            self.toasts.update(cx, |toasts, cx| {
                toasts.push_action(
                    ToastKind::Error,
                    message,
                    label,
                    move |window, cx| {
                        entity
                            .update(cx, |this, cx| this.activate(session, window, cx))
                            .ok();
                    },
                    cx,
                );
            });
        }
        self.drop_stale_run_confirm(window, cx);
        self.check_after_stop(window, cx);
    }

    /// Opens the session of a connection's dialog from its toast.
    ///
    /// # Arguments
    /// * `key` - The connection.
    /// * `cx` - The view's context.
    pub(super) fn announce_waiting(&mut self, key: LinkKey, cx: &mut Context<Self>) {
        let Some(link) = self.link(key) else {
            return;
        };
        let session = link.session;
        let message = format::waiting_for_you(cx.language(), link.target.name());
        let label = cx.tr(Text::OpenRun);
        let entity = cx.entity().downgrade();
        self.toasts.update(cx, |toasts, cx| {
            toasts.push_action(
                ToastKind::Info,
                message,
                label,
                move |window, cx| {
                    entity
                        .update(cx, |this, cx| this.activate(session, window, cx))
                        .ok();
                },
                cx,
            );
        });
    }

    /// Renders the strip above a host session's terminal: state, Disconnect or Reconnect.
    ///
    /// # Arguments
    /// * `link` - The connection.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The strip.
    pub(super) fn render_link_header(&self, link: &LiveLink, cx: &Context<Self>) -> AnyElement {
        let key = link.key;
        let (mut line, status) = self.link_view(link, cx.language());
        let trailing = if link.is_live() {
            Button::new("link-disconnect", cx.tr(Text::Disconnect))
                .variant(ButtonVariant::Secondary)
                .size(ButtonSize::Small)
                .icon(Icon::Unplug)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.disconnect_link(key, window, cx)),
                )
                .into_any_element()
        } else {
            let saved = match &link.target {
                Target::Saved(host) => HostCenter::host(cx, &host.uid).is_some(),
                Target::Config(_) => true,
            };
            if link.stored_at.is_some() {
                line = format!("{} · {line}", link.target.name());
            }
            if !saved && HostCenter::load(cx) == Load::Ready {
                line = format!("{line} · {}", cx.tr(Text::HostDeleted));
            }
            Button::new("link-reconnect", cx.tr(Text::Reconnect))
                .variant(ButtonVariant::Secondary)
                .size(ButtonSize::Small)
                .icon(Icon::Plug)
                .disabled(!saved)
                .on_click(
                    cx.listener(move |this, _, window, cx| this.reconnect_link(key, window, cx)),
                )
                .into_any_element()
        };
        self.run_strip(status, line, trailing, cx)
    }

    /// Renders the rows of the live connections for the Control tab.
    ///
    /// # Arguments
    /// * `query` - The trimmed search text.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// One row per live connection whose host matches.
    pub(super) fn render_link_rows(&self, query: &str, cx: &Context<Self>) -> Vec<AnyElement> {
        let language = cx.language();
        self.links
            .list
            .iter()
            .filter(|link| link.is_live())
            .filter(|link| super::history::folded_contains(link.target.name(), query))
            .enumerate()
            .map(|(index, link)| {
                let (key, session) = (link.key, link.session);
                let (line, status) = self.link_view(link, language);
                ListRow::new(("link", index), link.target.name().to_string())
                    .icon(Icon::Server)
                    .subtitle(line)
                    .selected(self.active == Some(session))
                    .trailing(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(spacing::S4))
                            .child(div().mr(px(spacing::S2)).child(StatusDot::new(status)))
                            .child(
                                IconButton::new(
                                    ("link-unplug", index),
                                    Icon::Unplug,
                                    cx.tr(Text::Disconnect),
                                )
                                .size(ButtonSize::Small)
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.disconnect_link(key, window, cx);
                                    },
                                )),
                            ),
                    )
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.activate(session, window, cx)),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// Renders the row of a host session in the Sessions list: no rename, pin or menu.
    ///
    /// # Arguments
    /// * `session` - The host session.
    /// * `link` - Its connection.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row with the connection's state and dot.
    pub(super) fn render_link_row(
        &self,
        session: &Session,
        link: &LiveLink,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = session.id;
        let (line, status) = self.link_view(link, cx.language());
        let item = ListRow::new(("session", id.0), session.display_title(cx))
            .icon(Icon::Control)
            .subtitle(line)
            .selected(self.active == Some(id))
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S4))
                    .child(div().mr(px(spacing::S2)).child(StatusDot::new(status)))
                    .child(
                        IconButton::new(
                            ("close-session", id.0),
                            Icon::Close,
                            cx.tr(Text::CloseSession),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_session(id, window, cx);
                            },
                        )),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| this.activate(id, window, cx)));
        div()
            .id(("link-session-row", id.0))
            .child(item)
            .into_any_element()
    }

    /// Asks before closing a host session whose ssh still runs.
    ///
    /// # Arguments
    /// * `id` - The session.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// True when it asked; false when the session may close now.
    pub(super) fn ask_close_link(
        &mut self,
        id: SessionId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let live = self
            .session(id)
            .and_then(|session| self.session_link(session))
            .is_some_and(LiveLink::is_live);
        if live {
            self.ask_run(RunConfirm::Disconnect(id), window, cx);
        }
        live
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_and_a_dot_follow_the_connection() {
        let en = Language::En;
        assert_eq!(
            link_line(en, LinkState::Connecting, false, None),
            "Connecting…"
        );
        assert_eq!(
            link_line(en, LinkState::Connecting, true, None),
            "Waiting for you"
        );
        assert_eq!(
            link_line(
                en,
                LinkState::Connected,
                false,
                Some(Duration::from_secs(83))
            ),
            "Connected · 01:23"
        );
        assert_eq!(
            link_line(en, LinkState::Ended(0), false, None),
            "Disconnected"
        );
        assert_eq!(
            link_line(en, LinkState::Ended(255), false, None),
            "Connection failed · exit code 255"
        );
        assert_eq!(
            link_line(Language::Es, LinkState::Ended(130), false, None),
            "Terminó · código de salida 130"
        );
        assert_eq!(
            link_line(en, LinkState::Ended(FAILED_TO_START), false, None),
            "ssh could not start"
        );
        assert_eq!(link_status(LinkState::Connecting, true), Status::Warning);
        assert_eq!(link_status(LinkState::Connecting, false), Status::Running);
        assert_eq!(link_status(LinkState::Connected, false), Status::Connected);
        assert_eq!(link_status(LinkState::Ended(0), false), Status::Stopped);
        assert_eq!(link_status(LinkState::Ended(255), false), Status::Failed);
    }

    #[test]
    fn chain_names_list_the_hops_then_the_target() {
        let mut gate = Host::new(HostUid::from_bytes([1; 16]), "Gate", "gate", 0);
        gate.jump = None;
        let mut web = Host::new(HostUid::from_bytes([2; 16]), "Web", "web", 0);
        web.jump = Some(gate.uid);
        let all = vec![gate.clone(), web.clone()];
        assert_eq!(
            chain_names(&web, &all),
            [(gate.uid, "Gate".to_string()), (web.uid, "Web".to_string())]
        );
    }
}
