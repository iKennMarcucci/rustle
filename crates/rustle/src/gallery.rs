use gpui::{
    AnyElement, App, AppContext, Axis, Bounds, Context, Div, DragMoveEvent, Entity, FocusHandle,
    FontWeight, Global, IntoElement, ParentElement, Pixels, Point, Render, ScrollHandle,
    SharedString, Styled, Subscription, TitlebarOptions, Window, WindowBounds, WindowHandle,
    WindowOptions, div, prelude::*, px, size,
};
use rustle_core::color::Rgba;
use rustle_core::config::{ConfigFile, FileIssue, FileProblem};
use rustle_core::config_text::file_problem;
use rustle_core::format;
use rustle_core::i18n::{Language, LanguagePreference, Text};
use rustle_core::metrics::{font_size, font_weight, radius, spacing, terminal_font};
use rustle_core::platform::Platform;
use rustle_core::settings::{
    FONT_SIZE_MAX, FONT_SIZE_MIN, SettingIssue, SettingKey, SettingProblem,
};
use rustle_core::theme::{Theme, ThemeMode};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant, IconButton};
use rustle_ui::caption::CaptionButtons;
use rustle_ui::field::{Field, FieldMessage};
use rustle_ui::icon::Icon;
use rustle_ui::input::TextInput;
use rustle_ui::kbd::Kbd;
use rustle_ui::layout::{
    Banner, BannerTone, Card, ResizeDrag, ResizeHandle, ScrollArea, SettingRow, clamp_panel,
};
use rustle_ui::list::{
    EmptyState, ListRow, NavRow, Segmented, Status, StatusDot, TabSpec, TabStrip,
};
use rustle_ui::number::{NumberEvent, NumberField};
use rustle_ui::overlay::{
    MenuAction, MenuEntry, Modal, PopoverMenu, ToastKind, ToastStack, toast_stack,
};
use rustle_ui::picker::{PathField, Picker};
use rustle_ui::slider::{Range, Slider};
use rustle_ui::state::{ToHsla, UiExt, UiState, appearance_of, set_system_appearance};
use rustle_ui::swatch::ColorSwatch;
use rustle_ui::switch::Switch;

use crate::actions::{CloseWindow, Minimize, use_click_sound, use_language, use_mode};
use crate::chrome::{TITLEBAR_HEIGHT, drag_area, title_insets, traffic_light_position};
use crate::platform::PLATFORM;
use crate::settings::SettingsCenter;

const SPLIT_DRAG: &str = "gallery-split";
const SHOWN_COMMANDS: [&str; 5] = [
    "session.new",
    "sidebar.toggle",
    "terminal.page_up",
    "pane.split_down",
    "pane.focus_right",
];

#[derive(Default)]
struct GalleryWindow(Option<WindowHandle<Gallery>>);

impl Global for GalleryWindow {}

/// Opens the component gallery, or focuses it when already open.
///
/// # Arguments
/// * `cx` - Application context.
pub fn open(cx: &mut App) {
    if let Some(handle) = cx.try_global::<GalleryWindow>().and_then(|global| global.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        return;
    }
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(980.0), px(760.0)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(cx.tr(Text::ComponentGallery).into()),
            appears_transparent: true,
            traffic_light_position: Some(traffic_light_position()),
        }),
        window_min_size: Some(size(px(640.0), px(480.0))),
        inactive_frame_interval: None,
        ..Default::default()
    };
    let opening = cx.open_window(options, |window, cx| cx.new(|cx| Gallery::new(window, cx)));
    cx.spawn(async move |cx| {
        if let Ok(handle) = opening.await {
            cx.update(|cx| cx.set_global(GalleryWindow(Some(handle))));
        }
    })
    .detach();
}

pub struct Gallery {
    focus: FocusHandle,
    name: Entity<TextInput>,
    command: Entity<TextInput>,
    invalid: Entity<TextInput>,
    secret: Entity<TextInput>,
    path: Entity<TextInput>,
    days: Entity<NumberField>,
    notifications: bool,
    compact: bool,
    tab: usize,
    selected_row: usize,
    nav: usize,
    slider: f32,
    hue: f32,
    menu_at: Option<Point<Pixels>>,
    modal_open: bool,
    modal_focus: FocusHandle,
    split_width: Pixels,
    page_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    toasts: Entity<ToastStack>,
    _subscriptions: Vec<Subscription>,
}

