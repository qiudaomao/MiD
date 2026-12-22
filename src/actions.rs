use crate::i18n::Language;
use gpui::{KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};

actions!(
    mid,
    [
        About,
        OpenPreferences,
        Hide,
        HideOthers,
        Quit,
        NewMarkdownNote,
        NewPlainTextNote,
        DeleteNote,
        OpenVault,
        PickAssetsFolder,
        SaveNote,
        CloseTab,
        ReloadVault,
        RevealInFinder,
        Undo,
        Redo,
        Cut,
        Copy,
        ForceCopy,
        Paste,
        PasteImage,
        SelectAll,
        OpenGlobalSearch,
        ToggleSidebar,
        ToggleAiSidebar,
        ModeEdit,
        ModeMerged,
        ModeDual,
        ModeView,
        CycleEditorMode,
        ToggleBookmark,
        OpenTodos,
        OpenPalette,
        ToggleVim,
        ToggleTheme,
        ToggleLanguage,
        Minimize,
        Zoom,
        ToggleFullScreen,
    ]
);

/// Standard keybindings for both the macOS native menu bar and cross-platform shortcuts.
pub fn build_keybindings() -> Vec<KeyBinding> {
    vec![
        // App
        KeyBinding::new("cmd-,", OpenPreferences, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-q", Quit, None),
        // File
        KeyBinding::new("secondary-n", NewMarkdownNote, None),
        KeyBinding::new("secondary-shift-n", NewPlainTextNote, None),
        KeyBinding::new("secondary-o", OpenVault, None),
        KeyBinding::new("secondary-s", SaveNote, None),
        KeyBinding::new("secondary-w", CloseTab, None),
        KeyBinding::new("secondary-r", ReloadVault, None),
        // Edit
        KeyBinding::new("secondary-z", Undo, None),
        KeyBinding::new("secondary-shift-z", Redo, None),
        KeyBinding::new("secondary-x", Cut, None),
        KeyBinding::new("secondary-c", Copy, None),
        KeyBinding::new("ctrl-shift-c", ForceCopy, None),
        KeyBinding::new("secondary-v", Paste, None),
        KeyBinding::new("ctrl-shift-v", Paste, None),
        KeyBinding::new("secondary-a", SelectAll, None),
        KeyBinding::new("secondary-shift-f", OpenGlobalSearch, None),
        // View
        KeyBinding::new("secondary-b", ToggleSidebar, None),
        KeyBinding::new("secondary-shift-l", ToggleAiSidebar, None),
        KeyBinding::new("secondary-e", CycleEditorMode, None),
        KeyBinding::new("secondary-d", ToggleBookmark, None),
        KeyBinding::new("secondary-t", OpenTodos, None),
        KeyBinding::new("secondary-shift-p", OpenPalette, None),
        // Window
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]
}

/// Standard native macOS application menu bar (`MiD`, `File`, `Edit`, `View`, `Window`), localized.
pub fn build_app_menus(lang: Language) -> Vec<Menu> {
    vec![
        Menu {
            name: "MiD".into(),
            items: vec![
                MenuItem::action(lang.tr("menu.about"), About),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.settings"), OpenPreferences),
                MenuItem::separator(),
                MenuItem::os_submenu(lang.tr("menu.services"), SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.hide"), Hide),
                MenuItem::action(lang.tr("menu.hide_others"), HideOthers),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.quit"), Quit),
            ],
        },
        Menu {
            name: lang.tr("menu.file").into(),
            items: vec![
                MenuItem::action(lang.tr("menu.new_note"), NewMarkdownNote),
                MenuItem::action(lang.tr("ctx.new_txt_note"), NewPlainTextNote),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.open_vault"), OpenVault),
                MenuItem::action(lang.tr("menu.pick_assets"), PickAssetsFolder),
                MenuItem::action(lang.tr("menu.reload_vault"), ReloadVault),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.save"), SaveNote),
                MenuItem::action(lang.tr("menu.reveal"), RevealInFinder),
                MenuItem::action(lang.tr("menu.delete_note"), DeleteNote),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.close_tab"), CloseTab),
            ],
        },
        Menu {
            name: lang.tr("menu.edit").into(),
            items: vec![
                MenuItem::os_action(lang.tr("menu.undo"), Undo, OsAction::Undo),
                MenuItem::os_action(lang.tr("menu.redo"), Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action(lang.tr("menu.cut"), Cut, OsAction::Cut),
                MenuItem::os_action(lang.tr("menu.copy"), Copy, OsAction::Copy),
                MenuItem::os_action(lang.tr("menu.paste"), Paste, OsAction::Paste),
                MenuItem::action(lang.tr("menu.paste_image"), PasteImage),
                MenuItem::os_action(lang.tr("menu.select_all"), SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.find_in_vault"), OpenGlobalSearch),
            ],
        },
        Menu {
            name: lang.tr("menu.view").into(),
            items: vec![
                MenuItem::action(lang.tr("menu.toggle_sidebar"), ToggleSidebar),
                MenuItem::action(lang.tr("menu.toggle_ai"), ToggleAiSidebar),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.mode_edit"), ModeEdit),
                MenuItem::action(lang.tr("menu.mode_merged"), ModeMerged),
                MenuItem::action(lang.tr("menu.mode_dual"), ModeDual),
                MenuItem::action(lang.tr("menu.mode_view"), ModeView),
                MenuItem::action(lang.tr("menu.cycle_mode"), CycleEditorMode),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.toggle_bookmark"), ToggleBookmark),
                MenuItem::action(lang.tr("menu.open_todos"), OpenTodos),
                MenuItem::action(lang.tr("menu.command_palette"), OpenPalette),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.toggle_vim"), ToggleVim),
                MenuItem::action(lang.tr("menu.toggle_theme"), ToggleTheme),
                MenuItem::action(lang.tr("menu.toggle_language"), ToggleLanguage),
            ],
        },
        Menu {
            name: lang.tr("menu.window").into(),
            items: vec![
                MenuItem::action(lang.tr("menu.minimize"), Minimize),
                MenuItem::action(lang.tr("menu.zoom"), Zoom),
                MenuItem::separator(),
                MenuItem::action(lang.tr("menu.fullscreen"), ToggleFullScreen),
            ],
        },
    ]
}
