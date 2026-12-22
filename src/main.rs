#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod config;
mod icons;
mod macos_vibrancy;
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
    Application::new()
        .with_assets(icons::IconAssets)
        .run(|cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1380.0), px(880.0)), cx);
            let window_background = if cfg!(target_os = "macos") {
                // Transparent Metal layer backed by our genuine NSVisualEffectView(Sidebar)
                WindowBackgroundAppearance::Transparent
            } else {
                WindowBackgroundAppearance::Opaque
            };
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("MiD".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(14.0), px(15.0))),
                    }),
                    window_background,
                    window_min_size: Some(size(px(900.0), px(600.0))),
                    ..Default::default()
                },
                |window, cx| cx.new(|cx| MiDWorkspace::new(window, cx)),
            )
            .expect("Failed to open MiD window");
            cx.activate(true);
        });
}
