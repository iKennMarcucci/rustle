mod actions;
mod aliases;
mod chrome;
mod fonts;
mod gallery;
mod jobs;
mod keymap;
mod limits;
mod purge;
mod recorder;
mod remote;
mod settings;
mod settings_window;
mod terminal;
mod update;
mod version;
mod workspace;

use gpui::{
    App, AppContext, Bounds, DisplayId, TitlebarOptions, WindowBounds, WindowOptions, point,
    prelude::*, px, size,
};
use gpui_platform::application;
use rustle_core::config::{DisplayArea, Frame, WindowState};
use rustle_core::ports::{SystemPreferences, UiSoundPlayer};
use rustle_core::settings::Settings;
use rustle_core::sound::click_wav;
use rustle_core::theme::ThemeBase;
use rustle_macos::{
    KEYCHAIN_VARIABLE, MacClickPlayer, MacKeychain, MacSystemPreferences, SecretWorker,
    run_askpass_helper, socket_roots, sweep_stale,
};
use rustle_pty::home_dir;
use rustle_ui::state::{UiConfig, appearance_of};

use crate::jobs::center::JobCenter;
use crate::recorder::Recorder;
use crate::remote::center::Keychain;
use crate::settings::SettingsCenter;
use crate::terminal::state_root;
use crate::workspace::Workspace;

pub const NO_ACTIVATE_VARIABLE: &str = "RUSTLE_NO_ACTIVATE";
pub const DISPLAY_VARIABLE: &str = "RUSTLE_DISPLAY";
pub const SSH_CONFIG_VARIABLE: &str = "RUSTLE_SSH_CONFIG";
pub const HOOK_VARIABLES: [&str; 5] = [
    NO_ACTIVATE_VARIABLE,
    DISPLAY_VARIABLE,
    KEYCHAIN_VARIABLE,
    SSH_CONFIG_VARIABLE,
    update::FEED_VARIABLE,
];

/// Builds the options of the main window.
///
/// # Arguments
/// * `cx` - Application context used to find the displays.
/// * `focus` - Whether the window becomes key when shown.
/// * `saved` - The frame and display saved by the last run.
///
/// # Returns
/// Window options at the saved frame when it still fits, else centered at the default size.
fn main_window_options(cx: &App, focus: bool, saved: &WindowState) -> WindowOptions {
    let forced = chosen_display(cx);
    let (display, bounds) = match restored_frame(cx, saved, forced) {
        Some((display, frame)) => (
            Some(display),
            Bounds::new(
                point(px(frame.x), px(frame.y)),
                size(px(frame.width), px(frame.height)),
            ),
        ),
        None => (
            forced,
            Bounds::centered(forced, size(px(1100.0), px(720.0)), cx),
        ),
    };
    WindowOptions {
        focus,
        display_id: display,
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Rustle".into()),
            appears_transparent: true,
            traffic_light_position: Some(chrome::traffic_light_position()),
        }),
        window_min_size: Some(size(px(560.0), px(360.0))),
        inactive_frame_interval: None,
        ..Default::default()
    }
}

/// Finds where the saved frame reopens among the connected displays.
///
/// # Arguments
/// * `cx` - Application context.
/// * `saved` - The frame and display saved by the last run.
/// * `forced` - The display live tests ask for.
///
/// # Returns
/// The display and the frame in its coordinates, or `None` to center the window.
fn restored_frame(
    cx: &App,
    saved: &WindowState,
    forced: Option<DisplayId>,
) -> Option<(DisplayId, Frame)> {
    let displays: Vec<(DisplayId, DisplayArea)> = cx
        .displays()
        .iter()
        .filter_map(|display| {
            let size = display.bounds().size;
            let area = DisplayArea {
                id: display.uuid().ok()?.to_string(),
                frame: Frame {
                    x: 0.0,
                    y: 0.0,
                    width: size.width.as_f32(),
                    height: size.height.as_f32(),
                },
            };
            Some((display.id(), area))
        })
        .collect();
    let forced = forced.and_then(|forced| {
        displays
            .iter()
            .find(|(id, _)| *id == forced)
            .map(|(_, area)| area.id.clone())
    });
    let areas: Vec<DisplayArea> = displays.iter().map(|(_, area)| area.clone()).collect();
    let (uuid, frame) = saved.restore(&areas, forced.as_deref())?;
    displays
        .iter()
        .find(|(_, area)| area.id == uuid)
        .map(|(id, _)| (*id, frame))
}

