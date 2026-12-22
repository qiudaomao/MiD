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
        Paste,
        PasteImage,
        SelectAll,
        OpenGlobalSearch,
        ToggleSidebar,
        ModeEdit,
        ModeDual,
        ModeView,
        CycleEditorMode,
        ToggleBookmark,
        OpenTodos,
        OpenPalette,
        ToggleVim,
        ToggleTheme,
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
        KeyBinding::new("secondary-v", Paste, None),
        KeyBinding::new("secondary-a", SelectAll, None),
        KeyBinding::new("secondary-shift-f", OpenGlobalSearch, None),
        // View
        KeyBinding::new("secondary-b", ToggleSidebar, None),
        KeyBinding::new("secondary-e", CycleEditorMode, None),
        KeyBinding::new("secondary-d", ToggleBookmark, None),
        KeyBinding::new("secondary-t", OpenTodos, None),
        KeyBinding::new("secondary-shift-p", OpenPalette, None),
        // Window
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
    ]
}

/// Standard native macOS application menu bar (`MiD`, `File`, `Edit`, `View`, `Window`).
pub fn build_app_menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "MiD".into(),
            items: vec![
                MenuItem::action("About MiD", About),
                MenuItem::separator(),
                MenuItem::action("Settings…", OpenPreferences),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Hide MiD", Hide),
                MenuItem::action("Hide Others", HideOthers),
                MenuItem::separator(),
                MenuItem::action("Quit MiD", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Markdown Note", NewMarkdownNote),
                MenuItem::action("New Plain Text Note", NewPlainTextNote),
                MenuItem::separator(),
                MenuItem::action("Open Obsidian Vault…", OpenVault),
                MenuItem::action("Pick Image Assets Folder…", PickAssetsFolder),
                MenuItem::action("Reload Vault", ReloadVault),
                MenuItem::separator(),
                MenuItem::action("Save", SaveNote),
                MenuItem::action("Reveal Active Note in Finder", RevealInFinder),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
            ],
        },
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::os_action("Undo", Undo, OsAction::Undo),
                MenuItem::os_action("Redo", Redo, OsAction::Redo),
                MenuItem::separator(),
                MenuItem::os_action("Cut", Cut, OsAction::Cut),
                MenuItem::os_action("Copy", Copy, OsAction::Copy),
                MenuItem::os_action("Paste", Paste, OsAction::Paste),
                MenuItem::action("Paste Clipboard Image to Assets", PasteImage),
                MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
                MenuItem::separator(),
                MenuItem::action("Find in Vault…", OpenGlobalSearch),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Toggle Sidebar", ToggleSidebar),
                MenuItem::separator(),
                MenuItem::action("Edit Mode", ModeEdit),
                MenuItem::action("Dual Column Mode", ModeDual),
                MenuItem::action("View Mode", ModeView),
                MenuItem::action("Cycle Editor Mode", CycleEditorMode),
                MenuItem::separator(),
                MenuItem::action("Toggle Bookmark", ToggleBookmark),
                MenuItem::action("Todos & Timeline", OpenTodos),
                MenuItem::action("Command Palette…", OpenPalette),
                MenuItem::separator(),
                MenuItem::action("Toggle Vim Keybindings", ToggleVim),
                MenuItem::action("Toggle Dark / Light Theme", ToggleTheme),
            ],
        },
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
                MenuItem::separator(),
                MenuItem::action("Toggle Full Screen", ToggleFullScreen),
            ],
        },
    ]
}
