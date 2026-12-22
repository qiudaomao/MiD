use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LanguagePref {
    #[default]
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh")]
    Zh,
}

impl LanguagePref {
    pub fn resolve(self) -> Language {
        match self {
            Self::System => detect_system_language(),
            Self::En => Language::En,
            Self::Zh => Language::Zh,
        }
    }
}

/// Detect the operating system's preferred UI language (macOS `NSLocale`, Windows UI lang, or `LANG`/`LC_ALL`).
pub fn detect_system_language() -> Language {
    #[cfg(all(target_os = "macos", feature = "gui"))]
    {
        use objc2_foundation::NSLocale;
        let langs = NSLocale::preferredLanguages();
        if !langs.is_empty() {
            let first = langs.objectAtIndex(0).to_string().to_ascii_lowercase();
            if first.starts_with("zh") {
                return Language::Zh;
            }
            return Language::En;
        }
    }

    #[cfg(target_os = "windows")]
    {
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // Primary language ID 0x04 is LANG_CHINESE (Simplified & Traditional)
        let lang_id = unsafe { GetUserDefaultUILanguage() };
        if (lang_id & 0x03ff) == 0x04 {
            return Language::Zh;
        }
        return Language::En;
    }

    #[allow(unreachable_code)]
    {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"] {
            if let Ok(val) = std::env::var(var) {
                let lower = val.to_ascii_lowercase();
                if lower.starts_with("zh") {
                    return Language::Zh;
                }
                if !lower.is_empty() && lower != "c" && lower != "posix" {
                    return Language::En;
                }
            }
        }
        Language::En
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Language {
    #[default]
    #[serde(rename = "en")]
    En,
    #[serde(rename = "zh")]
    Zh,
}

impl Language {
    pub fn tr(self, key: &str) -> &'static str {
        match self {
            Self::En => tr_en(key),
            Self::Zh => tr_zh(key),
        }
    }
}

