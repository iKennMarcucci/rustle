use std::path::Path;

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, FocusHandle, FontWeight, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, Pixels, Point, SharedString, Styled, Window, div,
    prelude::*, px,
};
use rustle_core::format;
use rustle_core::i18n::{Language, Text};
use rustle_core::metrics::{font_size, font_weight, spacing};
use rustle_remote::{Auth, ConfigHost, Host, HostUid, ReadProblem, jump_choices};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::icon::{Icon, IconView};
use rustle_ui::list::ListRow;
use rustle_ui::overlay::{MenuAction, MenuEntry, Modal, PopoverMenu, ToastKind};
use rustle_ui::state::{ToHsla, UiExt};

use super::Workspace;
use super::aliases::section_open;
use super::history::{fold_header, folded_contains, section};
use super::host_form::{HostForm, HostSeed};
use crate::jobs::center::Load;
use crate::platform::{PLATFORM, home_dir};
use crate::remote::center::{HostCenter, SecretChange};
use crate::remote::ssh_config::{config_line, tilde_path};

const LOCK_SIZE: f32 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HostConfirm {
    Delete(HostUid),
    Discard,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Busy {
    #[default]
    Idle,
    Store,
    Keychain,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum HostChange {
    Save { host: Host, secret: SecretChange },
    Secret { host: Host, secret: SecretChange },
    Delete(HostUid),
}

pub(super) struct HostFailure {
    change: HostChange,
    title: Text,
    message: String,
}

pub(super) struct HostsTab {
    pub(super) form: Option<HostForm>,
    pub(super) row_menu: Option<(HostUid, Point<Pixels>)>,
    pub(super) config_menu: Option<(String, Point<Pixels>)>,
    pub(super) config_open: Option<bool>,
    pub(super) jump_menu: Option<Point<Pixels>>,
    pub(super) confirm: Option<HostConfirm>,
    pub(super) modal_focus: FocusHandle,
    pub(super) failure: Option<HostFailure>,
    pub(super) busy: Busy,
}

impl HostsTab {
    /// Creates the Control tab's state.
    ///
    /// # Arguments
    /// * `modal_focus` - Focus handle of the confirmation dialog.
    ///
    /// # Returns
    /// The state with no form, menu or failure.
    pub(super) fn new(modal_focus: FocusHandle) -> Self {
        Self {
            form: None,
            row_menu: None,
            config_menu: None,
            config_open: None,
            jump_menu: None,
            confirm: None,
            modal_focus,
            failure: None,
            busy: Busy::Idle,
        }
    }

    /// Tells whether the host form is open.
    ///
    /// # Returns
    /// True while it replaces the list.
    pub(super) fn editing(&self) -> bool {
        self.form.is_some()
    }
}

/// Filters hosts by name, address or user.
///
/// # Arguments
/// * `hosts` - The hosts in list order.
/// * `query` - The search text.
///
/// # Returns
/// The matching hosts.
pub(super) fn host_matches<'a>(hosts: &'a [Host], query: &str) -> Vec<&'a Host> {
    hosts
        .iter()
        .filter(|host| {
            folded_contains(&host.name, query)
                || folded_contains(&host.address, query)
                || folded_contains(&host.user, query)
        })
        .collect()
}

/// Filters the ssh config's entries by alias or host name.
///
/// # Arguments
/// * `entries` - The entries in file order.
/// * `query` - The search text.
///
/// # Returns
/// The matching entries.
pub(super) fn config_matches<'a>(entries: &'a [ConfigHost], query: &str) -> Vec<&'a ConfigHost> {
    entries
        .iter()
        .filter(|entry| {
            folded_contains(&entry.alias, query)
                || entry
                    .hostname
                    .as_deref()
                    .is_some_and(|hostname| folded_contains(hostname, query))
        })
        .collect()
}

/// Writes a config entry's second line: the parts of `user@hostname:port` the file sets and its jump.
///
/// # Arguments
/// * `entry` - The entry.
/// * `language` - The display language.
///
/// # Returns
/// The line, empty when the file sets none of them.
pub(super) fn config_subtitle(entry: &ConfigHost, language: Language) -> String {
    let mut line = config_line(entry);
    if let Some(jump) = &entry.jump {
        if !line.is_empty() {
            line.push_str(" · ");
        }
        line.push_str(&format::host_via(language, jump));
    }
    line
}

