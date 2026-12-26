#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod actions;
mod aliases;
mod chrome;
mod fonts;
mod gallery;
mod jobs;
mod keymap;
mod limits;
mod logs;
mod menu;
mod platform;
mod purge;
mod recorder;
mod remote;
mod settings;
mod settings_window;
mod shells;
mod terminal;
#[cfg(test)]
#[path = "../../rustle-pty/tests/support/git.rs"]
mod test_git;
mod trace;
mod update;
mod version;
mod workspace;

use std::path::Path;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{
    App, AppContext, Bounds, DisplayId, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions,
    point, px, size,
};
use gpui_platform::application;
use rustle_core::config::{DisplayArea, Frame, WindowState};
use rustle_core::dirs::DATA_ROOT_VARIABLE;
use rustle_core::opening::Opening;
use rustle_core::platform::Platform;
use rustle_core::ports::{SystemPreferences, UiSoundPlayer};
use rustle_core::secret::KEYCHAIN_VARIABLE;
use rustle_core::secret_worker::SecretWorker;
use rustle_core::settings::Settings;
use rustle_core::sound::click_wav;
use rustle_core::theme::ThemeBase;
use rustle_ui::state::{UiConfig, appearance_of};

use crate::jobs::center::JobCenter;
use crate::platform::{AskpassEndpoint, ClickPlayer, PLATFORM, Preferences, SecretVault, app_dirs};
use crate::recorder::Recorder;
use crate::remote::center::Keychain;
use crate::settings::SettingsCenter;
use crate::shells::Shells;
use crate::workspace::Workspace;

