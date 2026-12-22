#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod parser;
mod search;
mod theme;
mod todo;
mod ui;
mod vault;
mod vim;

use gpui::*;
use ui::MiDWorkspace;

fn main() {
    Application::new().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1360.0), px(860.0)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("MiD".into()),
                    appears_transparent: true,
                    traffic_light_position: Some(point(px(12.0), px(14.0))),
                }),
                window_min_size: Some(size(px(900.0), px(600.0))),
                ..Default::default()
            },
            |window, cx| cx.new(|cx| MiDWorkspace::new(window, cx)),
        )
        .expect("Failed to open MiD window");
        cx.activate(true);
    });
}
