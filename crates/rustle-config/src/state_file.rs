use rustle_core::config::{Frame, SavedWindow, WindowState};
use toml_edit::{DocumentMut, Item, Table, TableLike, value};

use crate::doc::parse;

const WINDOW: &str = "window";
const SIDEBAR: &str = "sidebar";
const X: &str = "x";
const Y: &str = "y";
const WIDTH: &str = "width";
const HEIGHT: &str = "height";
const DISPLAY: &str = "display";
const MAXIMIZED: &str = "maximized";

/// Reads the window state from the text of `state.toml`, ignoring whatever is unusable.
///
/// # Arguments
/// * `text` - The file's text.
///
/// # Returns
/// The state, cleaned; empty when the text does not parse.
pub fn read_state(text: &str) -> WindowState {
    let Ok(document) = parse(text) else {
        return WindowState::default();
    };
    let root = document.as_table();
    let window = root
        .get(WINDOW)
        .and_then(Item::as_table_like)
        .and_then(|table| {
            Some(SavedWindow {
                frame: Frame {
                    x: number(table, X)?,
                    y: number(table, Y)?,
                    width: number(table, WIDTH)?,
                    height: number(table, HEIGHT)?,
                },
                display: table
                    .get(DISPLAY)
                    .and_then(Item::as_str)
                    .map(str::to_string),
                maximized: table
                    .get(MAXIMIZED)
                    .and_then(Item::as_bool)
                    .unwrap_or(false),
            })
        });
    let sidebar_width = root
        .get(SIDEBAR)
        .and_then(Item::as_table_like)
        .and_then(|table| number(table, WIDTH));
    WindowState {
        window,
        sidebar_width,
    }
    .clamped()
}

/// Writes the window state as the text of `state.toml`.
///
/// # Arguments
/// * `state` - The state.
///
/// # Returns
/// The file's text.
pub fn write_state(state: &WindowState) -> String {
    let mut document = DocumentMut::new();
    if let Some(saved) = &state.window {
        let mut window = Table::new();
        window[X] = value(f64::from(saved.frame.x));
        window[Y] = value(f64::from(saved.frame.y));
        window[WIDTH] = value(f64::from(saved.frame.width));
        window[HEIGHT] = value(f64::from(saved.frame.height));
        if let Some(display) = &saved.display {
            window[DISPLAY] = value(display.as_str());
        }
        if saved.maximized {
            window[MAXIMIZED] = value(true);
        }
        document[WINDOW] = Item::Table(window);
    }
    if let Some(width) = state.sidebar_width {
        let mut sidebar = Table::new();
        sidebar[WIDTH] = value(f64::from(width));
        document[SIDEBAR] = Item::Table(sidebar);
    }
    document.to_string()
}

/// Reads a number, whole or not, from a table.
///
/// # Arguments
/// * `table` - The table.
/// * `key` - The key.
///
/// # Returns
/// The number, or `None` when it is missing or not a number.
fn number(table: &dyn TableLike, key: &str) -> Option<f32> {
    let item = table.get(key)?;
    item.as_float()
        .or_else(|| item.as_integer().map(|whole| whole as f64))
        .map(|number| number as f32)
}

#[cfg(test)]
mod tests {
    use rustle_core::metrics::size::{SIDEBAR_MAX, SIDEBAR_MIN};

    use super::*;

    fn state() -> WindowState {
        WindowState {
            window: Some(SavedWindow {
                frame: Frame {
                    x: -1200.5,
                    y: 40.0,
                    width: 1100.0,
                    height: 720.0,
                },
                display: Some("1E2D-AA".into()),
                maximized: false,
            }),
            sidebar_width: Some(312.5),
        }
    }

    #[test]
    fn a_written_state_reads_back_the_same() {
        assert_eq!(read_state(&write_state(&state())), state());
        assert_eq!(
            read_state(&write_state(&WindowState::default())),
            WindowState::default()
        );
    }

    #[test]
    fn a_maximised_window_is_remembered_with_the_frame_it_goes_back_to() {
        let mut maximized = state();
        maximized.window.as_mut().unwrap().maximized = true;
        let text = write_state(&maximized);
        assert!(text.contains("maximized = true"), "{text}");
        assert_eq!(read_state(&text), maximized);
        assert!(!write_state(&state()).contains(MAXIMIZED));
    }

    #[test]
    fn values_are_clamped_when_read() {
        let text = "[window]\nx = 0\ny = 0\nwidth = 50\nheight = 600\n[sidebar]\nwidth = 9000\n";
        let read = read_state(text);
        assert_eq!(read.window, None);
        assert_eq!(read.sidebar_width, Some(SIDEBAR_MAX));
        assert_eq!(
            read_state("[sidebar]\nwidth = 1\n").sidebar_width,
            Some(SIDEBAR_MIN)
        );
    }

    #[test]
    fn missing_or_broken_values_are_dropped() {
        assert_eq!(read_state("[window\n"), WindowState::default());
        assert_eq!(
            read_state("[window]\nx = 1\ny = 2\nwidth = \"wide\"\nheight = 600\n").window,
            None
        );
        let whole = read_state("[window]\nx = 10\ny = 20\nwidth = 800\nheight = 600\n");
        assert_eq!(whole.window.map(|saved| saved.frame.width), Some(800.0));
    }
}
