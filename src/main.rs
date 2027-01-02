#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use gpui::*;
use mid_core::{actions, config, http_server, icons, macos_vibrancy, mcp, ui::MiDWorkspace, vault};

fn main() {
    let args: Vec<String> = std::env::args().collect();

    // 1. Headless MCP (Model Context Protocol) stdio server mode: `mid --mcp [--vault <dir>]`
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

    // 2. Headless HTTP + MCP server mode: `mid --serve [--bind 0.0.0.0:3927] [--token <tok>] [--vault <dir>]`
    if args.iter().any(|a| a == "--serve") {
        let mut cfg = config::AppConfig::load();
        let explicit_vault = args
            .windows(2)
            .find(|w| w[0] == "--vault")
            .map(|w| std::path::PathBuf::from(&w[1]));
        let vault_path = explicit_vault
            .or(cfg.last_vault.clone())
            .filter(|p| p.exists() && p.is_dir())
            .unwrap_or_else(vault::Vault::default_starter_vault);
        cfg.load_vault_settings(&vault_path);
        let bind = args
            .windows(2)
            .find(|w| w[0] == "--bind")
            .map(|w| w[1].clone())
            .unwrap_or_else(|| cfg.http.bind.clone());
        let token = args
            .windows(2)
            .find(|w| w[0] == "--token")
            .map(|w| w[1].clone())
            .unwrap_or_else(|| cfg.http.token.clone());
        let webui_enabled = if args.iter().any(|a| a == "--no-webui") {
            false
        } else if args.iter().any(|a| a == "--webui") {
            true
        } else {
            cfg.http.webui_enabled
        };
        let webui_username = args
            .windows(2)
            .find(|w| w[0] == "--username")
            .map(|w| w[1].clone())
            .unwrap_or_else(|| cfg.http.webui_username.clone());
        let webui_password = args
            .windows(2)
            .find(|w| w[0] == "--password")
            .map(|w| w[1].clone())
            .unwrap_or_else(|| cfg.http.webui_password.clone());
        if let Err(err) = http_server::run_http_server_blocking(
            &bind,
            vault_path,
            cfg.effective_device_name(),
            token,
            webui_enabled,
            webui_username,
            webui_password,
            cfg.ai.clone(),
        ) {
            eprintln!("Error: {}", err);
            std::process::exit(1);
        }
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
                    app_id: Some("com.mid.notes".into()),
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(TitlebarOptions {
                        title: Some("MiD".into()),
                        appears_transparent: true,
                        // y = 12pt inside macOS's 28pt NSTitlebarView keeps origin.y = 0pt (12pt circle
                        // spans y = 2..14pt with zero clipping) and centers at ~18.75pt, matching our 38pt topbar!
                        traffic_light_position: Some(point(px(14.0), px(12.0))),
                    }),
                    window_decorations: if cfg!(target_os = "linux") {
                        Some(WindowDecorations::Client)
                    } else {
                        None
                    },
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