/// Writes one line per part of the ssh config that could not be read.
///
/// # Arguments
/// * `problems` - The read problems.
/// * `home` - The home folder, shortened to `~`.
/// * `language` - The display language.
///
/// # Returns
/// `<file>: <reason>` for each problem.
pub(super) fn config_problem_lines(
    problems: &[ReadProblem],
    home: &Path,
    language: Language,
) -> Vec<String> {
    problems
        .iter()
        .map(|problem| {
            format!(
                "{}: {}",
                tilde_path(&problem.file, home),
                problem.kind.message(language)
            )
        })
        .collect()
}

/// Writes a host's second line: the parts of `user@address:port` that are set and its jump host.
///
/// # Arguments
/// * `host` - The host.
/// * `all` - Every saved host, to name the jump host.
/// * `language` - The display language.
///
/// # Returns
/// The line.
pub(super) fn host_line(host: &Host, all: &[Host], language: Language) -> String {
    let mut line = String::new();
    if !host.user.is_empty() {
        line.push_str(&host.user);
        line.push('@');
    }
    match host.port {
        Some(port) if host.address.contains(':') => {
            line.push_str(&format!("[{}]:{port}", host.address))
        }
        Some(port) => line.push_str(&format!("{}:{port}", host.address)),
        None => line.push_str(&host.address),
    }
    let jump = host
        .jump
        .and_then(|uid| all.iter().find(|candidate| candidate.uid == uid));
    if let Some(jump) = jump {
        line.push_str(" · ");
        line.push_str(&format::host_via(language, &jump.name));
    }
    line
}

/// Names the hosts that jump through a host.
///
/// # Arguments
/// * `uid` - The host.
/// * `all` - Every saved host.
///
/// # Returns
/// Their names, in list order.
pub(super) fn dependents(uid: &HostUid, all: &[Host]) -> Vec<String> {
    all.iter()
        .filter(|host| host.jump == Some(*uid))
        .map(|host| host.name.clone())
        .collect()
}

fn auth_mark(auth: Auth) -> Text {
    match auth {
        Auth::Agent => Text::AuthAgent,
        Auth::Key => Text::AuthKey,
        Auth::Password => Text::AuthPassword,
    }
}

impl Workspace {
    fn open_host_menu(&mut self, uid: HostUid, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.hosts.row_menu = Some((uid, position));
        cx.notify();
    }

    fn edit_host(&mut self, uid: HostUid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = HostCenter::host(cx, &uid) {
            self.open_host_form(HostSeed::Edit(host), window, cx);
        }
    }

    fn duplicate_host(&mut self, uid: HostUid, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(host) = HostCenter::host(cx, &uid) {
            self.open_host_form(HostSeed::Duplicate(host), window, cx);
        }
    }

