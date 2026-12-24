use gpui::{
    Action, ClickEvent, Context, FocusHandle, IntoElement, OwnedMenu, OwnedMenuItem, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use rustle_core::i18n::Text;
use rustle_core::metrics::size;
use rustle_ui::button::{ButtonSize, IconButton};
use rustle_ui::icon::Icon;
use rustle_ui::menu::MenuCursor;
use rustle_ui::overlay::{MenuAction, MenuEntry, PopoverMenu};
use rustle_ui::state::UiExt;

use crate::keymap;

struct OpenMenu {
    entries: Vec<MenuEntry>,
    cursor: MenuCursor,
    previous: Option<FocusHandle>,
}

pub struct MenuButton {
    focus: FocusHandle,
    open: Option<OpenMenu>,
    pressed_open: bool,
    _blur: Subscription,
}

/// Arranges the application menus in one menu with a single level of submenus.
///
/// # Arguments
/// * `menus` - The menus, the application's own first.
/// * `item` - Turns an action's name, action, and state if it has one, into an entry.
///
/// # Returns
/// The other menus and what they nest as submenus, then the application's own items.
fn arrange(
    menus: Vec<OwnedMenu>,
    item: &dyn Fn(String, Box<dyn Action>, bool) -> MenuEntry,
) -> Vec<MenuEntry> {
    let flat = |items: Vec<OwnedMenuItem>| {
        let mut nested = Vec::new();
        let mut entries: Vec<MenuEntry> = Vec::new();
        for entry in items {
            match entry {
                OwnedMenuItem::Action {
                    name,
                    action,
                    checked,
                    ..
                } => entries.push(item(name, action, checked)),
                OwnedMenuItem::Submenu(menu) => nested.push(menu),
                OwnedMenuItem::SystemMenu(_) => {}
                OwnedMenuItem::Separator => {
                    if !matches!(entries.last(), None | Some(MenuEntry::Separator)) {
                        entries.push(MenuEntry::Separator);
                    }
                }
            }
        }
        entries.pop_if(|last| matches!(last, MenuEntry::Separator));
        (entries, nested)
    };
    let mut menus = menus.into_iter();
    let (own, _) = menus
        .next()
        .map(|menu| flat(menu.items))
        .unwrap_or_default();
    let mut arranged = Vec::new();
    for menu in menus {
        let (entries, nested) = flat(menu.items);
        arranged.push(MenuEntry::Submenu(menu.name, entries));
        arranged.extend(
            nested
                .into_iter()
                .map(|menu| MenuEntry::Submenu(menu.name, flat(menu.items).0)),
        );
    }
    if !arranged.is_empty() {
        arranged.push(MenuEntry::Separator);
    }
    arranged.extend(own);
    arranged
}

impl MenuButton {
    /// Creates the button, with its menu closed.
    ///
    /// # Arguments
    /// * `window` - The window it is drawn in.
    /// * `cx` - The button's context.
    ///
    /// # Returns
    /// The button.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        let blur = cx.on_blur(&focus, window, |this: &mut Self, _, cx| {
            this.open = None;
            cx.notify();
        });
        Self {
            focus,
            open: None,
            pressed_open: false,
            _blur: blur,
        }
    }

    /// Opens the menu, or leaves it closed when the press that ended in this click closed it.
    ///
    /// # Arguments
    /// * `event` - The click.
    /// * `window` - The window.
    /// * `cx` - The button's context.
    fn toggle(&mut self, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.pressed_open) || event.is_keyboard() {
            self.show(event.is_keyboard(), window, cx);
        }
    }

    /// Opens the menu and gives it the keyboard, or closes it when it is open.
    ///
    /// # Arguments
    /// * `by_key` - True to highlight the first entry, as keyboard users need.
    /// * `window` - The window.
    /// * `cx` - The button's context.
    pub fn show(&mut self, by_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_some() {
            return self.close(window, cx);
        }
        let previous = window.focused(cx);
        let item = |name: String, action: Box<dyn Action>, checked: bool| {
            let usable = window.is_action_available(action.as_ref(), cx);
            let shortcut = keymap::action_label(cx, action.as_ref());
            MenuEntry::Action(
                MenuAction::new(name, move |window, cx| {
                    window.dispatch_action(action.boxed_clone(), cx)
                })
                .shortcut(shortcut)
                .checked(checked)
                .disabled(!usable),
            )
        };
        self.open = Some(OpenMenu {
            entries: arrange(cx.get_menus().unwrap_or_default(), &item),
            cursor: MenuCursor {
                entry: by_key.then_some(0),
                ..MenuCursor::default()
            },
            previous,
        });
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the menu and gives the keyboard back to what had it.
    ///
    /// # Arguments
    /// * `window` - The window.
    /// * `cx` - The button's context.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(previous) = self.open.take().and_then(|open| open.previous) {
            previous.focus(window, cx);
        }
        cx.notify();
    }
}

impl Render for MenuButton {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = SharedString::from(cx.tr(Text::AppMenu));
        let menu = self.open.as_ref().map(|open| {
            let close = cx.listener(|this, _: &(), window, cx| this.close(window, cx));
            let follow = cx.listener(|this, cursor: &MenuCursor, _, cx| {
                if let Some(open) = &mut this.open {
                    open.cursor = *cursor;
                    cx.notify();
                }
            });
            div().absolute().top(px(size::CONTROL_SM)).left_0().child(
                PopoverMenu::new("app-menu", open.entries.clone(), move |window, cx| {
                    close(&(), window, cx)
                })
                .label(label.clone())
                .navigate(
                    self.focus.clone(),
                    open.cursor,
                    move |cursor, window, cx| follow(&cursor, window, cx),
                ),
            )
        });
        div()
            .relative()
            .flex_none()
            .capture_any_mouse_down(cx.listener(|this, _, _, _| {
                this.pressed_open = this.open.is_some();
            }))
            .child(
                IconButton::new("app-menu-button", Icon::Menu, label.clone())
                    .size(ButtonSize::Small)
                    .selected(self.open.is_some())
                    .on_click(cx.listener(Self::toggle)),
            )
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Menu, MenuItem, SystemMenuType, actions};

    use super::*;

    actions!(menu_test, [Settings, Leave, Open, Shrink, Dark]);

    fn shape(entries: &[MenuEntry]) -> String {
        entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Action(_) => "action".to_string(),
                MenuEntry::Separator => "-".to_string(),
                MenuEntry::Submenu(name, children) => format!("{name}({})", shape(children)),
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn nested_menus_move_beside_their_parent_and_system_ones_leave() {
        let menus = [
            Menu::new("App").items([
                MenuItem::action("Settings", Settings),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit", Leave),
            ]),
            Menu::new("File").items([MenuItem::action("Open", Open)]),
            Menu::new("View").items([
                MenuItem::action("Shrink", Shrink),
                MenuItem::separator(),
                MenuItem::submenu(
                    Menu::new("Appearance").items([MenuItem::action("Dark", Dark).checked(true)]),
                ),
            ]),
        ];
        let seen = std::cell::RefCell::new(Vec::new());
        let entries = arrange(
            menus.into_iter().map(Menu::owned).collect(),
            &|name, _, checked| {
                seen.borrow_mut().push((name.clone(), checked));
                MenuEntry::Action(MenuAction::new(name, |_, _| {}))
            },
        );
        assert_eq!(
            shape(&entries),
            "File(action) View(action) Appearance(action) - action - action"
        );
        assert!(seen.borrow().contains(&("Dark".to_string(), true)));
        assert!(arrange(Vec::new(), &|_, _, _| MenuEntry::Separator).is_empty());
    }
}