fn tr_en(key: &str) -> &'static str {
    match key {
        // Nav & Sidebar
        "nav.notes" => "Notes",
        "nav.todos" => "Todos",
        "nav.search" => "Search",
        "sidebar.files" => "Files",
        "sidebar.tags" => "Tags",
        "sidebar.marks" => "Marks",
        "sidebar.filter_placeholder" => "Filter files...",
        "sidebar.scanning" => "Scanning vault folders...",
        "sidebar.no_notes" => "No notes yet. Click + to create one.",
        "sidebar.no_tags" => "No tags found. Add #tags or YAML frontmatter tags to notes.",
        "sidebar.no_bookmarks" => "No bookmarks yet. Click the star next to any note or press Cmd/Ctrl+D.",
        "sidebar.notes_unit" => "notes",
        // Sort
        "sort.modified" => "Latest Modified",
        "sort.created" => "Latest Created",
        "sort.name" => "Name (A–Z)",
        // Topbar & Editor Modes
        "mode.edit" => "Edit",
        "mode.merged" => "Merged",
        "mode.dual" => "Dual",
        "mode.view" => "View",
        "editor.no_note" => "No note open",
        "editor.loading_vault" => "Loading vault...",
        "editor.empty_hint" => "Select a note in the sidebar, press Cmd/Ctrl+Shift+P, or create a new note",
        "editor.new_note" => "New Note",
        "editor.goto_anywhere" => "Goto Anywhere",
        "editor.properties" => "Properties",
        "editor.properties_upper" => "PROPERTIES",
        "editor.add_property" => "+ Add Property",
        "editor.prop_key_placeholder" => "Property name (e.g. status, tags)",
        "editor.prop_val_placeholder" => "Value (comma-separated for list)",
        "editor.no_properties" => "No properties yet. Click + Add Property to add metadata.",
        "editor.apply" => "Save",
        "editor.cancel" => "Cancel",
        "editor.hide" => "Hide",
        "editor.paste" => "Paste",
        "editor.save" => "Save",
        "editor.autosaved" => "Auto-saved",
        "editor.sync_now" => "Sync Now",
        "editor.syncing" => "Syncing…",
        "editor.copy" => "Copy",
        "editor.add_row" => "+ Row",
        "editor.add_col" => "+ Col",
        "editor.modified" => "modified",
        "editor.words" => "words",
        "editor.min_read" => "min read",
        "editor.markdown" => "Markdown",
        "editor.plain_text" => "Plain Text",
        "editor.todo" => "Todo",
        // Palette
        "palette.placeholder" => "Type file name, >action, #tag, or @todo...",
        "palette.all" => "All",
        "palette.actions" => "> Actions",
        "palette.tags" => "# Tags",
        "palette.todos" => "@ Todos",
        "palette.clear" => "Clear",
        "palette.empty" => "No matching files, actions, tags, or todos.",
        "palette.results" => "result(s)",
        "palette.footer_hint" => "↑↓ Navigate  ·  ←→ Cursor  ·  ↵ Open  ·  Esc Close",
        // Search
        "search.placeholder" => "Search across all .md, .txt, and YAML frontmatter...",
        "search.searching" => "Searching...",
        "search.hits" => "hits",
        "search.files" => "files",
        "search.empty_prompt" => "Start typing to search instantly across Markdown notes, plain-text (.txt) files, and YAML frontmatter. Use ↑↓ and Enter to jump.",
        "search.no_matches" => "No matches found.",
        "search.open_in_editor" => "Open in Editor",
        "search.preview_hint" => "Click any search hit to preview or open at that line.",
        // Todos
        "todo.title" => "Todos & Timeline",
        "todo.active" => "active",
        "todo.done" => "done",
        "todo.sort" => "Sort",
        "todo.list" => "List",
        "todo.split" => "Split",
        "todo.timeline" => "Timeline",
        "todo.add_placeholder" => "New todo title... (Enter to add, Tab for next)",
        "todo.category_placeholder" => "Category",
        "todo.start_placeholder" => "Start (-3d, now)",
        "todo.add_btn" => "+ Add",
        "todo.new_file" => "+ .todo.md",
        "todo.color" => "Color:",
        "todo.tags" => "Tags:",
        "todo.start" => "Start:",
        "todo.category" => "Category:",
        "todo.tag" => "Tag:",
        "todo.clear" => "Clear",
        "todo.hide_done" => "Hide Done",
        "todo.show_done" => "Show Done",
        "todo.all" => "All",
        "todo.list_header" => "TODO LIST",
        "todo.empty" => "No matching todos. Add one above or clear filters.",
        "todo.timeline_header" => "TIMELINE VIEW",
        "todo.task_hint" => "Task (click bar to toggle)",
        "todo.span" => "Span",
        "todo.done_badge" => "Done",
        // Settings Popup
        "settings.title" => "Settings",
        "settings.language_section" => "Language / 语言",
        "settings.vault_section" => "Vault & Image Assets",
        "settings.current_vault" => "Current Vault",
        "settings.assets_folder" => "Image Paste Assets Folder",
        "settings.open_vault" => "Open Obsidian Vault…",
        "settings.pick_assets" => "Pick Assets Folder…",
        "settings.editor_section" => "Editor & Appearance",
        "settings.vim_on" => "✓ Vim Keybindings: ON",
        "settings.vim_off" => "○ Vim Keybindings: OFF",
        "settings.theme_label" => "Appearance",
        "settings.system" => "System",
        "settings.light" => "Light",
        "settings.dark" => "Dark",
        "settings.theme_dark" => "Theme: Dark (Switch to Light)",
        "settings.theme_light" => "Theme: Light (Switch to Dark)",
        "settings.shortcuts_section" => "Keyboard Shortcuts",
        "settings.recent_vaults" => "Recent Vaults",
        "settings.hidden_section" => "Hidden Files & Folders (Wildcards)",
        "settings.hidden_placeholder" => "e.g. *.tmp, *.bak, _*, assets",
        "settings.sync_section" => "Sync (WebDAV / Git)",
        "settings.sync_off" => "Off",
        "settings.sync_webdav" => "WebDAV",
        "settings.sync_git" => "Git",
        "settings.device_name" => "This Device Name (e.g. MacBook-Pro)",
        "settings.local_only_hint" => "🔒 Local only (never synced to .mid/)",
        "settings.webdav_url" => "WebDAV URL (https://...)",
        "settings.webdav_user" => "Username",
        "settings.webdav_pass" => "Password (local only)",
        "settings.git_remote" => "Git remote (e.g. origin)",
        "settings.ai_section" => "AI Chat (OpenAI-Compatible)",
        "settings.ai_base_url" => "Base URL (https://api.openai.com/v1)",
        "settings.ai_api_key" => "API Key (local only)",
        "settings.ai_model" => "Model (e.g. gpt-4o-mini)",
        "settings.fetch_models" => "Fetch Models",
        "settings.fetching_models" => "Loading…",
        "settings.mcp_section" => "MCP Server (stdio)",
        "settings.copy_mcp" => "Copy MCP JSON",
        "settings.http_section" => "HTTP & Remote API Server (for mid-cli / TUI / HTTP MCP)",
        "settings.http_on" => "✓ Running",
        "settings.http_off" => "○ Stopped",
        "settings.http_bind" => "Bind address (127.0.0.1:3927 or 0.0.0.0:3927 for LAN)",
        "settings.http_token" => "Optional Bearer Token (local only)",
        "settings.webui_on" => "✓ WebUI: ON",
        "settings.webui_off" => "○ WebUI: OFF",
        "settings.webui_password" => "WebUI Login Password (local only)",
        "settings.http_restart" => "Apply & Restart",
        "settings.copy_cli_cmd" => "Copy Remote TUI Command",
        // Conflict Modal
        "conflict.title" => "Sync Conflict Detected",
        "conflict.subtitle" => "Automatic 3-way merge could not resolve overlapping changes. Choose how to resolve:",
        "conflict.local" => "Local Version",
        "conflict.remote" => "Remote Version",
        "conflict.keep_local" => "Keep Local",
        "conflict.use_remote" => "Use Remote",
        "conflict.keep_both" => "Keep Both",
        // AI Sidebar
        "ai.title" => "AI Assistant",
        "ai.new_chat" => "New",
        "ai.history" => "History",
        "ai.no_sessions" => "No saved chat sessions yet.",
        "ai.clear" => "Clear",
        "ai.placeholder" => "Ask AI to search, summarize, or edit notes…",
        "ai.empty_hint" => "Chats auto-save as JSONL in .mid/chats/. Native high-speed vault tools enabled (search, read, edit, create, tags, todos — no embeddings).",
        "ai.thinking" => "Thinking & running tools…",
        "ai.tools_used" => "tool calls",
        "ai.running_tool" => "Running",
        "ai.send" => "Send",
        // Context menus
        "ctx.copy" => "Copy",
        "ctx.copy_all" => "Copy All Text",
        "ctx.select_all" => "Select All",
        "ctx.switch_dual" => "Switch to Dual Column",
        "ctx.switch_view" => "Switch to View Mode",
        "ctx.switch_edit" => "Switch to Edit Mode",
        "ctx.add_bookmark" => "Add Bookmark",
        "ctx.remove_bookmark" => "Remove Bookmark",
        "ctx.copy_note_path" => "Copy Note Path",
        "ctx.reveal_finder" => "Reveal in Finder",
        "ctx.cut_line" => "Cut Line",
        "ctx.copy_line" => "Copy Line",
        "ctx.paste" => "Paste",
        "ctx.paste_image" => "Paste Clipboard Image",
        "ctx.undo" => "Undo",
        "ctx.redo" => "Redo",
        "ctx.save" => "Save",
        "ctx.disable_vim" => "Disable Vim Keybindings",
        "ctx.enable_vim" => "Enable Vim Keybindings",
        "ctx.open_note" => "Open Note",
        "ctx.rename" => "Rename…",
        "ctx.bookmark_note" => "Bookmark Note",
        "ctx.copy_rel_path" => "Copy Relative Path",
        "ctx.new_note" => "New Note (.md)",
        "ctx.new_txt_note" => "Plain Text Note (.txt)",
        "ctx.new_todo_note" => "New Todo Note (.todo.md)",
        "ctx.pin_note" => "Pin to Top",
        "ctx.unpin_note" => "Unpin",
        "ctx.new_folder" => "New Folder",
        "ctx.new_subfolder" => "New Subfolder",
        "ctx.rename_folder" => "Rename Folder…",
        "ctx.delete_note" => "Delete Note…",
        "ctx.delete_folder" => "Delete Folder…",
        // Dialogs
        "dialog.delete_title" => "Delete Note?",
        "dialog.delete_detail" => "This note will be moved to Trash (or deleted from disk).",
        "dialog.delete_folder_title" => "Delete Folder?",
        "dialog.delete_folder_detail" => "This folder and all notes inside it will be moved to Trash.",
        "dialog.delete_confirm" => "Delete",
        "dialog.cancel" => "Cancel",
        // App Menu Bar
        "menu.about" => "About MiD",
        "menu.settings" => "Settings…",
        "menu.services" => "Services",
        "menu.hide" => "Hide MiD",
        "menu.hide_others" => "Hide Others",
        "menu.quit" => "Quit MiD",
        "menu.file" => "File",
        "menu.new_note" => "New Note",
        "menu.delete_note" => "Delete Active Note…",
        "menu.open_vault" => "Open Obsidian Vault…",
        "menu.pick_assets" => "Pick Image Assets Folder…",
        "menu.reload_vault" => "Reload Vault",
        "menu.save" => "Save & Sync",
        "menu.reveal" => "Reveal Active Note in Finder",
        "menu.close_tab" => "Close Tab",
        "menu.edit" => "Edit",
        "menu.undo" => "Undo",
        "menu.redo" => "Redo",
        "menu.cut" => "Cut",
        "menu.copy" => "Copy",
        "menu.paste" => "Paste",
        "menu.paste_image" => "Paste Clipboard Image to Assets",
        "menu.select_all" => "Select All",
        "menu.find_in_vault" => "Find in Vault…",
        "menu.view" => "View",
        "menu.toggle_sidebar" => "Toggle Sidebar",
        "menu.toggle_ai" => "Toggle AI Chat Sidebar",
        "menu.mode_edit" => "Edit Mode",
        "menu.mode_merged" => "Merged Live Mode",
        "menu.mode_dual" => "Dual Column Mode",
        "menu.mode_view" => "View Mode",
        "menu.cycle_mode" => "Cycle Editor Mode",
        "menu.toggle_bookmark" => "Toggle Bookmark",
        "menu.open_todos" => "Todos & Timeline",
        "menu.command_palette" => "Command Palette…",
        "menu.toggle_vim" => "Toggle Vim Keybindings",
        "menu.toggle_theme" => "Toggle Dark / Light Theme",
        "menu.toggle_language" => "Switch Language (EN / 中文)",
        "menu.window" => "Window",
        "menu.minimize" => "Minimize",
        "menu.zoom" => "Zoom",
        "menu.fullscreen" => "Toggle Full Screen",
        _ => "",
    }
}