    /// Opens a confirmation dialog of the Control tab.
    ///
    /// # Arguments
    /// * `confirm` - Delete or discard.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn ask_host(
        &mut self,
        confirm: HostConfirm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts.confirm = Some(confirm);
        self.hosts.row_menu = None;
        self.hosts.config_menu = None;
        self.hosts.jump_menu = None;
        self.hosts.modal_focus.focus(window, cx);
        cx.notify();
    }

    fn refocus_after_host_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hosts.form.as_ref() {
            Some(form) => form.name_focus(cx).focus(window, cx),
            None => self.focus_active(window, cx),
        }
    }

    fn dismiss_host_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.hosts.confirm = None;
        self.refocus_after_host_dialog(window, cx);
        cx.notify();
    }

    fn accept_host_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.hosts.confirm.take() {
            Some(HostConfirm::Delete(uid)) => {
                self.disconnect_host(uid, window, cx);
                self.apply_host_change(HostChange::Delete(uid), window, cx);
                self.refocus_after_host_dialog(window, cx);
            }
            Some(HostConfirm::Discard) => self.close_host_form(window, cx),
            None => {}
        }
        cx.notify();
    }

    /// Saves or deletes a host: the row before its secret on save, the secret first on delete.
    ///
    /// # Arguments
    /// * `change` - The change.
    /// * `window` - The main window.
    /// * `cx` - The view's context.
    pub(super) fn apply_host_change(
        &mut self,
        change: HostChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match change {
            HostChange::Save { host, secret } => {
                self.hosts.busy = Busy::Store;
                let task = HostCenter::save(cx, host.clone());
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    this.update_in(cx, |this, window, cx| match result {
                        Ok(()) => this.write_host_secret(host, secret, window, cx),
                        Err(message) => this.host_change_failed(
                            HostChange::Save { host, secret },
                            Text::HostSaveFailed,
                            message,
                            cx,
                        ),
                    })
                    .ok();
                })
                .detach();
            }
            HostChange::Secret { host, secret } => self.write_host_secret(host, secret, window, cx),
            HostChange::Delete(uid) => {
                self.hosts.busy = Busy::Keychain;
                let host = HostCenter::host(cx, &uid).unwrap_or_else(|| Host::new(uid, "", "", 0));
                let task = HostCenter::write_secret(cx, &host, SecretChange::Remove);
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    this.update_in(cx, |this, window, cx| match result {
                        Ok(()) => this.delete_host_row(uid, window, cx),
                        Err(error) => {
                            let message = error.message(PLATFORM, cx.language());
                            this.host_change_failed(
                                HostChange::Delete(uid),
                                Text::HostDeleteFailed,
                                message,
                                cx,
                            )
                        }
                    })
                    .ok();
                })
                .detach();
            }
        }
        cx.notify();
    }

    fn write_host_secret(
        &mut self,
        host: Host,
        secret: SecretChange,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hosts.busy = Busy::Keychain;
        let task = HostCenter::write_secret(cx, &host, secret.clone());
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.hosts.busy = Busy::Idle;
                if this.hosts.form.is_some() {
                    this.close_host_form(window, cx);
                }
                match result {
                    Ok(()) => this.hosts.failure = None,
                    Err(error) => {
                        let title = match secret {
                            SecretChange::Set(_) => Text::HostSecretSaveFailed,
                            SecretChange::Keep | SecretChange::Remove => {
                                Text::HostSecretRemoveFailed
                            }
                        };
                        let message = error.message(PLATFORM, cx.language());
                        this.host_change_failed(
                            HostChange::Secret { host, secret },
                            title,
                            message,
                            cx,
                        );
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn delete_host_row(&mut self, uid: HostUid, window: &mut Window, cx: &mut Context<Self>) {
        self.hosts.busy = Busy::Store;
        let task = HostCenter::delete(cx, uid);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(_) => {
                    this.hosts.busy = Busy::Idle;
                    this.hosts.failure = None;
                    let open = this.hosts.form.as_ref().and_then(HostForm::editing);
                    if open == Some(uid) {
                        this.close_host_form(window, cx);
                    }
                    cx.notify();
                }
                Err(message) => this.host_change_failed(
                    HostChange::Delete(uid),
                    Text::HostDeleteFailed,
                    message,
                    cx,
                ),
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn host_change_failed(
        &mut self,
        change: HostChange,
        title: Text,
        message: String,
        cx: &mut Context<Self>,
    ) {
        self.hosts.busy = Busy::Idle;
        let toast = cx.tr(title);
        self.toasts
            .update(cx, |toasts, cx| toasts.push(ToastKind::Error, toast, cx));
        self.hosts.failure = Some(HostFailure {
            change,
            title,
            message,
        });
        cx.notify();
    }

    fn retry_host_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.hosts.busy != Busy::Idle {
            return;
        }
        if let Some(failure) = self.hosts.failure.take() {
            self.apply_host_change(failure.change, window, cx);
        }
        cx.notify();
    }

    fn dismiss_host_failure(&mut self, cx: &mut Context<Self>) {
        self.hosts.failure = None;
        cx.notify();
    }

    fn host_entries(&self, uid: HostUid, cx: &Context<Self>) -> Vec<MenuEntry> {
        vec![
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::Connect),
                Icon::Play,
                cx,
                move |this, window, cx| this.connect_host(uid, window, cx),
            )),
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::Edit),
                Icon::Pencil,
                cx,
                move |this, window, cx| this.edit_host(uid, window, cx),
            )),
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::Duplicate),
                Icon::Duplicate,
                cx,
                move |this, window, cx| this.duplicate_host(uid, window, cx),
            )),
            MenuEntry::Separator,
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::Delete),
                Icon::Trash,
                cx,
                move |this, window, cx| this.ask_host(HostConfirm::Delete(uid), window, cx),
            )),
        ]
    }

    fn open_config_menu(&mut self, alias: String, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.hosts.config_menu = Some((alias, position));
        cx.notify();
    }

    fn copy_config_host(&mut self, alias: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = HostCenter::config_host(cx, alias) {
            self.open_host_form(HostSeed::Config(entry), window, cx);
        }
    }

    fn copy_config_alias(&mut self, alias: &str, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(alias.to_string()));
        let message = cx.tr(Text::Copied);
        self.toasts.update(cx, |toasts, cx| {
            toasts.push(ToastKind::Success, message, cx)
        });
    }

    fn config_entries(&self, alias: &str, cx: &Context<Self>) -> Vec<MenuEntry> {
        let playable =
            HostCenter::config_host(cx, alias).is_some_and(|entry| entry.problem().is_none());
        let (connect, copy, clip) = (alias.to_string(), alias.to_string(), alias.to_string());
        vec![
            MenuEntry::Action(
                self.menu_action(
                    cx.tr(Text::Connect),
                    Icon::Play,
                    cx,
                    move |this, window, cx| this.connect_config(&connect, window, cx),
                )
                .disabled(!playable),
            ),
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::CopyToRustle),
                Icon::Duplicate,
                cx,
                move |this, window, cx| this.copy_config_host(&copy, window, cx),
            )),
            MenuEntry::Action(self.menu_action(
                cx.tr(Text::CopyAlias),
                Icon::Copy,
                cx,
                move |this, _, cx| this.copy_config_alias(&clip, cx),
            )),
        ]
    }

    fn jump_entry(
        &self,
        jump: Option<HostUid>,
        label: String,
        selected: bool,
        cx: &Context<Self>,
    ) -> MenuEntry {
        let entity = cx.entity().downgrade();
        let action = MenuAction::new(label, move |_, cx| {
            entity
                .update(cx, |this, cx| this.set_host_jump(jump, cx))
                .ok();
        });
        MenuEntry::Action(if selected {
            action.icon(Icon::Check)
        } else {
            action
        })
    }

    fn jump_entries(&self, cx: &Context<Self>) -> Vec<MenuEntry> {
        let Some(form) = self.hosts.form.as_ref() else {
            return Vec::new();
        };
        let all = HostCenter::hosts(cx);
        let draft = form.draft(cx);
        let current = form.jump();
        let mut entries = vec![self.jump_entry(
            None,
            cx.tr(Text::JumpNone).to_string(),
            current.is_none(),
            cx,
        )];
        entries.extend(jump_choices(&draft, &all).into_iter().map(|host| {
            self.jump_entry(
                Some(host.uid),
                host.name.clone(),
                current == Some(host.uid),
                cx,
            )
        }));
        entries
    }

    /// Renders the Control tab's open menus and confirmation.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The overlays that are open.
    pub(super) fn render_host_overlays(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        if let Some((uid, position)) = self.hosts.row_menu {
            let entries = self.host_entries(uid, cx);
            let entity = cx.entity().downgrade();
            overlays.push(
                PopoverMenu::new("host-row-menu", entries, move |_, cx| {
                    entity
                        .update(cx, |this, cx| {
                            this.hosts.row_menu = None;
                            cx.notify();
                        })
                        .ok();
                })
                .label(cx.tr(Text::HostOptions))
                .at(position)
                .into_any_element(),
            );
        }
        if let Some((alias, position)) = self.hosts.config_menu.clone() {
            let entries = self.config_entries(&alias, cx);
            let entity = cx.entity().downgrade();
            overlays.push(
                PopoverMenu::new("config-host-menu", entries, move |_, cx| {
                    entity
                        .update(cx, |this, cx| {
                            this.hosts.config_menu = None;
                            cx.notify();
                        })
                        .ok();
                })
                .label(cx.tr(Text::HostOptions))
                .at(position)
                .into_any_element(),
            );
        }
        if let Some(position) = self.hosts.jump_menu {
            let entries = self.jump_entries(cx);
            let entity = cx.entity().downgrade();
            overlays.push(
                PopoverMenu::new("host-jump-menu", entries, move |_, cx| {
                    entity
                        .update(cx, |this, cx| {
                            this.hosts.jump_menu = None;
                            cx.notify();
                        })
                        .ok();
                })
                .label(cx.tr(Text::JumpHost))
                .at(position)
                .into_any_element(),
            );
        }
        if let Some(confirm) = self.hosts.confirm {
            overlays.push(self.render_host_confirm(confirm, cx));
        }
        overlays
    }

    fn render_host_confirm(&self, confirm: HostConfirm, cx: &mut Context<Self>) -> AnyElement {
        let (title, body, accept) = match confirm {
            HostConfirm::Delete(uid) => {
                let all = HostCenter::hosts(cx);
                let name = all
                    .iter()
                    .find(|host| host.uid == uid)
                    .map(|host| host.name.clone())
                    .unwrap_or_default();
                let body = format::delete_host_body(
                    cx.language(),
                    &name,
                    HostCenter::stored(cx, &uid),
                    &dependents(&uid, &all),
                );
                if self.host_links(uid) > 0 {
                    (
                        Text::DisconnectDeleteTitle,
                        format!("{body} {}", cx.tr(Text::ConnectionsClosed)),
                        Text::DisconnectAndDelete,
                    )
                } else {
                    (Text::DeleteHostTitle, body, Text::Delete)
                }
            }
            HostConfirm::Discard => (
                Text::DiscardTitle,
                cx.tr(Text::DiscardBody).to_string(),
                Text::Discard,
            ),
        };
        let entity = cx.entity().downgrade();
        Modal::new("host-confirm", cx.tr(title), body, move |window, cx| {
            entity
                .update(cx, |this, cx| this.dismiss_host_confirm(window, cx))
                .ok();
        })
        .focus(self.hosts.modal_focus.clone())
        .action(
            Button::new("host-confirm-cancel", cx.tr(Text::Cancel))
                .variant(ButtonVariant::Secondary)
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_host_confirm(window, cx))),
        )
        .action(
            Button::new("host-confirm-accept", cx.tr(accept))
                .variant(ButtonVariant::Danger)
                .on_click(cx.listener(|this, _, window, cx| this.accept_host_confirm(window, cx))),
        )
        .into_any_element()
    }

    fn host_banner(
        &self,
        title: SharedString,
        detail: String,
        dismissable: bool,
        on_retry: impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.hosts.busy != Busy::Idle;
        div()
            .mx(px(spacing::S12))
            .mb(px(spacing::S8))
            .p(px(spacing::S8))
            .flex()
            .flex_col()
            .gap(px(spacing::S6))
            .rounded(px(spacing::S6))
            .border_1()
            .border_color(theme.status.error.hsla())
            .bg(theme.status.error.with_alpha(0.08).hsla())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S6))
                    .child(IconView::new(Icon::Error, theme.status.error.hsla()))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(font_size::SM))
                            .font_weight(FontWeight(font_weight::MEDIUM))
                            .text_color(theme.text.primary.hsla())
                            .child(title),
                    ),
            )
            .child(
                div()
                    .text_size(px(font_size::XS))
                    .text_color(theme.text.secondary.hsla())
                    .child(detail),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(spacing::S6))
                    .when(dismissable, |el| {
                        el.child(
                            Button::new("hosts-dismiss", cx.tr(Text::Dismiss))
                                .variant(ButtonVariant::Ghost)
                                .size(ButtonSize::Small)
                                .disabled(busy)
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.dismiss_host_failure(cx)),
                                ),
                        )
                    })
                    .child(
                        Button::new("hosts-retry", cx.tr(Text::Retry))
                            .variant(ButtonVariant::Secondary)
                            .size(ButtonSize::Small)
                            .disabled(busy)
                            .on_click(on_retry),
                    ),
            )
            .into_any_element()
    }

    /// Renders the failure of the last change, or of the last load.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The banner, or `None`.
    pub(super) fn render_hosts_banner(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(failure) = &self.hosts.failure {
            return Some(self.host_banner(
                cx.tr(failure.title).into(),
                failure.message.clone(),
                true,
                cx.listener(|this, _, window, cx| this.retry_host_change(window, cx)),
                cx,
            ));
        }
        match HostCenter::load(cx) {
            Load::Failed(message) if self.hosts.form.is_none() => Some(self.host_banner(
                cx.tr(Text::HostsReadFailed).into(),
                message,
                false,
                |_, _, cx| HostCenter::reload(cx),
                cx,
            )),
            _ => None,
        }
    }

    /// Renders the host form when it is open.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The form page, or `None` while the list shows.
    pub(super) fn render_host_page(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.hosts.editing().then(|| self.render_host_form(cx))
    }

    /// Renders the Control tab: banner, connections, saved hosts, the ssh config and the empty state.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The tab body.
    pub(super) fn render_hosts(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let query = self.history.query().trim().to_string();
        let hosts = HostCenter::hosts(cx);
        let config = HostCenter::config(cx);
        let banner = self.render_hosts_banner(cx);
        let links = self.render_link_rows(&query, cx);
        let has_config = !config.hosts.is_empty() || !config.problems.is_empty();
        if hosts.is_empty() && query.is_empty() && links.is_empty() && !has_config {
            return div()
                .flex_1()
                .flex()
                .flex_col()
                .children(banner)
                .child(self.render_empty_state(cx))
                .into_any_element();
        }
        let rows: Vec<AnyElement> = host_matches(&hosts, &query)
            .into_iter()
            .enumerate()
            .map(|(index, host)| self.render_host_row(index, host, &hosts, cx))
            .collect();
        let config_rows = config_matches(&config.hosts, &query);
        let open = section_open(
            self.hosts.config_open,
            config.hosts.len(),
            !query.is_empty(),
        );
        let show_config = !config_rows.is_empty() || (query.is_empty() && has_config);
        let config_elements: Vec<AnyElement> = if open {
            config_rows
                .iter()
                .enumerate()
                .map(|(index, entry)| self.render_config_row(index, entry, cx))
                .collect()
        } else {
            Vec::new()
        };
        let config_banner = (open && query.is_empty() && !config.problems.is_empty())
            .then(|| self.render_config_banner(&config.problems, cx));
        let config_header = show_config.then(|| {
            fold_header(
                "config-hosts-toggle",
                cx.tr(Text::ConfigSection),
                config_rows.len(),
                open,
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.hosts.config_open = Some(!open);
                cx.notify();
            }))
        });
        let theme = cx.theme().clone();
        let nothing =
            rows.is_empty() && links.is_empty() && config_rows.is_empty() && !query.is_empty();
        let titled = !rows.is_empty() && (!links.is_empty() || show_config);
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .children(banner)
            .child(
                div()
                    .id("host-list")
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S2))
                    .overflow_y_scroll()
                    .when(!links.is_empty(), |el| {
                        el.child(section(cx.tr(Text::Connected), cx))
                            .children(links)
                    })
                    .when(titled, |el| {
                        el.child(section(cx.tr(Text::HostsSection), cx))
                    })
                    .children(rows)
                    .children(config_header)
                    .children(config_banner)
                    .children(config_elements)
                    .when(nothing, |el| {
                        el.child(
                            div()
                                .px(px(spacing::S12 + spacing::S6))
                                .py(px(spacing::S12))
                                .text_size(px(font_size::SM))
                                .text_color(theme.text.tertiary.hsla())
                                .child(cx.tr(Text::NoMatches)),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_config_banner(&self, problems: &[ReadProblem], cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let lines = config_problem_lines(problems, &home_dir(), cx.language());
        div()
            .mx(px(spacing::S12))
            .my(px(spacing::S4))
            .p(px(spacing::S8))
            .flex()
            .gap(px(spacing::S6))
            .rounded(px(spacing::S6))
            .border_1()
            .border_color(theme.status.warn.hsla())
            .bg(theme.status.warn.with_alpha(0.08).hsla())
            .child(IconView::new(Icon::Warning, theme.status.warn.hsla()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(spacing::S2))
                    .text_size(px(font_size::XS))
                    .text_color(theme.text.secondary.hsla())
                    .children(lines),
            )
            .into_any_element()
    }

    fn render_config_row(
        &self,
        index: usize,
        entry: &ConfigHost,
        cx: &Context<Self>,
    ) -> AnyElement {
        let alias = entry.alias.clone();
        let problem = entry
            .problem()
            .map(|problem| problem.message(cx.language()));
        let subtitle = config_subtitle(entry, cx.language());
        let (play, menu, right) = (alias.clone(), alias.clone(), alias.clone());
        let item = ListRow::new(("config-host", index), alias)
            .mono()
            .when(!subtitle.is_empty(), |row| row.subtitle(subtitle))
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S2))
                    .child(
                        IconButton::new(
                            ("config-host-play", index),
                            Icon::Play,
                            problem
                                .clone()
                                .unwrap_or_else(|| cx.tr(Text::Connect).to_string()),
                        )
                        .size(ButtonSize::Small)
                        .disabled(problem.is_some())
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.connect_config(&play, window, cx);
                            },
                        )),
                    )
                    .child(
                        IconButton::new(
                            ("config-host-more", index),
                            Icon::More,
                            cx.tr(Text::HostOptions),
                        )
                        .size(ButtonSize::Small)
                        .on_click(cx.listener(
                            move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_config_menu(menu.clone(), event.position(), cx);
                            },
                        )),
                    ),
            );
        div()
            .id(("config-host-wrap", index))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_config_menu(right.clone(), event.position, cx)
                }),
            )
            .child(item)
            .into_any_element()
    }

    fn render_host_row(
        &self,
        index: usize,
        host: &Host,
        all: &[Host],
        cx: &Context<Self>,
    ) -> AnyElement {
        let uid = host.uid;
        let theme = cx.theme().clone();
        let stored = host.secret_kind().is_some() && HostCenter::stored(cx, &uid);
        let mark = div()
            .flex()
            .items_center()
            .gap(px(spacing::S2))
            .mr(px(spacing::S4))
            .text_size(px(font_size::XS))
            .text_color(theme.text.tertiary.hsla())
            .child(cx.tr(auth_mark(host.auth)))
            .when(stored, |el| {
                el.child(
                    div()
                        .id(("host-lock", index))
                        .aria_label(SharedString::from(cx.tr(Text::SecretStoredMark)))
                        .child(
                            IconView::new(Icon::Lock, theme.text.tertiary.hsla()).size(LOCK_SIZE),
                        ),
                )
            });
        let item = ListRow::new(("host", index), host.name.clone())
            .subtitle(host_line(host, all, cx.language()))
            .on_click(cx.listener(move |this, _, window, cx| this.edit_host(uid, window, cx)))
            .trailing(
                div()
                    .flex()
                    .items_center()
                    .gap(px(spacing::S2))
                    .child(mark)
                    .child(
                        IconButton::new(("host-play", index), Icon::Play, cx.tr(Text::Connect))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.connect_host(uid, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new(("host-gear", index), Icon::Gear, cx.tr(Text::EditHost))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.edit_host(uid, window, cx);
                            })),
                    )
                    .child(
                        IconButton::new(("host-more", index), Icon::More, cx.tr(Text::HostOptions))
                            .size(ButtonSize::Small)
                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.open_host_menu(uid, event.position(), cx);
                            })),
                    ),
            );
        div()
            .id(("host-wrap", index))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.open_host_menu(uid, event.position, cx)
                }),
            )
            .child(item)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use rustle_remote::ReadProblemKind;

    fn host(byte: u8, name: &str, address: &str) -> Host {
        Host::new(
            HostUid::from_bytes([byte; 16]),
            name,
            address,
            i64::from(byte),
        )
    }

    #[test]
    fn the_second_line_shows_the_parts_that_are_set_and_the_jump_host() {
        let gate = host(1, "Gate", "gate.example.com");
        let mut web = host(2, "Web", "10.0.0.5");
        assert_eq!(host_line(&web, &[], Language::En), "10.0.0.5");
        web.user = "deploy".into();
        web.port = Some(2222);
        assert_eq!(host_line(&web, &[], Language::En), "deploy@10.0.0.5:2222");
        web.jump = Some(gate.uid);
        let all = vec![gate.clone(), web.clone()];
        assert_eq!(
            host_line(&web, &all, Language::Es),
            "deploy@10.0.0.5:2222 · vía Gate"
        );
        let mut six = host(3, "Six", "fe80::1%en0");
        six.port = Some(22);
        assert_eq!(host_line(&six, &[], Language::En), "[fe80::1%en0]:22");
        six.jump = Some(HostUid::from_bytes([9; 16]));
        assert_eq!(host_line(&six, &[], Language::En), "[fe80::1%en0]:22");
    }

    #[test]
    fn search_matches_name_address_and_user_ignoring_case() {
        let mut web = host(1, "Producción", "web.example.com");
        web.user = "Deploy".into();
        let db = host(2, "Database", "10.0.0.9");
        let all = vec![web, db];
        let names = |query: &str| {
            host_matches(&all, query)
                .into_iter()
                .map(|host| host.name.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("PRODUCCIÓN"), ["Producción"]);
        assert_eq!(names("EXAMPLE"), ["Producción"]);
        assert_eq!(names("deploy"), ["Producción"]);
        assert_eq!(names("10.0"), ["Database"]);
        assert_eq!(names(""), ["Producción", "Database"]);
        assert!(names("nothing").is_empty());
    }

    fn entry(alias: &str, hostname: Option<&str>) -> ConfigHost {
        ConfigHost {
            alias: alias.into(),
            hostname: hostname.map(Into::into),
            user: None,
            port: None,
            identity: None,
            jump: None,
            file: std::path::PathBuf::from("/Users/someone/.ssh/config"),
            line: 1,
        }
    }

    #[test]
    fn config_search_matches_the_alias_or_the_host_name_ignoring_case() {
        let entries = vec![entry("Prod", Some("web.example.com")), entry("db", None)];
        let aliases = |query: &str| {
            config_matches(&entries, query)
                .into_iter()
                .map(|entry| entry.alias.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(aliases("prod"), ["Prod"]);
        assert_eq!(aliases("EXAMPLE"), ["Prod"]);
        assert_eq!(aliases("db"), ["db"]);
        assert_eq!(aliases(""), ["Prod", "db"]);
        assert!(aliases("nothing").is_empty());
    }

    #[test]
    fn a_config_row_names_its_jump_after_what_the_file_sets() {
        let mut web = entry("web", Some("10.0.0.5"));
        assert_eq!(config_subtitle(&web, Language::En), "10.0.0.5");
        web.user = Some("deploy".into());
        web.jump = Some("gate".into());
        assert_eq!(
            config_subtitle(&web, Language::Es),
            "deploy@10.0.0.5 · vía gate"
        );
        let mut bare = entry("bare", None);
        assert_eq!(config_subtitle(&bare, Language::En), "");
        bare.jump = Some("gate".into());
        assert_eq!(config_subtitle(&bare, Language::En), "via gate");
    }

    #[test]
    fn read_problems_name_the_file_from_home() {
        let problems = vec![
            ReadProblem {
                file: "/Users/someone/.ssh/config.d/work".into(),
                kind: ReadProblemKind::Unreadable("Permission denied".into()),
            },
            ReadProblem {
                file: "/etc/ssh/big".into(),
                kind: ReadProblemKind::TooLarge,
            },
        ];
        assert_eq!(
            config_problem_lines(&problems, Path::new("/Users/someone"), Language::En),
            [
                "~/.ssh/config.d/work: Could not be read: Permission denied",
                "/etc/ssh/big: Larger than 1 MB, not read"
            ]
        );
    }

    #[test]
    fn dependents_are_the_hosts_that_jump_through_it() {
        let gate = host(1, "Gate", "gate");
        let mut web = host(2, "Web", "web");
        let mut db = host(3, "Db", "db");
        web.jump = Some(gate.uid);
        db.jump = Some(web.uid);
        let all = vec![gate.clone(), web.clone(), db];
        assert_eq!(dependents(&gate.uid, &all), ["Web"]);
        assert_eq!(dependents(&web.uid, &all), ["Db"]);
        assert!(dependents(&HostUid::from_bytes([3; 16]), &all).is_empty());
    }
}
