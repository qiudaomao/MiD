#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod actions;
mod ai;
mod config;
mod i18n;
mod icons;
mod macos_menu;
mod macos_vibrancy;
mod mcp;
mod parser;
mod search;
mod sync;
mod text_input;
mod theme;
mod todo;
mod ui;
mod vault;
mod vim;

use gpui::*;
use ui::MiDWorkspace;

fn main() {
    // Headless MCP (Model Context Protocol) stdio server mode: `mid --mcp [--vault <dir>]`
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--mcp") {
        let explicit_vault = args
            .windows(2)
            .find(|w| w[0] == "--vault")
            .map(|w| std::path::PathBuf::from(&w[1]));
        let vault_path = explicit_vault
            .or_else(|| config::AppConfig::load().last_vault)
            .filter(|p| p.exists() && p.is_dir())
            .unwrap_or_else(vault::Vault::default_starter_vault);
        mcp::run_stdio_server(&vault_path);
        return;
    }

    Application::new()
        .with_assets(icons::IconAssets)
        .run(|cx: &mut App| {
            // Apply MiD's custom Dock / App Switcher icon on macOS
            macos_vibrancy::install_app_icon();

            // Register standard macOS menus & keybindings (auto-synced to system or saved preference)
            let initial_lang = config::AppConfig::load().language_pref.resolve();
            cx.bind_keys(actions::build_keybindings());
            cx.set_menus(actions::build_app_menus(initial_lang));

            // App-level standard macOS actions
            cx.on_action(|_: &actions::Quit, cx| cx.quit());
            cx.on_action(|_: &actions::Hide, cx| cx.hide());
            cx.on_action(|_: &actions::HideOthers, cx| cx.hide_other_apps());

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
