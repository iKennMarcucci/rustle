use std::time::Duration;

use gpui::{
    App, Bounds, Context, FocusHandle, TitlebarOptions, Window, WindowBounds, WindowControlArea,
    WindowOptions, div, prelude::*, px, rgb, size,
};
use gpui_platform::application;

use crate::log;

struct Check {
    focus: FocusHandle,
    keys: Vec<String>,
    dialog: bool,
    frames: usize,
}

impl Check {
    /// Draws one caption button.
    ///
    /// # Arguments
    /// * `id` - Its element name.
    /// * `glyph` - What it shows.
    /// * `area` - What Windows takes it for.
    ///
    /// # Returns
    /// The button.
    fn caption(id: &'static str, glyph: &'static str, area: WindowControlArea) -> impl IntoElement {
        div()
            .id(id)
            .w(px(46.0))
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .hover(|style| style.bg(rgb(0x333A44)))
            .window_control_area(area)
            .child(glyph)
    }
}

impl Render for Check {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.frames += 1;
        if self.frames == 1 {
            let scale = window.scale_factor();
            let gpu = window.gpu_specs().map(|specs| {
                format!(
                    "{} software={}",
                    specs.device_name, specs.is_software_emulated
                )
            });
            log::line(&format!("first frame, scale {scale}, gpu {gpu:?}"));
        }
        div()
            .key_context("Check")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let stroke = &event.keystroke;
                let line = format!(
                    "key {:?} char {:?} ctrl={} alt={} shift={} win={}",
                    stroke.key,
                    stroke.key_char,
                    stroke.modifiers.control,
                    stroke.modifiers.alt,
                    stroke.modifiers.shift,
                    stroke.modifiers.platform
                );
                log::line(&line);
                this.keys.push(line);
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x0A0C0F))
            .text_color(rgb(0xE8EAED))
            .child(
                div()
                    .h(px(38.0))
                    .flex()
                    .bg(rgb(0x14181D))
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .items_center()
                            .px(px(12.0))
                            .window_control_area(WindowControlArea::Drag)
                            .child("Rustle: prueba de ventana"),
                    )
                    .child(Self::caption("min", "–", WindowControlArea::Min))
                    .child(Self::caption("max", "□", WindowControlArea::Max))
                    .child(Self::caption("close", "×", WindowControlArea::Close)),
            )
            .child(
                div()
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child("Si lees esto, Rustle puede abrir una ventana en este PC. á é ñ ¿ € @ #")
                    .child(
                        div()
                            .id("dialog")
                            .px(px(12.0))
                            .py(px(6.0))
                            .w(px(180.0))
                            .rounded(px(6.0))
                            .bg(rgb(0x1597C1))
                            .child("Abrir un cuadro encima")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.dialog = !this.dialog;
                                cx.notify();
                            })),
                    )
                    .children(self.keys.iter().rev().take(12).cloned()),
            )
            .children(self.dialog.then(|| {
                div()
                    .absolute()
                    .inset_0()
                    .bg(gpui::black().opacity(0.6))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("Los tres botones de arriba deben seguir funcionando")
            }))
    }
}

/// Opens the window, and closes it after a while when asked to.
///
/// # Arguments
/// * `seconds` - How long to stay open, or `None` until the user closes it.
pub fn run(seconds: Option<u64>) {
    log::line("starting the window");
    application().run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(760.0), px(460.0)), cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Rustle: prueba".into()),
                appears_transparent: true,
                traffic_light_position: None,
            }),
            focus: seconds.is_none(),
            ..Default::default()
        };
        cx.on_window_closed(|cx, _| {
            log::line("window closed");
            cx.quit();
        })
        .detach();
        let opening = cx.open_window(options, |window, cx| {
            cx.new(|cx| {
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                Check {
                    focus,
                    keys: Vec::new(),
                    dialog: false,
                    frames: 0,
                }
            })
        });
        cx.spawn(async move |cx| {
            match opening.await {
                Ok(_) => log::line("window open"),
                Err(error) => log::line(&format!("the window did not open: {error:#}")),
            }
            if let Some(seconds) = seconds {
                cx.background_executor()
                    .timer(Duration::from_secs(seconds))
                    .await;
                log::line("closing on time");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
    log::line("finished");
}
