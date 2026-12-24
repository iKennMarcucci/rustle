use gpui::{
    AnyElement, App, Context, Entity, Focusable, FontWeight, Hsla, IntoElement, KeyDownEvent,
    ParentElement, Role, Styled, Subscription, Window, anchored, deferred, div, hsla, prelude::*,
    px,
};
use rustle_core::color::Rgba;
use rustle_core::config::StoreError;
use rustle_core::config_text::{ansi_name, store_error, theme_problem};
use rustle_core::i18n::Text;
use rustle_core::metrics::{font_size, font_weight, radius, spacing};
use rustle_core::theme::{Appearance, ThemeBase, ThemeProblem};
use rustle_ui::button::{Button, ButtonSize, ButtonVariant};
use rustle_ui::icon::Icon;
use rustle_ui::input::{InputEvent, TextInput};
use rustle_ui::layout::{Banner, BannerTone, SettingRow};
use rustle_ui::list::Segmented;
use rustle_ui::slider::{Range, Slider};
use rustle_ui::state::{ToHsla, UiExt, set_theme_preview};
use rustle_ui::swatch::ColorSwatch;

use super::SettingsView;
use crate::settings::SettingsCenter;

const HEX_WIDTH: f32 = 96.0;
const NAME_WIDTH: f32 = 220.0;
const PICKER_WIDTH: f32 = 272.0;
const PREVIEW_HEIGHT: f32 = 32.0;
const SMALL_SWATCH: f32 = 22.0;
const HEX_PLACEHOLDER: &str = "#RRGGBB";
const HUE_RANGE: Range = Range {
    min: 0.0,
    max: 360.0,
    step: 1.0,
};
const PERCENT_RANGE: Range = Range {
    min: 0.0,
    max: 100.0,
    step: 1.0,
};
const HUE_STOPS: [f32; 7] = [0.0, 60.0, 120.0, 180.0, 240.0, 300.0, 360.0];
const MAIN_SLOTS: [Slot; 3] = [Slot::Background, Slot::Foreground, Slot::Accent];
const STATUS_SLOTS: [Slot; 4] = [Slot::Success, Slot::Warn, Slot::Error, Slot::Info];
const ANSI_ROW: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Background,
    Foreground,
    Accent,
    Ansi(usize),
    Success,
    Warn,
    Error,
    Info,
}

impl Slot {
    /// Reads this slot's color from a theme.
    ///
    /// # Arguments
    /// * `base` - The theme.
    ///
    /// # Returns
    /// The color.
    pub fn get(self, base: &ThemeBase) -> Rgba {
        match self {
            Slot::Background => base.background,
            Slot::Foreground => base.foreground,
            Slot::Accent => base.accent,
            Slot::Ansi(index) => base.ansi[index],
            Slot::Success => base.status.success,
            Slot::Warn => base.status.warn,
            Slot::Error => base.status.error,
            Slot::Info => base.status.info,
        }
    }

    /// Writes this slot's color into a theme.
    ///
    /// # Arguments
    /// * `base` - The theme.
    /// * `color` - The new color.
    pub fn set(self, base: &mut ThemeBase, color: Rgba) {
        match self {
            Slot::Background => base.background = color,
            Slot::Foreground => base.foreground = color,
            Slot::Accent => base.accent = color,
            Slot::Ansi(index) => base.ansi[index] = color,
            Slot::Success => base.status.success = color,
            Slot::Warn => base.status.warn = color,
            Slot::Error => base.status.error = color,
            Slot::Info => base.status.info = color,
        }
    }

    /// Numbers the slot for element ids.
    ///
    /// # Returns
    /// A number no other slot has.
    pub fn number(self) -> usize {
        match self {
            Slot::Background => 0,
            Slot::Foreground => 1,
            Slot::Accent => 2,
            Slot::Ansi(index) => 3 + index,
            Slot::Success => 19,
            Slot::Warn => 20,
            Slot::Error => 21,
            Slot::Info => 22,
        }
    }