impl Gallery {
    /// Creates the gallery view.
    ///
    /// # Arguments
    /// * `window` - The gallery window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The gallery.
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_hint = cx.tr(Text::NamePlaceholder);
        let command_hint = cx.tr(Text::CommandPlaceholder);
        let name = cx.new(|cx| TextInput::new(name_hint, cx));
        let command = cx.new(|cx| TextInput::new(command_hint, cx).mono());
        let invalid = cx.new(|cx| {
            let mut input = TextInput::new("", cx).mono();
            input.set_text("my alias", cx);
            input.set_invalid(true, cx);
            input
        });
        let secret = cx.new(|cx| {
            let mut input = TextInput::new("token", cx).mono().masked();
            input.set_text("hunter22", cx);
            input
        });
        let path = cx.new(|cx| TextInput::new("~/.ssh/id_ed25519", cx).mono());
        let days = cx.new(|cx| NumberField::new(30, 1, 365, window, cx));
        let days_changes = cx.subscribe(&days, |_, days, event: &NumberEvent, cx| {
            let NumberEvent::Committed(value) = *event;
            days.update(cx, |days, cx| days.set_value(value, cx));
        });
        let subscriptions = vec![
            cx.observe_window_appearance(window, |_, window, cx| {
                set_system_appearance(cx, appearance_of(window.appearance()));
            }),
            cx.observe_global_in::<UiState>(window, |this: &mut Self, window, cx| {
                window.set_window_title(cx.tr(Text::ComponentGallery));
                let name_hint = cx.tr(Text::NamePlaceholder);
                let command_hint = cx.tr(Text::CommandPlaceholder);
                this.name
                    .update(cx, |input, cx| input.set_placeholder(name_hint, cx));
                this.command
                    .update(cx, |input, cx| input.set_placeholder(command_hint, cx));
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            focus,
            name,
            command,
            invalid,
            secret,
            path,
            days,
            notifications: true,
            compact: false,
            tab: 0,
            selected_row: 0,
            nav: 0,
            slider: terminal_font::SIZE,
            hue: 210.0,
            menu_at: None,
            modal_open: false,
            modal_focus: cx.focus_handle(),
            split_width: px(220.0),
            page_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            toasts: toast_stack(cx),
            _subscriptions: subscriptions.into_iter().chain([days_changes]).collect(),
        }
    }

    /// Shows a toast of a kind with a sample message.
    ///
    /// # Arguments
    /// * `kind` - Info, success or error.
    /// * `cx` - The view's context.
    fn toast(&mut self, kind: ToastKind, cx: &mut Context<Self>) {
        let message = match kind {
            ToastKind::Info => cx.tr(Text::ComingSoon),
            ToastKind::Success => cx.tr(Text::ToastSaved),
            ToastKind::Error => cx.tr(Text::ToastFailed),
        };
        self.toasts
            .update(cx, |toasts, cx| toasts.push(kind, message, cx));
    }

    /// Shows a toast with an Open button, as a finished job does.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn action_toast(&mut self, cx: &mut Context<Self>) {
        let message = format::job_finished(cx.language(), "Deploy");
        let label = cx.tr(Text::OpenRun);
        let entity = cx.entity().downgrade();
        self.toasts.update(cx, |toasts, cx| {
            toasts.push_action(
                ToastKind::Success,
                message,
                label,
                move |_, cx| {
                    entity
                        .update(cx, |this, cx| this.toast(ToastKind::Info, cx))
                        .ok();
                },
                cx,
            )
        });
    }

    /// Opens the sample dialog and focuses it for Escape.
    ///
    /// # Arguments
    /// * `window` - The gallery window.
    /// * `cx` - The view's context.
    fn open_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_open = true;
        self.modal_focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the sample dialog and returns focus to the gallery.
    ///
    /// # Arguments
    /// * `window` - The gallery window.
    /// * `cx` - The view's context.
    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal_open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Resizes the split demo while its divider is dragged.
    ///
    /// # Arguments
    /// * `event` - The drag move event.
    /// * `cx` - The view's context.
    fn on_split(
        &mut self,
        event: &DragMoveEvent<ResizeDrag>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.drag(cx).id != SPLIT_DRAG {
            return;
        }
        self.split_width = clamp_panel(event.event.position.x - event.bounds.left(), 120.0, 420.0);
        cx.notify();
    }

    /// Renders the header with the appearance, language and sound controls.
    ///
    /// # Arguments
    /// * `window` - The gallery window.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The header row.
    fn render_header(&mut self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let insets = title_insets(window);
        let mode_index = match cx.theme_mode() {
            ThemeMode::System => 0,
            ThemeMode::Dark => 1,
            ThemeMode::Light => 2,
        };
        let language_index = match cx.language_preference() {
            LanguagePreference::System => 0,
            LanguagePreference::Fixed(Language::En) => 1,
            LanguagePreference::Fixed(Language::Es) => 2,
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(spacing::S12))
            .h(px(TITLEBAR_HEIGHT))
            .pl(px(insets.left.max(spacing::S16)))
            .pr(px(spacing::S16 + insets.right))
            .border_b_1()
            .border_color(theme.border.subtle.hsla())
            .child(
                drag_area("gallery-titlebar")
                    .flex()
                    .items_center()
                    .text_size(px(font_size::MD))
                    .font_weight(FontWeight(font_weight::SEMIBOLD))
                    .child(cx.tr(Text::ComponentGallery)),
            )
            .child(
                Segmented::new(
                    "gallery-theme",
                    vec![
                        cx.tr(Text::AppearanceSystem).into(),
                        cx.tr(Text::AppearanceDark).into(),
                        cx.tr(Text::AppearanceLight).into(),
                    ],
                    mode_index,
                )
                .on_select(|index, _, cx| {
                    let mode = [ThemeMode::System, ThemeMode::Dark, ThemeMode::Light][*index];
                    use_mode(cx, mode);
                }),
            )
            .child(
                Segmented::new(
                    "gallery-language",
                    vec![
                        cx.tr(Text::LanguageSystem).into(),
                        Language::En.native_name().into(),
                        Language::Es.native_name().into(),
                    ],
                    language_index,
                )
                .on_select(|index, _, cx| {
                    let preference = [
                        LanguagePreference::System,
                        LanguagePreference::Fixed(Language::En),
                        LanguagePreference::Fixed(Language::Es),
                    ][*index];
                    use_language(cx, preference);
                }),
            )
            .child(
                Switch::new("gallery-sound", !cx.click_muted())
                    .label(cx.tr(Text::ClickSound))
                    .on_toggle(|on, _, cx| {
                        use_click_sound(cx, *on);
                        cx.refresh_windows();
                    }),
            )
    }

