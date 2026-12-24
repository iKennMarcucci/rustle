use std::rc::Rc;

use gpui::{
    AnchoredPositionMode, Animation, AnimationExt, AnyElement, App, AppContext, Context, ElementId,
    FocusHandle, FontWeight, IntoElement, MouseButton, ParentElement, Render, RenderOnce, Role,
    SharedString, Styled, Window, WindowControlArea, anchored, deferred, div, point, prelude::*,
    px,
};
use rustle_core::i18n::Text;
use rustle_core::metrics::{
    CubicBezier, Motion, TOAST_LIFETIME, font_size, font_weight, radius, size, spacing,
};
use rustle_core::platform::Platform;

use crate::button::{Button, ButtonSize, ButtonVariant, IconButton};
use crate::icon::{Icon, IconView};
pub use crate::menu::{MenuAction, MenuEntry, PopoverMenu};
use crate::state::{ToHsla, UiExt};

const MAX_TAB_STOPS: usize = 1_000;
pub const DIALOG_CONTEXT: &str = "Dialog";

pub type ActionHandler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

#[derive(IntoElement)]
pub struct Modal {
    id: ElementId,
    title: SharedString,
    body: SharedString,
    content: Option<AnyElement>,
    actions: Vec<AnyElement>,
    focus: Option<FocusHandle>,
    on_dismiss: ActionHandler,
}

impl Modal {
    /// Creates a centered dialog over a scrim.
    ///
    /// # Arguments
    /// * `id` - Stable element id.
    /// * `title` - The dialog title.
    /// * `body` - The explanation.
    /// * `on_dismiss` - Called on Escape or a click on the scrim.
    ///
    /// # Returns
    /// The dialog.
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            body: body.into(),
            content: None,
            actions: Vec::new(),
            focus: None,
            on_dismiss: Rc::new(on_dismiss),
        }
    }

    /// Puts extra content between the explanation and the buttons.
    ///
    /// # Arguments
    /// * `content` - Any element, such as a code block or switches.
    ///
    /// # Returns
    /// The dialog.
    pub fn content(mut self, content: impl IntoElement) -> Self {
        self.content = Some(content.into_any_element());
        self
    }

    /// Adds an action button to the footer, right-aligned in insertion order.
    ///
    /// # Arguments
    /// * `action` - Usually a `Button`.
    ///
    /// # Returns
    /// The dialog.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    /// Tracks a focus handle so the dialog receives Escape.
    ///
    /// # Arguments
    /// * `focus` - A handle the owner focuses when it opens the dialog.
    ///
    /// # Returns
    /// The dialog.
    pub fn focus(mut self, focus: FocusHandle) -> Self {
        self.focus = Some(focus);
        self
    }
}

/// Tells whether an open dialog has the keyboard, on Windows, where dialogs name their key context.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// True while the focus is on a dialog or inside it.
pub fn dialog_has_keyboard(window: &Window) -> bool {
    window
        .context_stack()
        .iter()
        .any(|context| context.contains(DIALOG_CONTEXT))
}

/// Moves the keyboard to the next control of a dialog, skipping those it covers.
///
/// # Arguments
/// * `dialog` - The dialog's handle.
/// * `back` - True to go to the previous one.
/// * `window` - The window.
/// * `cx` - Application context.
fn focus_inside(dialog: &FocusHandle, back: bool, window: &mut Window, cx: &mut App) {
    for _ in 0..MAX_TAB_STOPS {
        if back {
            window.focus_prev(cx);
        } else {
            window.focus_next(cx);
        }
        if dialog_has_keyboard(window) {
            return;
        }
    }
    dialog.focus(window, cx);
}

impl RenderOnce for Modal {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let viewport = window.viewport_size();
        let dismiss_click = self.on_dismiss.clone();
        let dismiss_key = self.on_dismiss.clone();
        let on_windows = cx.platform() == Platform::Windows;
        let dialog = div()
            .id("modal-dialog")
            .role(Role::Dialog)
            .aria_label(self.title.clone())
            .w(px(size::MODAL_WIDTH))
            .flex()
            .flex_col()
            .gap(px(spacing::S12))
            .p(px(spacing::S20))
            .rounded(px(radius::MODAL))
            .bg(theme.surface[0].hsla())
            .border_1()
            .border_color(theme.border.normal.hsla())
            .shadow_2xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .text_size(px(font_size::LG))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .text_color(theme.text.primary.hsla())
                    .child(self.title),
            )
            .when(!self.body.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(font_size::BASE))
                        .text_color(theme.text.secondary.hsla())
                        .child(self.body),
                )
            })
            .children(self.content)
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(spacing::S8))
                    .mt(px(spacing::S8))
                    .children(self.actions),
            );
        let scrim = div()
            .id(self.id)
            .occlude()
            .w(viewport.width)
            .h(viewport.height)
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim.hsla())
            .when_some(self.focus, |el, focus| {
                el.track_focus(&focus)
                    .when(on_windows, |el| el.key_context(DIALOG_CONTEXT))
                    .on_key_down(
                        move |event, window, cx| match event.keystroke.key.as_str() {
                            "escape" => dismiss_key(window, cx),
                            "tab" if on_windows => {
                                focus_inside(&focus, event.keystroke.modifiers.shift, window, cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        },
                    )
            })
            .when(on_windows, |el| {
                el.child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w_full()
                        .h(px(size::TITLEBAR))
                        .window_control_area(WindowControlArea::Drag),
                )
            })
            .on_click(move |_, window, cx| dismiss_click(window, cx))
            .child(dialog)
            .with_animation(
                "modal-fade",
                Animation::new(Motion::Slow.duration(false))
                    .with_easing(|t| CubicBezier::STANDARD.ease(t)),
                |el, delta| el.opacity(delta),
            );
        deferred(
            anchored()
                .position(point(px(0.0), px(0.0)))
                .position_mode(AnchoredPositionMode::Window)
                .child(scrim),
        )
        .with_priority(2)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Error,
}