    /// Names the slot in the display language.
    ///
    /// # Arguments
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The name, such as "Background" or "Bright Red".
    fn label(self, cx: &App) -> String {
        let key = match self {
            Slot::Ansi(index) => return ansi_name(cx.language(), index),
            Slot::Background => Text::ThemeBackground,
            Slot::Foreground => Text::ThemeForeground,
            Slot::Accent => Text::ThemeAccent,
            Slot::Success => Text::StatusSuccess,
            Slot::Warn => Text::StatusWarning,
            Slot::Error => Text::StatusError,
            Slot::Info => Text::StatusInfo,
        };
        cx.tr(key).into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsl {
    pub hue: f32,
    pub saturation: f32,
    pub lightness: f32,
}

impl Hsl {
    /// Reads a color as whole degrees and percentages, as the sliders step.
    ///
    /// # Arguments
    /// * `color` - The color.
    ///
    /// # Returns
    /// Hue 0–360, saturation and lightness 0–100.
    pub fn of(color: Rgba) -> Self {
        let (hue, saturation, lightness) = color.to_hsl();
        Self {
            hue: hue.round() % 360.0,
            saturation: (saturation * 100.0).round(),
            lightness: (lightness * 100.0).round(),
        }
    }

    /// Turns the values back into an opaque color a hex code can hold exactly.
    ///
    /// # Returns
    /// The color.
    pub fn color(self) -> Rgba {
        let color = Rgba::from_hsl(self.hue, self.saturation / 100.0, self.lightness / 100.0);
        Rgba::parse(&color.to_hex()).unwrap_or(color)
    }
}

/// Makes a GPUI color from degrees and percentages, for slider tracks.
///
/// # Arguments
/// * `hue` - Degrees.
/// * `saturation` - Percent.
/// * `lightness` - Percent.
///
/// # Returns
/// The color.
fn track_color(hue: f32, saturation: f32, lightness: f32) -> Hsla {
    hsla(hue / 360.0, saturation / 100.0, lightness / 100.0, 1.0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Field,
    Sliders,
    PickerHex,
}

pub struct ColorPicker {
    slot: Slot,
    hsl: Hsl,
    hex: Entity<TextInput>,
    _subscription: Subscription,
}

pub struct ThemeEditor {
    slug: Option<String>,
    previous: Option<ThemeBase>,
    draft: ThemeBase,
    name: Entity<TextInput>,
    hexes: Vec<Entity<TextInput>>,
    picker: Option<ColorPicker>,
    notes: Vec<String>,
    advanced: bool,
    saving: bool,
    error: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ThemeEditor {
    /// Tells which theme file the editor writes.
    ///
    /// # Returns
    /// The file stem, or `None` for a theme not saved yet.
    pub fn slug(&self) -> Option<&str> {
        self.slug.as_deref()
    }
}

/// Makes a monospaced field holding the hex color of a slot.
///
/// # Arguments
/// * `slot` - The slot, which names the field.
/// * `color` - The color shown.
/// * `cx` - The view's context.
///
/// # Returns
/// The field.
fn hex_field(slot: Slot, color: Rgba, cx: &mut Context<SettingsView>) -> Entity<TextInput> {
    let field = cx.new(|cx| TextInput::new(HEX_PLACEHOLDER, cx).mono());
    let name = slot.label(cx);
    field.update(cx, |field, cx| {
        field.set_name(name, cx);
        field.set_text(&color.to_hex(), cx);
    });
    field
}

/// Reads a hex field and marks it when it does not hold a color.
///
/// # Arguments
/// * `field` - The field.
/// * `text` - Its text.
/// * `cx` - The view's context.
///
/// # Returns
/// The color typed, if any.
fn read_hex(field: &Entity<TextInput>, text: &str, cx: &mut Context<SettingsView>) -> Option<Rgba> {
    let color = Rgba::parse(text.trim());
    field.update(cx, |field, cx| field.set_invalid(color.is_none(), cx));
    color
}

/// Renders a short message under a form row.
///
/// # Arguments
/// * `text` - The message.
/// * `color` - Its color.
///
/// # Returns
/// The line.
fn problem_line(text: String, color: Rgba) -> AnyElement {
    div()
        .pb(px(spacing::S8))
        .text_size(px(font_size::SM))
        .text_color(color.hsla())
        .child(text)
        .into_any_element()
}

impl SettingsView {
    /// Opens the theme editor on a draft and shows it on the whole app.
    ///
    /// # Arguments
    /// * `slug` - The file the draft replaces, or `None` for a new theme.
    /// * `previous` - The theme before the edit, or `None` for a new theme.
    /// * `draft` - The theme being edited.
    /// * `notes` - What an import changed, shown above the form.
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    pub(super) fn open_editor(
        &mut self,
        slug: Option<String>,
        previous: Option<ThemeBase>,
        draft: ThemeBase,
        notes: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let placeholder = cx.tr(Text::Name);
        let name = cx.new(|cx| TextInput::new(placeholder, cx));
        name.update(cx, |field, cx| field.set_text(&draft.name, cx));
        let mut subscriptions = vec![cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            let InputEvent::Changed(text) = event;
            if let Some(editor) = this.editor.as_mut()
                && editor.draft.name != *text
            {
                editor.draft.name = text.clone();
                this.preview_draft(cx);
            }
        })];
        let hexes: Vec<Entity<TextInput>> = MAIN_SLOTS
            .iter()
            .map(|slot| hex_field(*slot, slot.get(&draft), cx))
            .collect();
        for (slot, field) in MAIN_SLOTS.into_iter().zip(&hexes) {
            subscriptions.push(
                cx.subscribe(field, move |this, field, event: &InputEvent, cx| {
                    let InputEvent::Changed(text) = event;
                    if let Some(color) = read_hex(&field, text, cx) {
                        this.set_color(slot, color, Source::Field, cx);
                    }
                }),
            );
        }
        name.read(cx).focus_handle(cx).focus(window, cx);
        self.theme_menu = None;
        self.editor = Some(ThemeEditor {
            slug,
            previous,
            draft,
            name,
            hexes,
            picker: None,
            notes,
            advanced: false,
            saving: false,
            error: None,
            _subscriptions: subscriptions,
        });
        self.preview_draft(cx);
    }

    /// Shows the draft on the whole app.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn preview_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_ref() {
            set_theme_preview(cx, Some(editor.draft.clone()));
        }
        cx.notify();
    }

