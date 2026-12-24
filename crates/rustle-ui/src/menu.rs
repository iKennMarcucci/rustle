use std::rc::Rc;

use gpui::{
    Anchor, AnchoredPositionMode, Animation, AnimationExt, AnyElement, App, Context, Div,
    ElementId, Entity, FocusHandle, IntoElement, KeyDownEvent, ParentElement, Pixels, Point,
    RenderOnce, Role, SharedString, Stateful, Styled, Toggled, Window, anchored, deferred, div,
    prelude::*, px,
};
use rustle_core::metrics::{CubicBezier, Motion, font_size, radius, size, spacing};
use rustle_core::platform::Platform;

use crate::icon::{Icon, IconView};
use crate::overlay::ActionHandler;
use crate::state::{ToHsla, UiExt, play_click};

const MARK: f32 = 14.0;

#[derive(Clone)]
pub struct MenuAction {
    label: SharedString,
    icon: Option<Icon>,
    shortcut: Option<SharedString>,
    checked: bool,
    danger: bool,
    disabled: bool,
    handler: ActionHandler,
}

impl MenuAction {
    /// Creates a menu action.
    ///
    /// # Arguments
    /// * `label` - The visible text.
    /// * `handler` - Called when the action is chosen.
    ///
    /// # Returns
    /// The action.
    pub fn new(
        label: impl Into<SharedString>,
        handler: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: None,
            shortcut: None,
            checked: false,
            danger: false,
            disabled: false,
            handler: Rc::new(handler),
        }
    }

    /// Sets the leading icon.
    ///
    /// # Arguments
    /// * `icon` - The icon.
    ///
    /// # Returns
    /// The action.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Sets the shortcut hint shown on the right.
    ///
    /// # Arguments
    /// * `keys` - The rendered key combination, or `None` when the action has none.
    ///
    /// # Returns
    /// The action.
    pub fn shortcut(mut self, keys: Option<SharedString>) -> Self {
        self.shortcut = keys;
        self
    }

    /// Shows a check mark while the action's choice is in use.
    ///
    /// # Arguments
    /// * `checked` - The state now.
    ///
    /// # Returns
    /// The action.
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    /// Styles the action as destructive.
    ///
    /// # Returns
    /// The action.
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }

    /// Enables or disables the action.
    ///
    /// # Arguments
    /// * `disabled` - True to grey it out.
    ///
    /// # Returns
    /// The action.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }
}

#[derive(Clone)]
pub enum MenuEntry {
    Action(MenuAction),
    Submenu(SharedString, Vec<MenuEntry>),
    Separator,
}

impl MenuEntry {
    /// Tells whether the entry can be highlighted and chosen.
    ///
    /// # Returns
    /// False for separators and disabled actions.
    fn is_usable(&self) -> bool {
        match self {
            MenuEntry::Action(action) => !action.disabled,
            MenuEntry::Submenu(_, entries) => !entries.is_empty(),
            MenuEntry::Separator => false,
        }
    }