struct ToastItem {
    id: usize,
    kind: ToastKind,
    message: SharedString,
    action: Option<(SharedString, ActionHandler)>,
}

#[derive(Default)]
pub struct ToastStack {
    toasts: Vec<ToastItem>,
    next_id: usize,
}

impl ToastStack {
    /// Shows a toast that closes itself after the toast lifetime.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `message` - The text.
    /// * `cx` - The stack's context.
    pub fn push(
        &mut self,
        kind: ToastKind,
        message: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.insert(kind, message.into(), None, cx);
    }

    /// Shows a toast with a button that runs an action and closes the toast.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `message` - The text.
    /// * `label` - The button text.
    /// * `action` - What the button does.
    /// * `cx` - The stack's context.
    pub fn push_action(
        &mut self,
        kind: ToastKind,
        message: impl Into<SharedString>,
        label: impl Into<SharedString>,
        action: impl Fn(&mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let action: ActionHandler = Rc::new(action);
        self.insert(kind, message.into(), Some((label.into(), action)), cx);
    }

    /// Adds a toast and closes it after the toast lifetime.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `message` - The text.
    /// * `action` - The button text and what it does, if any.
    /// * `cx` - The stack's context.
    fn insert(
        &mut self,
        kind: ToastKind,
        message: SharedString,
        action: Option<(SharedString, ActionHandler)>,
        cx: &mut Context<Self>,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.toasts.push(ToastItem {
            id,
            kind,
            message,
            action,
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_LIFETIME).await;
            this.update(cx, |this, cx| this.dismiss(id, cx)).ok();
        })
        .detach();
    }

    /// Removes a toast.
    ///
    /// # Arguments
    /// * `id` - The toast id.
    /// * `cx` - The stack's context.
    pub fn dismiss(&mut self, id: usize, cx: &mut Context<Self>) {
        let before = self.toasts.len();
        self.toasts.retain(|toast| toast.id != id);
        if self.toasts.len() != before {
            cx.notify();
        }
    }
}

impl Render for ToastStack {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let close_label = cx.tr(Text::Close);
        let this = cx.entity().downgrade();
        div()
            .absolute()
            .bottom(px(spacing::S16))
            .right(px(spacing::S16))
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .children(self.toasts.iter().map(|toast| {
                let (icon, color) = match toast.kind {
                    ToastKind::Info => (Icon::Info, theme.status.info),
                    ToastKind::Success => (Icon::Success, theme.status.success),
                    ToastKind::Error => (Icon::Error, theme.status.error),
                };
                let id = toast.id;
                let this = this.clone();
                let action = toast.action.clone().map(|(label, run)| {
                    let this = this.clone();
                    Button::new(("toast-action", id), label)
                        .variant(ButtonVariant::Secondary)
                        .size(ButtonSize::Small)
                        .on_click(move |_, window, cx| {
                            run(window, cx);
                            this.update(cx, |stack, cx| stack.dismiss(id, cx)).ok();
                        })
                });
                div()
                    .id(("toast", id))
                    .role(Role::Alert)
                    .aria_label(toast.message.clone())
                    .occlude()
                    .w(px(size::TOAST_WIDTH))
                    .flex()
                    .items_center()
                    .gap(px(spacing::S8))
                    .pl(px(spacing::S12))
                    .pr(px(spacing::S6))
                    .py(px(spacing::S8))
                    .rounded(px(radius::MENU))
                    .bg(theme.surface[2].hsla())
                    .border_1()
                    .border_color(theme.border.normal.hsla())
                    .shadow_lg()
                    .child(IconView::new(icon, color.hsla()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(font_size::BASE))
                            .text_color(theme.text.primary.hsla())
                            .child(toast.message.clone()),
                    )
                    .children(action)
                    .child(
                        IconButton::new(("toast-close", id), Icon::Close, close_label)
                            .size(ButtonSize::Small)
                            .on_click(move |_, _, cx| {
                                this.update(cx, |stack, cx| stack.dismiss(id, cx)).ok();
                            }),
                    )
                    .with_animation(
                        ("toast-fade", id as u64),
                        Animation::new(Motion::Medium.duration(false))
                            .with_easing(|t| CubicBezier::STANDARD.ease(t)),
                        |el, delta| el.opacity(delta),
                    )
            }))
    }
}

/// Creates an empty toast stack entity.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The stack, to be rendered as the last child of a relative root.
pub fn toast_stack(cx: &mut App) -> gpui::Entity<ToastStack> {
    cx.new(|_| ToastStack::default())
}