    /// Closes the editor without saving and shows the chosen themes again.
    ///
    /// # Arguments
    /// * `window` - The Settings window.
    /// * `cx` - The view's context.
    pub(super) fn cancel_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editor.take().is_some() {
            set_theme_preview(cx, None);
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    /// Changes one color of the draft and keeps the fields and the picker in step.
    ///
    /// # Arguments
    /// * `slot` - The color changed.
    /// * `color` - Its new value.
    /// * `source` - Where the change came from, which is left as typed.
    /// * `cx` - The view's context.
    fn set_color(&mut self, slot: Slot, color: Rgba, source: Source, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_mut() else {
            return;
        };
        if slot.get(&editor.draft) == color {
            return;
        }
        slot.set(&mut editor.draft, color);
        let field = MAIN_SLOTS
            .iter()
            .position(|main| *main == slot)
            .filter(|_| source != Source::Field)
            .map(|index| editor.hexes[index].clone());
        let mut picker_hex = None;
        if let Some(picker) = editor.picker.as_mut().filter(|picker| picker.slot == slot) {
            if source != Source::Sliders {
                picker.hsl = Hsl::of(color);
            }
            if source != Source::PickerHex {
                picker_hex = Some(picker.hex.clone());
            }
        }
        for field in field.into_iter().chain(picker_hex) {
            field.update(cx, |field, cx| {
                field.set_invalid(false, cx);
                field.set_text(&color.to_hex(), cx);
            });
        }
        self.preview_draft(cx);
    }

    /// Opens the color picker for a slot, or closes it when it is already open there.
    ///
    /// # Arguments
    /// * `slot` - The color to edit.
    /// * `cx` - The view's context.
    fn toggle_picker(&mut self, slot: Slot, cx: &mut Context<Self>) {
        let Some(color) = self.editor.as_ref().map(|editor| slot.get(&editor.draft)) else {
            return;
        };
        let open_here = self
            .editor
            .as_ref()
            .and_then(|editor| editor.picker.as_ref())
            .is_some_and(|picker| picker.slot == slot);
        if open_here {
            self.close_picker(cx);
            return;
        }
        let hex = hex_field(slot, color, cx);
        let subscription = cx.subscribe(&hex, move |this, field, event: &InputEvent, cx| {
            let InputEvent::Changed(text) = event;
            if let Some(color) = read_hex(&field, text, cx) {
                this.set_color(slot, color, Source::PickerHex, cx);
            }
        });
        if let Some(editor) = self.editor.as_mut() {
            editor.picker = Some(ColorPicker {
                slot,
                hsl: Hsl::of(color),
                hex,
                _subscription: subscription,
            });
        }
        cx.notify();
    }

    /// Closes the color picker.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn close_picker(&mut self, cx: &mut Context<Self>) {
        if let Some(editor) = self.editor.as_mut()
            && editor.picker.take().is_some()
        {
            cx.notify();
        }
    }

