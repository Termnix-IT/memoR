//! memoR entry point. See DESIGN.md for the overall design.

// Release builds are GUI-only; debug builds keep the console for logs.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod theme;
mod ui;

use gpui::App;
use gpui_platform::application;

fn main() {
    application().run(|cx: &mut App| {
        gpui_base::init(cx);
        let families: Vec<String> = theme::DEFAULT_FONT_FAMILIES
            .iter()
            .map(|family| family.to_string())
            .collect();
        theme::init(
            cx,
            &families,
            theme::DEFAULT_FONT_SIZE,
            theme::DEFAULT_LINE_HEIGHT,
            theme::DEFAULT_EDITOR_MAX_WIDTH,
        );
        ui::init(cx);
        ui::open_main_window(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}