    /// Gives the room the entry takes in its menu.
    ///
    /// # Returns
    /// The height in pixels.
    fn height(&self) -> f32 {
        match self {
            MenuEntry::Separator => 2.0 * spacing::S4 + size::HAIRLINE,
            MenuEntry::Action(_) | MenuEntry::Submenu(..) => size::MENU_ITEM,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct MenuCursor {
    entry: Option<usize>,
    open: bool,
    child: Option<usize>,
}

impl MenuCursor {
    /// Highlights an entry of the menu itself.
    ///
    /// # Arguments
    /// * `entry` - The entry's place.
    /// * `open` - True to show the submenu it has.
    ///
    /// # Returns
    /// The cursor.
    fn at(entry: usize, open: bool) -> Self {
        Self {
            entry: Some(entry),
            open,
            child: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuStep {
    Show(MenuCursor),
    Choose,
    Dismiss,
}

/// Finds the submenu that is open.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `cursor` - The highlighted entry.
///
/// # Returns
/// Its name and entries, or `None` while none is open.
fn open_submenu(
    entries: &[MenuEntry],
    cursor: MenuCursor,
) -> Option<(&SharedString, &[MenuEntry])> {
    match entries.get(cursor.entry.filter(|_| cursor.open)?)? {
        MenuEntry::Submenu(name, children) => Some((name, children)),
        _ => None,
    }
}

/// Finds the next entry that can be highlighted, going round at the ends.
///
/// # Arguments
/// * `entries` - The entries.
/// * `from` - The highlighted one, or `None` to start outside.
/// * `forward` - True to go down.
///
/// # Returns
/// The entry's place, or `None` when none can be highlighted.
fn next_entry(entries: &[MenuEntry], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = entries.len();
    let start = match (from, forward) {
        (Some(place), _) => place,
        (None, true) => count.checked_sub(1)?,
        (None, false) => 0,
    };
    (1..=count)
        .map(|step| (start + if forward { step } else { count - step }) % count)
        .find(|place| entries[*place].is_usable())
}

/// Decides what a menu highlights when it opens.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `by_keyboard` - True when a key opened it, so there is no pointer to choose with.
///
/// # Returns
/// The first usable entry for the keyboard, nothing for the mouse.
fn opening_cursor(entries: &[MenuEntry], by_keyboard: bool) -> MenuCursor {
    next_entry(entries, None, true)
        .filter(|_| by_keyboard)
        .map(|entry| MenuCursor::at(entry, false))
        .unwrap_or_default()
}

/// Decides what a key does in an open menu.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `cursor` - The highlighted entry.
/// * `key` - The GPUI key name.
///
/// # Returns
/// The step, or `None` for a key that menus ignore.
fn menu_step(entries: &[MenuEntry], cursor: MenuCursor, key: &str) -> Option<MenuStep> {
    let children = open_submenu(entries, cursor)
        .filter(|_| cursor.child.is_some())
        .map(|(_, children)| children);
    let place = |entry| match (children, cursor.entry) {
        (Some(_), Some(parent)) => MenuCursor {
            entry: Some(parent),
            open: true,
            child: Some(entry),
        },
        _ => MenuCursor::at(entry, false),
    };
    let list = children.unwrap_or(entries);
    let current = if children.is_some() {
        cursor.child
    } else {
        cursor.entry
    };
    let step =
        |from, forward| next_entry(list, from, forward).map(|entry| MenuStep::Show(place(entry)));
    let submenu = cursor.entry.and_then(|entry| match entries.get(entry) {
        Some(MenuEntry::Submenu(_, children)) => Some((entry, children)),
        _ => None,
    });
    let enter = || {
        submenu
            .filter(|_| children.is_none())
            .map(|(entry, children)| {
                MenuStep::Show(MenuCursor {
                    entry: Some(entry),
                    open: true,
                    child: next_entry(children, None, true),
                })
            })
    };
    match key {
        "down" => step(current, true),
        "up" => step(current, false),
        "home" => step(None, true),
        "end" => step(None, false),
        "right" => enter(),
        "left" | "escape" if children.is_some() => cursor
            .entry
            .map(|entry| MenuStep::Show(MenuCursor::at(entry, false))),
        "escape" => Some(MenuStep::Dismiss),
        "enter" | "space" => enter().or(current.map(|_| MenuStep::Choose)),
        _ => None,
    }
}

/// Finds the action the cursor is on.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `cursor` - The highlighted entry.
///
/// # Returns
/// The action, or `None` on a submenu or when it is disabled.
fn chosen_action(entries: &[MenuEntry], cursor: MenuCursor) -> Option<&MenuAction> {
    let entry = match open_submenu(entries, cursor) {
        Some((_, children)) => children.get(cursor.child?)?,
        None => entries.get(cursor.entry?)?,
    };
    match entry {
        MenuEntry::Action(action) if !action.disabled => Some(action),
        _ => None,
    }
}

/// Measures how far below the menu's top a submenu opens, so its first row lines up with its parent.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `entry` - The entry that opens the submenu.
///
/// # Returns
/// The distance in pixels.
fn submenu_top(entries: &[MenuEntry], entry: usize) -> f32 {
    entries.iter().take(entry).map(MenuEntry::height).sum()
}

struct MenuState {
    focus: FocusHandle,
    previous: Option<FocusHandle>,
    cursor: MenuCursor,
    focused: bool,
    closed: bool,
}

impl MenuState {
    /// Remembers what has the keyboard and takes it once the menu is on screen.
    ///
    /// # Arguments
    /// * `entries` - The menu's entries.
    /// * `window` - The window.
    /// * `cx` - The state's context.
    ///
    /// # Returns
    /// The state of a menu that opens.
    fn new(entries: &[MenuEntry], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = cx.entity().downgrade();
        window.defer(cx, move |window, cx| {
            state
                .update(cx, |state, cx| {
                    state.focus.focus(window, cx);
                    state.focused = true;
                })
                .ok();
        });
        Self {
            focus: cx.focus_handle(),
            previous: window.focused(cx),
            cursor: opening_cursor(entries, window.last_input_was_keyboard()),
            focused: false,
            closed: false,
        }
    }
}

#[derive(Clone)]
struct MenuNav {
    focus: FocusHandle,
    cursor: MenuCursor,
    state: Entity<MenuState>,
}

impl MenuNav {
    /// Highlights another entry.
    ///
    /// # Arguments
    /// * `cursor` - The entry.
    /// * `cx` - Application context.
    fn show(&self, cursor: MenuCursor, cx: &mut App) {
        self.state.update(cx, |state, cx| {
            state.cursor = cursor;
            cx.notify();
        });
    }
}

#[derive(IntoElement)]
pub struct PopoverMenu {
    id: ElementId,
    label: Option<SharedString>,
    entries: Vec<MenuEntry>,
    position: Option<Point<Pixels>>,
    on_dismiss: ActionHandler,
}

impl PopoverMenu {
    /// Creates a floating menu anchored at its layout position.
    ///
    /// # Arguments
    /// * `id` - Stable element id.
    /// * `entries` - Actions and separators, top to bottom.
    /// * `on_dismiss` - Called when the menu should close.
    ///
    /// # Returns
    /// The menu.
    pub fn new(
        id: impl Into<ElementId>,
        entries: Vec<MenuEntry>,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            label: None,
            entries,
            position: None,
            on_dismiss: Rc::new(on_dismiss),
        }
    }

    /// Anchors the menu at a point in window coordinates, e.g. the mouse position.
    ///
    /// # Arguments
    /// * `position` - The top-left corner of the menu.
    ///
    /// # Returns
    /// The menu.
    pub fn at(mut self, position: Point<Pixels>) -> Self {
        self.position = Some(position);
        self
    }

    /// Names the menu for screen readers.
    ///
    /// # Arguments
    /// * `label` - The name.
    ///
    /// # Returns
    /// The menu.
    pub fn label(mut self, label: impl Into<SharedString>) -> Self {
        self.label = Some(label.into());
        self
    }
}

struct Panel<'a> {
    id: ElementId,
    label: Option<SharedString>,
    entries: &'a [MenuEntry],
    parent: Option<usize>,
    nav: Option<&'a MenuNav>,
    on_dismiss: &'a ActionHandler,
}

impl Panel<'_> {
    /// Tells whether an entry is the highlighted one, or the parent of the open submenu.
    ///
    /// # Arguments
    /// * `place` - The entry's place.
    ///
    /// # Returns
    /// True when it is painted as such.
    fn is_highlighted(&self, place: usize) -> bool {
        self.nav.is_some_and(|nav| match self.parent {
            Some(_) => nav.cursor.child == Some(place),
            None => nav.cursor.entry == Some(place),
        })
    }

    /// Gives the cursor that highlights an entry.
    ///
    /// # Arguments
    /// * `place` - The entry's place.
    /// * `open` - True when the entry has a submenu to show.
    ///
    /// # Returns
    /// The cursor.
    fn cursor_at(&self, place: usize, open: bool) -> MenuCursor {
        match self.parent {
            Some(parent) => MenuCursor {
                entry: Some(parent),
                open: true,
                child: Some(place),
            },
            None => MenuCursor::at(place, open),
        }
    }

    /// Renders the row shared by actions and submenus.
    ///
    /// # Arguments
    /// * `place` - The entry's place.
    /// * `label` - The visible text.
    /// * `open` - True when the entry has a submenu to show.
    /// * `usable` - False to grey it out.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The row, highlighted while the pointer or the cursor is on it.
    fn row(
        &self,
        place: usize,
        label: &SharedString,
        open: bool,
        usable: bool,
        cx: &App,
    ) -> Stateful<Div> {
        let hover = cx.theme().overlay.hover.hsla();
        let moved = self
            .nav
            .map(|nav| (nav.clone(), self.cursor_at(place, open)));
        div()
            .id(("menu-item", place))
            .role(Role::MenuItem)
            .aria_label(label.clone())
            .flex()
            .items_center()
            .gap(px(spacing::S8))
            .h(px(size::MENU_ITEM))
            .px(px(spacing::S8))
            .rounded(px(radius::CONTROL))
            .text_size(px(font_size::BASE))
            .when(!usable, |el| el.opacity(0.4))
            .when(usable, |el| {
                el.cursor_pointer().hover(move |style| style.bg(hover))
            })
            .when(self.is_highlighted(place), |el| {
                el.bg(hover).aria_active_descendant()
            })
            .when_some(moved, |el, (nav, next)| {
                el.on_hover(move |hovered, _, cx| {
                    let now = nav.cursor;
                    let same_submenu = now.entry == next.entry && now.open && next.child.is_none();
                    if *hovered && !same_submenu {
                        nav.show(next, cx);
                    }
                })
            })
    }

    /// Renders one action.
    ///
    /// # Arguments
    /// * `place` - The entry's place.
    /// * `action` - The action.
    /// * `marks` - Whether the menu keeps room for check marks.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The row.
    fn action(&self, place: usize, action: &MenuAction, marks: bool, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let color = if action.danger {
            theme.status.error
        } else {
            theme.text.primary
        };
        let dismiss = self.on_dismiss.clone();
        let handler = action.handler.clone();
        self.row(place, &action.label, false, !action.disabled, cx)
            .text_color(color.hsla())
            .when(action.checked, |el| {
                el.role(Role::MenuItemCheckBox).aria_toggled(Toggled::True)
            })
            .when(!action.disabled, |el| {
                el.on_click(move |_, window, cx| {
                    play_click(cx);
                    dismiss(window, cx);
                    handler(window, cx);
                })
            })
            .when(marks, |el| {
                el.child(div().flex_none().size(px(MARK)).when(action.checked, |el| {
                    el.child(IconView::new(Icon::Check, color.hsla()).size(MARK))
                }))
            })
            .when_some(action.icon, |el, icon| {
                el.child(IconView::new(icon, color.hsla()).size(MARK))
            })
            .child(div().flex_1().child(action.label.clone()))
            .when_some(action.shortcut.clone(), |el, keys| {
                el.child(
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(theme.text.tertiary.hsla())
                        .child(keys),
                )
            })
            .into_any_element()
    }

    /// Renders one submenu's row in its parent menu.
    ///
    /// # Arguments
    /// * `place` - The entry's place.
    /// * `label` - The submenu's name.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The row, with an arrow.
    fn submenu(&self, place: usize, label: &SharedString, cx: &App) -> AnyElement {
        let theme = cx.theme();
        let open = self.nav.is_some_and(|nav| nav.cursor.open) && self.is_highlighted(place);
        let show = self
            .nav
            .map(|nav| (nav.clone(), self.cursor_at(place, true)));
        self.row(place, label, true, true, cx)
            .text_color(theme.text.primary.hsla())
            .aria_expanded(open)
            .when_some(show, |el, (nav, cursor)| {
                el.on_click(move |_, _, cx| nav.show(cursor, cx))
            })
            .child(div().flex_1().child(label.clone()))
            .child(IconView::new(Icon::ChevronRight, theme.text.tertiary.hsla()).size(MARK))
            .into_any_element()
    }

    /// Renders the menu's frame and rows.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The panel.
    fn render(&self, cx: &App) -> Stateful<Div> {
        let theme = cx.theme();
        let marks = self
            .entries
            .iter()
            .any(|entry| matches!(entry, MenuEntry::Action(action) if action.checked));
        div()
            .id(self.id.clone())
            .role(Role::Menu)
            .when_some(self.label.clone(), |el, label| el.aria_label(label))
            .occlude()
            .min_w(px(size::MENU_MIN_WIDTH))
            .p(px(spacing::S4))
            .flex()
            .flex_col()
            .rounded(px(radius::MENU))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.normal.hsla())
            .shadow_lg()
            .children(self.entries.iter().enumerate().map(|(place, entry)| {
                match entry {
                    MenuEntry::Separator => div()
                        .my(px(spacing::S4))
                        .mx(px(spacing::S4))
                        .h(px(size::HAIRLINE))
                        .bg(theme.border.subtle.hsla())
                        .into_any_element(),
                    MenuEntry::Action(action) => self.action(place, action, marks, cx),
                    MenuEntry::Submenu(label, _) => self.submenu(place, label, cx),
                }
            }))
    }
}

/// Runs what a key does in a menu that has focus.
///
/// # Arguments
/// * `entries` - The menu's entries.
/// * `nav` - The cursor and the state it belongs to.
/// * `dismiss` - Closes the menu.
/// * `event` - The key that went down.
/// * `window` - The window.
/// * `cx` - Application context.
fn press(
    entries: &[MenuEntry],
    nav: &MenuNav,
    dismiss: &ActionHandler,
    event: &KeyDownEvent,
    window: &mut Window,
    cx: &mut App,
) {
    if event.keystroke.modifiers.modified() {
        return;
    }
    cx.stop_propagation();
    match menu_step(entries, nav.cursor, &event.keystroke.key) {
        Some(MenuStep::Show(cursor)) => nav.show(cursor, cx),
        Some(MenuStep::Choose) => {
            if let Some(action) = chosen_action(entries, nav.cursor) {
                play_click(cx);
                dismiss(window, cx);
                (action.handler)(window, cx);
            }
        }
        Some(MenuStep::Dismiss) => dismiss(window, cx),
        None => {}
    }
}

/// Lays out a menu beside its open submenu; the empty corners count as outside.
///
/// # Arguments
/// * `panel` - The menu.
/// * `submenu` - The open submenu and how far below the menu's top it starts.
/// * `dismiss` - Closes both.
///
/// # Returns
/// The row of both.
fn beside(
    panel: Stateful<Div>,
    submenu: Option<(Stateful<Div>, f32)>,
    dismiss: &ActionHandler,
) -> Div {
    let outside = || {
        let dismiss = dismiss.clone();
        div().on_any_mouse_down(move |_, window, cx| dismiss(window, cx))
    };
    div()
        .flex()
        .gap(px(spacing::S2))
        .child(
            div()
                .flex()
                .flex_col()
                .child(panel)
                .child(outside().flex_1()),
        )
        .children(submenu.map(|(submenu, top)| {
            div()
                .flex()
                .flex_col()
                .child(outside().h(px(top)))
                .child(submenu)
                .child(outside().flex_1())
        }))
}

/// Gives a menu the keyboard on Windows, where menus answer to it, until it closes or something else takes it.
///
/// # Arguments
/// * `id` - The menu's element id.
/// * `entries` - Its entries.
/// * `dismiss` - Closes the menu.
/// * `window` - The window.
/// * `cx` - Application context.
///
/// # Returns
/// The cursor and what closes the menu and gives the keyboard back, or `None` on macOS.
fn keyboard(
    id: &ElementId,
    entries: &[MenuEntry],
    dismiss: &ActionHandler,
    window: &mut Window,
    cx: &mut App,
) -> Option<(MenuNav, ActionHandler)> {
    if cx.platform() == Platform::MacOs {
        return None;
    }
    let state = window.use_keyed_state(id.clone(), cx, |window, cx| {
        MenuState::new(entries, window, cx)
    });
    if state.read(cx).closed {
        state.update(cx, |state, cx| *state = MenuState::new(entries, window, cx));
    }
    let (focus, cursor, focused) = {
        let state = state.read(cx);
        (state.focus.clone(), state.cursor, state.focused)
    };
    if focused && !focus.is_focused(window) {
        let dismiss = dismiss.clone();
        window.defer(cx, move |window, cx| dismiss(window, cx));
    }
    let close: ActionHandler = Rc::new({
        let state = state.clone();
        let dismiss = dismiss.clone();
        move |window, cx| {
            let previous = state.update(cx, |state, _| {
                state.closed = true;
                state.previous.clone()
            });
            if let Some(previous) = previous {
                previous.focus(window, cx);
            }
            dismiss(window, cx);
        }
    });
    let nav = MenuNav {
        focus,
        cursor,
        state,
    };
    Some((nav, close))
}

impl RenderOnce for PopoverMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let keyboard = keyboard(&self.id, &self.entries, &self.on_dismiss, window, cx);
        let (nav, dismiss) = match keyboard {
            Some((nav, close)) => (Some(nav), close),
            None => (None, self.on_dismiss),
        };
        let outside = dismiss.clone();
        let panel = Panel {
            id: self.id,
            label: self.label,
            entries: &self.entries,
            parent: None,
            nav: nav.as_ref(),
            on_dismiss: &dismiss,
        }
        .render(cx);
        let fade = Animation::new(Motion::Medium.duration(false))
            .with_easing(|t| CubicBezier::STANDARD.ease(t));
        let menu = match nav {
            None => panel
                .on_mouse_down_out(move |_, window, cx| outside(window, cx))
                .with_animation("menu-fade", fade, |el, delta| el.opacity(delta))
                .into_any_element(),
            Some(nav) => {
                let submenu = open_submenu(&self.entries, nav.cursor)
                    .zip(nav.cursor.entry)
                    .map(|((name, entries), parent)| {
                        let panel = Panel {
                            id: ("submenu", parent).into(),
                            label: Some(name.clone()),
                            entries,
                            parent: Some(parent),
                            nav: Some(&nav),
                            on_dismiss: &dismiss,
                        };
                        (panel.render(cx), submenu_top(&self.entries, parent))
                    });
                let group = beside(panel, submenu, &dismiss);
                let entries = self.entries;
                group
                    .track_focus(&nav.focus)
                    .on_mouse_down_out(move |_, window, cx| outside(window, cx))
                    .on_key_down(move |event, window, cx| {
                        press(&entries, &nav, &dismiss, event, window, cx)
                    })
                    .with_animation("menu-fade", fade, |el, delta| el.opacity(delta))
                    .into_any_element()
            }
        };
        let anchor = anchored()
            .anchor(Anchor::TopLeft)
            .snap_to_window_with_margin(px(spacing::S8));
        let anchor = match self.position {
            Some(position) => anchor
                .position(position)
                .position_mode(AnchoredPositionMode::Window),
            None => anchor,
        };
        deferred(anchor.child(menu)).with_priority(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(label: &'static str) -> MenuAction {
        MenuAction::new(label, |_, _| {})
    }

    fn entries() -> Vec<MenuEntry> {
        vec![
            MenuEntry::Submenu(
                "File".into(),
                vec![
                    MenuEntry::Action(action("New").disabled(true)),
                    MenuEntry::Action(action("Open")),
                    MenuEntry::Separator,
                    MenuEntry::Action(action("Close")),
                ],
            ),
            MenuEntry::Separator,
            MenuEntry::Action(action("Settings")),
            MenuEntry::Action(action("Update").disabled(true)),
            MenuEntry::Action(action("Quit")),
        ]
    }

    fn cursor(entry: usize, open: bool, child: Option<usize>) -> MenuCursor {
        MenuCursor {
            entry: Some(entry),
            open,
            child,
        }
    }

    fn after(keys: &[&str]) -> MenuCursor {
        let entries = entries();
        keys.iter().fold(MenuCursor::default(), |cursor, key| {
            match menu_step(&entries, cursor, key) {
                Some(MenuStep::Show(cursor)) => cursor,
                other => panic!("{key} gave {other:?}"),
            }
        })
    }

    #[test]
    fn arrows_skip_what_cannot_be_chosen_and_go_round() {
        assert_eq!(after(&["down"]), cursor(0, false, None));
        assert_eq!(after(&["down", "down"]), cursor(2, false, None));
        assert_eq!(after(&["down", "down", "down"]), cursor(4, false, None));
        assert_eq!(after(&["down", "up"]), cursor(4, false, None));
        assert_eq!(after(&["up"]), cursor(4, false, None));
        assert_eq!(after(&["up", "home"]), cursor(0, false, None));
        assert_eq!(after(&["down", "end"]), cursor(4, false, None));
        assert_eq!(next_entry(&[MenuEntry::Separator], None, true), None);
        assert_eq!(next_entry(&[], None, false), None);
    }

    #[test]
    fn a_menu_opened_with_a_key_starts_on_its_first_usable_entry() {
        assert_eq!(opening_cursor(&entries(), true), cursor(0, false, None));
        assert_eq!(opening_cursor(&entries(), false), MenuCursor::default());
        let greyed = [
            MenuEntry::Action(action("Copy").disabled(true)),
            MenuEntry::Action(action("Paste")),
        ];
        assert_eq!(opening_cursor(&greyed, true), cursor(1, false, None));
        assert_eq!(opening_cursor(&greyed[..1], true), MenuCursor::default());
    }

    #[test]
    fn a_submenu_opens_on_its_first_usable_entry_and_closes_back() {
        assert_eq!(after(&["down", "right"]), cursor(0, true, Some(1)));
        assert_eq!(after(&["down", "enter"]), cursor(0, true, Some(1)));
        assert_eq!(after(&["down", "right", "down"]), cursor(0, true, Some(3)));
        assert_eq!(after(&["down", "right", "up"]), cursor(0, true, Some(3)));
        assert_eq!(after(&["down", "right", "left"]), cursor(0, false, None));
        assert_eq!(after(&["down", "right", "escape"]), cursor(0, false, None));
        let entries = entries();
        assert_eq!(menu_step(&entries, cursor(2, false, None), "right"), None);
        assert_eq!(menu_step(&entries, cursor(2, false, None), "left"), None);
        assert_eq!(menu_step(&entries, cursor(2, false, None), "tab"), None);
        assert_eq!(
            menu_step(&entries, cursor(0, true, None), "escape"),
            Some(MenuStep::Dismiss)
        );
    }

    #[test]
    fn enter_chooses_the_highlighted_action_and_nothing_else() {
        let entries = entries();
        let chosen = |cursor| chosen_action(&entries, cursor).map(|action| action.label.clone());
        for key in ["enter", "space"] {
            assert_eq!(
                menu_step(&entries, cursor(4, false, None), key),
                Some(MenuStep::Choose)
            );
            assert_eq!(
                menu_step(&entries, cursor(0, true, Some(3)), key),
                Some(MenuStep::Choose)
            );
            assert_eq!(menu_step(&entries, MenuCursor::default(), key), None);
        }
        assert_eq!(chosen(cursor(4, false, None)).as_deref(), Some("Quit"));
        assert_eq!(chosen(cursor(0, true, Some(3))).as_deref(), Some("Close"));
        assert_eq!(chosen(cursor(0, true, Some(0))), None);
        assert_eq!(chosen(cursor(0, true, None)), None);
        assert_eq!(chosen(cursor(0, false, None)), None);
        assert_eq!(chosen(MenuCursor::default()), None);
    }

    #[test]
    fn a_submenu_lines_up_with_its_parent_row() {
        let entries = entries();
        assert_eq!(submenu_top(&entries, 0), 0.0);
        assert_eq!(submenu_top(&entries, 2), size::MENU_ITEM + 9.0);
    }
}