    /// Uses the picker's slider values as the edited color.
    ///
    /// # Arguments
    /// * `change` - Applies one slider's value to the current values.
    /// * `cx` - The view's context.
    fn move_picker(&mut self, change: impl FnOnce(&mut Hsl), cx: &mut Context<Self>) {
        let Some(picker) = self
            .editor
            .as_mut()
            .and_then(|editor| editor.picker.as_mut())
        else {
            return;
        };
        change(&mut picker.hsl);
        let (slot, color) = (picker.slot, picker.hsl.color());
        self.set_color(slot, color, Source::Sliders, cx);
        cx.notify();
    }

    /// Names the themes the draft must not share a name with.
    ///
    /// # Arguments
    /// * `editor` - The editor.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The other user themes' names.
    fn other_names(editor: &ThemeEditor, cx: &App) -> Vec<String> {
        SettingsCenter::stored_themes(cx)
            .iter()
            .filter(|stored| Some(stored.slug.as_str()) != editor.slug())
            .map(|stored| stored.base.name.clone())
            .collect()
    }

    /// Checks the draft's name and contrast.
    ///
    /// # Arguments
    /// * `editor` - The editor.
    /// * `cx` - Application context.
    ///
    /// # Returns
    /// The problems found.
    fn draft_problems(editor: &ThemeEditor, cx: &App) -> Vec<ThemeProblem> {
        let others = Self::other_names(editor, cx);
        let others: Vec<&str> = others.iter().map(String::as_str).collect();
        editor.draft.problems(&others)
    }