    /// Renders the color token swatches.
    ///
    /// # Arguments
    /// * `theme` - The active theme.
    ///
    /// # Returns
    /// The swatch grid.
    fn render_colors(theme: &Theme) -> impl IntoElement {
        let bg = theme.background;
        let tokens: Vec<(&'static str, Rgba)> = vec![
            ("bg.base", theme.background),
            ("fg.base", theme.foreground),
            ("accent", theme.accent),
            ("accent.fill", theme.accent_fill),
            ("surface.1", theme.surface[0]),
            ("surface.2", theme.surface[1]),
            ("surface.3", theme.surface[2]),
            ("surface.4", theme.surface[3]),
            ("border.subtle", theme.border.subtle),
            ("border.default", theme.border.normal),
            ("border.strong", theme.border.strong),
            ("text.primary", theme.text.primary),
            ("text.secondary", theme.text.secondary),
            ("text.tertiary", theme.text.tertiary),
            ("text.disabled", theme.text.disabled),
            ("overlay.hover", theme.overlay.hover),
            ("overlay.selected", theme.overlay.selected),
            ("selection", theme.selection),
            ("success", theme.status.success),
            ("warn", theme.status.warn),
            ("error", theme.status.error),
            ("info", theme.status.info),
        ];
        let ansi = theme
            .ansi
            .iter()
            .enumerate()
            .map(|(index, color)| (index, *color));
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S16))
            .child(
                row().flex_wrap().gap(px(spacing::S12)).children(
                    tokens
                        .into_iter()
                        .map(|(name, color)| swatch(name.into(), color, bg, theme)),
                ),
            )
            .child(row().flex_wrap().gap(px(spacing::S8)).children(
                ansi.map(|(index, color)| swatch(format!("ansi {index}").into(), color, bg, theme)),
            ))
    }

    /// Renders the type scale and weights.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The typography samples.
    fn render_typography(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let sample = cx.tr(Text::PaneWelcomeTitle);
        let sizes = [
            font_size::XS,
            font_size::SM,
            font_size::BASE,
            font_size::MD,
            font_size::LG,
            font_size::XL,
            font_size::XXL,
        ];
        let weights = [
            font_weight::REGULAR,
            font_weight::MEDIUM,
            font_weight::SEMIBOLD,
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S6))
            .children(sizes.into_iter().map(|text_size| {
                row()
                    .gap(px(spacing::S16))
                    .child(
                        div()
                            .w(px(40.0))
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.tertiary.hsla())
                            .child(format!("{text_size}")),
                    )
                    .child(div().text_size(px(text_size)).child(sample))
            }))
            .child(row().gap(px(spacing::S16)).mt(px(spacing::S8)).children(
                weights.into_iter().map(|weight| {
                    div()
                        .text_size(px(font_size::LG))
                        .font_weight(FontWeight(weight))
                        .child(format!("{weight} · Rustle"))
                }),
            ))
    }

    /// Renders every button variant, size and state.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The button samples.
    fn render_buttons(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let variants = [
            (ButtonVariant::Primary, Text::Primary),
            (ButtonVariant::Secondary, Text::Secondary),
            (ButtonVariant::Ghost, Text::Ghost),
            (ButtonVariant::Danger, Text::Danger),
        ];
        let icons = [
            (Icon::Plus, Text::NewSession),
            (Icon::Search, Text::Search),
            (Icon::Pencil, Text::Rename),
            (Icon::Copy, Text::Duplicate),
            (Icon::Trash, Text::Delete),
            (Icon::More, Text::ShowMenu),
            (Icon::Play, Text::Running),
            (Icon::Stop, Text::Stopped),
            (Icon::Pause, Text::Paused),
            (Icon::Clock, Text::JobSchedule),
            (Icon::ArrowUp, Text::MoveUp),
            (Icon::ArrowDown, Text::MoveDown),
            (Icon::History, Text::JobRuns),
            (Icon::Duplicate, Text::Duplicate),
            (Icon::Gear, Text::EditHost),
            (Icon::Key, Text::AuthKey),
            (Icon::Lock, Text::SecretStoredMark),
            (Icon::Server, Text::HostAddress),
            (Icon::Plug, Text::Connect),
            (Icon::Unplug, Text::Disconnect),
            (Icon::Jump, Text::JumpHost),
        ];
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S12))
            .children(
                variants
                    .into_iter()
                    .enumerate()
                    .map(|(index, (variant, label))| {
                        row()
                            .gap(px(spacing::S8))
                            .child(Button::new(("btn-md", index), cx.tr(label)).variant(variant))
                            .child(
                                Button::new(("btn-icon", index), cx.tr(label))
                                    .variant(variant)
                                    .icon(Icon::Plus),
                            )
                            .child(
                                Button::new(("btn-sm", index), cx.tr(Text::Small))
                                    .variant(variant)
                                    .size(ButtonSize::Small),
                            )
                            .child(
                                Button::new(("btn-off", index), cx.tr(Text::Disabled))
                                    .variant(variant)
                                    .disabled(true),
                            )
                    }),
            )
            .child(
                row()
                    .gap(px(spacing::S4))
                    .children(icons.into_iter().enumerate().map(|(index, (icon, label))| {
                        IconButton::new(("icon-btn", index), icon, cx.tr(label))
                            .selected(index == 0)
                    })),
            )
    }

    /// Renders text inputs, switches, the segmented control and key chips.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The input samples.
    fn render_inputs(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let language = cx.language();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S12))
            .child(
                row()
                    .gap(px(spacing::S16))
                    .items_start()
                    .child(
                        div()
                            .w(px(220.0))
                            .child(Field::new(cx.tr(Text::Name), self.name.clone())),
                    )
                    .child(div().w(px(220.0)).child(
                        Field::new(cx.tr(Text::Command), self.command.clone()).message(Some(
                            FieldMessage::Hint(format::alias_hides_command(language, "ls").into()),
                        )),
                    ))
                    .child(div().w(px(220.0)).child(
                        Field::new(cx.tr(Text::Name), self.invalid.clone()).message(Some(
                            FieldMessage::Error(format::alias_bad_character(language, ' ').into()),
                        )),
                    ))
                    .child(
                        div().w(px(220.0)).child(
                            Field::new("token", self.secret.clone()).message(Some(
                                FieldMessage::Hint(cx.tr(Text::SecretNotSaved).into()),
                            )),
                        ),
                    ),
            )
            .child(
                row()
                    .gap(px(spacing::S24))
                    .child(
                        Switch::new("switch-notify", self.notifications)
                            .label(cx.tr(Text::EnableFeature))
                            .on_toggle(cx.listener(|this, on, _, cx| {
                                this.notifications = *on;
                                cx.notify();
                            })),
                    )
                    .child(
                        Switch::new("switch-compact", self.compact)
                            .label(cx.tr(Text::Small))
                            .on_toggle(cx.listener(|this, on, _, cx| {
                                this.compact = *on;
                                cx.notify();
                            })),
                    )
                    .child(
                        Switch::new("switch-disabled", true)
                            .label(cx.tr(Text::Disabled))
                            .disabled(true),
                    ),
            )
            .child(
                row()
                    .gap(px(spacing::S16))
                    .items_start()
                    .child(
                        div().w(px(220.0)).child(Field::new(
                            cx.tr(Text::JumpHost),
                            Picker::new("gallery-picker", cx.tr(Text::JumpNone))
                                .icon(Icon::Jump)
                                .muted(true)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.menu_at = Some(window.mouse_position());
                                    cx.notify();
                                })),
                        )),
                    )
                    .child(
                        div().w(px(220.0)).child(Field::new(
                            cx.tr(Text::JumpHost),
                            Picker::new("gallery-picker-invalid", "Bastion")
                                .icon(Icon::Jump)
                                .invalid(true),
                        )),
                    )
                    .child(
                        div().w(px(340.0)).child(Field::new(
                            cx.tr(Text::IdentityFile),
                            PathField::new(
                                "gallery-path",
                                self.path.clone(),
                                cx.tr(Text::ChooseFile),
                            )
                            .on_choose(cx.listener(
                                |this, _, _, cx| {
                                    this.path.update(cx, |input, cx| {
                                        input.set_text("~/.ssh/id_ed25519", cx)
                                    });
                                },
                            )),
                        )),
                    ),
            )
            .child(
                row().gap(px(spacing::S8)).children(
                    SHOWN_COMMANDS
                        .iter()
                        .filter_map(|id| SettingsCenter::shortcut_label(cx, id))
                        .map(Kbd::new),
                ),
            )
    }

    /// Renders the tab strip, list rows and an empty state.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The list samples.
    fn render_lists(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let tabs = [
            (Icon::Sessions, Text::TabSessions, "sidebar.sessions"),
            (Icon::Jobs, Text::TabJobs, "sidebar.jobs"),
            (Icon::Control, Text::TabControl, "sidebar.control"),
            (Icon::Alias, Text::TabAlias, "sidebar.alias"),
        ]
        .into_iter()
        .map(|(icon, label, command)| TabSpec {
            icon,
            label: cx.tr(label).into(),
            shortcut: SettingsCenter::shortcut_label(cx, command),
        })
        .collect();
        let rows: Vec<(Icon, &str, &str, AnyElement)> = vec![
            (
                Icon::Terminal,
                "zsh",
                "~/projects/rustle",
                StatusDot::new(Status::Running)
                    .label(cx.tr(Text::Running))
                    .into_any_element(),
            ),
            (
                Icon::Jobs,
                "npm run dev",
                "~/projects/web",
                StatusDot::new(Status::Failed)
                    .label(cx.tr(Text::Failed))
                    .into_any_element(),
            ),
            (
                Icon::Control,
                "api-prod",
                "deploy@10.0.4.12",
                StatusDot::new(Status::Connected)
                    .label(cx.tr(Text::Connected))
                    .into_any_element(),
            ),
            (
                Icon::Jobs,
                "nightly backup",
                "rsync -a ~/work /Volumes/backup",
                StatusDot::new(Status::Warning)
                    .label(cx.tr(Text::WithFailures))
                    .into_any_element(),
            ),
            (
                Icon::Alias,
                "gs",
                "git status -sb",
                div()
                    .children(SettingsCenter::shortcut_label(cx, "app.settings").map(Kbd::new))
                    .into_any_element(),
            ),
        ];
        let surface = theme.surface[0].hsla();
        let border = theme.border.subtle.hsla();
        row()
            .items_start()
            .gap(px(spacing::S16))
            .child(
                div()
                    .w(px(320.0))
                    .flex()
                    .flex_col()
                    .rounded(px(radius::MENU))
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(
                        TabStrip::new("gallery-tabs", tabs, self.tab).on_select(cx.listener(
                            |this, index, _, cx| {
                                this.tab = *index;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        div()
                            .py(px(spacing::S6))
                            .children(rows.into_iter().enumerate().map(
                                |(index, (icon, title, subtitle, trailing))| {
                                    ListRow::new(("gallery-row", index), title)
                                        .subtitle(subtitle)
                                        .icon(icon)
                                        .trailing(trailing)
                                        .selected(index == self.selected_row)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.selected_row = index;
                                            cx.notify();
                                        }))
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .w(px(320.0))
                    .h(px(260.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::MENU))
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(
                        EmptyState::new(
                            Icon::Jobs,
                            cx.tr(Text::JobsEmptyTitle),
                            cx.tr(Text::JobsEmptyBody),
                        )
                        .action(
                            Button::new("gallery-empty-action", cx.tr(Text::NewJob))
                                .icon(Icon::Plus)
                                .size(ButtonSize::Small),
                        ),
                    ),
            )
            .child(
                div()
                    .w(px(420.0))
                    .h(px(300.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::MENU))
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(
                        EmptyState::new(
                            Icon::Terminal,
                            cx.tr(Text::PaneWelcomeTitle),
                            cx.tr(Text::PaneWelcomeBody),
                        )
                        .logo(),
                    ),
            )
    }

    /// Renders the menu, dialog, tooltip and toast triggers.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The overlay and feedback samples.
    fn render_overlays(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .flex_col()
            .gap(px(spacing::S12))
            .child(
                row()
                    .gap(px(spacing::S8))
                    .child(
                        Button::new("show-menu", cx.tr(Text::ShowMenu))
                            .icon(Icon::ChevronDown)
                            .on_click(cx.listener(|this, event: &gpui::ClickEvent, _, cx| {
                                this.menu_at = Some(event.position());
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("show-modal", cx.tr(Text::ShowModal)).on_click(
                            cx.listener(|this, _, window, cx| this.open_modal(window, cx)),
                        ),
                    )
                    .child(
                        div()
                            .text_size(px(font_size::SM))
                            .text_color(theme.text.tertiary.hsla())
                            .child(cx.tr(Text::TooltipHint)),
                    ),
            )
            .child(
                row()
                    .gap(px(spacing::S8))
                    .child(
                        Button::new("toast-info", cx.tr(Text::ShowToast))
                            .icon(Icon::Info)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toast(ToastKind::Info, cx)),
                            ),
                    )
                    .child(
                        Button::new("toast-success", cx.tr(Text::ToastSaved))
                            .icon(Icon::Success)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toast(ToastKind::Success, cx)),
                            ),
                    )
                    .child(
                        Button::new("toast-error", cx.tr(Text::ToastFailed))
                            .icon(Icon::Error)
                            .variant(ButtonVariant::Danger)
                            .on_click(
                                cx.listener(|this, _, _, cx| this.toast(ToastKind::Error, cx)),
                            ),
                    )
                    .child(
                        Button::new("toast-action", cx.tr(Text::OpenRun))
                            .icon(Icon::Jobs)
                            .variant(ButtonVariant::Secondary)
                            .on_click(cx.listener(|this, _, _, cx| this.action_toast(cx))),
                    ),
            )
            .child(
                row()
                    .gap(px(spacing::S16))
                    .child(StatusDot::new(Status::Running).label(cx.tr(Text::Running)))
                    .child(StatusDot::new(Status::Stopped).label(cx.tr(Text::Stopped)))
                    .child(StatusDot::new(Status::Failed).label(cx.tr(Text::Failed)))
                    .child(StatusDot::new(Status::Connected).label(cx.tr(Text::Connected))),
            )
    }

    /// Renders the section list, setting rows and banner used by the Settings window.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The settings samples.
    fn render_settings(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let sections = [
            (Icon::Gear, Text::SectionGeneral),
            (Icon::Appearance, Text::Appearance),
            (Icon::Update, Text::UpdatesSection),
            (Icon::Folder, Text::SectionData),
        ];
        let nav = div()
            .flex()
            .flex_col()
            .gap(px(spacing::S2))
            .w(px(188.0))
            .p(px(spacing::S8))
            .rounded(px(radius::MENU))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.subtle.hsla())
            .children(
                sections
                    .into_iter()
                    .enumerate()
                    .map(|(index, (icon, label))| {
                        NavRow::new(("gallery-nav", index), icon, cx.tr(label))
                            .selected(self.nav == index)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.nav = index;
                                cx.notify();
                            }))
                    }),
            );
        let rows = div()
            .flex()
            .flex_col()
            .w(px(460.0))
            .gap(px(spacing::S8))
            .child(
                Banner::new(
                    "gallery-banner",
                    BannerTone::Error,
                    cx.tr(Text::SettingsProblemsTitle),
                )
                .line(file_problem(
                    PLATFORM,
                    cx.language(),
                    &FileProblem {
                        file: ConfigFile::Settings,
                        line: Some(4),
                        issue: FileIssue::Setting(SettingProblem {
                            key: SettingKey::FontSize,
                            issue: SettingIssue::OutOfRange {
                                min: FONT_SIZE_MIN.into(),
                                max: FONT_SIZE_MAX.into(),
                            },
                        }),
                    },
                ))
                .action(
                    Button::new("gallery-banner-reveal", cx.tr(Text::RevealFile))
                        .size(ButtonSize::Small),
                )
                .action(
                    Button::new("gallery-banner-read", cx.tr(Text::ReadAgain))
                        .size(ButtonSize::Small),
                ),
            )
            .child(
                SettingRow::new(cx.tr(Text::ClickSound))
                    .description(cx.tr(Text::ClickSoundDescription))
                    .control(
                        Switch::new("gallery-setting-switch", self.compact).on_toggle(cx.listener(
                            |this, on: &bool, _, cx| {
                                this.compact = *on;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                SettingRow::new(cx.tr(Text::FontSizeLabel))
                    .when_some(SettingsCenter::font_size_shortcuts(cx), |row, text| {
                        row.description(text)
                    })
                    .control(
                        Slider::new(
                            "gallery-slider",
                            self.slider,
                            Range {
                                min: FONT_SIZE_MIN,
                                max: FONT_SIZE_MAX,
                                step: 1.0,
                            },
                        )
                        .label(cx.tr(Text::FontSizeLabel))
                        .shown(format!("{:.0} pt", self.slider))
                        .on_change(cx.listener(
                            |this, value: &f32, _, cx| {
                                this.slider = *value;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                SettingRow::new(cx.tr(Text::UpdateVersionLabel))
                    .description(format::update_downloading(cx.language(), 84, 200))
                    .control(
                        div()
                            .flex()
                            .gap(px(spacing::S6))
                            .child(
                                Button::new("gallery-update-now", cx.tr(Text::UpdateNow))
                                    .size(ButtonSize::Small)
                                    .variant(ButtonVariant::Primary)
                                    .icon(Icon::Update),
                            )
                            .child(
                                Button::new(
                                    "gallery-update-progress",
                                    format::update_downloading(cx.language(), 84, 200),
                                )
                                .size(ButtonSize::Small),
                            )
                            .child(
                                Button::new("gallery-update-restart", cx.tr(Text::RestartToUpdate))
                                    .size(ButtonSize::Small)
                                    .variant(ButtonVariant::Primary)
                                    .icon(Icon::Update),
                            ),
                    ),
            )
            .child(
                SettingRow::new(cx.tr(Text::SessionDaysLabel))
                    .description(cx.tr(Text::SessionDaysDescription))
                    .control(self.days.clone()),
            )
            .child(
                SettingRow::new(cx.tr(Text::Hue)).control(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(spacing::S8))
                        .child(ColorSwatch::new(
                            "gallery-swatch",
                            gpui::hsla(self.hue / 360.0, 0.6, 0.5, 1.0),
                            cx.tr(Text::Hue),
                        ))
                        .child(
                            Slider::new(
                                "gallery-hue",
                                self.hue,
                                Range {
                                    min: 0.0,
                                    max: 360.0,
                                    step: 1.0,
                                },
                            )
                            .label(cx.tr(Text::Hue))
                            .shown(format!("{:.0}°", self.hue))
                            .gradient(
                                [0.0, 60.0, 120.0, 180.0, 240.0, 300.0, 360.0]
                                    .iter()
                                    .map(|hue| gpui::hsla(hue / 360.0, 1.0, 0.5, 1.0))
                                    .collect(),
                            )
                            .on_change(cx.listener(
                                |this, value: &f32, _, cx| {
                                    this.hue = *value;
                                    cx.notify();
                                },
                            )),
                        ),
                ),
            )
            .child(
                SettingRow::new(cx.tr(Text::SettingsFolder))
                    .description(cx.tr(Text::SettingsFolderDescription))
                    .control(
                        Button::new("gallery-setting-button", cx.tr(Text::RevealInFinder))
                            .size(ButtonSize::Small)
                            .icon(Icon::Folder),
                    ),
            );
        row()
            .items_start()
            .gap(px(spacing::S16))
            .child(nav)
            .child(rows)
    }

    /// Renders the resizable split and the scrollbar demo.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The layout samples.
    fn render_layout(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let surface = theme.surface[0].hsla();
        let border = theme.border.subtle.hsla();
        let hint = cx.tr(Text::ScrollHint);
        let lines = div().flex().flex_col().children((1..=40).map(|line| {
            div()
                .h(px(24.0))
                .px(px(spacing::S12))
                .flex()
                .items_center()
                .text_size(px(font_size::BASE))
                .text_color(theme.text.secondary.hsla())
                .child(div().truncate().child(format!("{line:02}  {hint}")))
        }));
        row()
            .items_start()
            .gap(px(spacing::S16))
            .child(
                div()
                    .id("gallery-split")
                    .w(px(520.0))
                    .h(px(180.0))
                    .flex()
                    .rounded(px(radius::MENU))
                    .overflow_hidden()
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .on_drag_move(cx.listener(Self::on_split))
                    .child(
                        div()
                            .w(self.split_width)
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.text.tertiary.hsla())
                            .child(format!("{:.0} px", f32::from(self.split_width))),
                    )
                    .child(ResizeHandle::new(SPLIT_DRAG, Axis::Horizontal))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .bg(theme.background.hsla())
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_color(theme.text.tertiary.hsla())
                            .child(cx.tr(Text::Layout)),
                    ),
            )
            .child(
                div()
                    .w(px(280.0))
                    .h(px(180.0))
                    .rounded(px(radius::MENU))
                    .overflow_hidden()
                    .bg(surface)
                    .border_1()
                    .border_color(border)
                    .child(ScrollArea::new(
                        "gallery-lines",
                        self.list_scroll.clone(),
                        lines,
                    )),
            )
            .child(
                div().w(px(280.0)).child(
                    Card::new()
                        .child(
                            div()
                                .text_size(px(font_size::SM))
                                .text_color(theme.text.secondary.hsla())
                                .child(format::step_title(cx.language(), 1)),
                        )
                        .child(
                            div()
                                .font_family(terminal_font::FAMILY)
                                .text_size(px(font_size::SM))
                                .child("npm run build"),
                        )
                        .child(Segmented::new(
                            "gallery-policy",
                            vec![
                                cx.tr(Text::PolicyStop).into(),
                                cx.tr(Text::PolicyContinue).into(),
                                cx.tr(Text::PolicyRetry).into(),
                            ],
                            2,
                        )),
                ),
            )
    }
}

/// Creates a horizontal flex row with centered items.
///
/// # Returns
/// The row.
fn row() -> Div {
    div().flex().items_center()
}

/// Renders one color token swatch with its name and composited hex value.
///
/// # Arguments
/// * `name` - The token name.
/// * `color` - The token color, possibly translucent.
/// * `background` - The background translucent colors are composited over.
/// * `theme` - The active theme.
///
/// # Returns
/// The swatch.
fn swatch(name: SharedString, color: Rgba, background: Rgba, theme: &Theme) -> impl IntoElement {
    let shown = color.over(background);
    div()
        .w(px(76.0))
        .flex()
        .flex_col()
        .gap(px(spacing::S4))
        .child(
            div()
                .h(px(32.0))
                .rounded(px(radius::CONTROL))
                .bg(shown.hsla())
                .border_1()
                .border_color(theme.border.normal.hsla()),
        )
        .child(
            div()
                .text_size(px(font_size::XS))
                .text_color(theme.text.secondary.hsla())
                .truncate()
                .child(name),
        )
        .child(
            div()
                .text_size(px(font_size::XS))
                .text_color(theme.text.tertiary.hsla())
                .child(shown.to_hex()),
        )
}

/// Wraps a gallery section with its title.
///
/// # Arguments
/// * `title` - The localized section title.
/// * `theme` - The active theme.
/// * `content` - The section body.
///
/// # Returns
/// The section.
fn section(title: &'static str, theme: &Theme, content: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(spacing::S12))
        .child(
            div()
                .text_size(px(font_size::SM))
                .font_weight(FontWeight(font_weight::SEMIBOLD))
                .text_color(theme.text.tertiary.hsla())
                .child(title.to_uppercase()),
        )
        .child(content)
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let body = div()
            .flex()
            .flex_col()
            .gap(px(spacing::S32))
            .p(px(spacing::S24))
            .child(section(
                cx.tr(Text::Colors),
                &theme,
                Self::render_colors(&theme),
            ))
            .child(section(
                cx.tr(Text::Typography),
                &theme,
                self.render_typography(cx),
            ))
            .child(section(
                cx.tr(Text::Buttons),
                &theme,
                self.render_buttons(cx),
            ))
            .child(section(cx.tr(Text::Inputs), &theme, self.render_inputs(cx)))
            .child(section(cx.tr(Text::Lists), &theme, self.render_lists(cx)))
            .child(section(
                cx.tr(Text::SettingsWindowTitle),
                &theme,
                self.render_settings(cx),
            ))
            .child(section(
                cx.tr(Text::Overlays),
                &theme,
                self.render_overlays(cx),
            ))
            .child(section(cx.tr(Text::Layout), &theme, self.render_layout(cx)));
        let menu = self.menu_at.map(|position| {
            let dismiss = cx.listener(|this, _: &(), _, cx| {
                this.menu_at = None;
                cx.notify();
            });
            let toast = cx.entity().downgrade();
            PopoverMenu::new(
                "gallery-menu",
                vec![
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::Rename), |_, _| {})
                            .icon(Icon::Pencil)
                            .shortcut(SettingsCenter::shortcut_label(cx, "session.new")),
                    ),
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::Duplicate), move |_, cx| {
                            toast
                                .update(cx, |this, cx| this.toast(ToastKind::Success, cx))
                                .ok();
                        })
                        .icon(Icon::Copy)
                        .shortcut(SettingsCenter::shortcut_label(cx, "pane.split_right")),
                    ),
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::Disabled), |_, _| {})
                            .icon(Icon::Stop)
                            .disabled(true),
                    ),
                    MenuEntry::Separator,
                    MenuEntry::Action(
                        MenuAction::new(cx.tr(Text::Delete), |_, _| {})
                            .icon(Icon::Trash)
                            .danger(),
                    ),
                ],
                move |window, cx| dismiss(&(), window, cx),
            )
            .label(cx.tr(Text::SessionOptions))
            .at(position)
        });
        let modal = self.modal_open.then(|| {
            let theme = cx.theme().clone();
            let sample = div()
                .p(px(spacing::S8))
                .rounded(px(radius::CONTROL))
                .bg(theme.surface[1].hsla())
                .border_1()
                .border_color(theme.border.subtle.hsla())
                .font_family(terminal_font::FAMILY)
                .text_size(px(font_size::XS))
                .text_color(theme.text.primary.hsla())
                .child(match cx.platform() {
                    Platform::MacOs => "rm -rf ~/Library/Caches/example",
                    Platform::Windows => "rm -rf ~/AppData/Local/example",
                });
            let close = cx.listener(|this, _: &(), window, cx| this.close_modal(window, cx));
            let cancel = cx.listener(|this, _, window, cx| this.close_modal(window, cx));
            let confirm = cx.listener(|this, _, window, cx| {
                this.close_modal(window, cx);
                this.toast(ToastKind::Success, cx);
            });
            Modal::new(
                "gallery-modal",
                cx.tr(Text::ModalTitle),
                cx.tr(Text::ModalBody),
                move |window, cx| close(&(), window, cx),
            )
            .focus(self.modal_focus.clone())
            .content(sample)
            .action(Button::new("modal-cancel", cx.tr(Text::Cancel)).on_click(cancel))
            .action(
                Button::new("modal-confirm", cx.tr(Text::Delete))
                    .variant(ButtonVariant::Danger)
                    .icon(Icon::Trash)
                    .on_click(confirm),
            )
        });
        div()
            .id("gallery")
            .key_context("Gallery")
            .track_focus(&self.focus)
            .on_action(|_: &CloseWindow, window, _| window.remove_window())
            .on_action(|_: &Minimize, window, _| window.minimize_window())
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.background.hsla())
            .text_color(theme.text.primary.hsla())
            .text_size(px(font_size::BASE))
            .child(self.render_header(window, cx))
            .child(div().flex_1().min_h_0().child(ScrollArea::new(
                "gallery-page",
                self.page_scroll.clone(),
                body,
            )))
            .children(menu)
            .children(modal)
            .child(self.toasts.clone())
            .child(CaptionButtons)
    }
}