pub const NO_ACTIVATE_VARIABLE: &str = "RUSTLE_NO_ACTIVATE";
pub const DISPLAY_VARIABLE: &str = "RUSTLE_DISPLAY";
pub const SSH_CONFIG_VARIABLE: &str = "RUSTLE_SSH_CONFIG";
pub const TEST_SHELL_VARIABLE: &str = "RUSTLE_TEST_SHELL";
pub const HOOK_VARIABLES: [&str; 9] = [
    NO_ACTIVATE_VARIABLE,
    DISPLAY_VARIABLE,
    KEYCHAIN_VARIABLE,
    SSH_CONFIG_VARIABLE,
    TEST_SHELL_VARIABLE,
    update::FEED_VARIABLE,
    DATA_ROOT_VARIABLE,
    trace::START_VARIABLE,
    trace::FRAMES_VARIABLE,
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
    let maximized = saved.window.as_ref().is_some_and(|saved| saved.maximized);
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
        window_bounds: Some(if maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        }),
        titlebar: Some(TitlebarOptions {
            title: Some("Rustle".into()),
            appears_transparent: true,
            traffic_light_position: Some(chrome::traffic_light_position()),
        }),
        window_min_size: Some(size(px(chrome::minimum_width(PLATFORM)), px(360.0))),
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
            let bounds = display.bounds();
            let area = DisplayArea {
                id: display.uuid().ok()?.to_string(),
                frame: Frame {
                    x: bounds.origin.x.as_f32(),
                    y: bounds.origin.y.as_f32(),
                    width: bounds.size.width.as_f32(),
                    height: bounds.size.height.as_f32(),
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

/// Builds the UI configuration from the settings and the system adapters.
///
/// # Arguments
/// * `settings` - The settings read at launch.
/// * `themes` - The dark and light themes chosen.
///
/// # Returns
/// The appearance, themes, language and click sound chosen, with the synthesized click loaded.
fn ui_config(settings: &Settings, [dark, light]: [ThemeBase; 2]) -> UiConfig {
    let player =
        ClickPlayer::new(&click_wav()).map(|player| Box::new(player) as Box<dyn UiSoundPlayer>);
    UiConfig {
        platform: PLATFORM,
        theme_mode: settings.appearance.mode,
        dark_theme: dark,
        light_theme: light,
        language_preference: settings.general.language,
        click_muted: !settings.general.click_sound,
        preferences: Box::new(Preferences),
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

/// Finds the main window.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The window, or `None` before it opens and once it is closed.
fn main_window(cx: &App) -> Option<WindowHandle<Workspace>> {
    cx.windows()
        .into_iter()
        .find_map(|handle| handle.downcast::<Workspace>())
}

/// Tells whether Rustle ends after a window closed.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// True without windows; on Windows, where nothing else could open the main one again, also without that one.
fn is_over(cx: &App) -> bool {
    match PLATFORM {
        Platform::MacOs => cx.windows().is_empty(),
        Platform::Windows => main_window(cx).is_none(),
    }
}

/// Puts the main window in front and opens there what a later copy was started for.
///
/// # Arguments
/// * `cx` - Application context.
/// * `opening` - What to open.
/// * `answer` - Lets that copy end; dropped when Rustle is about to end, so that the copy takes its place.
fn bring_forward(cx: &mut App, opening: Opening, answer: &Sender<()>) {
    let Some(main) = main_window(cx) else {
        return;
    };
    let taken = main.update(cx, |workspace, window, cx| {
        let taken = workspace.open_for_later_copy(opening, window, cx);
        if taken {
            window.activate_window();
        }
        taken
    });
    if taken.unwrap_or(false) {
        answer.send(()).ok();
    }
}

/// Goes home on Windows, which lets nobody rename or delete the folder a program is in.
///
/// # Arguments
/// * `platform` - The system.
/// * `home` - The user's home folder.
fn leave_start_folder(platform: Platform, home: &Path) {
    if platform == Platform::Windows {
        std::env::set_current_dir(home).ok();
    }
}

/// Starts the application and opens the main window.
fn main() {
    if let Some(code) = platform::run_as_helper() {
        std::process::exit(code);
    }
    if std::env::args_os().skip(1).any(|arg| arg == purge::FLAG) {
        platform::attach_console();
        std::process::exit(purge::run_cli());
    }
    let dirs = app_dirs();
    let opening = Opening::asked(PLATFORM, std::env::args_os().skip(1));
    let (later_copy, mut later_copies) = mpsc::unbounded();
    let later = move |opening, answer| {
        later_copy.unbounded_send((opening, answer)).ok();
    };
    let Some(instance) = platform::sole_instance(&dirs.state, &opening, later) else {
        return;
    };
    let instance = Rc::new(instance);
    let leaving = Rc::clone(&instance);
    logs::start(&dirs.logs);
    if update::gives_way(|| instance.leave()) {
        return;
    }
    leave_start_folder(PLATFORM, &dirs.home);
    logs::starting(true);
    application().run(move |cx: &mut App| {
        let search = Shells::search(cx);
        cx.set_reduce_motion(Preferences.reduce_motion());
        let appearance = appearance_of(cx.window_appearance());
        let center = SettingsCenter::load(&dirs);
        let settings = center.settings().clone();
        let retention = limits::session_retention(&center.limits());
        let saved = center.window_state().clone();
        let themes = center.chosen_themes().map(|(theme, _)| theme);
        cx.set_global(center);
        rustle_ui::init(cx, ui_config(&settings, themes), appearance);
        fonts::register(cx).ok();
        trace::keys(cx);
        terminal::init(cx, &settings);
        aliases::init(cx);
        actions::register(cx);
        keymap::rebind(cx);
        cx.on_keyboard_layout_change(keymap::rebind).detach();
        let (recorder, opened) =
            Recorder::start(dirs.state, limits::redactor(&settings), retention);
        cx.set_global(recorder);
        if let Ok(worker) = SecretWorker::start(Box::new(SecretVault::from_env())) {
            Keychain::install(cx, worker);
        }
        cx.background_executor()
            .spawn(async { AskpassEndpoint::sweep() })
            .detach();
        update::UpdateCenter::start(cx);
        Shells::start(cx, search);
        cx.on_app_quit(move |cx| {
            leaving.leave();
            logs::note("quit");
            JobCenter::note_quit(cx);
            let flushed = cx.global::<Recorder>().query(|_| ());
            let saved = SettingsCenter::flush(cx);
            let settled = update::UpdateCenter::on_quit(cx);
            async move {
                flushed.await.ok();
                saved.await.ok();
                if let Some(settled) = settled {
                    settled.await;
                }
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if is_over(cx) {
                cx.quit();
            }
        })
        .detach();
        let background = starts_in_background();
        let window = cx.open_window(
            main_window_options(cx, !background, &saved),
            |window, cx| {
                window.on_next_frame(|window, _| {
                    window.on_next_frame(|_, _| trace::start("window"));
                });
                cx.new(|cx| Workspace::new(window, cx, opened, opening))
            },
        );
        cx.spawn(async move |cx| {
            let opened = window.await;
            logs::starting(false);
            if let Err(error) = opened {
                logs::note(format_args!("the window could not open: {error}"));
                logs::explain_failed_start(&error.to_string(), &dirs.logs);
                cx.update(|cx| cx.quit());
            }
            while let Some((opening, answer)) = later_copies.next().await {
                cx.update(|cx| bring_forward(cx, opening, &answer));
            }
        })
        .detach();
        if !background {
            cx.activate(true);
        }
    });
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    use super::*;

    const HOME: &str = "RUSTLE_TEST_START_HOME";

    #[test]
    fn the_folder_rustle_starts_in_is_free_and_relative_paths_still_start_there() {
        if let Some(home) = std::env::var_os(HOME).map(PathBuf::from) {
            let start = std::env::current_dir().unwrap();
            let dirs = app_dirs();
            let opening = Opening::asked(Platform::Windows, ["inner".into()]);
            leave_start_folder(Platform::MacOs, &home);
            assert_eq!(std::env::current_dir().unwrap(), start);
            leave_start_folder(Platform::Windows, &home);
            let now = std::env::current_dir().unwrap();
            assert_eq!(now.canonicalize().unwrap(), home.canonicalize().unwrap());
            assert_eq!(opening, Opening::Folder(start.join("inner")));
            assert_eq!(dirs.state, start.join("data").join("state"));
            assert_eq!(app_dirs(), dirs);
            fs::rename(&start, start.with_file_name("renamed")).unwrap();
            return;
        }
        let root = std::env::temp_dir().join(format!("rustle-start-folder-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for name in ["start", "home"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        let ran = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tests::the_folder_rustle_starts_in_is_free_and_relative_paths_still_start_there",
            ])
            .env(HOME, root.join("home"))
            .env(DATA_ROOT_VARIABLE, "data")
            .current_dir(root.join("start"))
            .output()
            .unwrap();
        assert!(ran.status.success(), "{ran:?}");
        assert!(root.join("renamed").is_dir());
        fs::remove_dir_all(&root).unwrap();
    }
}