    /// Writes the draft to its theme file.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    fn save_editor(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.editor.as_ref() else {
            return;
        };
        let blocked = Self::draft_problems(editor, cx)
            .iter()
            .any(ThemeProblem::blocks_saving);
        if editor.saving || blocked {
            return;
        }
        let slug = editor.slug.clone();
        let previous = editor.previous.clone();
        let mut theme = editor.draft.clone();
        theme.name = theme.name.trim().to_string();
        if let Some(editor) = self.editor.as_mut() {
            editor.saving = true;
            editor.error = None;
        }
        let view = cx.entity().downgrade();
        SettingsCenter::save_theme(cx, slug, previous, theme, move |outcome, cx| {
            view.update(cx, |this, cx| this.editor_saved(outcome, cx))
                .ok();
        });
        cx.notify();
    }

    /// Ends a save: closes the editor, or says why the file could not be written.
    ///
    /// # Arguments
    /// * `outcome` - The file stem written, or the error.
    /// * `cx` - The view's context.
    fn editor_saved(&mut self, outcome: Result<String, StoreError>, cx: &mut Context<Self>) {
        match outcome {
            Ok(_) => {
                self.editor = None;
                set_theme_preview(cx, None);
            }
            Err(error) => {
                let message = store_error(cx.language(), &error);
                if let Some(editor) = self.editor.as_mut() {
                    editor.saving = false;
                    editor.error = Some(message);
                }
            }
        }
        cx.notify();
    }

    /// Renders the theme editor in place of the theme list.
    ///
    /// # Arguments
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The form rows, or nothing while no theme is being edited.
    pub(super) fn render_editor(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(editor) = self.editor.as_ref() else {
            return Vec::new();
        };
        let theme = cx.theme().clone();
        let language = cx.language();
        let problems = Self::draft_problems(editor, cx);
        let blocked = problems.iter().any(ThemeProblem::blocks_saving);
        let name_problem = problems
            .iter()
            .find(|problem| problem.blocks_saving())
            .map(|problem| theme_problem(language, problem));
        let contrast = problems
            .iter()
            .find(|problem| !problem.blocks_saving())
            .map(|problem| theme_problem(language, problem));
        let title = if editor.slug.is_some() {
            Text::EditTheme
        } else {
            Text::NewTheme
        };
        let mut rows = vec![
            div()
                .flex()
                .flex_col()
                .gap(px(spacing::S4))
                .pb(px(spacing::S8))
                .child(
                    div()
                        .text_size(px(font_size::LG))
                        .font_weight(FontWeight(font_weight::SEMIBOLD))
                        .child(cx.tr(title)),
                )
                .child(
                    div()
                        .text_size(px(font_size::SM))
                        .text_color(theme.text.secondary.hsla())
                        .child(cx.tr(Text::ThemePreviewNote)),
                )
                .into_any_element(),
        ];
        if !editor.notes.is_empty() {
            let mut banner = Banner::new(
                "theme-import-notes",
                BannerTone::Info,
                cx.tr(Text::ImportNotesTitle),
            );
            for note in &editor.notes {
                banner = banner.line(note.clone());
            }
            rows.push(banner.into_any_element());
        }
        rows.push(
            SettingRow::new(cx.tr(Text::Name))
                .control(div().w(px(NAME_WIDTH)).child(editor.name.clone()))
                .into_any_element(),
        );
        rows.extend(name_problem.map(|text| problem_line(text, theme.status.error)));
        let appearances = [Appearance::Dark, Appearance::Light];
        let selected = appearances
            .iter()
            .position(|appearance| *appearance == editor.draft.appearance)
            .unwrap_or(0);
        rows.push(
            SettingRow::new(cx.tr(Text::Appearance))
                .control(
                    Segmented::new(
                        "theme-appearance",
                        vec![
                            cx.tr(Text::AppearanceDark).into(),
                            cx.tr(Text::AppearanceLight).into(),
                        ],
                        selected,
                    )
                    .named(cx.tr(Text::Appearance))
                    .on_select(cx.listener(
                        move |this, index: &usize, _, cx| {
                            if let Some(editor) = this.editor.as_mut() {
                                editor.draft.appearance = appearances[*index];
                            }
                            this.preview_draft(cx);
                        },
                    )),
                )
                .into_any_element(),
        );
        for (index, slot) in MAIN_SLOTS.into_iter().enumerate() {
            let control = div()
                .flex()
                .items_center()
                .gap(px(spacing::S8))
                .child(self.swatch(slot, SMALL_SWATCH + 2.0, cx))
                .child(div().w(px(HEX_WIDTH)).child(editor.hexes[index].clone()));
            rows.push(
                SettingRow::new(slot.label(cx))
                    .control(control)
                    .into_any_element(),
            );
            if slot == Slot::Foreground {
                rows.extend(
                    contrast
                        .clone()
                        .map(|text| problem_line(text, theme.status.warn)),
                );
            }
        }
        rows.push(self.swatch_group(
            Text::TerminalColors,
            Text::TerminalColorsDescription,
            (0..16).map(Slot::Ansi).collect(),
            cx,
        ));
        rows.push(
            div()
                .py(px(spacing::S8))
                .child(
                    Button::new("theme-advanced", cx.tr(Text::ShowAdvanced))
                        .size(ButtonSize::Small)
                        .variant(ButtonVariant::Ghost)
                        .icon(if editor.advanced {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(editor) = this.editor.as_mut() {
                                editor.advanced = !editor.advanced;
                            }
                            cx.notify();
                        })),
                )
                .into_any_element(),
        );
        if editor.advanced {
            rows.push(self.swatch_group(
                Text::StatusColors,
                Text::StatusColorsDescription,
                STATUS_SLOTS.to_vec(),
                cx,
            ));
        }
        rows.push(self.render_editor_footer(editor, blocked, cx));
        rows
    }

    /// Renders the save and cancel buttons, with the last save error.
    ///
    /// # Arguments
    /// * `editor` - The editor.
    /// * `blocked` - True while a problem stops saving.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The footer.
    fn render_editor_footer(
        &self,
        editor: &ThemeEditor,
        blocked: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        div()
            .flex()
            .items_center()
            .gap(px(spacing::S8))
            .pt(px(spacing::S16))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(font_size::SM))
                    .text_color(theme.status.error.hsla())
                    .children(editor.error.clone()),
            )
            .child(
                Button::new("theme-cancel", cx.tr(Text::Cancel))
                    .on_click(cx.listener(|this, _, window, cx| this.cancel_editor(window, cx))),
            )
            .child(
                Button::new("theme-save", cx.tr(Text::Save))
                    .variant(ButtonVariant::Primary)
                    .disabled(blocked || editor.saving)
                    .on_click(cx.listener(|this, _, _, cx| this.save_editor(cx))),
            )
            .into_any_element()
    }

    /// Renders a labelled grid of swatches, eight to a row.
    ///
    /// # Arguments
    /// * `label` - The row name.
    /// * `description` - The line under it.
    /// * `slots` - The colors, in order.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The row.
    fn swatch_group(
        &self,
        label: Text,
        description: Text,
        slots: Vec<Slot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let rows: Vec<AnyElement> = slots
            .chunks(ANSI_ROW)
            .map(|chunk| {
                div()
                    .flex()
                    .gap(px(spacing::S4))
                    .children(
                        chunk
                            .iter()
                            .map(|slot| self.swatch(*slot, SMALL_SWATCH, cx)),
                    )
                    .into_any_element()
            })
            .collect();
        SettingRow::new(cx.tr(label))
            .description(cx.tr(description))
            .control(div().flex().flex_col().gap(px(spacing::S4)).children(rows))
            .into_any_element()
    }

    /// Renders one color swatch that opens the picker, with the picker under it when open.
    ///
    /// # Arguments
    /// * `slot` - The color.
    /// * `size` - The swatch's side.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The swatch.
    fn swatch(&self, slot: Slot, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let Some(editor) = self.editor.as_ref() else {
            return div().into_any_element();
        };
        let color = slot.get(&editor.draft);
        let open = editor.picker.as_ref().filter(|picker| picker.slot == slot);
        let label = format!("{}, {}", slot.label(cx), color.to_hex());
        div()
            .child(
                ColorSwatch::new(("theme-swatch", slot.number()), color.hsla(), label)
                    .size(size)
                    .selected(open.is_some())
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_picker(slot, cx))),
            )
            .children(open.map(|picker| self.render_picker(picker, cx)))
            .into_any_element()
    }

    /// Renders the floating color picker.
    ///
    /// # Arguments
    /// * `picker` - The open picker.
    /// * `cx` - The view's context.
    ///
    /// # Returns
    /// The panel with hue, saturation and lightness sliders and a hex field.
    fn render_picker(&self, picker: &ColorPicker, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let Hsl {
            hue,
            saturation,
            lightness,
        } = picker.hsl;
        let label = |text: Text| {
            div()
                .text_size(px(font_size::SM))
                .text_color(theme.text.secondary.hsla())
                .child(cx.tr(text))
        };
        let hue_stops = HUE_STOPS
            .iter()
            .map(|stop| track_color(*stop, 100.0, 50.0))
            .collect();
        let saturation_stops = vec![
            track_color(hue, 0.0, lightness),
            track_color(hue, 100.0, lightness),
        ];
        let lightness_stops = vec![
            track_color(hue, saturation, 0.0),
            track_color(hue, saturation, 50.0),
            track_color(hue, saturation, 100.0),
        ];
        let current = picker.hsl.color();
        let panel = div()
            .id("theme-color-picker")
            .role(Role::Dialog)
            .aria_label(picker.slot.label(cx))
            .occlude()
            .w(px(PICKER_WIDTH))
            .mt(px(spacing::S4))
            .p(px(spacing::S12))
            .flex()
            .flex_col()
            .gap(px(spacing::S8))
            .rounded(px(radius::MENU))
            .bg(theme.surface[1].hsla())
            .border_1()
            .border_color(theme.border.normal.hsla())
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_picker(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close_picker(cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .text_size(px(font_size::MD))
                    .font_weight(FontWeight(font_weight::MEDIUM))
                    .child(picker.slot.label(cx)),
            )
            .child(
                div()
                    .h(px(PREVIEW_HEIGHT))
                    .rounded(px(radius::CONTROL))
                    .bg(current.hsla())
                    .border_1()
                    .border_color(theme.border.strong.hsla()),
            )
            .child(label(Text::Hue))
            .child(
                Slider::new("theme-hue", hue, HUE_RANGE)
                    .label(cx.tr(Text::Hue))
                    .shown(format!("{hue:.0}°"))
                    .gradient(hue_stops)
                    .on_change(cx.listener(|this, value: &f32, _, cx| {
                        this.move_picker(|hsl| hsl.hue = *value, cx)
                    })),
            )
            .child(label(Text::Saturation))
            .child(
                Slider::new("theme-saturation", saturation, PERCENT_RANGE)
                    .label(cx.tr(Text::Saturation))
                    .shown(format!("{saturation:.0} %"))
                    .gradient(saturation_stops)
                    .on_change(cx.listener(|this, value: &f32, _, cx| {
                        this.move_picker(|hsl| hsl.saturation = *value, cx)
                    })),
            )
            .child(label(Text::Lightness))
            .child(
                Slider::new("theme-lightness", lightness, PERCENT_RANGE)
                    .label(cx.tr(Text::Lightness))
                    .shown(format!("{lightness:.0} %"))
                    .gradient(lightness_stops)
                    .on_change(cx.listener(|this, value: &f32, _, cx| {
                        this.move_picker(|hsl| hsl.lightness = *value, cx)
                    })),
            )
            .child(label(Text::HexColor))
            .child(div().w(px(HEX_WIDTH)).child(picker.hex.clone()));
        deferred(
            anchored()
                .snap_to_window_with_margin(px(spacing::S8))
                .child(panel),
        )
        .with_priority(1)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustle_core::theme::dark_base;

    #[test]
    fn every_slot_reads_back_what_it_writes() {
        let slots = MAIN_SLOTS
            .into_iter()
            .chain((0..16).map(Slot::Ansi))
            .chain(STATUS_SLOTS);
        let mut base = dark_base();
        let mut numbers = Vec::new();
        for (index, slot) in slots.enumerate() {
            let color = Rgba::from_hex(0x010203 * (index as u32 + 1));
            slot.set(&mut base, color);
            assert_eq!(slot.get(&base), color, "{slot:?}");
            numbers.push(slot.number());
        }
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), 23);
    }

    #[test]
    fn slider_values_round_trip_close_to_the_color() {
        for hex in [0x268BD2, 0x002B36, 0xFDF6E3, 0x808080, 0xE0574A] {
            let color = Rgba::from_hex(hex);
            let back = Hsl::of(color).color();
            for (a, b) in [(color.r, back.r), (color.g, back.g), (color.b, back.b)] {
                assert!(
                    (a - b).abs() <= 3.0 / 255.0,
                    "{hex:06X} gave {}",
                    back.to_hex()
                );
            }
            assert_eq!(Rgba::parse(&back.to_hex()), Some(back));
        }
    }

    #[test]
    fn whole_values_survive_the_round_trip() {
        let hsl = Hsl {
            hue: 210.0,
            saturation: 60.0,
            lightness: 40.0,
        };
        let again = Hsl::of(hsl.color());
        assert!((again.hue - hsl.hue).abs() <= 1.0);
        assert!((again.saturation - hsl.saturation).abs() <= 1.0);
        assert!((again.lightness - hsl.lightness).abs() <= 1.0);
    }
}