fn tr_zh(key: &str) -> &'static str {
    match key {
        // Nav & Sidebar
        "nav.notes" => "笔记",
        "nav.todos" => "待办",
        "nav.search" => "搜索",
        "sidebar.files" => "文件",
        "sidebar.tags" => "标签",
        "sidebar.marks" => "收藏",
        "sidebar.filter_placeholder" => "筛选文件…",
        "sidebar.scanning" => "正在后台扫描仓库目录…",
        "sidebar.no_notes" => "暂无笔记，点击 + 创建新笔记。",
        "sidebar.no_tags" => "暂无标签，请在笔记中添加 #标签 或 YAML tags。",
        "sidebar.no_bookmarks" => "暂无收藏，点击文件名旁星标或按 Cmd/Ctrl+D 收藏。",
        "sidebar.notes_unit" => "篇笔记",
        // Sort
        "sort.modified" => "最新修改",
        "sort.created" => "最新创建",
        "sort.name" => "名称 (A–Z)",
        // Topbar & Editor Modes
        "mode.edit" => "编辑",
        "mode.merged" => "融合",
        "mode.dual" => "双栏",
        "mode.view" => "预览",
        "editor.no_note" => "未打开笔记",
        "editor.loading_vault" => "正在加载仓库…",
        "editor.empty_hint" => "在左侧选择笔记、按 Cmd/Ctrl+Shift+P 或点击新建笔记",
        "editor.new_note" => "新建笔记",
        "editor.goto_anywhere" => "快速跳转",
        "editor.properties" => "属性",
        "editor.properties_upper" => "属性 (YAML)",
        "editor.add_property" => "+ 添加属性",
        "editor.prop_key_placeholder" => "属性名（如 status、tags）",
        "editor.prop_val_placeholder" => "属性值（多个用逗号分隔）",
        "editor.no_properties" => "暂无属性，点击「+ 添加属性」添加元数据。",
        "editor.apply" => "确定",
        "editor.cancel" => "取消",
        "editor.hide" => "收起",
        "editor.paste" => "贴图",
        "editor.save" => "保存",
        "editor.autosaved" => "已自动保存",
        "editor.sync_now" => "立即同步",
        "editor.syncing" => "同步中…",
        "editor.copy" => "复制",
        "editor.add_row" => "+ 行",
        "editor.add_col" => "+ 列",
        "editor.modified" => "已修改",
        "editor.words" => "字",
        "editor.min_read" => "分钟阅读",
        "editor.markdown" => "Markdown",
        "editor.plain_text" => "纯文本",
        "editor.todo" => "待办",
        // Palette
        "palette.placeholder" => "输入文件名、>命令、#标签 或 @待办…",
        "palette.all" => "全部",
        "palette.actions" => "> 命令",
        "palette.tags" => "# 标签",
        "palette.todos" => "@ 待办",
        "palette.clear" => "清空",
        "palette.empty" => "未找到匹配的文件、命令、标签或待办。",
        "palette.results" => "条结果",
        "palette.footer_hint" => "↑↓ 选择  ·  ←→ 移动光标  ·  ↵ 打开  ·  Esc 关闭",
        // Search
        "search.placeholder" => "搜索所有 .md、.txt 与 YAML 属性…",
        "search.searching" => "搜索中…",
        "search.hits" => "处匹配",
        "search.files" => "个文件",
        "search.empty_prompt" => "输入关键词即时搜索 Markdown、纯文本 (.txt) 与 YAML 元数据，支持 ↑↓ 选择并按 Enter 跳转。",
        "search.no_matches" => "未找到匹配项。",
        "search.open_in_editor" => "在编辑器中打开",
        "search.preview_hint" => "点击任意搜索结果预览或跳转到对应行。",
        // Todos
        "todo.title" => "待办与时间轴",
        "todo.active" => "进行中",
        "todo.done" => "已完成",
        "todo.sort" => "排序",
        "todo.list" => "列表",
        "todo.split" => "分栏",
        "todo.timeline" => "时间轴",
        "todo.add_placeholder" => "新建待办事项…（Enter 添加，Tab 切换）",
        "todo.category_placeholder" => "分类",
        "todo.start_placeholder" => "开始时间 (-3d, now)",
        "todo.add_btn" => "+ 添加",
        "todo.new_file" => "+ 新建待办文件",
        "todo.color" => "颜色：",
        "todo.tags" => "标签：",
        "todo.start" => "开始：",
        "todo.category" => "分类：",
        "todo.tag" => "标签：",
        "todo.clear" => "清空",
        "todo.hide_done" => "隐藏已完成",
        "todo.show_done" => "显示已完成",
        "todo.all" => "全部",
        "todo.list_header" => "待办列表",
        "todo.empty" => "没有匹配的待办事项，请在上方添加或清空筛选。",
        "todo.timeline_header" => "时间轴视图",
        "todo.task_hint" => "任务（点击进度条切换完成状态）",
        "todo.span" => "时长",
        "todo.done_badge" => "已完成",
        // Settings Popup
        "settings.title" => "设置",
        "settings.language_section" => "语言 / Language",
        "settings.vault_section" => "仓库与图片资源",
        "settings.current_vault" => "当前仓库",
        "settings.assets_folder" => "剪贴板图片保存目录",
        "settings.open_vault" => "打开 Obsidian 仓库…",
        "settings.pick_assets" => "选择图片资源目录…",
        "settings.editor_section" => "编辑器与外观",
        "settings.vim_on" => "✓ Vim 快捷键：已开启",
        "settings.vim_off" => "○ Vim 快捷键：已关闭",
        "settings.theme_label" => "外观主题",
        "settings.system" => "跟随系统",
        "settings.light" => "浅色",
        "settings.dark" => "深色",
        "settings.theme_dark" => "主题：深色（点击切换浅色）",
        "settings.theme_light" => "主题：浅色（点击切换深色）",
        "settings.shortcuts_section" => "常用快捷键",
        "settings.recent_vaults" => "最近打开的仓库",
        "settings.hidden_section" => "隐藏文件/文件夹（通配符）",
        "settings.hidden_placeholder" => "例如 *.tmp, *.bak, _*, assets",
        "settings.sync_section" => "同步设置 (WebDAV / Git)",
        "settings.sync_off" => "关闭",
        "settings.sync_webdav" => "WebDAV",
        "settings.sync_git" => "Git",
        "settings.device_name" => "本机设备名称（如 MacBook-Pro）",
        "settings.local_only_hint" => "🔒 仅保存在本机，不会同步到 .mid/",
        "settings.webdav_url" => "WebDAV 地址 (https://...)",
        "settings.webdav_user" => "用户名",
        "settings.webdav_pass" => "密码（仅存本机）",
        "settings.git_remote" => "Git 远端（如 origin）",
        "settings.ai_section" => "AI 助手 (OpenAI 兼容)",
        "settings.ai_base_url" => "Base URL (https://api.openai.com/v1)",
        "settings.ai_api_key" => "API Key（仅存本机）",
        "settings.ai_model" => "模型名（如 gpt-4o-mini）",
        "settings.fetch_models" => "获取模型",
        "settings.fetching_models" => "获取中…",
        "settings.mcp_section" => "对外 MCP 服务 (stdio)",
        "settings.copy_mcp" => "复制 MCP 配置",
        "settings.http_section" => "HTTP 与远程 API 服务（供 Linux mid-cli / TUI / HTTP MCP 远程连接）",
        "settings.http_on" => "✓ 已启动",
        "settings.http_off" => "○ 已关闭",
        "settings.http_bind" => "监听地址（本机 127.0.0.1:3927，局域网远程用 0.0.0.0:3927）",
        "settings.http_token" => "可选访问 Token（仅存本机）",
        "settings.webui_on" => "✓ WebUI：已开启",
        "settings.webui_off" => "○ WebUI：已关闭",
        "settings.webui_password" => "WebUI 登录密码（仅存本机）",
        "settings.http_restart" => "应用并重启",
        "settings.copy_cli_cmd" => "复制远程 TUI 命令",
        // Conflict Modal
        "conflict.title" => "同步冲突处理",
        "conflict.subtitle" => "自动三方合并无法解决重叠修改，请手动选择保留版本：",
        "conflict.local" => "本地版本",
        "conflict.remote" => "远端版本",
        "conflict.keep_local" => "保留本地",
        "conflict.use_remote" => "使用远端",
        "conflict.keep_both" => "合并保留两者",
        // AI Sidebar
        "ai.title" => "AI 助手",
        "ai.new_chat" => "新对话",
        "ai.history" => "历史",
        "ai.no_sessions" => "暂无历史会话。",
        "ai.clear" => "清空",
        "ai.placeholder" => "让 AI 搜索、查找、总结或直接编辑笔记…",
        "ai.empty_hint" => "对话自动以 JSONL 保存在 .mid/chats/。已内置高性能本地工具（搜索、读取、编辑、创建、标签、待办，无需向量化）。",
        "ai.thinking" => "正在思考并调用工具…",
        "ai.tools_used" => "次工具调用",
        "ai.running_tool" => "执行中",
        "ai.send" => "发送",
        // Context menus
        "ctx.copy" => "复制",
        "ctx.copy_all" => "复制全文",
        "ctx.select_all" => "全选",
        "ctx.switch_dual" => "切换为双栏模式",
        "ctx.switch_view" => "切换为预览模式",
        "ctx.switch_edit" => "切换为编辑模式",
        "ctx.add_bookmark" => "加入收藏",
        "ctx.remove_bookmark" => "取消收藏",
        "ctx.copy_note_path" => "复制笔记路径",
        "ctx.reveal_finder" => "在访达中显示",
        "ctx.cut_line" => "剪切当前行",
        "ctx.copy_line" => "复制当前行",
        "ctx.paste" => "粘贴",
        "ctx.paste_image" => "粘贴剪贴板图片",
        "ctx.undo" => "撤销",
        "ctx.redo" => "重做",
        "ctx.save" => "保存",
        "ctx.disable_vim" => "关闭 Vim 模式",
        "ctx.enable_vim" => "开启 Vim 模式",
        "ctx.open_note" => "打开笔记",
        "ctx.rename" => "重命名…",
        "ctx.bookmark_note" => "收藏笔记",
        "ctx.copy_rel_path" => "复制相对路径",
        "ctx.new_note" => "新建笔记 (.md)",
        "ctx.new_txt_note" => "纯文本笔记 (.txt)",
        "ctx.new_todo_note" => "新建待办笔记 (.todo.md)",
        "ctx.pin_note" => "置顶笔记",
        "ctx.unpin_note" => "取消置顶",
        "ctx.new_folder" => "新建文件夹",
        "ctx.new_subfolder" => "新建子文件夹",
        "ctx.rename_folder" => "重命名文件夹…",
        "ctx.delete_note" => "删除笔记…",
        "ctx.delete_folder" => "删除文件夹…",
        // Dialogs
        "dialog.delete_title" => "确认删除笔记？",
        "dialog.delete_detail" => "该笔记将被移至废纸篓（或从磁盘移除）。",
        "dialog.delete_folder_title" => "确认删除文件夹？",
        "dialog.delete_folder_detail" => "该文件夹及其包含的所有笔记将被移至废纸篓。",
        "dialog.delete_confirm" => "删除",
        "dialog.cancel" => "取消",
        // App Menu Bar
        "menu.about" => "关于 MiD",
        "menu.settings" => "设置…",
        "menu.services" => "服务",
        "menu.hide" => "隐藏 MiD",
        "menu.hide_others" => "隐藏其他",
        "menu.quit" => "退出 MiD",
        "menu.file" => "文件",
        "menu.new_note" => "新建笔记",
        "menu.delete_note" => "删除当前笔记…",
        "menu.open_vault" => "打开 Obsidian 仓库…",
        "menu.pick_assets" => "选择图片资源目录…",
        "menu.reload_vault" => "重新加载仓库",
        "menu.save" => "保存并同步",
        "menu.reveal" => "在访达中显示当前笔记",
        "menu.close_tab" => "关闭标签页",
        "menu.edit" => "编辑",
        "menu.undo" => "撤销",
        "menu.redo" => "重做",
        "menu.cut" => "剪切",
        "menu.copy" => "复制",
        "menu.paste" => "粘贴",
        "menu.paste_image" => "粘贴剪贴板图片到资源目录",
        "menu.select_all" => "全选",
        "menu.find_in_vault" => "在仓库中全局搜索…",
        "menu.view" => "视图",
        "menu.toggle_sidebar" => "显示/隐藏侧边栏",
        "menu.toggle_ai" => "显示/隐藏 AI 聊天侧边栏",
        "menu.mode_edit" => "编辑模式",
        "menu.mode_merged" => "融合模式",
        "menu.mode_dual" => "双栏模式",
        "menu.mode_view" => "预览模式",
        "menu.cycle_mode" => "循环切换视图模式",
        "menu.toggle_bookmark" => "收藏/取消收藏",
        "menu.open_todos" => "待办与时间轴",
        "menu.command_palette" => "命令面板…",
        "menu.toggle_vim" => "开启/关闭 Vim 模式",
        "menu.toggle_theme" => "切换深色/浅色主题",
        "menu.toggle_language" => "切换语言 (中文 / English)",
        "menu.window" => "窗口",
        "menu.minimize" => "最小化",
        "menu.zoom" => "缩放",
        "menu.fullscreen" => "切换全屏",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn i18n_returns_non_empty_en_and_zh() {
        let keys = [
            "nav.notes",
            "nav.todos",
            "nav.search",
            "sidebar.filter_placeholder",
            "settings.title",
            "settings.language_section",
            "menu.file",
            "menu.settings",
            "ctx.copy",
        ];
        for k in keys {
            assert!(!Language::En.tr(k).is_empty(), "Missing EN key: {}", k);
            assert!(!Language::Zh.tr(k).is_empty(), "Missing ZH key: {}", k);
            assert_ne!(Language::En.tr(k), Language::Zh.tr(k), "Untranslated key: {}", k);
        }
    }
}