/// Builds the UI configuration from the settings and the macOS adapters.
///
/// # Arguments
/// * `settings` - The settings read at launch.
/// * `themes` - The dark and light themes chosen.
///
/// # Returns
/// The appearance, themes, language and click sound chosen, with the synthesized click loaded.
fn ui_config(settings: &Settings, [dark, light]: [ThemeBase; 2]) -> UiConfig {
    let player =
        MacClickPlayer::new(&click_wav()).map(|player| Box::new(player) as Box<dyn UiSoundPlayer>);
    UiConfig {
        theme_mode: settings.appearance.mode,
        dark_theme: dark,
        light_theme: light,
        language_preference: settings.general.language,
        click_muted: !settings.general.click_sound,
        preferences: Box::new(MacSystemPreferences),
        player,
    }
}

/// Finds the display live tests ask for with `RUSTLE_DISPLAY=<index>`, counted from 0 in the system's order.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The display, or `None` for the primary one.
fn chosen_display(cx: &App) -> Option<DisplayId> {
    let index: usize = std::env::var(DISPLAY_VARIABLE).ok()?.trim().parse().ok()?;
    cx.displays().get(index).map(|display| display.id())
}

/// Tells whether Rustle must start behind the other apps, as live tests ask with `RUSTLE_NO_ACTIVATE=1`.
///
/// # Returns
/// True when the variable is `1`.
fn starts_in_background() -> bool {
    std::env::var_os(NO_ACTIVATE_VARIABLE).is_some_and(|value| value == "1")
}

/// Starts the application and opens the main window.
fn main() {
    if let Some(code) = run_askpass_helper() {
        std::process::exit(code);
    }
    if std::env::args().skip(1).any(|arg| arg == purge::FLAG) {
        std::process::exit(purge::run_cli());
    }
    if std::env::args().nth(1).as_deref() == Some(jobs::environment::PRINT_ENV_FLAG) {
        std::process::exit(jobs::environment::print_env());
    }
    application().run(|cx: &mut App| {
        cx.set_reduce_motion(MacSystemPreferences.reduce_motion());
        let appearance = appearance_of(cx.window_appearance());
        let center = SettingsCenter::load(&home_dir());
        let settings = center.settings().clone();
        let retention = limits::session_retention(&center.limits());
        let saved = center.window_state().clone();
        let themes = center.chosen_themes().map(|(theme, _)| theme);
        cx.set_global(center);
        rustle_ui::init(cx, ui_config(&settings, themes), appearance);
        fonts::register(cx).ok();
        terminal::init(cx, &settings);
        aliases::init(cx);
        actions::register(cx);
        keymap::rebind(cx);
        let (recorder, opened) =
            Recorder::start(state_root(), limits::redactor(&settings), retention);
        cx.set_global(recorder);
        if let Ok(worker) = SecretWorker::start(Box::new(MacKeychain::from_env())) {
            Keychain::install(cx, worker);
        }
        cx.background_executor()
            .spawn(async { sweep_stale(&socket_roots()) })
            .detach();
        update::UpdateCenter::start(cx);
        cx.on_app_quit(|cx| {
            JobCenter::note_quit(cx);
            let flushed = cx.global::<Recorder>().query(|_| ());
            let settled = update::UpdateCenter::on_quit(cx);
            async move {
                flushed.await.ok();
                if let Some(settled) = settled {
                    settled.await;
                }
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let background = starts_in_background();
        cx.open_window(
            main_window_options(cx, !background, &saved),
            |window, cx| cx.new(|cx| Workspace::new(window, cx, opened)),
        )
        .detach_and_log_err(cx);
        if !background {
            cx.activate(true);
        }
    });
}
