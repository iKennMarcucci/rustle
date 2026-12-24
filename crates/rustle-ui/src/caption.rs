use gpui::{
    App, Hsla, IntoElement, ParentElement, RenderOnce, Role, Styled, Window, WindowControlArea,
    deferred, div, prelude::*, px, svg,
};
use rustle_core::color::Rgba;
use rustle_core::i18n::Text;
use rustle_core::metrics::size;
use rustle_core::platform::Platform;

use crate::icon::Icon;
use crate::state::{ToHsla, UiExt};

const ABOVE_DIALOGS: usize = 3;
const CLOSE_FILL: Rgba = Rgba::from_hex(0xC42B1C);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Caption {
    id: &'static str,
    icon: Icon,
    label: Text,
    area: WindowControlArea,
}

/// Lists the buttons a window draws itself.
///
/// # Arguments
/// * `platform` - The system.
/// * `maximized` - Whether the window fills its display.
/// * `fullscreen` - Whether the window covers the taskbar too.
///
/// # Returns
/// Minimize, maximize or restore, and close on Windows; none on macOS, which draws its own, and in full screen.
fn captions(platform: Platform, maximized: bool, fullscreen: bool) -> Vec<Caption> {
    if platform == Platform::MacOs || fullscreen {
        return Vec::new();
    }
    let (icon, label) = if maximized {
        (Icon::CaptionRestore, Text::RestoreWindow)
    } else {
        (Icon::CaptionMaximize, Text::MaximizeWindow)
    };
    vec![
        Caption {
            id: "caption-minimize",
            icon: Icon::CaptionMinimize,
            label: Text::Minimize,
            area: WindowControlArea::Min,
        },
        Caption {
            id: "caption-maximize",
            icon,
            label,
            area: WindowControlArea::Max,
        },
        Caption {
            id: "caption-close",
            icon: Icon::CaptionClose,
            label: Text::Close,
            area: WindowControlArea::Close,
        },
    ]
}

#[derive(IntoElement)]
pub struct CaptionButtons;

impl RenderOnce for CaptionButtons {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let idle = if window.is_window_active() {
            theme.text.primary
        } else {
            theme.text.disabled
        };
        let hover = theme.overlay.hover.hsla();
        let buttons = captions(cx.platform(), window.is_maximized(), window.is_fullscreen())
            .into_iter()
            .map(|caption| {
                let (fill, icon): (Hsla, Hsla) = if caption.area == WindowControlArea::Close {
                    (CLOSE_FILL.hsla(), Rgba::WHITE.hsla())
                } else {
                    (hover, theme.text.primary.hsla())
                };
                div()
                    .id(caption.id)
                    .group(caption.id)
                    .role(Role::Button)
                    .aria_label(cx.tr(caption.label))
                    .occlude()
                    .window_control_area(caption.area)
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(size::CAPTION_BUTTON))
                    .h_full()
                    .hover(move |style| style.bg(fill))
                    .child(
                        svg()
                            .data(caption.icon.data())
                            .size(px(size::ICON))
                            .flex_none()
                            .text_color(idle.hsla())
                            .group_hover(caption.id, move |style| style.text_color(icon)),
                    )
            });
        deferred(
            div()
                .absolute()
                .top_0()
                .right_0()
                .h(px(size::TITLEBAR - size::HAIRLINE))
                .flex()
                .children(buttons),
        )
        .with_priority(ABOVE_DIALOGS)
    }
}

#[cfg(test)]
mod tests {
    use rustle_core::i18n::{Language, text};

    use super::*;

    #[test]
    fn windows_draws_three_buttons_and_macos_none() {
        assert!(captions(Platform::MacOs, false, false).is_empty());
        assert!(captions(Platform::MacOs, true, false).is_empty());
        assert!(captions(Platform::Windows, false, true).is_empty());
        let areas = |maximized| {
            captions(Platform::Windows, maximized, false)
                .iter()
                .map(|caption| caption.area)
                .collect::<Vec<_>>()
        };
        let expected = [
            WindowControlArea::Min,
            WindowControlArea::Max,
            WindowControlArea::Close,
        ];
        assert_eq!(areas(false), expected);
        assert_eq!(areas(true), expected);
    }

    #[test]
    fn the_middle_button_says_what_it_does_now() {
        let middle = |maximized| {
            let caption = captions(Platform::Windows, maximized, false)[1];
            (
                caption.icon,
                text(Platform::Windows, Language::Es, caption.label),
            )
        };
        assert_eq!(middle(false), (Icon::CaptionMaximize, "Maximizar"));
        assert_eq!(middle(true), (Icon::CaptionRestore, "Restaurar"));
    }
}
