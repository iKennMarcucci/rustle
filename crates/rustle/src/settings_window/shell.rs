use gpui::{AnyElement, App, Context, IntoElement, ParentElement, SharedString, Styled, div, px};
use rustle_core::format;
use rustle_core::i18n::Text;
use rustle_core::settings::SettingChange;
use rustle_shell::ShellCatalog;
use rustle_ui::layout::SettingRow;
use rustle_ui::overlay::{MenuAction, MenuEntry, PopoverMenu};
use rustle_ui::picker::Picker;
use rustle_ui::state::UiExt;
use rustle_ui::switch::Switch;

use super::SettingsView;
use crate::settings::SettingsCenter;
use crate::shells::{missing_entries, shell_catalog, wants_blocks};

const PICKER_WIDTH: f32 = 200.0;

impl SettingsView {
    /// Renders the row that chooses the shell of new sessions.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row, or `None` on a system that offers one shell.
    pub(super) fn render_shell_choice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let catalog = shell_catalog(cx);
        if catalog.shells().len() < 2 {
            return None;
        }
        let picker = div()
            .w(px(PICKER_WIDTH))
            .child(
                Picker::new("settings-shell", catalog.preferred().name)
                    .named(cx.tr(Text::DefaultShell))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.shell_menu = !this.shell_menu;
                        cx.notify();
                    })),
            )
            .children(
                self.shell_menu
                    .then(|| self.render_shell_menu(&catalog, cx)),
            );
        Some(
            SettingRow::new(cx.tr(Text::DefaultShell))
                .description(cx.tr(Text::DefaultShellDescription))
                .control(picker)
                .into_any_element(),
        )
    }

    /// Renders a switch for each shell that can show its commands as blocks.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The rows; none on a system that offers one shell.
    pub(super) fn render_block_choices(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let catalog = shell_catalog(cx);
        if catalog.shells().len() < 2 {
            return Vec::new();
        }
        catalog
            .shells()
            .iter()
            .filter(|shell| shell.kind.integrated())
            .map(|shell| {
                let id = shell.id.clone();
                let label = format::shell_blocks(cx.language(), &shell.name);
                SettingRow::new(label.clone())
                    .description(cx.tr(Text::ShellBlocksDescription))
                    .control(
                        Switch::new(
                            SharedString::from(format!("settings-blocks-{id}")),
                            wants_blocks(shell, cx),
                        )
                        .named(label)
                        .on_toggle(move |on, _, cx: &mut App| {
                            let mut classic = SettingsCenter::get(cx).shell.classic.clone();
                            classic.retain(|other| *other != id);
                            if !on {
                                classic.push(id.clone());
                            }
                            SettingsCenter::change(cx, SettingChange::ClassicShells(classic));
                        }),
                    )
                    .into_any_element()
            })
            .collect()
    }

    /// Renders the list of shells under the picker.
    ///
    /// # Arguments
    /// * `catalog` - The shells found.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The menu, with the shell in use marked and what could be installed at the end.
    fn render_shell_menu(&self, catalog: &ShellCatalog, cx: &mut Context<Self>) -> PopoverMenu {
        let preferred = catalog.preferred().id;
        let mut entries: Vec<MenuEntry> = catalog
            .shells()
            .iter()
            .map(|shell| {
                let id = shell.id.clone();
                let action = MenuAction::new(shell.name.clone(), move |_, cx| {
                    SettingsCenter::change(cx, SettingChange::DefaultShell(id.clone()))
                });
                MenuEntry::Action(action.checked(shell.id == preferred))
            })
            .collect();
        entries.extend(missing_entries(catalog, cx));
        let view = cx.entity().downgrade();
        PopoverMenu::new("settings-shell-menu", entries, move |_, cx| {
            view.update(cx, |this, cx| {
                this.shell_menu = false;
                cx.notify();
            })
            .ok();
        })
        .label(cx.tr(Text::DefaultShell))
    }
}
