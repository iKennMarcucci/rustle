use gpui::{
    App, Div, MouseButton, Pixels, Point, Stateful, Window, WindowControlArea, div, point,
    prelude::*, px,
};
use rustle_core::i18n::Text;
use rustle_core::metrics::{TitleInsets, radius, size, spacing};
use rustle_core::platform::Platform;
use rustle_ui::state::{ToHsla, UiExt};

use crate::platform::TITLE_INSETS;

pub const TITLEBAR_HEIGHT: f32 = size::TITLEBAR;
const TITLE_YIELD: f32 = 1_000.0;

/// Places the traffic lights so they share the custom titlebar's vertical center.
///
/// # Returns
/// The traffic light origin for `TitlebarOptions`.
pub fn traffic_light_position() -> Point<Pixels> {
    point(px(14.0), px(12.0))
}

/// Tells how much of the titlebar the window buttons take at each end.
///
/// # Arguments
/// * `window` - The window.
///
/// # Returns
/// The room to keep free; Windows takes none in full screen, where its buttons are gone.
pub fn title_insets(window: &Window) -> TitleInsets {
    let right = if window.is_fullscreen() {
        0.0
    } else {
        TITLE_INSETS.right
    };
    TitleInsets {
        right,
        ..TITLE_INSETS
    }
}

/// Keeps the sidebar's own titlebar buttons clear of the window buttons in a narrow window.
///
/// # Arguments
/// * `width` - The width the sidebar would have.
/// * `viewport` - The window's width.
/// * `insets` - The room the window buttons take.
///
/// # Returns
/// The width to draw.
pub fn sidebar_beside_captions(width: Pixels, viewport: Pixels, insets: TitleInsets) -> Pixels {
    width.min(viewport - px(insets.right + spacing::S8))
}

/// Gives the narrowest main window; Windows snaps windows to zones that a wider one would not fit.
///
/// # Arguments
/// * `platform` - The system.
///
/// # Returns
/// The width in pixels.
pub fn minimum_width(platform: Platform) -> f32 {
    match platform {
        Platform::MacOs => 560.0,
        Platform::Windows => 500.0,
    }
}

/// Shows a window's title, which gives up its room before a mark beside it does.
///
/// # Arguments
/// * `title` - The title.
///
/// # Returns
/// The title, cut when it does not fit.
pub fn title_text(title: String) -> Div {
    let mut text = div().truncate().child(title);
    text.style().flex_shrink = Some(TITLE_YIELD);
    text
}

/// Marks the window of a copy that runs as administrator, whose shells can change the whole computer.
///
/// # Arguments
/// * `cx` - Application context.
///
/// # Returns
/// The mark, which still lets the titlebar drag the window.
pub fn administrator_mark(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .min_w_0()
        .truncate()
        .px(px(spacing::S6))
        .py(px(1.0))
        .rounded(px(radius::CHIP))
        .bg(theme.status.warn.with_alpha(0.16).hsla())
        .text_color(theme.text.primary.hsla())
        .child(cx.tr(Text::AdministratorMark))
}

/// Creates an empty area of the custom titlebar that drags the window.
///
/// # Arguments
/// * `id` - Stable element id.
///
/// # Returns
/// A flexible spacer that moves the window on drag and zooms it on double-click.
pub fn drag_area(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex_1()
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |event, window, _| {
            if event.click_count >= 2 {
                window.titlebar_double_click();
            } else {
                window.start_window_move();
            }
        })
}

#[cfg(test)]
mod tests {
    use rustle_core::metrics::size::{SIDEBAR_MAX, SIDEBAR_MIN};

    use super::*;

    const MAC: TitleInsets = TitleInsets {
        left: 84.0,
        right: 0.0,
    };
    const WINDOWS: TitleInsets = TitleInsets {
        left: 0.0,
        right: 3.0 * size::CAPTION_BUTTON,
    };

    #[test]
    fn the_sidebar_never_reaches_under_the_window_buttons() {
        let drawn = |width, viewport, insets| {
            sidebar_beside_captions(px(width), px(viewport), insets).as_f32()
        };
        let narrow = minimum_width(Platform::Windows);
        assert_eq!(drawn(SIDEBAR_MAX, narrow, WINDOWS), narrow - 146.0);
        assert!(drawn(SIDEBAR_MIN, narrow, WINDOWS) == SIDEBAR_MIN);
        assert_eq!(drawn(SIDEBAR_MAX, 1100.0, WINDOWS), SIDEBAR_MAX);
        let mac = minimum_width(Platform::MacOs);
        assert_eq!(drawn(SIDEBAR_MAX, mac, MAC), SIDEBAR_MAX);
    }
}
