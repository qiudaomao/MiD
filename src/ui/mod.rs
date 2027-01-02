pub mod ai_sidebar;
pub mod editor_view;
pub mod palette;
pub mod search_view;
pub mod sidebar;
pub mod todo_view;

use crate::actions;
use crate::ai::{
    ActiveNoteSnapshot, AiChatMessage, AiRole, AiSessionSummary, AiToolProgress, OpenTabSnapshot,
    WorkspaceStateSnapshot, append_chat_message, delete_chat_session, fetch_available_models,
    list_chat_sessions, load_chat_session, new_session_id, run_agent_turn, save_workspace_state,
};
use crate::config::{AppConfig, SyncMode};
use crate::http_server::{
    HttpServerHandle, HttpServerState, generate_bearer_token, spawn_http_server,
};
use crate::i18n::{Language, LanguagePref};
use crate::icons::{Icon, icon};
use crate::macos_menu::{
    NativeMenuEntry, extract_ns_view_addr, popup_native_menu_unborrowed, reveal_in_file_manager,
};
use crate::parser::{
    LineSyntaxKind, MdBlock, ParsedFrontmatter, YamlDisplayValue, YamlField, compute_line_syntax,
    find_table_blocks, parse_markdown_blocks, serialize_markdown_table, split_frontmatter,
    update_frontmatter_fields,
};
use crate::search::{
    FileSearchHit, PaletteAction, PaletteItem, PaletteItemKind, SearchOptions,
    build_search_snapshot, fuzzy_score_lower, global_search_snapshot, query_palette,
};
use crate::sync::{
    ConflictChoice, DiffLineKind, SyncConflict, SyncHistoryEntry, SyncProgressEvent,
    append_sync_history, compute_side_by_side_diff, decrypt_webdav_to_plaintext_with_progress,
    load_sync_history, resolve_conflict, run_sync_with_progress,
};
use crate::text_input::TextInputState;
use crate::theme::{Theme, ThemeMode, ThemePref};
use crate::todo::{
    DEFAULT_TODO_FILENAME, TimelineZoom, TodoColor, TodoItem, TodoSort, TodoStore,
    parse_start_time_input,
};
use crate::updater::{
    CURRENT_VERSION, GITHUB_REPO, UpdateCheck, check_for_update, download_and_install_update,
};
use crate::vault::{
    FileSortOrder, FolderNode, NoteKind, Vault, index_notes_batch, is_hidden_by_patterns,
    touch_updated_in_lines,
};
use crate::vim::{VimBuffer, VimCommandResult, VimMode};
use chrono::Local;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, Instant};

const INDEX_BATCH_SIZE: usize = 64;
const PREVIEW_DEBOUNCE_LINES: usize = 120;
const PREVIEW_DEBOUNCE_MS: u64 = 75;
const AUTO_SAVE_DEBOUNCE_MS: u64 = 600;
const SEARCH_DEBOUNCE_MS: u64 = 110;
const TOAST_TTL_MS: u64 = 3500;
const LEFT_SIDEBAR_MIN_W: f32 = 210.0;
const LEFT_SIDEBAR_MAX_W: f32 = 440.0;
const LEFT_SIDEBAR_DEFAULT_W: f32 = 272.0;
const RIGHT_SIDEBAR_MIN_W: f32 = 220.0;
const RIGHT_SIDEBAR_MAX_W: f32 = 480.0;
const RIGHT_SIDEBAR_DEFAULT_W: f32 = 268.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeSide {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActiveNav {
    Notes,
    Todos,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SidebarTab {
    Files,
    Tags,
    Bookmarks,
    Todos,
}

#[derive(Clone, Debug)]
pub enum ContextMenuTarget {
    AddMenu,
    SortMenu,
    SidebarFile(String),
    SidebarMultiFiles(Vec<String>),
    SidebarFolder(String),
    SidebarTag(String),
    Preview(String),
    Editor(String),
    Tab(usize),
    TextInput(InputFocus),
    AiMessage(usize),
    TodoItem {
        id: String,
        categories: Vec<String>,
    },
}

#[derive(Clone, Debug)]
pub struct FloatingContextMenu {
    pub pos: Point<Pixels>,
    pub entries: Vec<NativeMenuEntry>,
    pub target: ContextMenuTarget,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorMode {
    Edit,
    View,
}

impl EditorMode {
    pub fn cycle(&self) -> Self {
        match self {
            Self::Edit => Self::View,
            Self::View => Self::Edit,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SlashCommandItem {
    pub id: &'static str,
    pub badge: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub keywords: &'static str,
}

pub fn slash_command_items(lang: Language) -> Vec<SlashCommandItem> {
    let zh = lang == Language::Zh;
    vec![
        SlashCommandItem {
            id: "h1",
            badge: "H1",
            label: if zh { "一级标题" } else { "Heading 1" },
            hint: "# ",
            keywords: "h1 heading 1 title 标题",
        },
        SlashCommandItem {
            id: "h2",
            badge: "H2",
            label: if zh { "二级标题" } else { "Heading 2" },
            hint: "## ",
            keywords: "h2 heading 2 title 标题",
        },
        SlashCommandItem {
            id: "h3",
            badge: "H3",
            label: if zh { "三级标题" } else { "Heading 3" },
            hint: "### ",
            keywords: "h3 heading 3 title 标题",
        },
        SlashCommandItem {
            id: "quote",
            badge: "❝",
            label: if zh { "引用块" } else { "Blockquote" },
            hint: "> ",
            keywords: "quote blockquote 引用",
        },
        SlashCommandItem {
            id: "table",
            badge: "⊞",
            label: if zh { "表格（可视化编辑）" } else { "Table (Visual)" },
            hint: "| Col |",
            keywords: "table grid 表格",
        },
        SlashCommandItem {
            id: "code",
            badge: "</>",
            label: if zh { "代码块" } else { "Code Block" },
            hint: "```",
            keywords: "code fence 代码",
        },
        SlashCommandItem {
            id: "math",
            badge: "$x$",
            label: if zh { "行内数学公式" } else { "Inline Math" },
            hint: "$...$",
            keywords: "math inline formula latex 数学 公式",
        },
        SlashCommandItem {
            id: "math_block",
            badge: "∑",
            label: if zh { "块级数学公式" } else { "Math Block" },
            hint: "$$...$$",
            keywords: "math block equation latex 数学 公式",
        },
        SlashCommandItem {
            id: "todo",
            badge: "☑",
            label: if zh { "待办勾选框" } else { "Checklist" },
            hint: "- [ ] ",
            keywords: "todo task checkbox 待办 勾选",
        },
        SlashCommandItem {
            id: "bullet",
            badge: "•",
            label: if zh { "无序列表" } else { "Bullet List" },
            hint: "- ",
            keywords: "list bullet 列表",
        },
        SlashCommandItem {
            id: "hr",
            badge: "—",
            label: if zh { "分割线" } else { "Divider" },
            hint: "---",
            keywords: "hr divider line 分割线",
        },
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoLayout {
    Split,
    ListOnly,
    TimelineOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputFocus {
    Editor,
    Palette,
    GlobalSearch,
    SidebarFilter,
    RenameNote,
    TodoTitle,
    TodoCategory,
    TodoStartTime,
    TodoCustomTag,
    TodoEditTitle,
    TodoEditCategory,
    TodoEditCustomTag,
    PropNewKey,
    PropNewVal,
    PropEditVal,
    TableCell,
    AiChat,
    SettingsHidden,
    SettingsDeviceName,
    SettingsWebDavUrl,
    SettingsWebDavUser,
    SettingsWebDavPass,
    SettingsWebDavE2eePass,
    SettingsGitRemote,
    SettingsAiBaseUrl,
    SettingsAiApiKey,
    SettingsAiModel,
    SettingsHttpBind,
    SettingsHttpToken,
    SettingsWebuiUsername,
    SettingsWebuiPassword,
}

#[derive(Clone, Debug)]
pub enum SidebarRow {
    PinnedHeader {
        count: usize,
        collapsed: bool,
    },
    Folder {
        name: String,
        rel_path: String,
        depth: usize,
        collapsed: bool,
        file_count: usize,
    },
    File {
        rel_path: String,
        file_name: String,
        kind: NoteKind,
        depth: usize,
        in_pinned_section: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PreviewPos {
    pub block_idx: usize,
    pub byte_offset: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreviewSelection {
    pub anchor: PreviewPos,
    pub head: PreviewPos,
}

impl PreviewSelection {
    pub fn ordered(&self) -> (PreviewPos, PreviewPos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

pub const RICH_EDITOR_MAX_LINES: usize = 2000;

pub struct OpenTab {
    pub rel_path: String,
    pub kind: NoteKind,
    pub buffer: VimBuffer,
    pub scroll_handle: UniformListScrollHandle,
    pub editor_scroll_handle: ScrollHandle,
    pub preview_scroll_handle: ScrollHandle,
    pub last_synced_editor_y: RefCell<f32>,
    pub cached_meta_version: u64,
    pub cached_blocks_version: u64,
    pub cached_word_count: usize,
    pub cached_line_syntax: Vec<LineSyntaxKind>,
    pub cached_frontmatter: Option<ParsedFrontmatter>,
    pub cached_blocks: Vec<MdBlock>,
    pub cached_raw: String,
    pub cached_image_paths: HashMap<String, Option<PathBuf>>,
    // View/Preview text selection state + live TextLayout registry for hit-testing
    // Value tuple: (text, TextLayout, separator before this piece when joining multi-block/table selections)
    pub preview_selection: Option<PreviewSelection>,
    pub preview_layouts: Rc<RefCell<BTreeMap<usize, (String, TextLayout, &'static str)>>>,
}

impl OpenTab {
    pub fn new(rel_path: String, kind: NoteKind, buffer: VimBuffer, vault: &Vault) -> Self {
        let mut tab = Self {
            rel_path,
            kind,
            buffer,
            scroll_handle: UniformListScrollHandle::new(),
            editor_scroll_handle: ScrollHandle::new(),
            preview_scroll_handle: ScrollHandle::new(),
            last_synced_editor_y: RefCell::new(f32::NAN),
            cached_meta_version: 0,
            cached_blocks_version: 0,
            cached_word_count: 0,
            cached_line_syntax: Vec::new(),
            cached_frontmatter: None,
            cached_blocks: Vec::new(),
            cached_raw: String::new(),
            cached_image_paths: HashMap::new(),
            preview_selection: None,
            preview_layouts: Rc::new(RefCell::new(BTreeMap::new())),
        };
        tab.ensure_meta_cache();
        tab.ensure_preview_cache(vault);
        tab
    }

    pub fn preview_selection_range_for_block(
        &self,
        block_idx: usize,
        text_len: usize,
    ) -> Option<Range<usize>> {
        let sel = self.preview_selection?;
        if sel.is_empty() || text_len == 0 {
            return None;
        }
        let (start, end) = sel.ordered();
        if block_idx < start.block_idx || block_idx > end.block_idx {
            return None;
        }
        let s = if block_idx == start.block_idx {
            start.byte_offset.min(text_len)
        } else {
            0
        };
        let e = if block_idx == end.block_idx {
            end.byte_offset.min(text_len)
        } else {
            text_len
        };
        if s < e { Some(s..e) } else { None }
    }

    pub fn selected_preview_text(&self) -> Option<String> {
        let sel = self.preview_selection?;
        if sel.is_empty() {
            return None;
        }
        let (start, end) = sel.ordered();
        let layouts = self.preview_layouts.borrow();
        let mut out = String::new();
        for (&bidx, (text, _, sep)) in layouts.range(start.block_idx..=end.block_idx) {
            let len = text.len();
            let s = if bidx == start.block_idx {
                clamp_char_boundary(text, start.byte_offset)
            } else {
                0
            };
            let e = if bidx == end.block_idx {
                clamp_char_boundary(text, end.byte_offset)
            } else {
                len
            };
            if s < e {
                if !out.is_empty() {
                    out.push_str(sep);
                }
                out.push_str(&text[s..e]);
            }
        }
        if out.is_empty() { None } else { Some(out) }
    }

    pub fn select_all_preview(&mut self) {
        let layouts = self.preview_layouts.borrow();
        let Some((&first_idx, _)) = layouts.iter().next() else {
            return;
        };
        let Some((&last_idx, (last_text, _, _))) = layouts.iter().next_back() else {
            return;
        };
        self.preview_selection = Some(PreviewSelection {
            anchor: PreviewPos {
                block_idx: first_idx,
                byte_offset: 0,
            },
            head: PreviewPos {
                block_idx: last_idx,
                byte_offset: last_text.len(),
            },
        });
    }

    pub fn hit_test_preview(&self, pos: Point<Pixels>) -> Option<PreviewPos> {
        let layouts = self.preview_layouts.borrow();
        if layouts.is_empty() {
            return None;
        }
        // 2D hit-test: prioritize exact (x, y) cell hit, then closest horizontal cell in the same
        // vertical band (essential for multi-column Markdown tables!), then closest (dy, dx).
        let mut best_in_band: Option<(f32, usize, usize)> = None;
        let mut closest: Option<(f32, f32, usize, usize)> = None;
        for (&bidx, (text, layout, _)) in layouts.iter() {
            let bounds = layout.bounds();
            if bounds.size.width <= px(0.0) && bounds.size.height <= px(0.0) {
                continue;
            }
            let in_y = pos.y >= bounds.top() && pos.y <= bounds.bottom();
            let dx = if pos.x < bounds.left() {
                f32::from(bounds.left() - pos.x)
            } else if pos.x > bounds.right() {
                f32::from(pos.x - bounds.right())
            } else {
                0.0
            };
            if in_y {
                let offset = if pos.x < bounds.left() {
                    0
                } else if pos.x > bounds.right() {
                    text.len()
                } else {
                    match layout.index_for_position(pos) {
                        Ok(ix) | Err(ix) => clamp_char_boundary(text, ix),
                    }
                };
                if dx == 0.0 {
                    return Some(PreviewPos {
                        block_idx: bidx,
                        byte_offset: offset,
                    });
                }
                if best_in_band.is_none_or(|(best_dx, _, _)| dx < best_dx) {
                    best_in_band = Some((dx, bidx, offset));
                }
                continue;
            }
            let dy = if pos.y < bounds.top() {
                f32::from(bounds.top() - pos.y)
            } else {
                f32::from(pos.y - bounds.bottom())
            };
            let offset = if pos.y < bounds.top() { 0 } else { text.len() };
            if closest.is_none_or(|(best_dy, best_dx, _, _)| {
                dy < best_dy - 0.5 || ((dy - best_dy).abs() <= 0.5 && dx < best_dx)
            }) {
                closest = Some((dy, dx, bidx, offset));
            }
        }
        if let Some((_, block_idx, byte_offset)) = best_in_band {
            return Some(PreviewPos {
                block_idx,
                byte_offset,
            });
        }
        closest.map(|(_, _, block_idx, byte_offset)| PreviewPos {
            block_idx,
            byte_offset,
        })
    }

    /// Fast O(lines) metadata cache: word count, per-line syntax kinds, and YAML frontmatter.
    /// Does NOT parse full Markdown AST so typing in Edit mode stays instantaneous.
    pub fn ensure_meta_cache(&mut self) {
        if self.cached_meta_version == self.buffer.version {
            return;
        }
        self.cached_meta_version = self.buffer.version;
        self.cached_word_count = self.buffer.word_count();
        self.cached_line_syntax =
            compute_line_syntax(&self.buffer.lines, self.kind == NoteKind::Markdown);

        if self.kind == NoteKind::Markdown {
            // Fast check: only extract YAML frontmatter when line 0 starts with `---`
            if self
                .buffer
                .lines
                .first()
                .is_some_and(|l| l.trim() == "---")
            {
                let mut fm_text = String::new();
                for (i, line) in self.buffer.lines.iter().enumerate() {
                    fm_text.push_str(line);
                    fm_text.push('\n');
                    if i > 0 && (line.trim() == "---" || line.trim() == "...") {
                        break;
                    }
                    if i > 200 {
                        break;
                    }
                }
                let (fm, _) = split_frontmatter(&fm_text);
                self.cached_frontmatter = fm;
            } else {
                self.cached_frontmatter = None;
            }
        } else {
            self.cached_frontmatter = None;
        }
    }

    /// Full preview cache: parses Markdown blocks & resolves local image paths once per version.
    /// Zero filesystem `exists()` syscalls happen during `render()`!
    pub fn ensure_preview_cache(&mut self, vault: &Vault) {
        self.ensure_meta_cache();
        if self.cached_blocks_version == self.buffer.version {
            return;
        }
        self.cached_blocks_version = self.buffer.version;
        self.cached_raw = self.buffer.to_text();
        self.cached_image_paths.clear();

        if self.kind == NoteKind::Markdown {
            let (fm, body) = split_frontmatter(&self.cached_raw);
            self.cached_frontmatter = fm;
            self.cached_blocks = parse_markdown_blocks(body);
            for block in &self.cached_blocks {
                if let MdBlock::Image { path, .. } = block {
                    if !self.cached_image_paths.contains_key(path) {
                        let resolved = vault.resolve_image_path(Some(&self.rel_path), path);
                        self.cached_image_paths.insert(path.clone(), resolved);
                    }
                }
            }
        } else {
            self.cached_blocks.clear();
        }
    }

    pub fn invalidate_image_cache(&mut self, vault: &Vault) {
        self.cached_image_paths.clear();
        for block in &self.cached_blocks {
            if let MdBlock::Image { path, .. } = block {
                if !self.cached_image_paths.contains_key(path) {
                    let resolved = vault.resolve_image_path(Some(&self.rel_path), path);
                    self.cached_image_paths.insert(path.clone(), resolved);
                }
            }
        }
    }

    pub fn scroll_cursor_into_view(&self) {
        if self.buffer.lines.len() <= RICH_EDITOR_MAX_LINES {
            self.editor_scroll_handle.scroll_to_item(self.buffer.row);
        } else {
            self.scroll_handle
                .scroll_to_item(self.buffer.row, ScrollStrategy::Center);
        }
        // Keep right preview aligned with cursor position in Dual mode
        let total = self.buffer.lines.len().saturating_sub(1).max(1) as f32;
        let frac = (self.buffer.row as f32 / total).clamp(0.0, 1.0);
        let prev_max = f32::from(self.preview_scroll_handle.max_offset().height);
        if prev_max > 1.0 {
            self.preview_scroll_handle
                .set_offset(point(px(0.0), px(-frac * prev_max)));
        }
    }

    /// Synchronize right preview scroll position to follow left editor scroll in Dual mode.
    /// Returns true if preview offset was updated.
    pub fn sync_preview_from_editor_scroll(&self) -> bool {
        let (frac, cur_key) = if self.buffer.lines.len() <= RICH_EDITOR_MAX_LINES {
            let max_y = f32::from(self.editor_scroll_handle.max_offset().height);
            let cur_y = -f32::from(self.editor_scroll_handle.offset().y);
            if max_y <= 1.0 {
                return false;
            }
            ((cur_y / max_y).clamp(0.0, 1.0), cur_y)
        } else {
            let state = self.scroll_handle.0.borrow();
            let max_y = f32::from(state.base_handle.max_offset().height);
            let cur_y = -f32::from(state.base_handle.offset().y);
            if max_y <= 1.0 {
                return false;
            }
            ((cur_y / max_y).clamp(0.0, 1.0), cur_y)
        };

        let mut last = self.last_synced_editor_y.borrow_mut();
        if last.is_finite() && (cur_key - *last).abs() < 0.5 {
            return false;
        }
        *last = cur_key;

        let prev_max = f32::from(self.preview_scroll_handle.max_offset().height);
        if prev_max > 1.0 {
            self.preview_scroll_handle
                .set_offset(point(px(0.0), px(-frac * prev_max)));
            return true;
        }
        false
    }
}

pub struct TodoDraft {
    pub title: TextInputState,
    pub category: TextInputState,
    pub start_input: TextInputState,
    pub custom_tag: TextInputState,
    pub color: TodoColor,
    pub tags: Vec<String>,
}

impl Default for TodoDraft {
    fn default() -> Self {
        Self {
            title: TextInputState::default(),
            category: TextInputState::new("Work"),
            start_input: TextInputState::new("now"),
            custom_tag: TextInputState::default(),
            color: TodoColor::Blue,
            tags: vec!["Important".to_string()],
        }
    }
}

pub struct MiDWorkspace {
    pub config: AppConfig,
    pub theme: Theme,
    pub vault: Vault,
    pub todos: TodoStore,

    pub vault_load_gen: u64,
    pub vault_loading: bool,
    pub index_progress: Option<(usize, usize)>,

    pub nav: ActiveNav,
    pub sidebar_tab: SidebarTab,
    pub sidebar_visible: bool,
    pub sidebar_anim_progress: f32,
    pub sidebar_anim_gen: u64,
    pub left_sidebar_width: f32,
    pub right_sidebar_width: f32,
    pub resizing_side: Option<ResizeSide>,
    pub resize_start_x: f32,
    pub resize_start_width: f32,
    pub sidebar_filter: TextInputState,
    pub file_sort: FileSortOrder,
    pub sidebar_rows: Vec<SidebarRow>,
    pub sidebar_scroll_handle: UniformListScrollHandle,
    pub editor_mode: EditorMode,
    pub yaml_collapsed: bool,
    pub prop_adding: bool,
    pub prop_new_key: TextInputState,
    pub prop_new_val: TextInputState,
    pub prop_edit_idx: Option<usize>,
    pub prop_edit_val: TextInputState,

    pub collapsed_folders: BTreeSet<String>,
    pub pinned_section_collapsed: bool,
    pub selected_files: BTreeSet<String>,
    pub selection_anchor: Option<String>,
    pub selected_tag: Option<String>,
    pub rename_target: Option<String>,
    pub rename_is_folder: bool,
    pub rename_input: TextInputState,

    pub tabs: Vec<OpenTab>,
    pub active_tab: Option<usize>,
    pub tab_bar_scroll_handle: ScrollHandle,
    pub preview_parse_gen: u64,
    pub auto_save_gen: u64,
    pub preview_dragging: bool,
    pub text_input_dragging: Option<InputFocus>,
    pub context_menu: Option<FloatingContextMenu>,

    // Slash (`/`) quick-insert command popup
    pub slash_open: bool,
    pub slash_query: String,
    pub slash_selected: usize,
    pub slash_start_col: usize,

    // Interactive Visual Table Editor active cell: (table_start_row, row_in_table [0=header], col_idx)
    pub table_edit_cell: Option<(usize, usize, usize)>,
    pub table_cell_input: TextInputState,

    // WebDAV / Git Sync & Conflict Resolution
    pub sync_in_progress: bool,
    pub sync_progress_text: Option<String>,
    pub sync_last_summary: Option<String>,
    pub sync_last_error: Option<String>,
    pub sync_logs: Vec<(String, String, bool)>,
    pub sync_history: Vec<SyncHistoryEntry>,
    pub sync_log_open: bool,
    pub sync_popover_open: bool,
    pub sync_btn_hovered: bool,
    pub sync_popover_hovered: bool,
    pub sync_popover_gen: u64,
    pub pending_conflicts: Vec<SyncConflict>,

    // Right-side AI Chat Sidebar (persisted as JSONL in `<vault>/.mid/chats/*.jsonl`)
    pub ai_sidebar_open: bool,
    pub ai_anim_progress: f32,
    pub ai_anim_gen: u64,
    pub ai_session_id: String,
    pub ai_sessions: Vec<AiSessionSummary>,
    pub ai_history_open: bool,
    pub ai_messages: Vec<AiChatMessage>,
    pub ai_live_tools: Vec<AiToolProgress>,
    pub ai_expanded_tool_msgs: BTreeSet<usize>,
    pub ai_models: Vec<String>,
    pub ai_models_loading: bool,
    pub ai_model_picker_open: bool,
    pub ai_model_scroll_handle: ScrollHandle,
    pub settings_model_dropdown_open: bool,
    pub settings_model_scroll_handle: ScrollHandle,
    pub ai_input: TextInputState,
    pub ai_loading: bool,
    pub ai_selection: Option<(usize, PreviewSelection)>,
    pub ai_layouts: Rc<RefCell<BTreeMap<(usize, usize), (String, TextLayout)>>>,
    pub ai_dragging: bool,

    // Command Palette (Cmd+Shift+P)
    pub palette_open: bool,
    pub palette_query: TextInputState,
    pub palette_selected: usize,
    pub palette_results: Vec<PaletteItem>,
    pub palette_scroll_handle: ScrollHandle,

    // Settings Popup Modal (bottom-right gear / Cmd+,) + live-editable inputs
    pub settings_open: bool,
    pub settings_hidden_input: TextInputState,
    pub settings_device_name: TextInputState,
    pub settings_webdav_url: TextInputState,
    pub settings_webdav_user: TextInputState,
    pub settings_webdav_pass: TextInputState,
    pub settings_webdav_e2ee_pass: TextInputState,
    pub settings_git_remote: TextInputState,
    pub settings_ai_base_url: TextInputState,
    pub settings_ai_api_key: TextInputState,
    pub settings_ai_model: TextInputState,
    pub settings_http_bind: TextInputState,
    pub settings_http_token: TextInputState,
    pub settings_webui_username: TextInputState,
    pub settings_webui_password: TextInputState,

    // Embedded HTTP + Streamable MCP server handle & hot-reload watcher
    pub http_server: Option<HttpServerHandle>,
    pub http_status_msg: Option<String>,

    // Zero-API-quota GitHub Releases auto-updater
    pub update_available: Option<String>,
    pub update_checking: bool,
    pub update_installing: bool,
    pub update_status: Option<String>,

    // Global Search Popup Dialog (Cmd+Shift+F / Search icon)
    pub search_open: bool,
    pub search_gen: u64,
    pub search_loading: bool,
    pub search_query: TextInputState,
    pub search_opts: SearchOptions,
    pub search_hits: Vec<FileSearchHit>,
    pub search_error: Option<String>,
    pub search_selected_file: Option<String>,
    pub search_selected_idx: usize,

    // Todo & Timeline state (backed by any selected `xxx.todo.md` file)
    pub active_todo_rel: Option<String>,
    pub todo_layout: TodoLayout,
    pub todo_sort: TodoSort,
    pub todo_zoom: TimelineZoom,
    pub todo_category_filter: Option<String>,
    pub todo_tag_filter: Option<String>,
    pub todo_show_done: bool,
    pub todo_draft: TodoDraft,
    pub todo_edit_id: Option<String>,
    pub todo_edit_title: TextInputState,
    pub todo_edit_category: TextInputState,
    pub todo_edit_tags: Vec<String>,
    pub todo_edit_custom_tag: TextInputState,
    pub todo_edit_color: TodoColor,

    // Focus, IME anchor & feedback
    pub focus_handle: FocusHandle,
    pub input_focus: InputFocus,
    pub ime_anchor_bounds: Rc<RefCell<Bounds<Pixels>>>,
    pub toast: Option<String>,
    pub toast_gen: u64,
    pub applied_dark_mode: bool,
    pub applied_theme_pref: ThemePref,
}

impl MiDWorkspace {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut config = AppConfig::load();
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let effective_dark = config.theme_pref.resolve_dark(system_dark);
        config.dark_mode = effective_dark;
        let theme_mode = if effective_dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };

        // Install native macOS NSVisualEffectView(Sidebar) vibrancy behind GPUI's Metal view
        let override_dark = match config.theme_pref {
            ThemePref::System => None,
            ThemePref::Light => Some(false),
            ThemePref::Dark => Some(true),
        };
        crate::macos_vibrancy::install_vibrancy(window, effective_dark, override_dark);

        // Live-sync theme & vibrancy whenever macOS/Windows system appearance switches Light <-> Dark!
        let weak = cx.entity().downgrade();
        window
            .observe_window_appearance(move |window, cx| {
                let _ = weak.update(cx, |ws, cx| {
                    ws.sync_theme_with_system(window);
                    cx.notify();
                });
            })
            .detach();

        let vault_path = config
            .last_vault
            .clone()
            .filter(|p| p.exists() && p.is_dir())
            .unwrap_or_else(Vault::default_starter_vault);

        config.set_last_vault(vault_path.clone());
        config.load_vault_settings(&vault_path);
        let assets_folder = config.assets_folder_for(&vault_path);

        let initial_left_w = config
            .left_sidebar_width
            .clamp(LEFT_SIDEBAR_MIN_W, LEFT_SIDEBAR_MAX_W);
        let initial_right_w = config
            .right_sidebar_width
            .clamp(RIGHT_SIDEBAR_MIN_W, RIGHT_SIDEBAR_MAX_W);
        let initial_theme_pref = config.theme_pref;
        let initial_hidden = config.hidden_patterns.join(", ");
        let initial_device_name = config.effective_device_name();
        let initial_dav_url = config.sync.webdav_url.clone();
        let initial_dav_user = config.sync.webdav_user.clone();
        let initial_dav_pass = config.sync.webdav_password.clone();
        let initial_dav_e2ee_pass = config.sync.webdav_e2ee_passphrase.clone();
        let initial_git_remote = config.sync.git_remote.clone();
        let initial_ai_url = config.ai.base_url.clone();
        let initial_ai_key = config.ai.api_key.clone();
        let initial_ai_model = config.ai.model.clone();
        let initial_http_bind = config.http.bind.clone();
        let initial_http_token = config.http.token.clone();
        let initial_webui_username = config.http.webui_username.clone();
        let initial_webui_password = config.http.webui_password.clone();
        let initial_sessions = list_chat_sessions(&vault_path);
        let initial_sync_history = load_sync_history(&vault_path);
        let (initial_session_id, initial_messages) = if let Some(latest) = initial_sessions.first()
        {
            let msgs = load_chat_session(&vault_path, &latest.id);
            (latest.id.clone(), msgs)
        } else {
            (new_session_id(), Vec::new())
        };
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window);

        let mut ws = Self {
            config,
            theme: Theme::for_mode(theme_mode),
            vault: Vault::empty(vault_path.clone(), assets_folder),
            todos: TodoStore {
                file_path: vault_path.join(DEFAULT_TODO_FILENAME),
                items: Vec::new(),
            },
            active_todo_rel: None,
            vault_load_gen: 0,
            vault_loading: true,
            index_progress: None,
            nav: ActiveNav::Notes,
            sidebar_tab: SidebarTab::Files,
            sidebar_visible: true,
            sidebar_anim_progress: 1.0,
            sidebar_anim_gen: 0,
            left_sidebar_width: initial_left_w,
            right_sidebar_width: initial_right_w,
            resizing_side: None,
            resize_start_x: 0.0,
            resize_start_width: 0.0,
            sidebar_filter: TextInputState::default(),
            file_sort: FileSortOrder::ModifiedDesc,
            sidebar_rows: Vec::new(),
            sidebar_scroll_handle: UniformListScrollHandle::new(),
            editor_mode: EditorMode::Edit,
            yaml_collapsed: false,
            prop_adding: false,
            prop_new_key: TextInputState::default(),
            prop_new_val: TextInputState::default(),
            prop_edit_idx: None,
            prop_edit_val: TextInputState::default(),
            collapsed_folders: BTreeSet::new(),
            pinned_section_collapsed: false,
            selected_files: BTreeSet::new(),
            selection_anchor: None,
            selected_tag: None,
            rename_target: None,
            rename_is_folder: false,
            rename_input: TextInputState::default(),
            tabs: Vec::new(),
            active_tab: None,
            tab_bar_scroll_handle: ScrollHandle::new(),
            preview_parse_gen: 0,
            auto_save_gen: 0,
            preview_dragging: false,
            text_input_dragging: None,
            context_menu: None,
            slash_open: false,
            slash_query: String::new(),
            slash_selected: 0,
            slash_start_col: 0,
            table_edit_cell: None,
            table_cell_input: TextInputState::default(),
            sync_in_progress: false,
            sync_progress_text: None,
            sync_last_summary: initial_sync_history
                .first()
                .filter(|e| e.success)
                .map(|e| e.summary.clone()),
            sync_last_error: initial_sync_history
                .first()
                .filter(|e| !e.success)
                .map(|e| e.summary.clone()),
            sync_logs: Vec::new(),
            sync_history: initial_sync_history,
            sync_log_open: false,
            sync_popover_open: false,
            sync_btn_hovered: false,
            sync_popover_hovered: false,
            sync_popover_gen: 0,
            pending_conflicts: Vec::new(),
            ai_sidebar_open: false,
            ai_anim_progress: 0.0,
            ai_anim_gen: 0,
            ai_session_id: initial_session_id,
            ai_sessions: initial_sessions,
            ai_history_open: false,
            ai_messages: initial_messages,
            ai_live_tools: Vec::new(),
            ai_expanded_tool_msgs: BTreeSet::new(),
            ai_models: Vec::new(),
            ai_models_loading: false,
            ai_model_picker_open: false,
            ai_model_scroll_handle: ScrollHandle::new(),
            settings_model_dropdown_open: false,
            settings_model_scroll_handle: ScrollHandle::new(),
            ai_input: TextInputState::new_multiline(""),
            ai_loading: false,
            ai_selection: None,
            ai_layouts: Rc::new(RefCell::new(BTreeMap::new())),
            ai_dragging: false,
            palette_open: false,
            palette_query: TextInputState::default(),
            palette_selected: 0,
            palette_results: Vec::new(),
            palette_scroll_handle: ScrollHandle::new(),
            settings_open: false,
            settings_hidden_input: TextInputState::new(initial_hidden),
            settings_device_name: TextInputState::new(initial_device_name),
            settings_webdav_url: TextInputState::new(initial_dav_url),
            settings_webdav_user: TextInputState::new(initial_dav_user),
            settings_webdav_pass: TextInputState::new(initial_dav_pass),
            settings_webdav_e2ee_pass: TextInputState::new(initial_dav_e2ee_pass),
            settings_git_remote: TextInputState::new(initial_git_remote),
            settings_ai_base_url: TextInputState::new(initial_ai_url),
            settings_ai_api_key: TextInputState::new(initial_ai_key),
            settings_ai_model: TextInputState::new(initial_ai_model),
            settings_http_bind: TextInputState::new(initial_http_bind),
            settings_http_token: TextInputState::new(initial_http_token),
            settings_webui_username: TextInputState::new(initial_webui_username),
            settings_webui_password: TextInputState::new(initial_webui_password),
            http_server: None,
            http_status_msg: None,
            update_available: None,
            update_checking: false,
            update_installing: false,
            update_status: None,
            search_open: false,
            search_gen: 0,
            search_loading: false,
            search_query: TextInputState::default(),
            search_opts: SearchOptions::default(),
            search_hits: Vec::new(),
            search_error: None,
            search_selected_file: None,
            search_selected_idx: 0,
            todo_layout: TodoLayout::Split,
            todo_sort: TodoSort::StartTimeAsc,
            todo_zoom: TimelineZoom::Week,
            todo_category_filter: None,
            todo_tag_filter: None,
            todo_show_done: true,
            todo_draft: TodoDraft::default(),
            todo_edit_id: None,
            todo_edit_title: TextInputState::default(),
            todo_edit_category: TextInputState::default(),
            todo_edit_tags: Vec::new(),
            todo_edit_custom_tag: TextInputState::default(),
            todo_edit_color: TodoColor::Blue,
            focus_handle,
            input_focus: InputFocus::Editor,
            ime_anchor_bounds: Rc::new(RefCell::new(Bounds::default())),
            toast: Some("Loading vault in background...".to_string()),
            toast_gen: 0,
            applied_dark_mode: theme_mode == ThemeMode::Dark,
            applied_theme_pref: initial_theme_pref,
        };

        ws.start_vault_load(vault_path, cx);
        ws.restart_http_server(cx);
        ws.schedule_startup_update_check(cx);
        ws
    }

    pub fn effective_language(&self) -> Language {
        self.config.language_pref.resolve()
    }

    pub fn tr(&self, key: &str) -> &'static str {
        self.effective_language().tr(key)
    }

    pub fn sort_label(&self, order: FileSortOrder) -> &'static str {
        match order {
            FileSortOrder::ModifiedDesc => self.tr("sort.modified"),
            FileSortOrder::CreatedDesc => self.tr("sort.created"),
            FileSortOrder::NameAsc => self.tr("sort.name"),
        }
    }

    pub fn kind_label(&self, kind: NoteKind) -> &'static str {
        match kind {
            NoteKind::Markdown => self.tr("editor.markdown"),
            NoteKind::PlainText => self.tr("editor.plain_text"),
            NoteKind::Todo => self.tr("editor.todo"),
        }
    }

    pub fn is_viewing_todos(&self) -> bool {
        self.nav == ActiveNav::Todos
            || (self.nav == ActiveNav::Notes
                && self
                    .active_tab_ref()
                    .is_some_and(|t| t.kind == NoteKind::Todo))
    }

    pub fn activate_todo_file(&mut self, rel_path: &str) {
        let Some(abs_path) = self.vault.note(rel_path).map(|n| n.abs_path.clone()) else {
            return;
        };
        if self.active_todo_rel.as_deref() != Some(rel_path) {
            self.todos = TodoStore::load_from_file(abs_path);
            self.active_todo_rel = Some(rel_path.to_string());
            self.todo_category_filter = None;
            self.todo_tag_filter = None;
        }
    }

    pub fn sync_active_todo_to_vault(&mut self) {
        if let Some(rel) = self.active_todo_rel.clone() {
            let md = self.todos.render_markdown();
            let _ = self.vault.update_note_content(&rel, md);
        }
    }

    pub fn select_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.flush_dirty_tabs_silently();
        self.slash_open = false;
        self.table_edit_cell = None;
        self.nav = ActiveNav::Notes;
        self.active_tab = Some(idx);
        self.tab_bar_scroll_handle.scroll_to_item(idx);
        if self.tabs[idx].kind == NoteKind::Todo {
            let rel = self.tabs[idx].rel_path.clone();
            self.activate_todo_file(&rel);
            self.input_focus = InputFocus::TodoTitle;
        } else {
            self.input_focus = InputFocus::Editor;
            if self.editor_mode == EditorMode::View {
                let vault = &self.vault;
                self.tabs[idx].ensure_preview_cache(vault);
            }
        }
        self.persist_open_tabs_state();
    }

    pub fn ensure_sidebar_open(&mut self) {
        self.sidebar_visible = true;
        self.sidebar_anim_gen = self.sidebar_anim_gen.wrapping_add(1);
        self.sidebar_anim_progress = 1.0;
    }

    pub fn create_and_rename_todo_file(&mut self, cx: &mut Context<Self>) {
        self.create_todo_in_folder(None, cx);
    }

    pub fn create_todo_in_folder(&mut self, folder_rel: Option<&str>, cx: &mut Context<Self>) {
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        self.sidebar_filter.clear();
        if let Some(dir) = folder_rel {
            self.collapsed_folders.remove(dir);
        }

        match self.vault.create_todo_in_folder(folder_rel, self.file_sort) {
            Ok(created_rel) => {
                self.rebuild_sidebar_rows();
                self.open_note(&created_rel, None);
                self.start_renaming(&created_rel);
                if let Some(row_idx) = self.sidebar_rows.iter().position(|r| {
                    matches!(r, SidebarRow::File { rel_path, .. } if rel_path == &created_rel)
                }) {
                    self.sidebar_scroll_handle
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn create_and_rename_folder(&mut self, parent_rel: Option<&str>, cx: &mut Context<Self>) {
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        self.sidebar_filter.clear();
        if let Some(dir) = parent_rel {
            self.collapsed_folders.remove(dir);
        }

        match self.vault.create_folder(parent_rel, self.file_sort) {
            Ok(created_rel) => {
                self.rebuild_sidebar_rows();
                self.start_renaming_folder(&created_rel);
                if let Some(row_idx) = self.sidebar_rows.iter().position(|r| {
                    matches!(r, SidebarRow::Folder { rel_path, .. } if rel_path == &created_rel)
                }) {
                    self.sidebar_scroll_handle
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    /// Native popup menu on macOS (`NSMenu`), and crisp GPUI floating context menu on Windows/Linux!
    pub fn open_context_menu(
        &mut self,
        pos: Point<Pixels>,
        entries: Vec<NativeMenuEntry>,
        target: ContextMenuTarget,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ns_view_addr) = extract_ns_view_addr(window) {
            let win_handle = window.window_handle();
            cx.spawn(async move |this, cx| {
                let chosen = popup_native_menu_unborrowed(ns_view_addr, pos, &entries);
                let Some(chosen) = chosen else {
                    return;
                };
                let _ = cx.update_window(win_handle, |_, window, cx| {
                    let _ = this.update(cx, |ws, cx| {
                        ws.dispatch_context_menu(target, chosen, window, cx);
                        cx.notify();
                    });
                });
            })
            .detach();
        } else {
            self.context_menu = Some(FloatingContextMenu {
                pos,
                entries,
                target,
            });
            cx.notify();
        }
    }

    pub fn dispatch_context_menu(
        &mut self,
        target: ContextMenuTarget,
        chosen: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            ContextMenuTarget::AddMenu => match chosen {
                1 => self.create_note_in_folder(None, cx),
                2 => self.create_txt_in_folder(None, cx),
                3 => self.create_todo_in_folder(None, cx),
                4 => self.create_and_rename_folder(None, cx),
                _ => {}
            },
            ContextMenuTarget::SortMenu => {
                let next = match chosen {
                    1 => FileSortOrder::ModifiedDesc,
                    2 => FileSortOrder::CreatedDesc,
                    3 => FileSortOrder::NameAsc,
                    _ => return,
                };
                self.set_file_sort(next, cx);
            }
            ContextMenuTarget::SidebarFolder(folder) => match chosen {
                1 => self.create_note_in_folder(Some(&folder), cx),
                2 => self.create_txt_in_folder(Some(&folder), cx),
                3 => self.create_todo_in_folder(Some(&folder), cx),
                4 => self.create_and_rename_folder(Some(&folder), cx),
                5 => self.start_renaming_folder(&folder),
                6 => {
                    let abs = self.vault.root.join(&folder);
                    reveal_in_file_manager(&abs);
                }
                7 => self.confirm_delete_folder(folder, window, cx),
                _ => {}
            },
            ContextMenuTarget::SidebarTag(tag) => match chosen {
                1 => self.create_note_with_tag(&tag, false, cx),
                2 => self.create_note_with_tag(&tag, true, cx),
                3 => {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!("#{}", tag)));
                    self.notify_toast(format!("Copied #{}", tag), cx);
                }
                _ => {}
            },
            ContextMenuTarget::SidebarFile(rel) => match chosen {
                1 => self.open_note(&rel, None),
                2 => self.start_renaming(&rel),
                8 => self.toggle_pin_note(&rel, cx),
                3 => {
                    let added = self.vault.toggle_bookmark(&rel);
                    self.notify_toast(
                        if added {
                            format!("Bookmarked {}", rel)
                        } else {
                            format!("Unbookmarked {}", rel)
                        },
                        cx,
                    );
                }
                4 => {
                    cx.write_to_clipboard(ClipboardItem::new_string(rel));
                    self.notify_toast("Copied relative path", cx);
                }
                5 => {
                    if let Some(note) = self.vault.note(&rel) {
                        reveal_in_file_manager(&note.abs_path);
                    }
                }
                6 => self.create_and_rename_note(cx),
                9 => self.create_txt_in_folder(None, cx),
                7 => self.confirm_delete_note(rel, window, cx),
                _ => {}
            },
            ContextMenuTarget::SidebarMultiFiles(files) => match chosen {
                1 => self.confirm_delete_notes(files, window, cx),
                2 => {
                    let all_pinned = files.iter().all(|f| self.vault.pins.contains(f));
                    for f in &files {
                        let is_p = self.vault.pins.contains(f);
                        if all_pinned == is_p {
                            self.vault.toggle_pin(f, self.file_sort);
                        }
                    }
                    self.rebuild_sidebar_rows();
                    let msg = match (self.effective_language(), all_pinned) {
                        (Language::Zh, false) => format!("已置顶 {} 篇笔记", files.len()),
                        (Language::Zh, true) => format!("已取消置顶 {} 篇笔记", files.len()),
                        (Language::En, false) => format!("Pinned {} notes", files.len()),
                        (Language::En, true) => format!("Unpinned {} notes", files.len()),
                    };
                    self.notify_toast(msg, cx);
                }
                3 => {
                    self.selected_files.clear();
                    self.selection_anchor = None;
                }
                _ => {}
            },
            ContextMenuTarget::Preview(rel) => match chosen {
                1 => self.handle_copy(cx),
                2 => {
                    if let Some(tab) = self.active_tab_ref() {
                        cx.write_to_clipboard(ClipboardItem::new_string(tab.cached_raw.clone()));
                        self.notify_toast("Copied full note", cx);
                    }
                }
                3 => {
                    if let Some(tab) = self.active_tab_mut() {
                        tab.select_all_preview();
                    }
                }
                4 => self.set_editor_mode(EditorMode::Edit),
                10 => self.toggle_pin_note(&rel, cx),
                6 => {
                    let added = self.vault.toggle_bookmark(&rel);
                    self.notify_toast(
                        if added {
                            format!("Bookmarked {}", rel)
                        } else {
                            format!("Removed bookmark {}", rel)
                        },
                        cx,
                    );
                }
                7 => {
                    cx.write_to_clipboard(ClipboardItem::new_string(rel));
                    self.notify_toast("Copied note path", cx);
                }
                8 => self.reveal_active_in_finder(cx),
                9 => self.confirm_delete_note(rel, window, cx),
                _ => {}
            },
            ContextMenuTarget::Editor(rel) => match chosen {
                1 => self.handle_cut(cx),
                2 => self.handle_copy(cx),
                3 => self.handle_paste(cx),
                4 => self.paste_image_explicit(cx),
                5 => {
                    if let Some(idx) = self.active_tab {
                        self.tabs[idx].buffer.undo();
                        self.sync_active_tab_after_edit(cx);
                    }
                }
                6 => {
                    if let Some(idx) = self.active_tab {
                        self.tabs[idx].buffer.redo();
                        self.sync_active_tab_after_edit(cx);
                    }
                }
                7 => self.save_and_sync(cx),
                12 => self.toggle_pin_note(&rel, cx),
                8 => {
                    let added = self.vault.toggle_bookmark(&rel);
                    self.notify_toast(
                        if added {
                            format!("Bookmarked {}", rel)
                        } else {
                            format!("Removed bookmark {}", rel)
                        },
                        cx,
                    );
                }
                9 => self.toggle_vim(cx),
                10 => self.reveal_active_in_finder(cx),
                11 => self.confirm_delete_note(rel, window, cx),
                _ => {}
            },
            ContextMenuTarget::Tab(idx) => match chosen {
                1 => self.close_tab(idx),
                2 => self.close_other_tabs(idx),
                3 => self.close_tabs_to_right(idx),
                4 => self.close_all_tabs(),
                _ => {}
            },
            ContextMenuTarget::TextInput(focus) => {
                self.focus_handle.focus(window);
                self.input_focus = focus;
                match chosen {
                    1 => self.handle_cut(cx),
                    2 => self.handle_copy(cx),
                    3 => self.handle_paste(cx),
                    4 => self.handle_select_all(),
                    _ => {}
                }
            }
            ContextMenuTarget::AiMessage(msg_idx) => match chosen {
                1 => {
                    if let Some(sel) = self.selected_ai_text() {
                        cx.write_to_clipboard(ClipboardItem::new_string(sel));
                        let msg = self.tr("ai.copied");
                        self.notify_toast(msg, cx);
                    }
                }
                2 => {
                    if let Some(msg) = self.ai_messages.get(msg_idx) {
                        cx.write_to_clipboard(ClipboardItem::new_string(msg.content.clone()));
                        let toast = self.tr("ai.copied");
                        self.notify_toast(toast, cx);
                    }
                }
                _ => {}
            },
            ContextMenuTarget::TodoItem { id, categories } => match chosen {
                1 => self.start_editing_todo(&id, InputFocus::TodoEditTitle, window),
                2 => {
                    self.todos.toggle_done(&id);
                    self.sync_active_todo_to_vault();
                }
                3 => self.start_editing_todo(&id, InputFocus::TodoEditCategory, window),
                4 => {
                    self.todos.cycle_color(&id);
                    self.sync_active_todo_to_vault();
                }
                5 => {
                    self.todos.delete(&id);
                    self.sync_active_todo_to_vault();
                }
                10..=19 => {
                    let tag_idx = chosen - 10;
                    if let Some(&tag) = crate::todo::PRESET_TAGS.get(tag_idx) {
                        self.todos.toggle_tag(&id, tag);
                        self.sync_active_todo_to_vault();
                    }
                }
                20..=99 => {
                    let cat_idx = chosen - 20;
                    if let Some(cat) = categories.get(cat_idx) {
                        self.todos.set_category(&id, cat.clone());
                        self.sync_active_todo_to_vault();
                    }
                }
                _ => {}
            },
        }
    }

    pub fn show_todo_context_menu(
        &mut self,
        todo_id: &str,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(item) = self.todos.get(todo_id).cloned() else {
            return;
        };
        let categories = self.todos.categories();
        let mut entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.edit_todo"), "", true),
            NativeMenuEntry::item(
                2,
                if item.done {
                    self.tr("ctx.mark_active")
                } else {
                    self.tr("ctx.mark_done")
                },
                "",
                true,
            ),
            NativeMenuEntry::separator(),
        ];

        // Quick 1-click preset tag toggles
        for (ti, &tag) in crate::todo::PRESET_TAGS.iter().enumerate() {
            let has_tag = item.tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
            entries.push(NativeMenuEntry::checked_item(
                10 + ti,
                format!("#{}", tag),
                has_tag,
            ));
        }

        // Quick 1-click category switcher + custom category edit
        entries.push(NativeMenuEntry::separator());
        for (ci, cat) in categories.iter().take(12).enumerate() {
            let is_cur = item.category.eq_ignore_ascii_case(cat);
            entries.push(NativeMenuEntry::checked_item(
                20 + ci,
                format!("{} {}", self.tr("todo.category"), cat),
                is_cur,
            ));
        }
        entries.push(NativeMenuEntry::item(
            3,
            self.tr("ctx.change_category"),
            "",
            true,
        ));
        entries.push(NativeMenuEntry::separator());
        entries.push(NativeMenuEntry::item(4, self.tr("ctx.cycle_color"), "", true));
        entries.push(NativeMenuEntry::item(5, self.tr("ctx.delete_todo"), "", true));

        self.open_context_menu(
            pos,
            entries,
            ContextMenuTarget::TodoItem {
                id: item.id,
                categories,
            },
            window,
            cx,
        );
    }

    pub fn start_editing_todo(
        &mut self,
        todo_id: &str,
        initial_focus: InputFocus,
        window: &mut Window,
    ) {
        let Some(item) = self.todos.get(todo_id).cloned() else {
            return;
        };
        self.todo_edit_id = Some(item.id);
        self.todo_edit_title.set_text(item.title);
        self.todo_edit_category.set_text(item.category);
        self.todo_edit_tags = item.tags;
        self.todo_edit_custom_tag.clear();
        self.todo_edit_color = item.color;
        self.focus_handle.focus(window);
        self.input_focus = initial_focus;
    }

    pub fn commit_edit_todo(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.todo_edit_id.take() else {
            return;
        };
        let title = self.todo_edit_title.text.trim().to_string();
        let category = self.todo_edit_category.text.trim().to_string();
        let mut tags = self.todo_edit_tags.clone();
        for extra in self.todo_edit_custom_tag.text.split([',', ' ', ';']) {
            let clean = extra.trim().trim_start_matches('#');
            if !clean.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
                tags.push(clean.to_string());
            }
        }
        if self
            .todos
            .update_item(&id, title, category, tags, self.todo_edit_color)
        {
            self.sync_active_todo_to_vault();
            self.notify_toast(self.tr("todo.save_changes"), cx);
        }
        self.input_focus = if self.nav == ActiveNav::Todos {
            InputFocus::TodoTitle
        } else {
            InputFocus::Editor
        };
    }

    pub fn cancel_edit_todo(&mut self) {
        self.todo_edit_id = None;
        self.input_focus = if self.nav == ActiveNav::Todos {
            InputFocus::TodoTitle
        } else {
            InputFocus::Editor
        };
    }

    pub fn show_tab_context_menu(
        &mut self,
        tab_idx: usize,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if tab_idx >= self.tabs.len() {
            return;
        }
        let has_others = self.tabs.len() > 1;
        let has_right = tab_idx + 1 < self.tabs.len();
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.close_tab"), "w", true),
            NativeMenuEntry::item(2, self.tr("ctx.close_other_tabs"), "", has_others),
            NativeMenuEntry::item(3, self.tr("ctx.close_tabs_right"), "", has_right),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(4, self.tr("ctx.close_all_tabs"), "", !self.tabs.is_empty()),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::Tab(tab_idx), window, cx);
    }

    pub fn show_text_input_context_menu(
        &mut self,
        focus: InputFocus,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window);
        self.input_focus = focus;
        let has_text = self
            .focused_text_input_mut()
            .map(|inp| !inp.is_empty())
            .unwrap_or(false);
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.cut"), "x", has_text),
            NativeMenuEntry::item(2, self.tr("ctx.copy"), "c", has_text),
            NativeMenuEntry::item(3, self.tr("ctx.paste"), "v", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(4, self.tr("ctx.select_all"), "a", has_text),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::TextInput(focus), window, cx);
    }

    pub fn show_ai_message_context_menu(
        &mut self,
        msg_idx: usize,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let has_sel = self
            .ai_selection
            .filter(|(m, s)| *m == msg_idx && !s.is_empty())
            .is_some();
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.copy"), "c", has_sel),
            NativeMenuEntry::item(2, self.tr("ctx.copy_message"), "", true),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::AiMessage(msg_idx), window, cx);
    }

    pub fn text_input_mouse_down(
        &mut self,
        focus: InputFocus,
        masked: bool,
        event: &MouseDownEvent,
        window: &mut Window,
    ) {
        let was_focused = self.input_focus == focus;
        self.focus_handle.focus(window);
        self.input_focus = focus;
        self.context_menu = None;
        if let Some(inp) = self.focused_text_input_mut() {
            if !masked || was_focused || inp.is_empty() {
                if inp.handle_mouse_down(event.position, event.click_count, event.modifiers.shift) {
                    self.text_input_dragging = Some(focus);
                } else {
                    self.text_input_dragging = None;
                }
            } else {
                // Masked input was unfocused (showing bullet dots): focus and place cursor at end
                inp.cursor = inp.char_len();
                inp.anchor = None;
                self.text_input_dragging = None;
            }
        }
    }

    pub fn selected_ai_text(&self) -> Option<String> {
        let (msg_idx, sel) = self.ai_selection?;
        if sel.is_empty() {
            return None;
        }
        let (start, end) = sel.ordered();
        let layouts = self.ai_layouts.borrow();
        let mut parts = Vec::new();
        for ((m, b_idx), (text, _)) in layouts.iter() {
            if *m != msg_idx || *b_idx < start.block_idx || *b_idx > end.block_idx {
                continue;
            }
            let s = if *b_idx == start.block_idx {
                clamp_char_boundary(text, start.byte_offset)
            } else {
                0
            };
            let e = if *b_idx == end.block_idx {
                clamp_char_boundary(text, end.byte_offset)
            } else {
                text.len()
            };
            if s < e {
                parts.push(text[s..e].to_string());
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("\n"))
        }
    }

    pub fn hit_test_ai_message(&self, msg_idx: usize, pos: Point<Pixels>) -> Option<PreviewPos> {
        let layouts = self.ai_layouts.borrow();
        let mut best: Option<(f32, f32, PreviewPos)> = None;
        for ((m, b_idx), (text, layout)) in layouts.iter() {
            if *m != msg_idx {
                continue;
            }
            let bounds = layout.bounds();
            if bounds.size.width <= px(0.0) && bounds.size.height <= px(0.0) {
                continue;
            }
            let dy = if pos.y < bounds.top() {
                f32::from(bounds.top() - pos.y)
            } else if pos.y > bounds.bottom() {
                f32::from(pos.y - bounds.bottom())
            } else {
                0.0
            };
            let dx = if pos.x < bounds.left() {
                f32::from(bounds.left() - pos.x)
            } else if pos.x > bounds.right() {
                f32::from(pos.x - bounds.right())
            } else {
                0.0
            };
            let offset = if dy == 0.0 && pos.x < bounds.left() {
                0
            } else if dy == 0.0 && pos.x > bounds.right() {
                text.len()
            } else {
                match layout.index_for_position(pos) {
                    Ok(ix) | Err(ix) => clamp_char_boundary(text, ix),
                }
            };
            let cand = PreviewPos {
                block_idx: *b_idx,
                byte_offset: offset,
            };
            if dy == 0.0 && dx == 0.0 {
                return Some(cand);
            }
            if best.is_none_or(|(bdy, bdx, _)| {
                dy < bdy - 0.5 || ((dy - bdy).abs() <= 0.5 && dx < bdx)
            }) {
                best = Some((dy, dx, cand));
            }
        }
        best.map(|(_, _, p)| p)
    }

    /// Popup menu for the `+` (Add) button: Note (.md), Plain Text (.txt), Todo Note, or Folder.
    pub fn show_add_menu(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.new_note"), "n", true),
            NativeMenuEntry::item(2, self.tr("ctx.new_txt_note"), "", true),
            NativeMenuEntry::item(3, self.tr("ctx.new_todo_note"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(4, self.tr("ctx.new_folder"), "", true),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::AddMenu, window, cx);
    }

    /// Apply structured YAML property changes to the active Markdown note and save.
    fn apply_active_note_frontmatter(&mut self, fields: Vec<YamlField>, cx: &mut Context<Self>) {
        let Some(idx) = self.active_tab else {
            return;
        };
        if self.tabs[idx].kind != NoteKind::Markdown {
            return;
        }
        let current_doc = self.tabs[idx].buffer.to_text();
        let next_doc = update_frontmatter_fields(&current_doc, &fields);
        self.tabs[idx].buffer.replace_all_text(&next_doc);
        self.tabs[idx].ensure_meta_cache();
        if self.editor_mode != EditorMode::Edit {
            let vault = &self.vault;
            self.tabs[idx].ensure_preview_cache(vault);
        }
        self.save_active_note(cx);
    }

    pub fn start_add_property(&mut self) {
        self.yaml_collapsed = false;
        self.prop_edit_idx = None;
        self.prop_adding = true;
        self.prop_new_key.clear();
        self.prop_new_val.clear();
        self.input_focus = InputFocus::PropNewKey;
    }

    pub fn cancel_property_edit(&mut self) {
        self.prop_adding = false;
        self.prop_edit_idx = None;
        self.prop_new_key.clear();
        self.prop_new_val.clear();
        self.prop_edit_val.clear();
        self.input_focus = InputFocus::Editor;
    }

    pub fn commit_add_property(&mut self, cx: &mut Context<Self>) {
        let key = self.prop_new_key.text.trim().to_string();
        let val_raw = self.prop_new_val.text.trim().to_string();
        if key.is_empty() {
            self.cancel_property_edit();
            return;
        }
        let mut fields = self
            .active_tab_ref()
            .and_then(|t| t.cached_frontmatter.as_ref())
            .map(|fm| fm.fields.clone())
            .unwrap_or_default();

        let is_list_key = key.eq_ignore_ascii_case("tags")
            || key.eq_ignore_ascii_case("tag")
            || key.eq_ignore_ascii_case("aliases");
        let parsed_val = if is_list_key || val_raw.contains(',') || val_raw.contains('，') {
            let items: Vec<String> = val_raw
                .split([',', '，'])
                .map(|s| s.trim().trim_start_matches('#').to_string())
                .filter(|s| !s.is_empty())
                .collect();
            YamlDisplayValue::List(items)
        } else {
            YamlDisplayValue::Scalar(val_raw)
        };

        if let Some(existing) = fields.iter_mut().find(|f| f.key == key) {
            existing.value = parsed_val;
        } else {
            fields.push(YamlField {
                key,
                value: parsed_val,
            });
        }

        self.cancel_property_edit();
        self.apply_active_note_frontmatter(fields, cx);
    }

    pub fn start_edit_property(&mut self, idx: usize) {
        let Some(field) = self
            .active_tab_ref()
            .and_then(|t| t.cached_frontmatter.as_ref())
            .and_then(|fm| fm.fields.get(idx))
            .cloned()
        else {
            return;
        };
        let text = match field.value {
            YamlDisplayValue::Scalar(s) => s,
            YamlDisplayValue::List(items) => items.join(", "),
        };
        self.prop_adding = false;
        self.prop_edit_idx = Some(idx);
        self.prop_edit_val.set_text(text);
        self.input_focus = InputFocus::PropEditVal;
    }

    pub fn commit_edit_property(&mut self, cx: &mut Context<Self>) {
        let Some(edit_idx) = self.prop_edit_idx.take() else {
            return;
        };
        let val_raw = self.prop_edit_val.text.trim().to_string();
        self.prop_edit_val.clear();
        self.input_focus = InputFocus::Editor;

        let mut fields = self
            .active_tab_ref()
            .and_then(|t| t.cached_frontmatter.as_ref())
            .map(|fm| fm.fields.clone())
            .unwrap_or_default();
        let Some(field) = fields.get_mut(edit_idx) else {
            return;
        };
        let is_list = matches!(field.value, YamlDisplayValue::List(_))
            || field.key.eq_ignore_ascii_case("tags")
            || field.key.eq_ignore_ascii_case("tag")
            || field.key.eq_ignore_ascii_case("aliases")
            || val_raw.contains(',')
            || val_raw.contains('，');
        field.value = if is_list {
            let items: Vec<String> = val_raw
                .split([',', '，'])
                .map(|s| s.trim().trim_start_matches('#').to_string())
                .filter(|s| !s.is_empty())
                .collect();
            YamlDisplayValue::List(items)
        } else {
            YamlDisplayValue::Scalar(val_raw)
        };

        self.apply_active_note_frontmatter(fields, cx);
    }

    pub fn delete_property(&mut self, idx: usize, cx: &mut Context<Self>) {
        let mut fields = self
            .active_tab_ref()
            .and_then(|t| t.cached_frontmatter.as_ref())
            .map(|fm| fm.fields.clone())
            .unwrap_or_default();
        if idx < fields.len() {
            fields.remove(idx);
            self.cancel_property_edit();
            self.apply_active_note_frontmatter(fields, cx);
        }
    }

    pub fn remove_property_list_item(
        &mut self,
        field_idx: usize,
        item_idx: usize,
        cx: &mut Context<Self>,
    ) {
        let mut fields = self
            .active_tab_ref()
            .and_then(|t| t.cached_frontmatter.as_ref())
            .map(|fm| fm.fields.clone())
            .unwrap_or_default();
        if let Some(field) = fields.get_mut(field_idx) {
            if let YamlDisplayValue::List(ref mut items) = field.value {
                if item_idx < items.len() {
                    items.remove(item_idx);
                    self.apply_active_note_frontmatter(fields, cx);
                }
            }
        }
    }

    pub fn set_language_pref(&mut self, pref: LanguagePref, cx: &mut Context<Self>) {
        if self.config.language_pref == pref {
            return;
        }
        self.config.language_pref = pref;
        self.config.save();
        let resolved = pref.resolve();
        cx.set_menus(actions::build_app_menus(resolved));
        if self.palette_open {
            self.refresh_palette_results();
        }
        let msg = match (pref, resolved) {
            (LanguagePref::System, Language::Zh) => "语言：跟随系统（简体中文）",
            (LanguagePref::System, Language::En) => "Language: System (English)",
            (_, Language::En) => "Language switched to English",
            (_, Language::Zh) => "语言已切换为简体中文",
        };
        self.notify_toast(msg, cx);
    }

    pub fn toggle_language(&mut self, cx: &mut Context<Self>) {
        let next = match self.effective_language() {
            Language::En => LanguagePref::Zh,
            Language::Zh => LanguagePref::En,
        };
        self.set_language_pref(next, cx);
    }

    pub fn set_theme_pref(&mut self, pref: ThemePref, window: &Window) {
        self.config.theme_pref = pref;
        self.sync_theme_with_system(window);
        self.config.save();
    }

    pub fn sync_theme_with_system(&mut self, window: &Window) {
        let system_dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let dark = self.config.theme_pref.resolve_dark(system_dark);
        let override_dark = match self.config.theme_pref {
            ThemePref::System => None,
            ThemePref::Light => Some(false),
            ThemePref::Dark => Some(true),
        };
        self.config.dark_mode = dark;
        self.theme = if dark { Theme::dark() } else { Theme::light() };
        if self.applied_dark_mode != dark || self.applied_theme_pref != self.config.theme_pref {
            self.applied_dark_mode = dark;
            self.applied_theme_pref = self.config.theme_pref;
            crate::macos_vibrancy::update_vibrancy_appearance(window, dark, override_dark);
        }
    }

    pub fn toggle_settings(&mut self) {
        if self.settings_open {
            self.settings_open = false;
            self.settings_model_dropdown_open = false;
        } else {
            self.palette_open = false;
            self.search_open = false;
            self.settings_open = true;
        }
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some(msg.into());
    }

    pub fn notify_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast = Some(msg.into());
        self.toast_gen = self.toast_gen.wrapping_add(1);
        let gen_id = self.toast_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(TOAST_TTL_MS))
                .await;
            let _ = this.update(cx, |ws, cx| {
                if ws.toast_gen == gen_id {
                    ws.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn active_tab_ref(&self) -> Option<&OpenTab> {
        self.active_tab.and_then(|i| self.tabs.get(i))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut OpenTab> {
        self.active_tab.and_then(|i| self.tabs.get_mut(i))
    }

    /// Rebuild cached flattened sidebar rows for O(visible) `uniform_list` rendering,
    /// placing pinned notes in a dedicated collapsible top section without altering folder tree order.
    pub fn rebuild_sidebar_rows(&mut self) {
        self.sidebar_rows.clear();
        let filter = self.sidebar_filter.text.trim().to_lowercase();
        let hidden = &self.config.hidden_patterns;
        if filter.is_empty() {
            // 1. Dedicated collapsible "Pinned" section at the very top (never disturbs folder tree order below!)
            let pinned_notes: Vec<(String, String, NoteKind)> = self
                .vault
                .notes
                .iter()
                .filter(|note| {
                    self.vault.pins.contains(&note.rel_path)
                        && !is_hidden_by_patterns(&note.rel_path, &note.file_name, hidden)
                })
                .map(|note| (note.rel_path.clone(), note.file_name.clone(), note.kind))
                .collect();
            if !pinned_notes.is_empty() {
                self.sidebar_rows.push(SidebarRow::PinnedHeader {
                    count: pinned_notes.len(),
                    collapsed: self.pinned_section_collapsed,
                });
                if !self.pinned_section_collapsed {
                    for (rel_path, file_name, kind) in pinned_notes {
                        self.sidebar_rows.push(SidebarRow::File {
                            rel_path,
                            file_name,
                            kind,
                            depth: 1,
                            in_pinned_section: true,
                        });
                    }
                }
            }
            // 2. Full folder tree & files below in their normal untouched order
            flatten_folder_node(
                &self.vault.tree,
                0,
                &self.collapsed_folders,
                &self.vault,
                hidden,
                &mut self.sidebar_rows,
            );
        } else {
            // Instant fuzzy-filtered flat file list when sidebar filter is active (pinned first!)
            let mut scored: Vec<(bool, i32, usize)> = self
                .vault
                .notes
                .iter()
                .enumerate()
                .filter(|(_, note)| !is_hidden_by_patterns(&note.rel_path, &note.file_name, hidden))
                .filter_map(|(idx, note)| {
                    let s1 = fuzzy_score_lower(&filter, &note.rel_path);
                    let s2 = fuzzy_score_lower(&filter, &note.title);
                    s1.into_iter()
                        .chain(s2)
                        .max()
                        .map(|score| (self.vault.pins.contains(&note.rel_path), score, idx))
                })
                .collect();
            scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
            for (_, _, idx) in scored {
                let note = &self.vault.notes[idx];
                self.sidebar_rows.push(SidebarRow::File {
                    rel_path: note.rel_path.clone(),
                    file_name: note.file_name.clone(),
                    kind: note.kind,
                    depth: 0,
                    in_pinned_section: false,
                });
            }
        }
    }

    pub fn set_file_sort(&mut self, order: FileSortOrder, cx: &mut Context<Self>) {
        self.file_sort = order;
        self.vault.resort(order);
        self.rebuild_sidebar_rows();
        let lbl = self.sort_label(order);
        let msg = match self.effective_language() {
            Language::En => format!("Sorted by {}", lbl),
            Language::Zh => format!("排序方式：{}", lbl),
        };
        self.notify_toast(msg, cx);
    }

    pub fn show_sort_menu(&mut self, pos: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let entries = vec![
            NativeMenuEntry::checked_item(
                1,
                self.tr("sort.modified"),
                self.file_sort == FileSortOrder::ModifiedDesc,
            ),
            NativeMenuEntry::checked_item(
                2,
                self.tr("sort.created"),
                self.file_sort == FileSortOrder::CreatedDesc,
            ),
            NativeMenuEntry::checked_item(
                3,
                self.tr("sort.name"),
                self.file_sort == FileSortOrder::NameAsc,
            ),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::SortMenu, window, cx);
    }

    pub fn toggle_folder_collapsed(&mut self, rel: &str) {
        if self.collapsed_folders.contains(rel) {
            self.collapsed_folders.remove(rel);
        } else {
            self.collapsed_folders.insert(rel.to_string());
        }
        self.rebuild_sidebar_rows();
    }

    pub fn refresh_palette_results(&mut self) {
        self.palette_results = query_palette(
            &self.vault,
            &self.todos,
            &self.palette_query.text,
            self.effective_language(),
        );
        if self.palette_results.is_empty() {
            self.palette_selected = 0;
        } else {
            self.palette_selected = self
                .palette_selected
                .min(self.palette_results.len() - 1);
        }
    }

    pub fn set_editor_mode(&mut self, mode: EditorMode) {
        self.nav = ActiveNav::Notes;
        self.editor_mode = mode;
        if mode == EditorMode::View {
            if let Some(idx) = self.active_tab {
                let vault = &self.vault;
                self.tabs[idx].ensure_preview_cache(vault);
            }
        }
    }

    /// Update tab metadata immediately, schedule debounced silent auto-save (prevents data loss on crash/power loss),
    /// and update preview immediately for small docs or debounced for large docs.
    pub fn sync_active_tab_after_edit(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.active_tab else {
            return;
        };
        self.tabs[idx].ensure_meta_cache();
        self.tabs[idx].scroll_cursor_into_view();
        self.schedule_auto_save(cx);

        if self.editor_mode == EditorMode::Edit {
            return;
        }

        if self.tabs[idx].buffer.lines.len() <= PREVIEW_DEBOUNCE_LINES {
            let vault = &self.vault;
            self.tabs[idx].ensure_preview_cache(vault);
            return;
        }

        self.preview_parse_gen = self.preview_parse_gen.wrapping_add(1);
        let gen_id = self.preview_parse_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(PREVIEW_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |ws, cx| {
                if ws.preview_parse_gen != gen_id {
                    return;
                }
                if let Some(cur_idx) = ws.active_tab {
                    let vault = &ws.vault;
                    ws.tabs[cur_idx].ensure_preview_cache(vault);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Silently flush all dirty open tabs to disk (called by auto-save timer, tab switch, close, and sync).
    pub fn flush_dirty_tabs_silently(&mut self) {
        for tab in &mut self.tabs {
            if tab.kind == NoteKind::Todo || !tab.buffer.dirty {
                continue;
            }
            if tab.kind == NoteKind::Markdown
                && touch_updated_in_lines(&mut tab.buffer.lines, tab.buffer.row)
            {
                tab.buffer.version = tab.buffer.version.wrapping_add(1);
                tab.cached_meta_version = 0;
            }
            let content = tab.buffer.to_text();
            if self.vault.update_note_content(&tab.rel_path, content).is_ok() {
                tab.buffer.dirty = false;
            }
        }
    }

    /// Debounced 600ms silent auto-save so edits are persisted continuously without manual Cmd+S.
    pub fn schedule_auto_save(&mut self, cx: &mut Context<Self>) {
        self.auto_save_gen = self.auto_save_gen.wrapping_add(1);
        let gen_id = self.auto_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(AUTO_SAVE_DEBOUNCE_MS))
                .await;
            let _ = this.update(cx, |ws, cx| {
                if ws.auto_save_gen != gen_id {
                    return;
                }
                ws.flush_dirty_tabs_silently();
                cx.notify();
            });
        })
        .detach();
    }

    /// Bound to `Cmd+S` / `Ctrl+S`: immediately flushes any unsaved edits and triggers WebDAV/Git Sync!
    pub fn save_and_sync(&mut self, cx: &mut Context<Self>) {
        self.flush_dirty_tabs_silently();
        if self.is_viewing_todos() {
            self.todos.save();
            self.sync_active_todo_to_vault();
        }
        if self.config.sync.mode != SyncMode::Off {
            self.trigger_sync(cx);
        } else {
            self.notify_toast(self.tr("editor.autosaved"), cx);
        }
    }

    pub fn update_sync_popover_hover(
        &mut self,
        btn_hovered: Option<bool>,
        pop_hovered: Option<bool>,
        cx: &mut Context<Self>,
    ) {
        if let Some(h) = btn_hovered {
            self.sync_btn_hovered = h;
        }
        if let Some(h) = pop_hovered {
            self.sync_popover_hovered = h;
        }
        self.sync_popover_gen = self.sync_popover_gen.wrapping_add(1);
        if self.sync_btn_hovered || self.sync_popover_hovered {
            self.sync_popover_open = true;
            return;
        }
        let gen_id = self.sync_popover_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let _ = this.update(cx, |ws, cx| {
                if ws.sync_popover_gen == gen_id
                    && !ws.sync_btn_hovered
                    && !ws.sync_popover_hovered
                {
                    ws.sync_popover_open = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sync_mode_label(&self) -> String {
        match self.config.sync.mode {
            SyncMode::Off => "Off".to_string(),
            SyncMode::WebDav if self.config.sync.webdav_e2ee => "WebDAV E2EE".to_string(),
            SyncMode::WebDav => "WebDAV".to_string(),
            SyncMode::Git => "Git".to_string(),
        }
    }

    pub fn push_sync_log(&mut self, msg: impl Into<String>, is_error: bool) {
        let ts = Local::now().format("%H:%M:%S").to_string();
        self.sync_logs.push((ts, msg.into(), is_error));
        if self.sync_logs.len() > 200 {
            let excess = self.sync_logs.len() - 200;
            self.sync_logs.drain(..excess);
        }
    }

    fn apply_sync_progress_event(&mut self, ev: SyncProgressEvent) {
        let display = if ev.total > 0 {
            format!("[{}/{}] {}", ev.done, ev.total, ev.message)
        } else {
            ev.message
        };
        if self.sync_in_progress {
            self.sync_progress_text = Some(display.clone());
        }
        self.push_sync_log(display, ev.is_error);
    }

    /// Run WebDAV or Git sync on the background executor, auto-merging non-overlapping edits and
    /// popping up the manual Conflict Resolution Modal if overlapping edits cannot be auto-merged.
    pub fn trigger_sync(&mut self, cx: &mut Context<Self>) {
        if self.sync_in_progress {
            return;
        }
        if self.config.sync.mode == SyncMode::Off {
            self.notify_toast("Configure WebDAV or Git in Settings first", cx);
            return;
        }
        self.flush_dirty_tabs_silently();
        if self.is_viewing_todos() {
            self.todos.save();
            self.sync_active_todo_to_vault();
        }
        self.sync_in_progress = true;
        self.sync_last_error = None;
        let syncing_label = self.tr("editor.syncing").to_string();
        self.sync_progress_text = Some(syncing_label);
        self.push_sync_log(
            format!("Starting {:?} sync…", self.config.sync.mode),
            false,
        );
        let vault_root = self.vault.root.clone();
        let sync_cfg = self.config.sync.clone();
        let device_name = self.config.effective_device_name();

        let progress_queue: Arc<Mutex<Vec<SyncProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let bg_queue = progress_queue.clone();
        let poll_queue = progress_queue.clone();
        let done_flag = Arc::new(AtomicBool::new(false));
        let bg_done = done_flag.clone();
        let poll_done = done_flag.clone();

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let batch = poll_queue
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                if !batch.is_empty() {
                    let _ = this.update(cx, |ws, cx| {
                        for ev in batch {
                            ws.apply_sync_progress_event(ev);
                        }
                        cx.notify();
                    });
                }
                if poll_done.load(Ordering::Acquire) {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = run_sync_with_progress(&vault_root, &sync_cfg, &device_name, &|ev| {
                        if let Ok(mut q) = bg_queue.lock() {
                            q.push(ev);
                        }
                    });
                    bg_done.store(true, Ordering::Release);
                    r
                })
                .await;

            let remaining = progress_queue
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();

            let _ = this.update(cx, |ws, cx| {
                for ev in remaining {
                    ws.apply_sync_progress_event(ev);
                }
                ws.sync_in_progress = false;
                ws.sync_progress_text = None;
                match res {
                    Ok(report) => {
                        if !report.changed_files.is_empty() {
                            ws.reload_external_changes(&report.changed_files);
                        }
                        ws.sync_last_error = None;
                        ws.sync_last_summary = Some(report.summary.clone());
                        ws.push_sync_log(format!("✓ {}", report.summary), false);
                        let history_entry = SyncHistoryEntry {
                            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            mode: ws.sync_mode_label(),
                            success: true,
                            summary: report.summary.clone(),
                            uploaded: report.uploaded,
                            downloaded: report.downloaded,
                            deleted: report.deleted,
                            auto_merged: report.auto_merged,
                            conflicts: report.conflicts.len(),
                        };
                        ws.sync_history = append_sync_history(&ws.vault.root, history_entry);
                        if !report.conflicts.is_empty() {
                            ws.pending_conflicts = report.conflicts;
                            let msg = format!(
                                "{} — {} conflict(s) require resolution",
                                report.summary,
                                ws.pending_conflicts.len()
                            );
                            ws.push_sync_log(msg.clone(), true);
                            ws.notify_toast(msg, cx);
                        } else {
                            ws.notify_toast(report.summary, cx);
                        }
                    }
                    Err(err) => {
                        ws.sync_last_error = Some(err.clone());
                        ws.push_sync_log(format!("✕ {}", err), true);
                        let history_entry = SyncHistoryEntry {
                            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            mode: ws.sync_mode_label(),
                            success: false,
                            summary: err.clone(),
                            uploaded: 0,
                            downloaded: 0,
                            deleted: 0,
                            auto_merged: 0,
                            conflicts: 0,
                        };
                        ws.sync_history = append_sync_history(&ws.vault.root, history_entry);
                        ws.notify_toast(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn trigger_decrypt_webdav_to_plaintext(&mut self, cx: &mut Context<Self>) {
        if self.sync_in_progress {
            return;
        }
        if self.config.sync.mode != SyncMode::WebDav {
            return;
        }
        if self.config.sync.webdav_e2ee_passphrase.is_empty() {
            self.notify_toast("Enter the current E2EE passphrase first", cx);
            return;
        }
        self.flush_dirty_tabs_silently();
        self.sync_in_progress = true;
        self.sync_last_error = None;
        self.sync_progress_text = Some("Decrypting WebDAV vault…".to_string());
        self.push_sync_log("Starting WebDAV E2EE decrypt to plaintext…", false);
        let vault_root = self.vault.root.clone();
        let sync_cfg = self.config.sync.clone();
        let device_name = self.config.effective_device_name();

        let progress_queue: Arc<Mutex<Vec<SyncProgressEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let bg_queue = progress_queue.clone();
        let poll_queue = progress_queue.clone();
        let done_flag = Arc::new(AtomicBool::new(false));
        let bg_done = done_flag.clone();
        let poll_done = done_flag.clone();

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let batch = poll_queue
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                if !batch.is_empty() {
                    let _ = this.update(cx, |ws, cx| {
                        for ev in batch {
                            ws.apply_sync_progress_event(ev);
                        }
                        cx.notify();
                    });
                }
                if poll_done.load(Ordering::Acquire) {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let r = decrypt_webdav_to_plaintext_with_progress(
                        &vault_root,
                        &sync_cfg,
                        &device_name,
                        &|ev| {
                            if let Ok(mut q) = bg_queue.lock() {
                                q.push(ev);
                            }
                        },
                    );
                    bg_done.store(true, Ordering::Release);
                    r
                })
                .await;

            let remaining = progress_queue
                .lock()
                .map(|mut q| std::mem::take(&mut *q))
                .unwrap_or_default();

            let _ = this.update(cx, |ws, cx| {
                for ev in remaining {
                    ws.apply_sync_progress_event(ev);
                }
                ws.sync_in_progress = false;
                ws.sync_progress_text = None;
                match res {
                    Ok(report) => {
                        if !report.changed_files.is_empty() {
                            ws.reload_external_changes(&report.changed_files);
                        }
                        ws.config.sync.webdav_e2ee = false;
                        let root = ws.vault.root.clone();
                        ws.config.save_vault_settings(&root);
                        ws.sync_last_error = None;
                        ws.sync_last_summary = Some(report.summary.clone());
                        ws.push_sync_log(format!("✓ {}", report.summary), false);
                        let history_entry = SyncHistoryEntry {
                            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            mode: "WebDAV Decrypt".to_string(),
                            success: true,
                            summary: report.summary.clone(),
                            uploaded: report.uploaded,
                            downloaded: report.downloaded,
                            deleted: report.deleted,
                            auto_merged: report.auto_merged,
                            conflicts: report.conflicts.len(),
                        };
                        ws.sync_history = append_sync_history(&ws.vault.root, history_entry);
                        ws.notify_toast(report.summary, cx);
                    }
                    Err(err) => {
                        ws.sync_last_error = Some(err.clone());
                        ws.push_sync_log(format!("✕ {}", err), true);
                        let history_entry = SyncHistoryEntry {
                            timestamp: Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
                            mode: "WebDAV Decrypt".to_string(),
                            success: false,
                            summary: err.clone(),
                            uploaded: 0,
                            downloaded: 0,
                            deleted: 0,
                            auto_merged: 0,
                            conflicts: 0,
                        };
                        ws.sync_history = append_sync_history(&ws.vault.root, history_entry);
                        ws.notify_toast(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn resolve_active_conflict(&mut self, choice: ConflictChoice, cx: &mut Context<Self>) {
        if self.pending_conflicts.is_empty() {
            return;
        }
        let conflict = self.pending_conflicts.remove(0);
        let rel = conflict.rel_path.clone();
        let vault_root = self.vault.root.clone();
        let cfg = self.config.sync.clone();
        let device_name = self.config.effective_device_name();
        match resolve_conflict(&vault_root, &cfg, &device_name, &conflict, choice) {
            Ok(_) => {
                self.reload_external_changes(&[rel.clone()]);
                self.notify_toast(format!("Resolved conflict: {}", rel), cx);
            }
            Err(err) => {
                self.pending_conflicts.insert(0, conflict);
                self.notify_toast(err, cx);
            }
        }
    }

    /// Hot-reload vault entries, `.mid/config.json`, `.mid/chats/*.jsonl`, and any open tabs
    /// modified by Sync or AI tools.
    pub fn reload_external_changes(&mut self, changed_files: &[String]) {
        let mut need_sidebar_rebuild = false;
        let mut reload_mid_cfg = false;
        let mut reload_chats = false;
        for rel in changed_files {
            if rel == ".mid/config.json" {
                reload_mid_cfg = true;
                continue;
            }
            if rel.starts_with(".mid/chats/") && rel.ends_with(".jsonl") {
                reload_chats = true;
                continue;
            }
            let abs = self.vault.root.join(rel);
            if !abs.exists() {
                if self.vault.note(rel).is_some() {
                    let _ = self.vault.delete_note(rel, self.file_sort);
                    if let Some(tab_idx) = self.tabs.iter().position(|t| t.rel_path == *rel) {
                        self.close_tab(tab_idx);
                    }
                    if self.active_todo_rel.as_deref() == Some(rel.as_str()) {
                        self.active_todo_rel = None;
                    }
                    need_sidebar_rebuild = true;
                }
                continue;
            }
            if self.vault.note(rel).is_none() {
                if self.vault.ensure_file_registered(&abs, self.file_sort).is_some() {
                    need_sidebar_rebuild = true;
                }
            } else if let Ok(content) = std::fs::read_to_string(&abs) {
                let _ = self.vault.update_note_content(rel, content.clone());
                if self.active_todo_rel.as_deref() == Some(rel.as_str()) {
                    self.todos = TodoStore::load_from_file(abs.clone());
                }
                for tab in &mut self.tabs {
                    if tab.rel_path == *rel {
                        tab.buffer.replace_all_text(&content);
                        tab.buffer.dirty = false;
                        tab.cached_meta_version = 0;
                        tab.cached_blocks_version = 0;
                        tab.ensure_meta_cache();
                        let vault_ref = &self.vault;
                        tab.ensure_preview_cache(vault_ref);
                    }
                }
            }
        }
        if reload_mid_cfg {
            let root = self.vault.root.clone();
            self.config.load_vault_settings(&root);
            self.sync_settings_inputs_from_config();
            need_sidebar_rebuild = true;
        }
        if reload_chats {
            self.refresh_ai_sessions();
            let current_loaded = load_chat_session(&self.vault.root, &self.ai_session_id);
            if !current_loaded.is_empty() {
                self.ai_messages = current_loaded;
            }
        }
        if need_sidebar_rebuild {
            self.rebuild_sidebar_rows();
        }
    }

    pub fn toggle_pin_note(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        let pinned = self.vault.toggle_pin(rel_path, self.file_sort);
        self.rebuild_sidebar_rows();
        let msg = match (self.effective_language(), pinned) {
            (Language::Zh, true) => format!("已置顶 {}", rel_path),
            (Language::Zh, false) => format!("已取消置顶 {}", rel_path),
            (Language::En, true) => format!("Pinned {}", rel_path),
            (Language::En, false) => format!("Unpinned {}", rel_path),
        };
        self.notify_toast(msg, cx);
    }

    pub fn create_txt_in_folder(&mut self, folder_rel: Option<&str>, cx: &mut Context<Self>) {
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        self.sidebar_filter.clear();
        if let Some(dir) = folder_rel {
            self.collapsed_folders.remove(dir);
        }

        match self.vault.create_txt_in_folder(folder_rel, self.file_sort) {
            Ok(created_rel) => {
                self.rebuild_sidebar_rows();
                self.open_note(&created_rel, None);
                self.start_renaming(&created_rel);
                if let Some(row_idx) = self.sidebar_rows.iter().position(|r| {
                    matches!(r, SidebarRow::File { rel_path, .. } if rel_path == &created_rel)
                }) {
                    self.sidebar_scroll_handle
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    // --- Slash (`/`) Quick-Insert Menu ---

    pub fn filtered_slash_commands(&self) -> Vec<SlashCommandItem> {
        let all = slash_command_items(self.effective_language());
        let q = self.slash_query.trim().to_lowercase();
        if q.is_empty() {
            return all;
        }
        all.into_iter()
            .filter(|item| {
                item.id.contains(&q)
                    || item.label.to_lowercase().contains(&q)
                    || item.keywords.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn close_slash_menu(&mut self) {
        self.slash_open = false;
        self.slash_query.clear();
        self.slash_selected = 0;
    }

    pub fn sync_slash_query_from_buffer(&mut self) {
        if !self.slash_open {
            return;
        }
        let Some(tab) = self.active_tab_ref() else {
            self.close_slash_menu();
            return;
        };
        let line = tab
            .buffer
            .lines
            .get(tab.buffer.row)
            .map(|s| s.as_str())
            .unwrap_or("");
        let chars: Vec<char> = line.chars().collect();
        if tab.buffer.col <= self.slash_start_col
            || chars.get(self.slash_start_col) != Some(&'/')
        {
            self.close_slash_menu();
            return;
        }
        let query: String = chars[self.slash_start_col + 1..tab.buffer.col.min(chars.len())]
            .iter()
            .collect();
        if query.contains(' ') {
            self.close_slash_menu();
            return;
        }
        self.slash_query = query;
        let len = self.filtered_slash_commands().len();
        if len == 0 {
            self.slash_selected = 0;
        } else {
            self.slash_selected = self.slash_selected.min(len - 1);
        }
    }

    pub fn apply_slash_command(&mut self, cmd_id: &str, cx: &mut Context<Self>) {
        let start_col = self.slash_start_col;
        self.close_slash_menu();

        let Some(idx) = self.active_tab else {
            return;
        };
        let row = self.tabs[idx].buffer.row;
        let cur_col = self.tabs[idx].buffer.col;
        let line = self.tabs[idx]
            .buffer
            .lines
            .get(row)
            .cloned()
            .unwrap_or_default();
        let chars: Vec<char> = line.chars().collect();
        let s = start_col.min(chars.len());
        let e = cur_col.min(chars.len()).max(s);
        let prefix: String = chars[..s].iter().collect();
        let suffix: String = chars[e..].iter().collect();

        let (replacement, cursor_back_chars, new_rows): (&str, usize, Option<Vec<String>>) =
            match cmd_id {
                "h1" => ("# ", 0, None),
                "h2" => ("## ", 0, None),
                "h3" => ("### ", 0, None),
                "quote" => ("> ", 0, None),
                "todo" => ("- [ ] ", 0, None),
                "bullet" => ("- ", 0, None),
                "hr" => ("---", 0, None),
                "math" => ("$x$", 1, None),
                "code" => ("", 0, Some(vec!["```".into(), String::new(), "```".into()])),
                "math_block" => ("", 0, Some(vec!["$$".into(), String::new(), "$$".into()])),
                "table" => (
                    "",
                    0,
                    Some(vec![
                        "| Column 1 | Column 2 | Column 3 |".into(),
                        "| --- | --- | --- |".into(),
                        "|  |  |  |".into(),
                        "|  |  |  |".into(),
                    ]),
                ),
                _ => return,
            };

        if let Some(block_lines) = new_rows {
            let mut full_lines = self.tabs[idx].buffer.lines.clone();
            let trimmed_prefix = prefix.trim().to_string();
            let mut insert_at = row;
            if trimmed_prefix.is_empty() && suffix.trim().is_empty() {
                full_lines.remove(row);
            } else {
                full_lines[row] = format!("{}{}", prefix, suffix);
                insert_at = row + 1;
            }
            for (offset, bl) in block_lines.iter().enumerate() {
                full_lines.insert(insert_at + offset, bl.clone());
            }
            let next_doc = full_lines.join("\n");
            self.tabs[idx].buffer.replace_all_text(&next_doc);
            let target_row = (insert_at + 1).min(self.tabs[idx].buffer.lines.len().saturating_sub(1));
            self.tabs[idx].buffer.set_cursor(target_row, 0);
            if cmd_id == "table" {
                self.sync_active_tab_after_edit(cx);
                self.start_edit_table_cell(insert_at, 1, 0, cx);
                return;
            }
        } else {
            let mut full_lines = self.tabs[idx].buffer.lines.clone();
            full_lines[row] = format!("{}{}{}", prefix, replacement, suffix);
            let next_doc = full_lines.join("\n");
            self.tabs[idx].buffer.replace_all_text(&next_doc);
            let new_col = (prefix.chars().count() + replacement.chars().count())
                .saturating_sub(cursor_back_chars);
            self.tabs[idx].buffer.set_cursor(row, new_col);
        }

        self.sync_active_tab_after_edit(cx);
    }

    // --- Interactive Visual Table Editor ---

    pub fn toggle_checkbox_on_line(&mut self, tab_idx: usize, row_idx: usize, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get_mut(tab_idx) else {
            return;
        };
        let Some(line) = tab.buffer.lines.get(row_idx).cloned() else {
            return;
        };
        let updated = if line.contains("- [ ] ") {
            line.replacen("- [ ] ", "- [x] ", 1)
        } else if line.contains("- [x] ") {
            line.replacen("- [x] ", "- [ ] ", 1)
        } else if line.contains("- [X] ") {
            line.replacen("- [X] ", "- [ ] ", 1)
        } else {
            return;
        };
        let mut lines = tab.buffer.lines.clone();
        lines[row_idx] = updated;
        tab.buffer.replace_all_text(&lines.join("\n"));
        self.sync_active_tab_after_edit(cx);
    }

    pub fn start_edit_table_cell(
        &mut self,
        table_start_row: usize,
        row_in_table: usize,
        col_idx: usize,
        cx: &mut Context<Self>,
    ) {
        if self.table_edit_cell.is_some() {
            self.commit_table_cell(cx);
        }
        let Some(tab) = self.active_tab_ref() else {
            return;
        };
        let tables = find_table_blocks(&tab.buffer.lines);
        let Some(tbl) = tables.into_iter().find(|t| t.start_row == table_start_row) else {
            return;
        };
        let current_val = if row_in_table == 0 {
            tbl.headers.get(col_idx).cloned().unwrap_or_default()
        } else {
            tbl.rows
                .get(row_in_table - 1)
                .and_then(|r| r.get(col_idx))
                .cloned()
                .unwrap_or_default()
        };
        self.table_edit_cell = Some((table_start_row, row_in_table, col_idx));
        self.table_cell_input.set_text(current_val);
        self.input_focus = InputFocus::TableCell;
    }

    pub fn cancel_table_cell(&mut self) {
        self.table_edit_cell = None;
        self.table_cell_input.clear();
        self.input_focus = InputFocus::Editor;
    }

    pub fn commit_table_cell(&mut self, cx: &mut Context<Self>) {
        let Some((start_row, row_in_table, col_idx)) = self.table_edit_cell.take() else {
            return;
        };
        let new_val = self.table_cell_input.text.clone();
        self.table_cell_input.clear();
        self.input_focus = InputFocus::Editor;

        let Some(idx) = self.active_tab else {
            return;
        };
        let tables = find_table_blocks(&self.tabs[idx].buffer.lines);
        let Some(mut tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        if row_in_table == 0 {
            if col_idx >= tbl.headers.len() {
                tbl.headers.resize(col_idx + 1, String::new());
            }
            tbl.headers[col_idx] = new_val;
        } else {
            let ri = row_in_table - 1;
            if ri < tbl.rows.len() {
                if col_idx >= tbl.rows[ri].len() {
                    tbl.rows[ri].resize(col_idx + 1, String::new());
                }
                tbl.rows[ri][col_idx] = new_val;
            }
        }
        self.replace_table_lines(tbl.start_row, tbl.end_row, &tbl.headers, &tbl.rows, cx);
    }

    pub fn commit_table_cell_and_next(&mut self, cx: &mut Context<Self>) {
        let Some((start_row, row_in_table, col_idx)) = self.table_edit_cell else {
            return;
        };
        self.commit_table_cell(cx);
        let Some(tab) = self.active_tab_ref() else {
            return;
        };
        let tables = find_table_blocks(&tab.buffer.lines);
        let Some(tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        let cols = tbl.headers.len().max(1);
        let total_rows = tbl.rows.len() + 1;
        let (next_r, next_c) = if col_idx + 1 < cols {
            (row_in_table, col_idx + 1)
        } else if row_in_table + 1 < total_rows {
            (row_in_table + 1, 0)
        } else {
            return;
        };
        self.start_edit_table_cell(start_row, next_r, next_c, cx);
    }

    pub fn add_table_row(&mut self, start_row: usize, _end_row: usize, cx: &mut Context<Self>) {
        if self.table_edit_cell.is_some() {
            self.commit_table_cell(cx);
        }
        let Some(idx) = self.active_tab else {
            return;
        };
        let tables = find_table_blocks(&self.tabs[idx].buffer.lines);
        let Some(mut tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        let cols = tbl.headers.len().max(1);
        tbl.rows.push(vec![String::new(); cols]);
        let new_row_in_table = tbl.rows.len();
        self.replace_table_lines(tbl.start_row, tbl.end_row, &tbl.headers, &tbl.rows, cx);
        self.start_edit_table_cell(start_row, new_row_in_table, 0, cx);
    }

    pub fn add_table_col(&mut self, start_row: usize, _end_row: usize, cx: &mut Context<Self>) {
        if self.table_edit_cell.is_some() {
            self.commit_table_cell(cx);
        }
        let Some(idx) = self.active_tab else {
            return;
        };
        let tables = find_table_blocks(&self.tabs[idx].buffer.lines);
        let Some(mut tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        let new_col = tbl.headers.len();
        tbl.headers.push(format!("Col {}", new_col + 1));
        for row in &mut tbl.rows {
            row.push(String::new());
        }
        self.replace_table_lines(tbl.start_row, tbl.end_row, &tbl.headers, &tbl.rows, cx);
        self.start_edit_table_cell(start_row, 0, new_col, cx);
    }

    pub fn delete_table_row(
        &mut self,
        start_row: usize,
        _end_row: usize,
        body_row_idx: usize,
        cx: &mut Context<Self>,
    ) {
        self.cancel_table_cell();
        let Some(idx) = self.active_tab else {
            return;
        };
        let tables = find_table_blocks(&self.tabs[idx].buffer.lines);
        let Some(mut tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        if body_row_idx < tbl.rows.len() {
            tbl.rows.remove(body_row_idx);
            self.replace_table_lines(tbl.start_row, tbl.end_row, &tbl.headers, &tbl.rows, cx);
        }
    }

    pub fn delete_table_col(
        &mut self,
        start_row: usize,
        _end_row: usize,
        col_idx: usize,
        cx: &mut Context<Self>,
    ) {
        self.cancel_table_cell();
        let Some(idx) = self.active_tab else {
            return;
        };
        let tables = find_table_blocks(&self.tabs[idx].buffer.lines);
        let Some(mut tbl) = tables.into_iter().find(|t| t.start_row == start_row) else {
            return;
        };
        if tbl.headers.len() <= 1 || col_idx >= tbl.headers.len() {
            return;
        }
        tbl.headers.remove(col_idx);
        for row in &mut tbl.rows {
            if col_idx < row.len() {
                row.remove(col_idx);
            }
        }
        self.replace_table_lines(tbl.start_row, tbl.end_row, &tbl.headers, &tbl.rows, cx);
    }

    fn replace_table_lines(
        &mut self,
        start_row: usize,
        end_row: usize,
        headers: &[String],
        rows: &[Vec<String>],
        cx: &mut Context<Self>,
    ) {
        let Some(idx) = self.active_tab else {
            return;
        };
        let mut lines = self.tabs[idx].buffer.lines.clone();
        if start_row >= lines.len() || end_row >= lines.len() || start_row > end_row {
            return;
        }
        let replacement = serialize_markdown_table(headers, rows);
        lines.splice(start_row..=end_row, replacement);
        self.tabs[idx].buffer.replace_all_text(&lines.join("\n"));
        self.sync_active_tab_after_edit(cx);
    }

    pub fn open_tabs_snapshot(&self) -> Vec<OpenTabSnapshot> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(i, tab)| OpenTabSnapshot {
                rel_path: tab.rel_path.clone(),
                kind: tab.kind.label().to_string(),
                is_active: self.active_tab == Some(i),
                dirty: tab.buffer.dirty,
            })
            .collect()
    }

    /// Persist live open tabs to `<vault>/.mid/workspace-state.local.json` so external MCP clients
    /// can inspect `get_open_tabs` and `get_active_note` in real time.
    pub fn persist_open_tabs_state(&self) {
        if self.vault_loading || !self.vault.root.exists() {
            return;
        }
        let state = WorkspaceStateSnapshot {
            active_tab: self.active_tab_ref().map(|t| t.rel_path.clone()),
            active_todo_rel: self.active_todo_rel.clone(),
            open_tabs: self.open_tabs_snapshot(),
        };
        save_workspace_state(&self.vault.root, &state);
    }

    pub fn fetch_ai_models(&mut self, cx: &mut Context<Self>) {
        if self.ai_models_loading {
            return;
        }
        let cfg = self.config.ai.clone();
        if cfg.base_url.trim().is_empty() {
            self.notify_toast("Configure AI Base URL first", cx);
            return;
        }
        self.ai_models_loading = true;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { fetch_available_models(&cfg) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.ai_models_loading = false;
                match res {
                    Ok(models) => {
                        let count = models.len();
                        if ws.config.ai.model.trim().is_empty() {
                            if let Some(first) = models.first().cloned() {
                                ws.config.ai.model = first.clone();
                                ws.settings_ai_model.set_text(first);
                                let root = ws.vault.root.clone();
                                ws.config.save_vault_settings(&root);
                            }
                        }
                        ws.ai_models = models;
                        ws.notify_toast(format!("Loaded {} model(s)", count), cx);
                    }
                    Err(err) => ws.notify_toast(err, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_ai_model(&mut self, model: String, cx: &mut Context<Self>) {
        self.config.ai.model = model.clone();
        self.settings_ai_model.set_text(model.clone());
        let root = self.vault.root.clone();
        self.config.save_vault_settings(&root);
        self.notify_toast(format!("Model: {}", model), cx);
    }

    pub fn mcp_config_snippet(&self) -> String {
        let exe = std::env::current_exe()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "/Applications/MiD.app/Contents/MacOS/mid".to_string());
        serde_json::json!({
            "mcpServers": {
                "mid": {
                    "command": exe,
                    "args": ["--mcp", "--vault", self.vault.root.display().to_string()]
                }
            }
        })
        .to_string()
    }

    // --- Right-Side AI Chat Sidebar (JSONL persistence in `.mid/chats/`) ---

    pub fn refresh_ai_sessions(&mut self) {
        self.ai_sessions = list_chat_sessions(&self.vault.root);
    }

    pub fn start_new_ai_session(&mut self) {
        self.ai_session_id = new_session_id();
        self.ai_messages.clear();
        self.ai_expanded_tool_msgs.clear();
        self.ai_selection = None;
        self.ai_history_open = false;
        self.input_focus = InputFocus::AiChat;
    }

    pub fn select_ai_session(&mut self, session_id: &str) {
        self.ai_session_id = session_id.to_string();
        self.ai_messages = load_chat_session(&self.vault.root, session_id);
        self.ai_expanded_tool_msgs.clear();
        self.ai_selection = None;
        self.input_focus = InputFocus::AiChat;
    }

    pub fn remove_ai_session(&mut self, session_id: &str) {
        delete_chat_session(&self.vault.root, session_id);
        self.refresh_ai_sessions();
        if self.ai_session_id == session_id {
            if let Some(next) = self.ai_sessions.first().map(|s| s.id.clone()) {
                self.select_ai_session(&next);
            } else {
                self.start_new_ai_session();
            }
        }
    }

    /// Smoothly animate right-side AI Chat sidebar hide/show (220ms ease-out cubic, matching left sidebar).
    pub fn toggle_ai_sidebar(&mut self, cx: &mut Context<Self>) {
        self.ai_sidebar_open = !self.ai_sidebar_open;
        if self.ai_sidebar_open {
            self.refresh_ai_sessions();
            self.input_focus = InputFocus::AiChat;
            if self.ai_models.is_empty() && !self.config.ai.base_url.trim().is_empty() {
                self.fetch_ai_models(cx);
            }
        } else {
            self.ai_model_picker_open = false;
            self.ai_history_open = false;
            if self.input_focus == InputFocus::AiChat {
                self.input_focus = InputFocus::Editor;
            }
        }

        self.ai_anim_gen = self.ai_anim_gen.wrapping_add(1);
        let gen_id = self.ai_anim_gen;
        let start_val = self.ai_anim_progress;
        let target_val = if self.ai_sidebar_open { 1.0_f32 } else { 0.0_f32 };
        let start_time = Instant::now();
        let total_ms = 220.0_f32;

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let t = (start_time.elapsed().as_secs_f32() * 1000.0 / total_ms).clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                let val = start_val + (target_val - start_val) * eased;
                let keep_going = this
                    .update(cx, |ws, cx| {
                        if ws.ai_anim_gen != gen_id {
                            return false;
                        }
                        ws.ai_anim_progress = if t >= 1.0 { target_val } else { val };
                        cx.notify();
                        t < 1.0
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn send_ai_message(&mut self, cx: &mut Context<Self>) {
        if self.ai_loading {
            return;
        }
        let prompt = self.ai_input.text.trim().to_string();
        if prompt.is_empty() {
            return;
        }
        self.flush_dirty_tabs_silently();
        self.ai_input.clear();
        let history = self.ai_messages.clone();
        let device_name = self.config.effective_device_name();
        let session_id = self.ai_session_id.clone();
        let user_msg = AiChatMessage {
            ts: Local::now().timestamp(),
            role: AiRole::User,
            content: prompt.clone(),
            tool_trace: Vec::new(),
            device: device_name.clone(),
        };
        append_chat_message(&self.vault.root, &session_id, &user_msg);
        self.ai_messages.push(user_msg);
        self.refresh_ai_sessions();
        self.ai_live_tools.clear();
        self.ai_loading = true;

        let cfg = self.config.ai.clone();
        let vault_root = self.vault.root.clone();
        let todo_file = self.todos.file_path.clone();
        let open_tabs = self.open_tabs_snapshot();
        let active_note = self.active_tab_ref().map(|t| ActiveNoteSnapshot {
            rel_path: t.rel_path.clone(),
            content: t.buffer.to_text(),
        });

        let live_tracker = std::sync::Arc::new(std::sync::Mutex::new(Vec::<AiToolProgress>::new()));
        let tracker_for_poll = live_tracker.clone();

        // Live UI updater while tool calls are running (auto-stops as soon as `ai_loading` becomes false)
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let snapshot = tracker_for_poll
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let still_loading = this
                    .update(cx, |ws, cx| {
                        if !ws.ai_loading {
                            return false;
                        }
                        if ws.ai_live_tools.len() != snapshot.len()
                            || ws
                                .ai_live_tools
                                .iter()
                                .zip(snapshot.iter())
                                .any(|(a, b)| a.done != b.done || a.summary != b.summary)
                        {
                            ws.ai_live_tools = snapshot;
                            cx.notify();
                        }
                        true
                    })
                    .unwrap_or(false);
                if !still_loading {
                    break;
                }
            }
        })
        .detach();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    run_agent_turn(
                        &cfg,
                        &vault_root,
                        &todo_file,
                        active_note.as_ref(),
                        &open_tabs,
                        &history,
                        &prompt,
                        Some(live_tracker),
                    )
                })
                .await;

            let _ = this.update(cx, |ws, cx| {
                ws.ai_loading = false;
                ws.ai_live_tools.clear();
                let assistant_msg = match res {
                    Ok(run) => {
                        if !run.modified_files.is_empty() {
                            ws.reload_external_changes(&run.modified_files);
                        }
                        if run.todo_modified {
                            ws.todos = TodoStore::load_from_file(ws.todos.file_path.clone());
                        }
                        let reply = if run.assistant_reply.is_empty() {
                            "(No text response)".to_string()
                        } else {
                            run.assistant_reply
                        };
                        AiChatMessage {
                            ts: Local::now().timestamp(),
                            role: AiRole::Assistant,
                            content: reply,
                            tool_trace: run.tool_trace,
                            device: device_name,
                        }
                    }
                    Err(err) => AiChatMessage {
                        ts: Local::now().timestamp(),
                        role: AiRole::Assistant,
                        content: format!("⚠ {}", err),
                        tool_trace: Vec::new(),
                        device: device_name,
                    },
                };
                append_chat_message(&ws.vault.root, &session_id, &assistant_msg);
                if ws.ai_session_id == session_id {
                    // Tool trace is auto-collapsed by default (not inserted into `ai_expanded_tool_msgs`)
                    ws.ai_messages.push(assistant_msg);
                }
                ws.refresh_ai_sessions();
                cx.notify();
            });
        })
        .detach();
    }

    pub fn sync_settings_inputs_from_config(&mut self) {
        self.settings_hidden_input
            .set_text(self.config.hidden_patterns.join(", "));
        self.settings_device_name
            .set_text(self.config.effective_device_name());
        self.settings_webdav_url
            .set_text(self.config.sync.webdav_url.clone());
        self.settings_webdav_user
            .set_text(self.config.sync.webdav_user.clone());
        self.settings_webdav_pass
            .set_text(self.config.sync.webdav_password.clone());
        self.settings_webdav_e2ee_pass
            .set_text(self.config.sync.webdav_e2ee_passphrase.clone());
        self.settings_git_remote
            .set_text(self.config.sync.git_remote.clone());
        self.settings_ai_base_url
            .set_text(self.config.ai.base_url.clone());
        self.settings_ai_api_key
            .set_text(self.config.ai.api_key.clone());
        self.settings_ai_model
            .set_text(self.config.ai.model.clone());
    }

    pub fn commit_settings_inputs(&mut self) {
        self.config.hidden_patterns = self
            .settings_hidden_input
            .text
            .split([',', '，', ';', '\n'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let dev = self.settings_device_name.text.trim().to_string();
        if !dev.is_empty() {
            self.config.device_name = dev;
        }
        self.config.sync.webdav_url = self.settings_webdav_url.text.trim().to_string();
        self.config.sync.webdav_user = self.settings_webdav_user.text.trim().to_string();
        self.config.sync.webdav_password = self.settings_webdav_pass.text.clone();
        self.config.sync.webdav_e2ee_passphrase = self.settings_webdav_e2ee_pass.text.clone();
        self.config.sync.git_remote = self.settings_git_remote.text.trim().to_string();
        self.config.ai.base_url = self.settings_ai_base_url.text.trim().to_string();
        self.config.ai.api_key = self.settings_ai_api_key.text.trim().to_string();
        self.config.ai.model = self.settings_ai_model.text.trim().to_string();
        let root = self.vault.root.clone();
        self.config.http.bind = self.settings_http_bind.text.trim().to_string();
        if self.config.http.bind.is_empty() {
            self.config.http.bind = "127.0.0.1:3927".to_string();
        }
        self.config.http.token = self.settings_http_token.text.clone();
        self.config.http.webui_username = self.settings_webui_username.text.trim().to_string();
        self.config.http.webui_password = self.settings_webui_password.text.clone();
        self.config.save_vault_settings(&root);
        if let Some(ref srv) = self.http_server {
            srv.state.update_context(
                root,
                self.config.effective_device_name(),
                self.config.http.token.clone(),
                self.config.http.webui_enabled,
                self.config.http.webui_username.clone(),
                self.config.http.webui_password.clone(),
                self.config.ai.clone(),
            );
        }
        self.rebuild_sidebar_rows();
    }

    pub fn restart_http_server(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.http_server.take() {
            prev.stop();
        }
        if !self.config.http.enabled {
            self.http_status_msg = None;
            return;
        }
        let bind = if self.config.http.bind.trim().is_empty() {
            "127.0.0.1:3927".to_string()
        } else {
            self.config.http.bind.trim().to_string()
        };
        let state = std::sync::Arc::new(HttpServerState::new(
            self.vault.root.clone(),
            self.config.effective_device_name(),
            self.config.http.token.clone(),
            self.config.http.webui_enabled,
            self.config.http.webui_username.clone(),
            self.config.http.webui_password.clone(),
            self.config.ai.clone(),
        ));
        match spawn_http_server(&bind, state.clone()) {
            Ok(handle) => {
                let actual = handle.bind_addr.clone();
                self.http_status_msg = Some(format!("http://{}", actual));
                self.http_server = Some(handle);
                // Live watcher: hot-reload any note/todo edited by remote `mid-cli` / HTTP clients!
                let state_poll = state.clone();
                cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(350))
                            .await;
                        let (changed, todo_mod) = state_poll.drain_changes();
                        let still_same = this
                            .update(cx, |ws, cx| {
                                let same = ws
                                    .http_server
                                    .as_ref()
                                    .is_some_and(|h| std::sync::Arc::ptr_eq(&h.state, &state_poll));
                                if !same {
                                    return false;
                                }
                                if !changed.is_empty() {
                                    ws.reload_external_changes(&changed);
                                    cx.notify();
                                }
                                if todo_mod {
                                    ws.todos =
                                        TodoStore::load_from_file(ws.todos.file_path.clone());
                                    cx.notify();
                                }
                                true
                            })
                            .unwrap_or(false);
                        if !still_same {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(err) => {
                self.http_status_msg = Some(format!("Error: {}", err));
            }
        }
    }

    pub fn remote_tui_command(&self) -> String {
        let addr = self
            .http_server
            .as_ref()
            .map(|h| h.bind_addr.clone())
            .unwrap_or_else(|| self.config.http.bind.clone());
        let host_hint = addr.replace("0.0.0.0", "<this-machine-ip>");
        if self.config.http.token.trim().is_empty() {
            format!("mid-cli tui --remote http://{}", host_hint)
        } else {
            format!(
                "mid-cli tui --remote http://{} --token '{}'",
                host_hint,
                self.config.http.token.trim()
            )
        }
    }

    // --- Zero-API-Quota Auto-Updater ---

    pub fn schedule_startup_update_check(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = this.update(cx, |ws, cx| {
                ws.check_for_updates(true, cx);
            });
        })
        .detach();
    }

    pub fn check_for_updates(&mut self, silent: bool, cx: &mut Context<Self>) {
        if self.update_checking || self.update_installing {
            return;
        }
        self.update_checking = true;
        if !silent {
            self.update_status = Some(self.tr("settings.checking_update").to_string());
        }
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { check_for_update() })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.update_checking = false;
                match res {
                    Ok(UpdateCheck::Available { latest, .. }) => {
                        ws.update_available = Some(latest.clone());
                        ws.update_status = Some(format!("New version {} available", latest));
                        ws.notify_toast(format!("Update {} available — open Settings to install", latest), cx);
                    }
                    Ok(UpdateCheck::UpToDate { current }) => {
                        ws.update_available = None;
                        ws.update_status = Some(format!("{} (v{})", ws.tr("settings.up_to_date"), current));
                        if !silent {
                            ws.notify_toast(format!("{} (v{})", ws.tr("settings.up_to_date"), current), cx);
                        }
                    }
                    Err(err) => {
                        if !silent {
                            ws.update_status = Some(err.clone());
                            ws.notify_toast(err, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install_available_update(&mut self, cx: &mut Context<Self>) {
        if self.update_installing {
            return;
        }
        let Some(tag) = self.update_available.clone() else {
            self.check_for_updates(false, cx);
            return;
        };
        self.update_installing = true;
        self.update_status = Some(format!("Downloading & installing {}…", tag));
        self.set_toast(format!("Updating MiD to {}…", tag));
        cx.spawn(async move |this, cx| {
            let tag_bg = tag.clone();
            let res = cx
                .background_executor()
                .spawn(async move { download_and_install_update(&tag_bg, true) })
                .await;
            let _ = this.update(cx, |ws, cx| {
                ws.update_installing = false;
                match res {
                    Ok(info) => {
                        ws.update_available = None;
                        let msg = if info.restart_required {
                            format!("Installed {} — restart MiD to apply", info.version)
                        } else {
                            format!("Installed {}", info.version)
                        };
                        ws.update_status = Some(msg.clone());
                        ws.notify_toast(msg, cx);
                    }
                    Err(err) => {
                        ws.update_status = Some(err.clone());
                        ws.notify_toast(err, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Non-blocking two-phase background vault loader:
    /// Phase 1: fast metadata directory walk on background thread -> UI immediately interactive.
    /// Phase 2: chunked background content/YAML/tag indexing without blocking the UI thread.
    pub fn start_vault_load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.vault_load_gen = self.vault_load_gen.wrapping_add(1);
        let load_gen = self.vault_load_gen;

        self.config.set_last_vault(path.clone());
        self.config.load_vault_settings(&path);
        self.sync_settings_inputs_from_config();
        let assets = self.config.assets_folder_for(&path);
        self.ai_sessions = list_chat_sessions(&path);
        if let Some(latest) = self.ai_sessions.first() {
            self.ai_session_id = latest.id.clone();
            self.ai_messages = load_chat_session(&path, &latest.id);
        } else {
            self.ai_session_id = new_session_id();
            self.ai_messages.clear();
        }
        self.ai_history_open = false;
        self.sync_history = load_sync_history(&path);
        self.sync_last_summary = self
            .sync_history
            .first()
            .filter(|e| e.success)
            .map(|e| e.summary.clone());
        self.sync_last_error = self
            .sync_history
            .first()
            .filter(|e| !e.success)
            .map(|e| e.summary.clone());
        self.sync_popover_open = false;
        if let Some(ref srv) = self.http_server {
            srv.state.update_context(
                path.clone(),
                self.config.effective_device_name(),
                self.config.http.token.clone(),
                self.config.http.webui_enabled,
                self.config.http.webui_username.clone(),
                self.config.http.webui_password.clone(),
                self.config.ai.clone(),
            );
        }
        self.vault = Vault::empty(path.clone(), assets.clone());
        self.vault_loading = true;
        self.index_progress = None;
        self.tabs.clear();
        self.active_tab = None;
        self.collapsed_folders.clear();
        self.sidebar_filter.clear();
        self.sidebar_rows.clear();
        self.selected_files.clear();
        self.selection_anchor = None;
        self.selected_tag = None;
        self.search_hits.clear();
        self.search_selected_file = None;
        self.search_selected_idx = 0;
        self.nav = ActiveNav::Notes;
        self.input_focus = InputFocus::Editor;
        self.set_toast(format!("Scanning {}...", self.vault.name));

        cx.spawn(async move |this, cx| {
            // Phase 1: Ensure `MiD.todo.md` exists, then fast directory structure + bookmarks scan
            let path_bg = path.clone();
            let assets_bg = assets.clone();
            let (scanned_vault, loaded_todos) = cx
                .background_executor()
                .spawn(async move {
                    let todos = TodoStore::load_for_vault(&path_bg);
                    let v = Vault::scan_structure(path_bg.clone(), assets_bg);
                    (v, todos)
                })
                .await;

            let jobs = scanned_vault.indexing_jobs();
            let total = jobs.len();

            // Publish structure to UI immediately so user can browse & open any note right away
            let should_continue = this
                .update(cx, |ws, cx| {
                    if ws.vault_load_gen != load_gen {
                        return false;
                    }
                    ws.vault = scanned_vault;
                    ws.todos = loaded_todos;
                    ws.active_todo_rel = ws
                        .vault
                        .ensure_file_registered(&ws.todos.file_path, ws.file_sort);
                    ws.vault_loading = false;

                    // Collapse subfolders by default in larger vaults
                    if ws.vault.notes.len() > 60 {
                        for folder in ws.vault.all_folder_paths() {
                            ws.collapsed_folders.insert(folder);
                        }
                    }
                    ws.rebuild_sidebar_rows();

                    // Open Welcome.md or first non-todo note on demand (or first note if only todo exists)
                    if let Some(first) = ws
                        .vault
                        .notes
                        .iter()
                        .find(|n| n.file_name.eq_ignore_ascii_case("Welcome.md"))
                        .or_else(|| ws.vault.notes.iter().find(|n| n.kind != NoteKind::Todo))
                        .or_else(|| ws.vault.notes.first())
                        .map(|n| n.rel_path.clone())
                    {
                        ws.open_note(&first, None);
                    }

                    if total > 0 {
                        ws.index_progress = Some((0, total));
                        ws.set_toast(format!(
                            "Opened {} ({} notes) — indexing...",
                            ws.vault.name, total
                        ));
                    } else {
                        ws.notify_toast(format!("Opened {} (empty vault)", ws.vault.name), cx);
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);

            if !should_continue || total == 0 {
                return;
            }

            // Phase 2: Stream-index markdown/txt YAML & tags in background batches
            let mut processed = 0usize;
            for chunk in jobs.chunks(INDEX_BATCH_SIZE) {
                let chunk_vec = chunk.to_vec();
                let updates = cx
                    .background_executor()
                    .spawn(async move { index_notes_batch(&chunk_vec) })
                    .await;
                processed = (processed + chunk.len()).min(total);

                let still_active = this
                    .update(cx, |ws, cx| {
                        if ws.vault_load_gen != load_gen {
                            return false;
                        }
                        ws.vault.apply_index_batch(updates);
                        if processed < total {
                            ws.index_progress = Some((processed, total));
                        } else {
                            ws.index_progress = None;
                            ws.notify_toast(
                                format!(
                                    "Ready — {} notes indexed ({} tags)",
                                    total,
                                    ws.vault.tags.len()
                                ),
                                cx,
                            );
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);

                if !still_active {
                    return;
                }
            }
        })
        .detach();
    }

    pub fn open_note(&mut self, rel_path: &str, jump_line: Option<usize>) {
        self.flush_dirty_tabs_silently();
        self.slash_open = false;
        self.table_edit_cell = None;
        self.search_open = false;
        self.nav = ActiveNav::Notes;

        let Some(kind) = self.vault.note(rel_path).map(|n| n.kind) else {
            return;
        };

        // Any `xxx.todo.md` file opens directly in the interactive Todo & Timeline renderer/editor!
        if kind == NoteKind::Todo {
            self.activate_todo_file(rel_path);
            let idx = if let Some(idx) = self.tabs.iter().position(|t| t.rel_path == rel_path) {
                self.tabs[idx].kind = NoteKind::Todo;
                idx
            } else {
                let buf = VimBuffer::from_text("", self.config.vim_enabled);
                let tab = OpenTab::new(rel_path.to_string(), NoteKind::Todo, buf, &self.vault);
                self.tabs.push(tab);
                self.tabs.len() - 1
            };
            self.active_tab = Some(idx);
            self.tab_bar_scroll_handle.scroll_to_item(idx);
            self.input_focus = InputFocus::TodoTitle;
            self.persist_open_tabs_state();
            return;
        }

        self.input_focus = InputFocus::Editor;

        if let Some(idx) = self.tabs.iter().position(|t| t.rel_path == rel_path) {
            self.active_tab = Some(idx);
            self.tab_bar_scroll_handle.scroll_to_item(idx);
            if let Some(line) = jump_line {
                self.tabs[idx].buffer.set_cursor(line.saturating_sub(1), 0);
                self.tabs[idx].scroll_cursor_into_view();
            }
            if self.editor_mode != EditorMode::Edit {
                let vault = &self.vault;
                self.tabs[idx].ensure_preview_cache(vault);
            }
            return;
        }

        // Read this single note immediately on demand even while background indexing runs
        let Some(content) = self.vault.ensure_note_loaded(rel_path) else {
            return;
        };

        let mut buf = VimBuffer::from_text(&content, self.config.vim_enabled);
        if let Some(line) = jump_line {
            buf.set_cursor(line.saturating_sub(1), 0);
        } else if kind == NoteKind::Markdown && buf.lines.first().is_some_and(|l| l.trim() == "---")
        {
            // Place cursor cleanly on the first Markdown body line below YAML frontmatter
            if let Some(end_idx) = buf
                .lines
                .iter()
                .enumerate()
                .skip(1)
                .find(|(_, l)| l.trim() == "---" || l.trim() == "...")
                .map(|(i, _)| i)
            {
                let first_body = (end_idx + 1).min(buf.lines.len().saturating_sub(1));
                buf.set_cursor(first_body, 0);
            }
        }

        let tab = OpenTab::new(rel_path.to_string(), kind, buf, &self.vault);
        if jump_line.is_some() {
            tab.scroll_cursor_into_view();
        }
        self.tabs.push(tab);
        let new_idx = self.tabs.len() - 1;
        self.active_tab = Some(new_idx);
        self.tab_bar_scroll_handle.scroll_to_item(new_idx);

        if kind == NoteKind::PlainText && self.editor_mode == EditorMode::View {
            self.editor_mode = EditorMode::Edit;
        }
        self.persist_open_tabs_state();
    }

    pub fn open_wikilink(&mut self, target: &str, cx: &mut Context<Self>) {
        if let Some(rel) = self.vault.resolve_note_link(target) {
            self.open_note(&rel, None);
        } else {
            self.notify_toast(format!("Linked note not found: [[{}]]", target), cx);
        }
    }

    pub fn open_tag_in_sidebar(&mut self, tag: &str) {
        let clean = tag.trim_start_matches('#').to_string();
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Tags;
        self.selected_tag = Some(clean);
    }

    pub fn close_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        self.flush_dirty_tabs_silently();
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active_tab = None;
        } else if let Some(cur) = self.active_tab {
            if cur >= self.tabs.len() {
                self.active_tab = Some(self.tabs.len() - 1);
            } else if cur > idx {
                self.active_tab = Some(cur - 1);
            }
        }
        self.persist_open_tabs_state();
    }

    pub fn close_other_tabs(&mut self, keep_idx: usize) {
        if keep_idx >= self.tabs.len() {
            return;
        }
        self.flush_dirty_tabs_silently();
        let kept = self.tabs.remove(keep_idx);
        self.tabs.clear();
        self.tabs.push(kept);
        self.active_tab = Some(0);
        self.persist_open_tabs_state();
    }

    pub fn close_tabs_to_right(&mut self, idx: usize) {
        if idx + 1 >= self.tabs.len() {
            return;
        }
        self.flush_dirty_tabs_silently();
        self.tabs.truncate(idx + 1);
        if let Some(cur) = self.active_tab {
            if cur >= self.tabs.len() {
                self.active_tab = Some(self.tabs.len() - 1);
            }
        }
        self.persist_open_tabs_state();
    }

    pub fn close_all_tabs(&mut self) {
        self.flush_dirty_tabs_silently();
        self.tabs.clear();
        self.active_tab = None;
        self.persist_open_tabs_state();
    }

    pub fn save_active_note(&mut self, cx: &mut Context<Self>) {
        if self.is_viewing_todos() {
            self.todos.save();
            self.sync_active_todo_to_vault();
            let name = self
                .active_todo_rel
                .clone()
                .unwrap_or_else(|| DEFAULT_TODO_FILENAME.to_string());
            self.notify_toast(format!("Saved {}", name), cx);
            return;
        }
        let Some(idx) = self.active_tab else {
            return;
        };
        let rel = self.tabs[idx].rel_path.clone();
        let content = self.tabs[idx].buffer.to_text();
        match self.vault.update_note_content(&rel, content) {
            Ok(()) => {
                self.tabs[idx].buffer.dirty = false;
                if self.editor_mode != EditorMode::Edit {
                    let vault = &self.vault;
                    self.tabs[idx].ensure_preview_cache(vault);
                }
                self.notify_toast(format!("Saved {}", rel), cx);
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn toggle_vim(&mut self, cx: &mut Context<Self>) {
        self.config.vim_enabled = !self.config.vim_enabled;
        self.config.save();
        for tab in &mut self.tabs {
            tab.buffer.set_vim_enabled(self.config.vim_enabled);
        }
        self.notify_toast(
            if self.config.vim_enabled {
                "Vim mode ON (NORMAL / INSERT / VISUAL / :cmd)"
            } else {
                "Standard editing mode (Vim OFF)"
            },
            cx,
        );
    }

    pub fn set_dark_mode(&mut self, dark: bool) {
        self.config.theme_pref = if dark {
            ThemePref::Dark
        } else {
            ThemePref::Light
        };
        self.config.dark_mode = dark;
        self.config.save();
        self.theme = if dark { Theme::dark() } else { Theme::light() };
    }

    pub fn toggle_theme(&mut self) {
        self.set_dark_mode(!self.config.dark_mode);
    }

    /// Smoothly animate sidebar hide/show (220ms ease-out cubic, reverses seamlessly mid-flight).
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_visible = !self.sidebar_visible;
        self.sidebar_anim_gen = self.sidebar_anim_gen.wrapping_add(1);
        let gen_id = self.sidebar_anim_gen;
        let start_val = self.sidebar_anim_progress;
        let target_val = if self.sidebar_visible { 1.0_f32 } else { 0.0_f32 };
        let start_time = Instant::now();
        let total_ms = 220.0_f32;

        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let t = (start_time.elapsed().as_secs_f32() * 1000.0 / total_ms).clamp(0.0, 1.0);
                // Ease-out cubic for silky macOS-like deceleration
                let eased = 1.0 - (1.0 - t).powi(3);
                let val = start_val + (target_val - start_val) * eased;
                let keep_going = this
                    .update(cx, |ws, cx| {
                        if ws.sidebar_anim_gen != gen_id {
                            return false;
                        }
                        ws.sidebar_anim_progress = if t >= 1.0 { target_val } else { val };
                        cx.notify();
                        t < 1.0
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn open_palette(&mut self) {
        self.settings_open = false;
        self.search_open = false;
        self.palette_open = true;
        self.palette_query.clear();
        self.palette_selected = 0;
        self.input_focus = InputFocus::Palette;
        self.refresh_palette_results();
        self.palette_scroll_handle.scroll_to_item(0);
    }

    pub fn close_palette(&mut self) {
        self.palette_open = false;
        self.input_focus = if self.is_viewing_todos() {
            InputFocus::TodoTitle
        } else {
            InputFocus::Editor
        };
    }

    pub fn open_global_search(&mut self, cx: &mut Context<Self>) {
        self.palette_open = false;
        self.settings_open = false;
        self.search_open = true;
        self.input_focus = InputFocus::GlobalSearch;
        self.run_global_search(false, cx);
    }

    pub fn close_global_search(&mut self) {
        self.search_open = false;
        self.input_focus = if self.is_viewing_todos() {
            InputFocus::TodoTitle
        } else {
            InputFocus::Editor
        };
    }

    pub fn toggle_global_search(&mut self, cx: &mut Context<Self>) {
        if self.search_open {
            self.close_global_search();
        } else {
            self.open_global_search(cx);
        }
    }

    /// On Windows/Linux, `Ctrl+C` (`^c`) exits Vim Insert/Visual/Command modes back to Normal,
    /// while still copying normally in Vim Normal mode, View mode, Standard mode, and text inputs.
    #[cfg(not(target_os = "macos"))]
    pub fn try_vim_ctrl_c(&mut self) -> bool {
        if self.palette_open
            || self.search_open
            || self.settings_open
            || self.input_focus != InputFocus::Editor
            || self.nav != ActiveNav::Notes
            || self.editor_mode == EditorMode::View
        {
            return false;
        }
        let Some(idx) = self.active_tab else {
            return false;
        };
        let buf = &mut self.tabs[idx].buffer;
        if buf.vim_enabled
            && matches!(buf.mode, VimMode::Insert | VimMode::Visual | VimMode::Command)
        {
            let _ = buf.handle_key_ime("c", Some("c"), true, false, false);
            return true;
        }
        false
    }

    /// Run full-text & YAML global search on background thread with optional debounce & cancellation.
    pub fn run_global_search(&mut self, debounced: bool, cx: &mut Context<Self>) {
        self.search_gen = self.search_gen.wrapping_add(1);
        let search_id = self.search_gen;
        let query = self.search_query.text.clone();
        if query.trim().is_empty() {
            self.search_hits.clear();
            self.search_error = None;
            self.search_loading = false;
            self.search_selected_file = None;
            self.search_selected_idx = 0;
            return;
        }

        let opts = self.search_opts.clone();
        // Lightweight O(N) Arc::clone snapshot — zero text copying on UI thread!
        let snapshot = build_search_snapshot(&self.vault);
        self.search_loading = true;

        cx.spawn(async move |this, cx| {
            if debounced {
                cx.background_executor()
                    .timer(Duration::from_millis(SEARCH_DEBOUNCE_MS))
                    .await;
            }

            // Bail early if superseded while debouncing
            let still_current = this
                .read_with(cx, |ws, _| ws.search_gen == search_id)
                .unwrap_or(false);
            if !still_current {
                return;
            }

            let res = cx
                .background_executor()
                .spawn(async move { global_search_snapshot(&snapshot, &query, &opts) })
                .await;

            let _ = this.update(cx, |ws, cx| {
                if ws.search_gen != search_id {
                    return;
                }
                ws.search_loading = false;
                match res {
                    Ok(hits) => {
                        ws.search_error = None;
                        ws.search_selected_idx = 0;
                        let first_rel = hits.first().map(|h| h.rel_path.clone());
                        if let Some(ref rel) = first_rel {
                            ws.vault.ensure_note_loaded(rel);
                        }
                        ws.search_selected_file = first_rel;
                        ws.search_hits = hits;
                    }
                    Err(err) => {
                        ws.search_error = Some(err);
                        ws.search_hits.clear();
                        ws.search_selected_file = None;
                        ws.search_selected_idx = 0;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn select_search_hit(&mut self, idx: usize) {
        if let Some(hit) = self.search_hits.get(idx) {
            let rel = hit.rel_path.clone();
            self.search_selected_idx = idx;
            self.vault.ensure_note_loaded(&rel);
            self.search_selected_file = Some(rel);
        }
    }

    /// Immediately create a new `Untitled.md` note on disk, open it, and enter inline rename mode
    /// in the sidebar so the user can edit both filename and extension (no popup dialog!).
    pub fn create_and_rename_note(&mut self, cx: &mut Context<Self>) {
        self.create_note_in_folder(None, cx);
    }

    pub fn create_note_in_folder(&mut self, folder_rel: Option<&str>, cx: &mut Context<Self>) {
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        self.sidebar_filter.clear();
        if let Some(dir) = folder_rel {
            self.collapsed_folders.remove(dir);
        }

        match self.vault.create_note_in_folder(folder_rel, self.file_sort) {
            Ok(created_rel) => {
                self.rebuild_sidebar_rows();
                self.open_note(&created_rel, None);
                self.start_renaming(&created_rel);
                if let Some(row_idx) = self.sidebar_rows.iter().position(|r| {
                    matches!(r, SidebarRow::File { rel_path, .. } if rel_path == &created_rel)
                }) {
                    self.sidebar_scroll_handle
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn create_note_with_tag(
        &mut self,
        tag: &str,
        is_todo: bool,
        cx: &mut Context<Self>,
    ) {
        let clean_tag = tag.trim().trim_start_matches('#').to_string();
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_filter.clear();
        self.selected_tag = Some(clean_tag.clone());

        let res = if is_todo {
            self.vault
                .create_todo_in_folder_with_tags(None, &[clean_tag], self.file_sort)
        } else {
            self.vault
                .create_note_in_folder_with_tags(None, &[clean_tag], self.file_sort)
        };
        match res {
            Ok(created_rel) => {
                self.sidebar_tab = SidebarTab::Files;
                self.rebuild_sidebar_rows();
                self.open_note(&created_rel, None);
                self.start_renaming(&created_rel);
                if let Some(row_idx) = self.sidebar_rows.iter().position(|r| {
                    matches!(r, SidebarRow::File { rel_path, .. } if rel_path == &created_rel)
                }) {
                    self.sidebar_scroll_handle
                        .scroll_to_item(row_idx, ScrollStrategy::Center);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    /// Enter inline rename mode for an existing sidebar note, pre-selecting the stem while
    /// keeping the extension (`.md`, `.todo.md`, `.txt`, etc.) fully editable.
    pub fn start_renaming(&mut self, rel_path: &str) {
        self.nav = ActiveNav::Notes;
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        let fname = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
        let stem_chars = if fname.to_ascii_lowercase().ends_with(".todo.md") && fname.len() > 8 {
            fname[..fname.len() - 8].chars().count()
        } else {
            fname
                .rfind('.')
                .map(|dot_byte| fname[..dot_byte].chars().count())
                .unwrap_or_else(|| fname.chars().count())
        };
        self.rename_target = Some(rel_path.to_string());
        self.rename_is_folder = false;
        self.rename_input
            .set_text_with_selection(fname, 0, stem_chars);
        self.input_focus = InputFocus::RenameNote;
    }

    pub fn start_renaming_folder(&mut self, rel_path: &str) {
        self.ensure_sidebar_open();
        self.sidebar_tab = SidebarTab::Files;
        let name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
        let len = name.chars().count();
        self.rename_target = Some(rel_path.to_string());
        self.rename_is_folder = true;
        self.rename_input.set_text_with_selection(name, 0, len);
        self.input_focus = InputFocus::RenameNote;
    }

    pub fn cancel_rename(&mut self) {
        self.rename_target = None;
        self.rename_is_folder = false;
        self.rename_input.clear();
        self.input_focus = if self.is_viewing_todos() {
            InputFocus::TodoTitle
        } else {
            InputFocus::Editor
        };
    }

    pub fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(old_rel) = self.rename_target.take() else {
            return;
        };
        let is_folder = self.rename_is_folder;
        self.rename_is_folder = false;
        let new_name = self.rename_input.text.trim().to_string();
        self.rename_input.clear();
        self.input_focus = InputFocus::Editor;

        if new_name.is_empty() {
            return;
        }

        if is_folder {
            match self.vault.rename_folder(&old_rel, &new_name, self.file_sort) {
                Ok(new_rel) => {
                    let old_prefix = format!("{}/", old_rel);
                    let new_prefix = format!("{}/", new_rel);
                    for tab in &mut self.tabs {
                        if let Some(rest) = tab.rel_path.strip_prefix(&old_prefix) {
                            tab.rel_path = format!("{}{}", new_prefix, rest);
                        }
                    }
                    if let Some(ref cur_todo) = self.active_todo_rel {
                        if let Some(rest) = cur_todo.strip_prefix(&old_prefix) {
                            let updated = format!("{}{}", new_prefix, rest);
                            if let Some(abs) =
                                self.vault.note(&updated).map(|n| n.abs_path.clone())
                            {
                                self.todos.file_path = abs;
                            }
                            self.active_todo_rel = Some(updated);
                        }
                    }
                    let updated_collapsed: BTreeSet<String> = self
                        .collapsed_folders
                        .iter()
                        .map(|f| {
                            if f == &old_rel {
                                new_rel.clone()
                            } else if let Some(rest) = f.strip_prefix(&old_prefix) {
                                format!("{}{}", new_prefix, rest)
                            } else {
                                f.clone()
                            }
                        })
                        .collect();
                    self.collapsed_folders = updated_collapsed;
                    self.rebuild_sidebar_rows();
                    if new_rel != old_rel {
                        self.notify_toast(format!("Renamed folder to {}", new_rel), cx);
                    }
                }
                Err(err) => self.notify_toast(err, cx),
            }
            return;
        }

        self.flush_dirty_tabs_silently();
        match self.vault.rename_note(&old_rel, &new_name, self.file_sort) {
            Ok((new_rel, new_kind)) => {
                let updated_disk_content = self
                    .vault
                    .note(&new_rel)
                    .filter(|n| n.content_loaded)
                    .map(|n| n.content.to_string());
                if self.active_todo_rel.as_deref() == Some(old_rel.as_str()) {
                    if let Some(abs) = self.vault.note(&new_rel).map(|n| n.abs_path.clone()) {
                        self.todos.file_path = abs;
                        self.active_todo_rel = Some(new_rel.clone());
                    }
                }
                for tab in &mut self.tabs {
                    if tab.rel_path == old_rel {
                        tab.rel_path = new_rel.clone();
                        tab.kind = new_kind;
                        if let Some(ref synced) = updated_disk_content {
                            if tab.buffer.to_text() != *synced {
                                let prev_row = tab.buffer.row;
                                let prev_col = tab.buffer.col;
                                let vim_on = tab.buffer.vim_enabled;
                                tab.buffer = VimBuffer::from_text(synced, vim_on);
                                tab.buffer.row =
                                    prev_row.min(tab.buffer.lines.len().saturating_sub(1));
                                let line_len = tab.buffer.lines[tab.buffer.row].chars().count();
                                tab.buffer.col = prev_col.min(line_len);
                                tab.buffer.dirty = false;
                            }
                        }
                        tab.cached_meta_version = 0;
                        tab.cached_blocks_version = 0;
                        if new_kind != NoteKind::Todo {
                            tab.ensure_meta_cache();
                            if self.editor_mode != EditorMode::Edit {
                                let vault = &self.vault;
                                tab.ensure_preview_cache(vault);
                            }
                        }
                    }
                }
                if new_kind == NoteKind::Todo
                    && self
                        .active_tab_ref()
                        .is_some_and(|t| t.rel_path == new_rel)
                {
                    self.active_todo_rel = None;
                    self.activate_todo_file(&new_rel);
                    self.input_focus = InputFocus::TodoTitle;
                }
                self.rebuild_sidebar_rows();
                if new_rel != old_rel {
                    self.notify_toast(format!("Renamed to {}", new_rel), cx);
                }
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    /// Move one or more notes into `dest_folder` (`Some("Dir/Sub")` or `None` for vault root).
    pub fn move_notes_to_folder(
        &mut self,
        rel_paths: &[String],
        dest_folder: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if rel_paths.len() <= 1 {
            if let Some(first) = rel_paths.first() {
                self.move_note_to_folder(first, dest_folder, cx);
            }
            return;
        }
        if self.rename_target.is_some() {
            self.commit_rename(cx);
        }
        self.flush_dirty_tabs_silently();
        let mut moved = 0usize;
        let mut last_err: Option<String> = None;
        let mut new_selected = BTreeSet::new();
        for old_rel in rel_paths {
            match self.vault.move_note_to_folder(old_rel, dest_folder, self.file_sort) {
                Ok((new_rel, new_kind)) => {
                    if new_rel != *old_rel {
                        moved += 1;
                        if self.active_todo_rel.as_deref() == Some(old_rel.as_str()) {
                            if let Some(abs) =
                                self.vault.note(&new_rel).map(|n| n.abs_path.clone())
                            {
                                self.todos.file_path = abs;
                                self.active_todo_rel = Some(new_rel.clone());
                            }
                        }
                        for tab in &mut self.tabs {
                            if tab.rel_path == *old_rel {
                                tab.rel_path = new_rel.clone();
                                tab.kind = new_kind;
                                tab.cached_meta_version = 0;
                                tab.cached_blocks_version = 0;
                                if new_kind != NoteKind::Todo {
                                    tab.ensure_meta_cache();
                                    if self.editor_mode != EditorMode::Edit {
                                        let vault = &self.vault;
                                        tab.ensure_preview_cache(vault);
                                    }
                                }
                            }
                        }
                    }
                    new_selected.insert(new_rel);
                }
                Err(err) => last_err = Some(err),
            }
        }
        if moved > 0 {
            if let Some(dir) = dest_folder.map(|d| d.trim_matches('/')).filter(|d| !d.is_empty()) {
                let mut accum = String::new();
                for part in dir.split('/') {
                    if !accum.is_empty() {
                        accum.push('/');
                    }
                    accum.push_str(part);
                    self.collapsed_folders.remove(&accum);
                }
            }
            self.selected_files = new_selected;
            self.rebuild_sidebar_rows();
            let toast = match (
                self.effective_language(),
                dest_folder.map(|d| d.trim_matches('/')).filter(|d| !d.is_empty()),
            ) {
                (Language::Zh, Some(dir)) => format!("已将 {} 篇笔记移至 {}", moved, dir),
                (Language::Zh, None) => format!("已将 {} 篇笔记移至根目录", moved),
                (Language::En, Some(dir)) => format!("Moved {} notes to {}", moved, dir),
                (Language::En, None) => format!("Moved {} notes to root", moved),
            };
            self.notify_toast(toast, cx);
        } else if let Some(err) = last_err {
            self.notify_toast(err, cx);
        }
    }

    /// Handle left-clicking a file in the sidebar:
    /// - Plain click: clear multi-selection and open note
    /// - Cmd+Click (macOS) / Ctrl+Click (Windows/Linux): toggle file in multi-selection
    /// - Shift+Click: select contiguous range of visible files from anchor to clicked file
    pub fn handle_sidebar_file_click(
        &mut self,
        rel_path: &str,
        mods: Modifiers,
        cx: &mut Context<Self>,
    ) {
        if self.rename_target.is_some() {
            self.commit_rename(cx);
        }
        let primary = is_primary_mod(&mods);
        if primary {
            if self.selected_files.is_empty() {
                if let Some(seed) = self
                    .selection_anchor
                    .clone()
                    .or_else(|| self.active_tab_ref().map(|t| t.rel_path.clone()))
                {
                    if seed != rel_path && self.vault.note(&seed).is_some() {
                        self.selected_files.insert(seed);
                    }
                }
            }
            if !self.selected_files.remove(rel_path) {
                self.selected_files.insert(rel_path.to_string());
            }
            self.selection_anchor = Some(rel_path.to_string());
            return;
        }
        if mods.shift {
            let mut visible_files: Vec<String> = Vec::new();
            for row in &self.sidebar_rows {
                if let SidebarRow::File { rel_path: r, .. } = row {
                    if !visible_files.contains(r) {
                        visible_files.push(r.clone());
                    }
                }
            }
            let anchor = self
                .selection_anchor
                .clone()
                .or_else(|| self.active_tab_ref().map(|t| t.rel_path.clone()));
            if let (Some(a), Some(target_idx)) = (
                anchor.and_then(|a| visible_files.iter().position(|r| r == &a)),
                visible_files.iter().position(|r| r == rel_path),
            ) {
                let (lo, hi) = if a <= target_idx {
                    (a, target_idx)
                } else {
                    (target_idx, a)
                };
                self.selected_files.clear();
                for r in &visible_files[lo..=hi] {
                    self.selected_files.insert(r.clone());
                }
                return;
            }
            self.selected_files.insert(rel_path.to_string());
            self.selection_anchor = Some(rel_path.to_string());
            return;
        }
        self.selected_files.clear();
        self.selection_anchor = Some(rel_path.to_string());
        self.open_note(rel_path, None);
    }

    /// Move a note into `dest_folder` (`Some("Dir/Sub")` or `None` for vault root),
    /// updating any open tabs, active todo file, folder expansion state, and sidebar rows.
    pub fn move_note_to_folder(
        &mut self,
        old_rel: &str,
        dest_folder: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.rename_target.is_some() {
            self.commit_rename(cx);
        }
        self.flush_dirty_tabs_silently();
        match self.vault.move_note_to_folder(old_rel, dest_folder, self.file_sort) {
            Ok((new_rel, new_kind)) => {
                if new_rel == old_rel {
                    return;
                }
                if let Some(dir) = dest_folder.map(|d| d.trim_matches('/')).filter(|d| !d.is_empty())
                {
                    // Expand destination folder (and any ancestor folders) so the moved file is immediately visible
                    let mut accum = String::new();
                    for part in dir.split('/') {
                        if !accum.is_empty() {
                            accum.push('/');
                        }
                        accum.push_str(part);
                        self.collapsed_folders.remove(&accum);
                    }
                }
                if self.active_todo_rel.as_deref() == Some(old_rel) {
                    if let Some(abs) = self.vault.note(&new_rel).map(|n| n.abs_path.clone()) {
                        self.todos.file_path = abs;
                        self.active_todo_rel = Some(new_rel.clone());
                    }
                }
                for tab in &mut self.tabs {
                    if tab.rel_path == old_rel {
                        tab.rel_path = new_rel.clone();
                        tab.kind = new_kind;
                        tab.cached_meta_version = 0;
                        tab.cached_blocks_version = 0;
                        if new_kind != NoteKind::Todo {
                            tab.ensure_meta_cache();
                            if self.editor_mode != EditorMode::Edit {
                                let vault = &self.vault;
                                tab.ensure_preview_cache(vault);
                            }
                        }
                    }
                }
                self.rebuild_sidebar_rows();
                let toast = match dest_folder
                    .map(|d| d.trim_matches('/'))
                    .filter(|d| !d.is_empty())
                {
                    Some(dir) => format!("{} {}", self.tr("sidebar.moved_to"), dir),
                    None => self.tr("sidebar.moved_to_root").to_string(),
                };
                self.notify_toast(toast, cx);
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    /// Helper returning mutable access to whichever single-line `TextInputState` is currently focused.
    fn focused_text_input_mut(&mut self) -> Option<&mut TextInputState> {
        match self.input_focus {
            InputFocus::Palette => Some(&mut self.palette_query),
            InputFocus::GlobalSearch => Some(&mut self.search_query),
            InputFocus::SidebarFilter => Some(&mut self.sidebar_filter),
            InputFocus::RenameNote => Some(&mut self.rename_input),
            InputFocus::TodoTitle => Some(&mut self.todo_draft.title),
            InputFocus::TodoCategory => Some(&mut self.todo_draft.category),
            InputFocus::TodoStartTime => Some(&mut self.todo_draft.start_input),
            InputFocus::TodoCustomTag => Some(&mut self.todo_draft.custom_tag),
            InputFocus::TodoEditTitle => Some(&mut self.todo_edit_title),
            InputFocus::TodoEditCategory => Some(&mut self.todo_edit_category),
            InputFocus::TodoEditCustomTag => Some(&mut self.todo_edit_custom_tag),
            InputFocus::PropNewKey => Some(&mut self.prop_new_key),
            InputFocus::PropNewVal => Some(&mut self.prop_new_val),
            InputFocus::PropEditVal => Some(&mut self.prop_edit_val),
            InputFocus::TableCell => Some(&mut self.table_cell_input),
            InputFocus::AiChat => Some(&mut self.ai_input),
            InputFocus::SettingsHidden => Some(&mut self.settings_hidden_input),
            InputFocus::SettingsDeviceName => Some(&mut self.settings_device_name),
            InputFocus::SettingsWebDavUrl => Some(&mut self.settings_webdav_url),
            InputFocus::SettingsWebDavUser => Some(&mut self.settings_webdav_user),
            InputFocus::SettingsWebDavPass => Some(&mut self.settings_webdav_pass),
            InputFocus::SettingsWebDavE2eePass => Some(&mut self.settings_webdav_e2ee_pass),
            InputFocus::SettingsGitRemote => Some(&mut self.settings_git_remote),
            InputFocus::SettingsAiBaseUrl => Some(&mut self.settings_ai_base_url),
            InputFocus::SettingsAiApiKey => Some(&mut self.settings_ai_api_key),
            InputFocus::SettingsAiModel => Some(&mut self.settings_ai_model),
            InputFocus::SettingsHttpBind => Some(&mut self.settings_http_bind),
            InputFocus::SettingsHttpToken => Some(&mut self.settings_http_token),
            InputFocus::SettingsWebuiUsername => Some(&mut self.settings_webui_username),
            InputFocus::SettingsWebuiPassword => Some(&mut self.settings_webui_password),
            InputFocus::Editor => None,
        }
    }

    pub fn open_vault_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Select Obsidian Vault Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(dir) = paths.into_iter().next() {
                    let _ = this.update(cx, |ws, cx| {
                        ws.start_vault_load(dir, cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn pick_assets_folder_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Pick Image Assets Folder".into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = receiver.await {
                if let Some(dir) = paths.into_iter().next() {
                    let _ = this.update(cx, |ws, cx| {
                        let chosen = ws.vault.set_assets_folder_from_path(dir);
                        let root = ws.vault.root.clone();
                        ws.config.set_assets_folder_for(&root, chosen.clone());
                        let vault_snapshot = ws.vault.clone();
                        for tab in &mut ws.tabs {
                            tab.invalidate_image_cache(&vault_snapshot);
                        }
                        ws.notify_toast(format!("Assets folder set to: {}", chosen), cx);
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn handle_copy(&mut self, cx: &mut Context<Self>) {
        if let Some(inp) = self.focused_text_input_mut() {
            let text = inp.selected_text().unwrap_or_else(|| inp.text.clone());
            if !text.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                self.notify_toast("Copied", cx);
            }
            return;
        }
        if let Some(ai_sel) = self.selected_ai_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(ai_sel));
            let msg = self.tr("ai.copied");
            self.notify_toast(msg, cx);
            return;
        }
        if self.nav == ActiveNav::Notes {
            if let Some(selected) = self.active_tab_ref().and_then(|t| t.selected_preview_text()) {
                cx.write_to_clipboard(ClipboardItem::new_string(selected));
                self.notify_toast("Copied selection", cx);
                return;
            }
            if self.input_focus == InputFocus::Editor && self.editor_mode != EditorMode::View {
                if let Some(tab) = self.active_tab_ref() {
                    if tab.buffer.mode == VimMode::Visual {
                        if let Some((ar, _)) = tab.buffer.visual_anchor {
                            let (s, e) = if ar <= tab.buffer.row {
                                (ar, tab.buffer.row)
                            } else {
                                (tab.buffer.row, ar)
                            };
                            let text = tab.buffer.lines[s..=e].join("\n");
                            cx.write_to_clipboard(ClipboardItem::new_string(text));
                            self.notify_toast("Copied selection", cx);
                            return;
                        }
                    }
                    if let Some(line) = tab.buffer.lines.get(tab.buffer.row) {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                        self.notify_toast("Copied line", cx);
                    }
                }
            }
        }
    }

    pub fn handle_cut(&mut self, cx: &mut Context<Self>) {
        if self.input_focus != InputFocus::Editor {
            let focus = self.input_focus;
            if let Some(inp) = self.focused_text_input_mut() {
                let text = if let Some(sel) = inp.selected_text() {
                    inp.delete_selection();
                    sel
                } else {
                    let all = inp.text.clone();
                    inp.clear();
                    all
                };
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    if focus == InputFocus::Palette {
                        self.palette_selected = 0;
                        self.refresh_palette_results();
                    } else if focus == InputFocus::GlobalSearch {
                        self.run_global_search(true, cx);
                    } else if focus == InputFocus::SidebarFilter {
                        self.rebuild_sidebar_rows();
                    } else if Self::is_settings_input_focus(focus) {
                        self.commit_settings_inputs();
                    }
                }
            }
            return;
        }
        if self.nav == ActiveNav::Notes && self.editor_mode != EditorMode::View {
            if let Some(idx) = self.active_tab {
                if let Some(line) = self.tabs[idx]
                    .buffer
                    .lines
                    .get(self.tabs[idx].buffer.row)
                    .cloned()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(line));
                    self.tabs[idx]
                        .buffer
                        .handle_key_ext("d", Some("d"), false, false, false);
                    self.tabs[idx]
                        .buffer
                        .handle_key_ext("d", Some("d"), false, false, false);
                    self.sync_active_tab_after_edit(cx);
                    self.notify_toast("Cut line", cx);
                }
            }
        }
    }

    pub fn handle_select_all(&mut self) {
        if let Some(inp) = self.focused_text_input_mut() {
            inp.select_all();
            return;
        }
        if self.nav == ActiveNav::Notes {
            let mode = self.editor_mode;
            if let Some(tab) = self.active_tab_mut() {
                if mode == EditorMode::View {
                    tab.select_all_preview();
                } else {
                    tab.buffer.mode = VimMode::Visual;
                    tab.buffer.visual_anchor = Some((0, 0));
                    let last = tab.buffer.lines.len().saturating_sub(1);
                    tab.buffer.set_cursor(last, 0);
                }
            }
        }
    }

    /// Show a native OS confirmation alert before moving a note to Trash / deleting it.
    pub fn confirm_delete_notes(
        &mut self,
        rel_paths: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if rel_paths.is_empty() {
            return;
        }
        if rel_paths.len() == 1 {
            self.confirm_delete_note(rel_paths[0].clone(), window, cx);
            return;
        }
        let count = rel_paths.len();
        let preview_names: Vec<&str> = rel_paths
            .iter()
            .take(5)
            .map(|p| p.rsplit('/').next().unwrap_or(p.as_str()))
            .collect();
        let suffix = if count > 5 {
            format!(" … (+{})", count - 5)
        } else {
            String::new()
        };
        let title = match self.effective_language() {
            Language::Zh => format!("{} ({} 篇)", self.tr("dialog.delete_multi_title"), count),
            Language::En => format!("{} ({})", self.tr("dialog.delete_multi_title"), count),
        };
        let detail = format!(
            "{}\n\n{}{}",
            self.tr("dialog.delete_multi_detail"),
            preview_names.join(", "),
            suffix
        );
        let answers = [
            PromptButton::ok(self.tr("dialog.delete_confirm")),
            PromptButton::cancel(self.tr("dialog.cancel")),
        ];
        let receiver = window.prompt(PromptLevel::Warning, &title, Some(&detail), &answers, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(0) = receiver.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.delete_notes(&rel_paths, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_notes(&mut self, rel_paths: &[String], cx: &mut Context<Self>) {
        let mut deleted = 0usize;
        let mut last_err: Option<String> = None;
        for rel in rel_paths {
            if self.rename_target.as_deref() == Some(rel.as_str()) {
                self.cancel_rename();
            }
            match self.vault.delete_note(rel, self.file_sort) {
                Ok(()) => {
                    deleted += 1;
                    self.selected_files.remove(rel);
                    while let Some(pos) = self.tabs.iter().position(|t| t.rel_path == *rel) {
                        self.close_tab(pos);
                    }
                    if self.active_todo_rel.as_deref() == Some(rel.as_str()) {
                        self.active_todo_rel = None;
                    }
                    self.search_hits.retain(|h| h.rel_path != *rel);
                }
                Err(err) => last_err = Some(err),
            }
        }
        if self.active_todo_rel.is_none() {
            if let Some(next_todo) = self.vault.todo_files().into_iter().next() {
                self.activate_todo_file(&next_todo);
            } else {
                self.todos.items.clear();
            }
        }
        if self
            .search_selected_file
            .as_ref()
            .is_some_and(|sel| !self.search_hits.iter().any(|h| &h.rel_path == sel))
        {
            self.search_selected_file = self.search_hits.first().map(|h| h.rel_path.clone());
            self.search_selected_idx = 0;
        }
        self.selected_files.clear();
        self.selection_anchor = None;
        self.rebuild_sidebar_rows();
        if self.palette_open {
            self.refresh_palette_results();
        }
        if deleted > 0 {
            let msg = match self.effective_language() {
                Language::En => format!("Deleted {} notes", deleted),
                Language::Zh => format!("已删除 {} 篇笔记", deleted),
            };
            self.notify_toast(msg, cx);
        } else if let Some(err) = last_err {
            self.notify_toast(err, cx);
        }
    }

    pub fn confirm_delete_note(
        &mut self,
        rel_path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("{} \"{}\"", self.tr("dialog.delete_title"), rel_path);
        let detail = self.tr("dialog.delete_detail");
        let answers = [
            PromptButton::ok(self.tr("dialog.delete_confirm")),
            PromptButton::cancel(self.tr("dialog.cancel")),
        ];
        let receiver = window.prompt(PromptLevel::Warning, &title, Some(detail), &answers, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(0) = receiver.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.delete_note(&rel_path, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_note(&mut self, rel_path: &str, cx: &mut Context<Self>) {
        if self.rename_target.as_deref() == Some(rel_path) {
            self.cancel_rename();
        }
        match self.vault.delete_note(rel_path, self.file_sort) {
            Ok(()) => {
                // Close any open tab(s) for this deleted note
                while let Some(pos) = self.tabs.iter().position(|t| t.rel_path == rel_path) {
                    self.close_tab(pos);
                }
                // If this was the active todo file, switch to another `.todo.md` if available
                if self.active_todo_rel.as_deref() == Some(rel_path) {
                    self.active_todo_rel = None;
                    if let Some(next_todo) = self.vault.todo_files().into_iter().next() {
                        self.activate_todo_file(&next_todo);
                    } else {
                        self.todos.items.clear();
                    }
                }
                // Remove from active global search results if present
                self.search_hits.retain(|h| h.rel_path != rel_path);
                if self.search_selected_file.as_deref() == Some(rel_path) {
                    self.search_selected_file =
                        self.search_hits.first().map(|h| h.rel_path.clone());
                    self.search_selected_idx = 0;
                }
                self.rebuild_sidebar_rows();
                if self.palette_open {
                    self.refresh_palette_results();
                }
                let msg = match self.effective_language() {
                    Language::En => format!("Deleted {}", rel_path),
                    Language::Zh => format!("已删除 {}", rel_path),
                };
                self.notify_toast(msg, cx);
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn confirm_delete_folder(
        &mut self,
        folder_rel: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("{} \"{}\"", self.tr("dialog.delete_folder_title"), folder_rel);
        let detail = self.tr("dialog.delete_folder_detail");
        let answers = [
            PromptButton::ok(self.tr("dialog.delete_confirm")),
            PromptButton::cancel(self.tr("dialog.cancel")),
        ];
        let receiver = window.prompt(PromptLevel::Warning, &title, Some(detail), &answers, cx);
        cx.spawn(async move |this, cx| {
            if let Ok(0) = receiver.await {
                let _ = this.update(cx, |ws, cx| {
                    ws.delete_folder(&folder_rel, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn delete_folder(&mut self, folder_rel: &str, cx: &mut Context<Self>) {
        if self.rename_target.as_deref() == Some(folder_rel) {
            self.cancel_rename();
        }
        match self.vault.delete_folder(folder_rel, self.file_sort) {
            Ok(removed_notes) => {
                for rel in &removed_notes {
                    while let Some(pos) = self.tabs.iter().position(|t| &t.rel_path == rel) {
                        self.close_tab(pos);
                    }
                    if self.active_todo_rel.as_deref() == Some(rel.as_str()) {
                        self.active_todo_rel = None;
                    }
                }
                if self.active_todo_rel.is_none() {
                    if let Some(next_todo) = self.vault.todo_files().into_iter().next() {
                        self.activate_todo_file(&next_todo);
                    } else {
                        self.todos.items.clear();
                    }
                }
                let prefix = format!("{}/", folder_rel);
                self.collapsed_folders
                    .retain(|f| f != folder_rel && !f.starts_with(&prefix));
                self.search_hits
                    .retain(|h| !h.rel_path.starts_with(&prefix));
                self.rebuild_sidebar_rows();
                if self.palette_open {
                    self.refresh_palette_results();
                }
                let msg = match self.effective_language() {
                    Language::En => format!("Deleted folder {}", folder_rel),
                    Language::Zh => format!("已删除文件夹 {}", folder_rel),
                };
                self.notify_toast(msg, cx);
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn show_sidebar_folder_context_menu(
        &mut self,
        folder_rel: &str,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = folder_rel.to_string();
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.new_note"), "", true),
            NativeMenuEntry::item(2, self.tr("ctx.new_txt_note"), "", true),
            NativeMenuEntry::item(3, self.tr("ctx.new_todo_note"), "", true),
            NativeMenuEntry::item(4, self.tr("ctx.new_subfolder"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(5, self.tr("ctx.rename_folder"), "", true),
            NativeMenuEntry::item(6, self.tr("ctx.reveal_finder"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(7, self.tr("ctx.delete_folder"), "", true),
        ];
        self.open_context_menu(
            pos,
            entries,
            ContextMenuTarget::SidebarFolder(folder),
            window,
            cx,
        );
    }

    pub fn show_sidebar_tag_context_menu(
        &mut self,
        tag: &str,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clean = tag.trim().trim_start_matches('#').to_string();
        let entries = vec![
            NativeMenuEntry::item(
                1,
                format!("{} (#{})", self.tr("ctx.new_note_with_tag"), clean),
                "",
                true,
            ),
            NativeMenuEntry::item(
                2,
                format!("{} (#{})", self.tr("ctx.new_todo_with_tag"), clean),
                "",
                true,
            ),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(3, format!("{} #{}", self.tr("ctx.copy_tag"), clean), "", true),
        ];
        self.open_context_menu(
            pos,
            entries,
            ContextMenuTarget::SidebarTag(clean),
            window,
            cx,
        );
    }

    pub fn reveal_active_in_finder(&mut self, cx: &mut Context<Self>) {
        if let Some(rel) = self.active_tab_ref().map(|t| t.rel_path.clone()) {
            if let Some(note) = self.vault.note(&rel) {
                reveal_in_file_manager(&note.abs_path);
                return;
            }
        }
        reveal_in_file_manager(&self.vault.root);
        self.notify_toast("Revealed vault in Finder", cx);
    }

    pub fn show_preview_context_menu(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rel) = self.active_tab_ref().map(|t| t.rel_path.clone()) else {
            return;
        };
        let has_selection = self
            .active_tab_ref()
            .and_then(|t| t.selected_preview_text())
            .is_some();
        let is_bookmarked = self.vault.bookmarks.contains(&rel);
        let is_pinned = self.vault.pins.contains(&rel);

        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.copy"), "c", has_selection),
            NativeMenuEntry::item(2, self.tr("ctx.copy_all"), "", true),
            NativeMenuEntry::item(3, self.tr("ctx.select_all"), "a", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(4, self.tr("ctx.switch_edit"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(
                10,
                if is_pinned {
                    self.tr("ctx.unpin_note")
                } else {
                    self.tr("ctx.pin_note")
                },
                "",
                true,
            ),
            NativeMenuEntry::item(
                6,
                if is_bookmarked {
                    self.tr("ctx.remove_bookmark")
                } else {
                    self.tr("ctx.add_bookmark")
                },
                "d",
                true,
            ),
            NativeMenuEntry::item(7, self.tr("ctx.copy_note_path"), "", true),
            NativeMenuEntry::item(8, self.tr("ctx.reveal_finder"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(9, self.tr("ctx.delete_note"), "", true),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::Preview(rel), window, cx);
    }

    pub fn show_editor_context_menu(
        &mut self,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(rel) = self.active_tab_ref().map(|t| t.rel_path.clone()) else {
            return;
        };
        let is_bookmarked = self.vault.bookmarks.contains(&rel);
        let is_pinned = self.vault.pins.contains(&rel);
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.cut_line"), "x", true),
            NativeMenuEntry::item(2, self.tr("ctx.copy_line"), "c", true),
            NativeMenuEntry::item(3, self.tr("ctx.paste"), "v", true),
            NativeMenuEntry::item(4, self.tr("ctx.paste_image"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(5, self.tr("ctx.undo"), "z", true),
            NativeMenuEntry::item(6, self.tr("ctx.redo"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(7, self.tr("menu.save"), "s", true),
            NativeMenuEntry::item(
                12,
                if is_pinned {
                    self.tr("ctx.unpin_note")
                } else {
                    self.tr("ctx.pin_note")
                },
                "",
                true,
            ),
            NativeMenuEntry::item(
                8,
                if is_bookmarked {
                    self.tr("ctx.remove_bookmark")
                } else {
                    self.tr("ctx.add_bookmark")
                },
                "d",
                true,
            ),
            NativeMenuEntry::item(
                9,
                if self.config.vim_enabled {
                    self.tr("ctx.disable_vim")
                } else {
                    self.tr("ctx.enable_vim")
                },
                "",
                true,
            ),
            NativeMenuEntry::item(10, self.tr("ctx.reveal_finder"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(11, self.tr("ctx.delete_note"), "", true),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::Editor(rel), window, cx);
    }

    pub fn show_sidebar_file_context_menu(
        &mut self,
        rel_path: &str,
        pos: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.selected_files.len() > 1 && self.selected_files.contains(rel_path) {
            let files: Vec<String> = self.selected_files.iter().cloned().collect();
            let count = files.len();
            let all_pinned = files.iter().all(|f| self.vault.pins.contains(f));
            let del_label = match self.effective_language() {
                Language::Zh => format!("删除 {} 篇笔记…", count),
                Language::En => format!("Delete {} Notes…", count),
            };
            let pin_label = match (self.effective_language(), all_pinned) {
                (Language::Zh, false) => format!("置顶 {} 篇笔记", count),
                (Language::Zh, true) => format!("取消置顶 {} 篇笔记", count),
                (Language::En, false) => format!("Pin {} Notes", count),
                (Language::En, true) => format!("Unpin {} Notes", count),
            };
            let entries = vec![
                NativeMenuEntry::item(1, del_label, "", true),
                NativeMenuEntry::item(2, pin_label, "", true),
                NativeMenuEntry::separator(),
                NativeMenuEntry::item(3, self.tr("sidebar.clear_selection"), "", true),
            ];
            self.open_context_menu(
                pos,
                entries,
                ContextMenuTarget::SidebarMultiFiles(files),
                window,
                cx,
            );
            return;
        }
        if !self.selected_files.is_empty() && !self.selected_files.contains(rel_path) {
            self.selected_files.clear();
        }
        let rel = rel_path.to_string();
        let is_bookmarked = self.vault.bookmarks.contains(rel_path);
        let is_pinned = self.vault.pins.contains(rel_path);
        let entries = vec![
            NativeMenuEntry::item(1, self.tr("ctx.open_note"), "", true),
            NativeMenuEntry::item(2, self.tr("ctx.rename"), "", true),
            NativeMenuEntry::item(
                8,
                if is_pinned {
                    self.tr("ctx.unpin_note")
                } else {
                    self.tr("ctx.pin_note")
                },
                "",
                true,
            ),
            NativeMenuEntry::item(
                3,
                if is_bookmarked {
                    self.tr("ctx.remove_bookmark")
                } else {
                    self.tr("ctx.bookmark_note")
                },
                "",
                true,
            ),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(4, self.tr("ctx.copy_rel_path"), "", true),
            NativeMenuEntry::item(5, self.tr("ctx.reveal_finder"), "", true),
            NativeMenuEntry::separator(),
            NativeMenuEntry::item(6, self.tr("ctx.new_note"), "n", true),
            NativeMenuEntry::item(9, self.tr("ctx.new_txt_note"), "", true),
            NativeMenuEntry::item(7, self.tr("ctx.delete_note"), "", true),
        ];
        self.open_context_menu(pos, entries, ContextMenuTarget::SidebarFile(rel), window, cx);
    }

    pub fn handle_paste(&mut self, cx: &mut Context<Self>) {
        if self.input_focus != InputFocus::Editor {
            if let Some(text) = read_clipboard_text(cx) {
                let focus = self.input_focus;
                if let Some(inp) = self.focused_text_input_mut() {
                    inp.insert_str(&text);
                }
                match focus {
                    InputFocus::Palette => {
                        self.palette_selected = 0;
                        self.refresh_palette_results();
                    }
                    InputFocus::GlobalSearch => {
                        self.run_global_search(true, cx);
                    }
                    InputFocus::SidebarFilter => {
                        self.rebuild_sidebar_rows();
                    }
                    f if Self::is_settings_input_focus(f) => {
                        self.commit_settings_inputs();
                    }
                    _ => {}
                }
            }
            return;
        }

        let Some(idx) = self.active_tab else {
            return;
        };
        let note_stem = self.tabs[idx]
            .rel_path
            .rsplit('/')
            .next()
            .unwrap_or("note")
            .split('.')
            .next()
            .unwrap_or("note")
            .to_string();

        if let Ok((rel_link, _abs)) = self.vault.save_clipboard_image(&note_stem) {
            let md_snippet = format!("![{}]({})", note_stem, rel_link);
            self.tabs[idx].buffer.insert_str(&md_snippet);
            let vault = &self.vault;
            self.tabs[idx].ensure_preview_cache(vault);
            self.save_active_note(cx);
            self.notify_toast(format!("Pasted image -> {}", rel_link), cx);
            return;
        }

        if let Some(text) = read_clipboard_text(cx) {
            self.tabs[idx].buffer.insert_str(&text);
            self.sync_active_tab_after_edit(cx);
            self.notify_toast("Pasted text", cx);
        }
    }

    pub fn paste_image_explicit(&mut self, cx: &mut Context<Self>) {
        let Some(idx) = self.active_tab else {
            self.notify_toast("Open a note first to paste an image", cx);
            return;
        };
        let note_stem = self.tabs[idx]
            .rel_path
            .rsplit('/')
            .next()
            .unwrap_or("note")
            .split('.')
            .next()
            .unwrap_or("note")
            .to_string();
        match self.vault.save_clipboard_image(&note_stem) {
            Ok((rel_link, _)) => {
                let md_snippet = format!("![{}]({})", note_stem, rel_link);
                self.tabs[idx].buffer.insert_str(&md_snippet);
                let vault = &self.vault;
                self.tabs[idx].ensure_preview_cache(vault);
                self.save_active_note(cx);
                self.notify_toast(format!("Saved clipboard image -> {}", rel_link), cx);
            }
            Err(err) => self.notify_toast(err, cx),
        }
    }

    pub fn add_todo_from_draft(&mut self, cx: &mut Context<Self>) {
        let title = self.todo_draft.title.text.trim().to_string();
        if title.is_empty() {
            self.notify_toast("Enter a todo title first", cx);
            return;
        }
        let now = Local::now();
        let start_time =
            parse_start_time_input(&self.todo_draft.start_input.text, now).unwrap_or(now);
        let category = if self.todo_draft.category.text.trim().is_empty() {
            "General".to_string()
        } else {
            self.todo_draft.category.text.trim().to_string()
        };
        let mut tags = self.todo_draft.tags.clone();
        let extra = self.todo_draft.custom_tag.text.trim().trim_start_matches('#');
        if !extra.is_empty() && !tags.iter().any(|t| t.eq_ignore_ascii_case(extra)) {
            tags.push(extra.to_string());
        }

        let item = TodoItem::new(
            title.clone(),
            self.todo_draft.color,
            category,
            tags,
            start_time,
        );
        self.todos.add(item);
        self.sync_active_todo_to_vault();
        self.todo_draft.title.clear();
        self.todo_draft.custom_tag.clear();
        self.notify_toast(format!("Added todo: {}", title), cx);
    }

    pub fn execute_palette_item(
        &mut self,
        item: &PaletteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette();
        match &item.kind {
            PaletteItemKind::File(rel) => self.open_note(rel, None),
            PaletteItemKind::Tag(tag) => self.open_tag_in_sidebar(tag),
            PaletteItemKind::Todo(_) => {
                self.nav = ActiveNav::Todos;
                self.input_focus = InputFocus::TodoTitle;
            }
            PaletteItemKind::Action(act) => match act {
                PaletteAction::OpenVault => self.open_vault_dialog(cx),
                PaletteAction::PickAssetsFolder => self.pick_assets_folder_dialog(cx),
                PaletteAction::NewMarkdownNote => self.create_and_rename_note(cx),
                PaletteAction::DeleteActiveNote => {
                    if let Some(rel) = self.active_tab_ref().map(|t| t.rel_path.clone()) {
                        self.confirm_delete_note(rel, window, cx);
                    }
                }
                PaletteAction::ModeEdit => self.set_editor_mode(EditorMode::Edit),
                PaletteAction::ModeView => self.set_editor_mode(EditorMode::View),
                PaletteAction::ToggleVim => self.toggle_vim(cx),
                PaletteAction::ToggleTheme => self.toggle_theme(),
                PaletteAction::ToggleLanguage => self.toggle_language(cx),
                PaletteAction::ToggleBookmark => {
                    if let Some(rel) = self.active_tab_ref().map(|t| t.rel_path.clone()) {
                        let added = self.vault.toggle_bookmark(&rel);
                        self.notify_toast(
                            if added {
                                format!("Bookmarked {}", rel)
                            } else {
                                format!("Removed bookmark {}", rel)
                            },
                            cx,
                        );
                    }
                }
                PaletteAction::OpenTodos => {
                    self.nav = ActiveNav::Todos;
                    self.input_focus = InputFocus::TodoTitle;
                }
                PaletteAction::OpenGlobalSearch => self.open_global_search(cx),
                PaletteAction::PasteClipboardImage => self.paste_image_explicit(cx),
                PaletteAction::ReloadVault => {
                    let root = self.vault.root.clone();
                    self.start_vault_load(root, cx);
                }
            },
        }
    }

    fn active_ime_target(&self) -> Option<(&str, Range<usize>, Option<Range<usize>>)> {
        if self.palette_open {
            return Some((
                &self.palette_query.text,
                self.palette_query.selection_byte_range(),
                self.palette_query.marked_range.clone(),
            ));
        }
        if self.search_open {
            return Some((
                &self.search_query.text,
                self.search_query.selection_byte_range(),
                self.search_query.marked_range.clone(),
            ));
        }
        let inp: Option<&TextInputState> = match self.input_focus {
            InputFocus::Palette => Some(&self.palette_query),
            InputFocus::GlobalSearch => Some(&self.search_query),
            InputFocus::SidebarFilter => Some(&self.sidebar_filter),
            InputFocus::RenameNote => Some(&self.rename_input),
            InputFocus::TodoTitle => Some(&self.todo_draft.title),
            InputFocus::TodoCategory => Some(&self.todo_draft.category),
            InputFocus::TodoStartTime => Some(&self.todo_draft.start_input),
            InputFocus::TodoCustomTag => Some(&self.todo_draft.custom_tag),
            InputFocus::TodoEditTitle => Some(&self.todo_edit_title),
            InputFocus::TodoEditCategory => Some(&self.todo_edit_category),
            InputFocus::TodoEditCustomTag => Some(&self.todo_edit_custom_tag),
            InputFocus::PropNewKey => Some(&self.prop_new_key),
            InputFocus::PropNewVal => Some(&self.prop_new_val),
            InputFocus::PropEditVal => Some(&self.prop_edit_val),
            InputFocus::TableCell => Some(&self.table_cell_input),
            InputFocus::AiChat => Some(&self.ai_input),
            InputFocus::SettingsHidden => Some(&self.settings_hidden_input),
            InputFocus::SettingsDeviceName => Some(&self.settings_device_name),
            InputFocus::SettingsWebDavUrl => Some(&self.settings_webdav_url),
            InputFocus::SettingsWebDavUser => Some(&self.settings_webdav_user),
            InputFocus::SettingsWebDavPass => Some(&self.settings_webdav_pass),
            InputFocus::SettingsWebDavE2eePass => Some(&self.settings_webdav_e2ee_pass),
            InputFocus::SettingsGitRemote => Some(&self.settings_git_remote),
            InputFocus::SettingsAiBaseUrl => Some(&self.settings_ai_base_url),
            InputFocus::SettingsAiApiKey => Some(&self.settings_ai_api_key),
            InputFocus::SettingsAiModel => Some(&self.settings_ai_model),
            InputFocus::SettingsHttpBind => Some(&self.settings_http_bind),
            InputFocus::SettingsHttpToken => Some(&self.settings_http_token),
            InputFocus::SettingsWebuiUsername => Some(&self.settings_webui_username),
            InputFocus::SettingsWebuiPassword => Some(&self.settings_webui_password),
            InputFocus::Editor => None,
        };
        if let Some(inp) = inp {
            return Some((
                &inp.text,
                inp.selection_byte_range(),
                inp.marked_range.clone(),
            ));
        }
        if self.settings_open {
            return None;
        }
        if self.nav == ActiveNav::Notes && self.editor_mode != EditorMode::View {
            if let Some(tab) = self.active_tab_ref() {
                if tab.buffer.accepts_ime_input() {
                    return Some((
                        tab.buffer.ime_active_text(),
                        tab.buffer.ime_selection_byte_range(),
                        tab.buffer.ime_marked_range(),
                    ));
                }
            }
        }
        None
    }

    fn is_settings_input_focus(focus: InputFocus) -> bool {
        matches!(
            focus,
            InputFocus::SettingsHidden
                | InputFocus::SettingsDeviceName
                | InputFocus::SettingsWebDavUrl
                | InputFocus::SettingsWebDavUser
                | InputFocus::SettingsWebDavPass
                | InputFocus::SettingsWebDavE2eePass
                | InputFocus::SettingsGitRemote
                | InputFocus::SettingsAiBaseUrl
                | InputFocus::SettingsAiApiKey
                | InputFocus::SettingsAiModel
                | InputFocus::SettingsHttpBind
                | InputFocus::SettingsHttpToken
                | InputFocus::SettingsWebuiUsername
                | InputFocus::SettingsWebuiPassword
        )
    }

    fn has_active_ime_marked(&self) -> bool {
        self.active_ime_target()
            .and_then(|(_, _, marked)| marked)
            .is_some()
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &event.keystroke;
        let mods = &ks.modifiers;
        let key = ks.key.as_str();
        let key_char = ks.key_char.as_deref();
        let primary = is_primary_mod(mods);

        if self.context_menu.is_some() && key == "escape" {
            self.context_menu = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if self.sync_log_open && key == "escape" {
            self.sync_log_open = false;
            cx.stop_propagation();
            cx.notify();
            return;
        }

        if key == "escape"
            && !self.selected_files.is_empty()
            && !self.settings_open
            && !self.palette_open
            && !self.search_open
            && self.todo_edit_id.is_none()
            && self.pending_conflicts.is_empty()
            && !self.active_tab_ref().is_some_and(|t| {
                t.buffer.vim_enabled
                    && matches!(
                        t.buffer.mode,
                        VimMode::Insert | VimMode::Visual | VimMode::Command
                    )
            })
        {
            self.selected_files.clear();
            self.selection_anchor = None;
            cx.stop_propagation();
            cx.notify();
            return;
        }

        // Settings popup keyboard handling (allows full editing of Sync / AI / Hidden wildcard inputs!)
        if self.settings_open {
            if key == "escape" {
                self.commit_settings_inputs();
                self.settings_open = false;
                if Self::is_settings_input_focus(self.input_focus) {
                    self.input_focus = InputFocus::Editor;
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if Self::is_settings_input_focus(self.input_focus) {
                if primary && !matches!(key, "left" | "right" | "backspace" | "delete" | "home" | "end") {
                    return;
                }
                if self.has_active_ime_marked() {
                    return;
                }
                if key == "enter" {
                    self.commit_settings_inputs();
                    self.notify_toast("Settings saved", cx);
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if TextInputState::handles_key(key) {
                    if let Some(inp) = self.focused_text_input_mut() {
                        if inp.handle_key(key, key_char, mods) {
                            self.commit_settings_inputs();
                        }
                    }
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            return;
        }

        // Cmd/Ctrl + 1..9 switches tabs cleanly (other primary shortcuts handled via menu actions)
        if primary && !mods.shift && key.len() == 1 {
            if let Some(digit) = key.chars().next().and_then(|c| c.to_digit(10)) {
                if (1..=9).contains(&digit) {
                    let target_idx = (digit - 1) as usize;
                    if target_idx < self.tabs.len() {
                        self.select_tab(target_idx);
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                }
            }
        }
        // Allow Cmd+Left/Right/Backspace/Delete inside single-line text inputs; other primary shortcuts go to actions
        let is_text_nav = matches!(key, "left" | "right" | "backspace" | "delete" | "home" | "end");
        if primary && !(is_text_nav && self.input_focus != InputFocus::Editor) {
            return;
        }

        // While OS IME is actively composing (e.g. Chinese Pinyin candidates), let NSTextInputContext handle all keys!
        if self.has_active_ime_marked() {
            return;
        }

        if self.palette_open {
            if self.handle_palette_key(key, key_char, mods, window, cx) {
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }

        if self.search_open {
            let handled = if key == "escape" {
                self.close_global_search();
                true
            } else if key == "up" {
                if self.search_selected_idx > 0 {
                    self.select_search_hit(self.search_selected_idx - 1);
                }
                true
            } else if key == "down" {
                if self.search_selected_idx + 1 < self.search_hits.len() {
                    self.select_search_hit(self.search_selected_idx + 1);
                }
                true
            } else if key == "enter" {
                if let Some(hit) = self
                    .search_hits
                    .get(self.search_selected_idx)
                    .or_else(|| self.search_hits.first())
                {
                    let rel = hit.rel_path.clone();
                    let ln = hit.matches.first().map(|m| m.line_number);
                    self.open_note(&rel, ln);
                }
                true
            } else if TextInputState::handles_key(key) {
                if self.search_query.handle_key(key, key_char, mods) {
                    self.run_global_search(true, cx);
                }
                true
            } else {
                false
            };
            if handled {
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }

        match self.input_focus {
            InputFocus::GlobalSearch => {}
            InputFocus::SidebarFilter => {
                let handled = if key == "escape" {
                    self.sidebar_filter.clear();
                    self.rebuild_sidebar_rows();
                    self.input_focus = InputFocus::Editor;
                    true
                } else if key == "enter" {
                    if let Some(SidebarRow::File { rel_path, .. }) = self.sidebar_rows.first() {
                        let rel = rel_path.clone();
                        self.open_note(&rel, None);
                    }
                    true
                } else if TextInputState::handles_key(key) {
                    if self.sidebar_filter.handle_key(key, key_char, mods) {
                        self.rebuild_sidebar_rows();
                    }
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::RenameNote => {
                let handled = if key == "escape" {
                    self.cancel_rename();
                    true
                } else if key == "enter" {
                    self.commit_rename(cx);
                    true
                } else if TextInputState::handles_key(key) {
                    self.rename_input.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoTitle => {
                let handled = if key == "enter" {
                    self.add_todo_from_draft(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoCategory;
                    true
                } else if key == "escape" {
                    self.input_focus = InputFocus::Editor;
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_draft.title.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoCategory => {
                let handled = if key == "enter" {
                    self.add_todo_from_draft(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoStartTime;
                    true
                } else if key == "escape" {
                    self.input_focus = InputFocus::Editor;
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_draft.category.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoStartTime => {
                let handled = if key == "enter" {
                    self.add_todo_from_draft(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoCustomTag;
                    true
                } else if key == "escape" {
                    self.input_focus = InputFocus::Editor;
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_draft.start_input.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoCustomTag => {
                let handled = if key == "enter" {
                    self.add_todo_from_draft(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoTitle;
                    true
                } else if key == "escape" {
                    self.input_focus = InputFocus::Editor;
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_draft.custom_tag.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoEditTitle => {
                let handled = if key == "enter" {
                    self.commit_edit_todo(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoEditCategory;
                    true
                } else if key == "escape" {
                    self.cancel_edit_todo();
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_edit_title.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoEditCategory => {
                let handled = if key == "enter" {
                    self.commit_edit_todo(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoEditCustomTag;
                    true
                } else if key == "escape" {
                    self.cancel_edit_todo();
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_edit_category.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TodoEditCustomTag => {
                let handled = if key == "enter" {
                    self.commit_edit_todo(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::TodoEditTitle;
                    true
                } else if key == "escape" {
                    self.cancel_edit_todo();
                    true
                } else if TextInputState::handles_key(key) {
                    self.todo_edit_custom_tag.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::PropNewKey => {
                let handled = if key == "enter" || key == "tab" {
                    self.input_focus = InputFocus::PropNewVal;
                    true
                } else if key == "escape" {
                    self.cancel_property_edit();
                    true
                } else if TextInputState::handles_key(key) {
                    self.prop_new_key.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::PropNewVal => {
                let handled = if key == "enter" {
                    self.commit_add_property(cx);
                    true
                } else if key == "tab" {
                    self.input_focus = InputFocus::PropNewKey;
                    true
                } else if key == "escape" {
                    self.cancel_property_edit();
                    true
                } else if TextInputState::handles_key(key) {
                    self.prop_new_val.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::PropEditVal => {
                let handled = if key == "enter" {
                    self.commit_edit_property(cx);
                    true
                } else if key == "escape" {
                    self.cancel_property_edit();
                    true
                } else if TextInputState::handles_key(key) {
                    self.prop_edit_val.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::TableCell => {
                let handled = if key == "enter" {
                    self.commit_table_cell(cx);
                    true
                } else if key == "tab" {
                    self.commit_table_cell_and_next(cx);
                    true
                } else if key == "escape" {
                    self.cancel_table_cell();
                    true
                } else if TextInputState::handles_key(key) {
                    self.table_cell_input.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::AiChat => {
                let handled = if key == "enter" && mods.shift {
                    self.ai_input.insert_newline();
                    true
                } else if key == "enter" && !mods.shift {
                    self.send_ai_message(cx);
                    true
                } else if key == "escape" {
                    self.input_focus = InputFocus::Editor;
                    true
                } else if self.ai_input.handles_key_for(key) {
                    self.ai_input.handle_key(key, key_char, mods);
                    true
                } else {
                    false
                };
                if handled {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
            InputFocus::SettingsHidden
            | InputFocus::SettingsDeviceName
            | InputFocus::SettingsWebDavUrl
            | InputFocus::SettingsWebDavUser
            | InputFocus::SettingsWebDavPass
            | InputFocus::SettingsWebDavE2eePass
            | InputFocus::SettingsGitRemote
            | InputFocus::SettingsAiBaseUrl
            | InputFocus::SettingsAiApiKey
            | InputFocus::SettingsAiModel
            | InputFocus::SettingsHttpBind
            | InputFocus::SettingsHttpToken
            | InputFocus::SettingsWebuiUsername
            | InputFocus::SettingsWebuiPassword => {}
            InputFocus::Palette => {}
            InputFocus::Editor => {
                if self.nav != ActiveNav::Notes || self.editor_mode == EditorMode::View {
                    return;
                }
                // Handle active Slash (`/`) Quick-Insert Menu navigation first
                if self.slash_open {
                    let cmds = self.filtered_slash_commands();
                    match key {
                        "escape" => {
                            self.close_slash_menu();
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        "up" => {
                            self.slash_selected = self.slash_selected.saturating_sub(1);
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        "down" => {
                            if !cmds.is_empty() {
                                self.slash_selected = (self.slash_selected + 1).min(cmds.len() - 1);
                            }
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        "enter" | "tab" => {
                            if let Some(chosen) = cmds.get(self.slash_selected) {
                                let id = chosen.id;
                                self.apply_slash_command(id, cx);
                            } else {
                                self.close_slash_menu();
                            }
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                        _ => {}
                    }
                }

                let Some(idx) = self.active_tab else {
                    return;
                };
                let prev_version = self.tabs[idx].buffer.version;
                let prev_row = self.tabs[idx].buffer.row;
                let (handled, res) = self.tabs[idx].buffer.handle_key_ime(
                    key,
                    key_char,
                    mods.control,
                    mods.shift,
                    mods.alt,
                );
                if !handled {
                    // Leave printable keys unconsumed so macOS/Windows IME (EntityInputHandler) receives them!
                    return;
                }
                if self.tabs[idx].buffer.version != prev_version {
                    self.sync_active_tab_after_edit(cx);
                    self.sync_slash_query_from_buffer();
                } else if self.tabs[idx].buffer.row != prev_row {
                    self.close_slash_menu();
                    self.tabs[idx].scroll_cursor_into_view();
                }
                if self.tabs[idx].buffer.status_hint.starts_with("Yanked")
                    && !self.tabs[idx].buffer.register.is_empty()
                {
                    cx.write_to_clipboard(ClipboardItem::new_string(
                        self.tabs[idx].buffer.register.clone(),
                    ));
                }
                match res {
                    VimCommandResult::None => {}
                    VimCommandResult::Save => self.save_and_sync(cx),
                    VimCommandResult::QuitTab => self.close_tab(idx),
                    VimCommandResult::SaveAndQuit => {
                        self.save_and_sync(cx);
                        self.close_tab(idx);
                    }
                    VimCommandResult::SwitchMode("edit")
                    | VimCommandResult::SwitchMode("merged")
                    | VimCommandResult::SwitchMode("dual") => {
                        self.set_editor_mode(EditorMode::Edit)
                    }
                    VimCommandResult::SwitchMode("view") => self.set_editor_mode(EditorMode::View),
                    VimCommandResult::SwitchMode(_) => {}
                    VimCommandResult::OpenTodos => self.nav = ActiveNav::Todos,
                    VimCommandResult::Message(msg) => self.notify_toast(msg, cx),
                }
                cx.stop_propagation();
                cx.notify();
            }
        }
    }

    fn handle_palette_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        mods: &Modifiers,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        match key {
            "escape" => {
                self.close_palette();
                true
            }
            "up" => {
                self.palette_selected = self.palette_selected.saturating_sub(1);
                self.palette_scroll_handle
                    .scroll_to_item(self.palette_selected);
                true
            }
            "down" => {
                if !self.palette_results.is_empty() {
                    self.palette_selected =
                        (self.palette_selected + 1).min(self.palette_results.len() - 1);
                    self.palette_scroll_handle
                        .scroll_to_item(self.palette_selected);
                }
                true
            }
            "enter" => {
                if let Some(chosen) = self.palette_results.get(self.palette_selected).cloned() {
                    self.execute_palette_item(&chosen, window, cx);
                }
                true
            }
            _ if TextInputState::handles_key(key) => {
                if self.palette_query.handle_key(key, key_char, mods) {
                    self.palette_selected = 0;
                    self.refresh_palette_results();
                    self.palette_scroll_handle.scroll_to_item(0);
                }
                true
            }
            _ => false,
        }
    }

    fn render_topbar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let is_maximized = window.is_maximized();
        let left_pad = if cfg!(target_os = "macos") {
            px(78.0)
        } else {
            px(12.0)
        };
        let active_idx = self.active_tab;
        let (active_todos, _) = self.todos.completion_stats();
        let p = self.sidebar_anim_progress.clamp(0.0, 1.0);
        // Keep enough width on the left when collapsed for traffic lights + toggle + 3 frameless nav icons
        let min_left_w = if cfg!(target_os = "macos") {
            204.0_f32
        } else {
            138.0_f32
        };
        let target_left_w = self.left_sidebar_width.clamp(LEFT_SIDEBAR_MIN_W, LEFT_SIDEBAR_MAX_W);
        let topbar_left_w = min_left_w + (target_left_w - min_left_w) * p;
        let active_tab_shadow = vec![BoxShadow {
            color: hsla(0.0, 0.0, 0.0, if self.config.dark_mode { 0.30 } else { 0.08 }),
            offset: point(px(0.0), px(1.0)),
            blur_radius: px(4.0),
            spread_radius: px(0.0),
        }];

        let show_client_controls = cfg!(target_os = "windows")
            || (cfg!(target_os = "linux")
                && matches!(window.window_decorations(), Decorations::Client { .. }));

        div()
            .relative()
            .flex()
            .items_center()
            .h(px(if cfg!(target_os = "macos") { 38.0 } else { 44.0 }))
            .when(!show_client_controls, |el| el.pr(px(10.0)))
            // Full-topbar drag surface underneath interactive controls (Windows WM_NCHITTEST + Linux Wayland/X11 start_window_move)
            .child(
                div()
                    .id("topbar-drag-bg")
                    .absolute()
                    .inset_0()
                    .window_control_area(WindowControlArea::Drag)
                    .when(cfg!(target_os = "linux"), |el| {
                        el.on_mouse_down(MouseButton::Left, |event, window, _| {
                            if event.click_count >= 2 {
                                window.zoom_window();
                            } else {
                                window.start_window_move();
                            }
                        })
                        .on_mouse_down(MouseButton::Right, |event, window, _| {
                            window.show_window_menu(event.position);
                        })
                    }),
            )
            // Transparent over native macOS NSVisualEffectView(Sidebar) vibrancy!
            .child(
                // Left zone (matches attached screenshot): traffic lights + sidebar toggle + drag gap + frameless Notes/Todos/Search icons
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .w(px(topbar_left_w))
                    .h_full()
                    .pl(left_pad)
                    .pr(px(10.0))
                    .gap(px(4.0))
                    .child(
                        div()
                            .id("toggle-sidebar-btn")
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(28.0))
                            .h(px(28.0))
                            .flex_shrink_0()
                            .rounded_full()
                            .hover(|s| s.bg(t.bg_glass_hover))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_sidebar(cx);
                                cx.notify();
                            }))
                            .child(icon(
                                Icon::PanelLeft,
                                px(15.5),
                                if self.sidebar_visible {
                                    t.text_primary
                                } else {
                                    t.text_muted
                                },
                            )),
                    )
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .window_control_area(WindowControlArea::Drag),
                    )
                    // Frameless macOS toolbar icons on the right edge of the sidebar header
                    .child(
                        div()
                            .occlude()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(2.0))
                            .child(self.topbar_nav_icon(
                                "nav-notes",
                                Icon::Notes,
                                ActiveNav::Notes,
                                false,
                                cx,
                            ))
                            .child(self.topbar_nav_icon(
                                "nav-todos",
                                Icon::Todos,
                                ActiveNav::Todos,
                                active_todos > 0,
                                cx,
                            ))
                            .child(
                                div()
                                    .id("nav-search")
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(28.0))
                                    .h(px(28.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .when(self.search_open, |el| el.bg(t.bg_glass_selected))
                                    .when(!self.search_open, |el| {
                                        el.hover(|s| s.bg(t.bg_glass_hover))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_global_search(cx);
                                        cx.notify();
                                    }))
                                    .child(icon(
                                        Icon::Search,
                                        px(15.5),
                                        if self.search_open {
                                            t.accent_primary
                                        } else {
                                            t.text_secondary
                                        },
                                    )),
                            ),
                    ),
            )
            .child(
                // Center Retty-style Big Pill Tab Track (horizontally scrollable on wheel/trackpad + right-click menu!)
                div()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(2.0))
                    .pr(px(8.0))
                    .gap(px(6.0))
                    .when(!self.tabs.is_empty(), |el| {
                        el.child(
                            // Outer capsule pill (keeps border & 2.5px padding cleanly outside the scroll clip!)
                            div()
                                .occlude()
                                .flex()
                                .items_center()
                                .min_w_0()
                                .max_w_full()
                                .h(px(32.0))
                                .p(px(2.5))
                                .rounded_full()
                                .bg(t.tab_track_bg)
                                .border_1()
                                .border_color(t.border_glass)
                                .overflow_hidden()
                                .child(
                                    // Inner horizontal scroll viewport strictly inside the pill padding
                                    div()
                                        .id("topbar-tabs-scroll")
                                        .flex()
                                        .items_center()
                                        .min_w_0()
                                        .max_w_full()
                                        .h_full()
                                        .rounded_full()
                                        .overflow_x_scroll()
                                        .track_scroll(&self.tab_bar_scroll_handle)
                                        .on_scroll_wheel(cx.listener(
                                            |this, event: &ScrollWheelEvent, _, cx| {
                                                let delta = event.delta.pixel_delta(px(32.0));
                                                let dx = if f32::from(delta.x).abs()
                                                    > f32::from(delta.y).abs()
                                                {
                                                    delta.x
                                                } else {
                                                    delta.y
                                                };
                                                let cur = this.tab_bar_scroll_handle.offset();
                                                let max_x = this
                                                    .tab_bar_scroll_handle
                                                    .max_offset()
                                                    .width;
                                                if max_x > px(0.0) {
                                                    let next_x =
                                                        (cur.x + dx).clamp(-max_x, px(0.0));
                                                    this.tab_bar_scroll_handle
                                                        .set_offset(point(next_x, px(0.0)));
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }
                                            },
                                        ))
                                        .children(self.tabs.iter().enumerate().map(|(i, tab)| {
                                            let is_active = self.nav == ActiveNav::Notes
                                                && active_idx == Some(i);
                                            let prev_is_active = self.nav == ActiveNav::Notes
                                                && i > 0
                                                && active_idx == Some(i - 1);
                                            let show_sep = i > 0 && !is_active && !prev_is_active;
                                            let name = tab
                                                .rel_path
                                                .rsplit('/')
                                                .next()
                                                .unwrap_or(&tab.rel_path)
                                                .to_string();
                                            let dirty = tab.buffer.dirty;
                                            let (tab_ic, tab_ic_col) = match tab.kind {
                                                NoteKind::Todo => (Icon::Todos, t.success),
                                                NoteKind::PlainText => (Icon::FileCode, t.tag_easy),
                                                NoteKind::Markdown => (
                                                    Icon::FileText,
                                                    if is_active {
                                                        t.accent_primary
                                                    } else {
                                                        t.text_muted
                                                    },
                                                ),
                                            };
                                            let shadow = active_tab_shadow.clone();

                                            div()
                                                .flex()
                                                .items_center()
                                                .flex_shrink_0()
                                                .min_w(px(84.0))
                                                .max_w(px(164.0))
                                                .h_full()
                                                .when(show_sep, |d| {
                                                    d.child(
                                                        div()
                                                            .w(px(1.0))
                                                            .h(px(13.0))
                                                            .flex_shrink_0()
                                                            .mx(px(1.5))
                                                            .bg(t.border_glass),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .id(SharedString::from(format!("tab-{}", i)))
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .h_full()
                                                        .gap(px(5.0))
                                                        .px(px(10.0))
                                                        .rounded_full()
                                                        .cursor_pointer()
                                                        .text_xs()
                                                        .when(is_active, |el| {
                                                            el.bg(t.tab_active_bg)
                                                                .text_color(t.text_primary)
                                                                .border_1()
                                                                .border_color(t.card_border)
                                                                .shadow(shadow)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                        })
                                                        .when(!is_active, |el| {
                                                            el.text_color(t.text_muted).hover(|s| {
                                                                s.bg(t.bg_glass_hover)
                                                                    .text_color(t.text_primary)
                                                            })
                                                        })
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.select_tab(i);
                                                            cx.notify();
                                                        }))
                                                        .on_mouse_down(
                                                            MouseButton::Right,
                                                            cx.listener(
                                                                move |this,
                                                                      event: &MouseDownEvent,
                                                                      window,
                                                                      cx| {
                                                                    cx.stop_propagation();
                                                                    this.show_tab_context_menu(
                                                                        i,
                                                                        event.position,
                                                                        window,
                                                                        cx,
                                                                    );
                                                                },
                                                            ),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(5.0))
                                                                .flex_1()
                                                                .min_w_0()
                                                                .child(icon(
                                                                    tab_ic,
                                                                    px(12.0),
                                                                    tab_ic_col,
                                                                ))
                                                                .when(
                                                                    dirty
                                                                        && tab.kind
                                                                            != NoteKind::Todo,
                                                                    |el| {
                                                                        el.child(
                                                                            div()
                                                                                .w(px(5.5))
                                                                                .h(px(5.5))
                                                                                .flex_shrink_0()
                                                                                .rounded_full()
                                                                                .bg(t.tag_important),
                                                                        )
                                                                    },
                                                                )
                                                                .child(
                                                                    div()
                                                                        .flex_1()
                                                                        .min_w_0()
                                                                        .truncate()
                                                                        .whitespace_nowrap()
                                                                        .child(name),
                                                                ),
                                                        )
                                                        .child(
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "tab-close-{}",
                                                                    i
                                                                )))
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .w(px(16.0))
                                                                .h(px(16.0))
                                                                .flex_shrink_0()
                                                                .rounded_full()
                                                                .hover(|s| s.bg(t.bg_hover))
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        cx.stop_propagation();
                                                                        this.close_tab(i);
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(icon(
                                                                    Icon::Close,
                                                                    px(10.0),
                                                                    t.text_muted,
                                                                )),
                                                        ),
                                                )
                                        })),
                                ),
                        )
                    })
                    // Draggable empty space filling remaining titlebar width to the right of the tab pill
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(12.0))
                            .h_full()
                            .window_control_area(WindowControlArea::Drag),
                    ),
            )
            .child(
                // Right: Mode capsule pill (Edit | Merged | Dual | View) + AI Sidebar toggle (+ Windows Controls)
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .h_full()
                    .gap(px(6.0))
                    .child(
                        div()
                            .occlude()
                            .flex()
                            .items_center()
                            .h(px(30.0))
                            .p(px(2.5))
                            .rounded_full()
                            .bg(t.tab_track_bg)
                            .border_1()
                            .border_color(t.border_glass)
                            .child(self.mode_pill("edit", self.tr("mode.edit"), EditorMode::Edit, cx))
                            .child(self.mode_pill("view", self.tr("mode.view"), EditorMode::View, cx)),
                    )
                    .child(
                        div()
                            .id("toggle-ai-sidebar-btn")
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded_full()
                            .cursor_pointer()
                            .border_1()
                            .when(self.ai_sidebar_open, |el| {
                                el.bg(t.accent_soft).border_color(t.accent_primary)
                            })
                            .when(!self.ai_sidebar_open, |el| {
                                el.bg(t.tab_track_bg)
                                    .border_color(t.border_glass)
                                    .hover(|s| s.bg(t.bg_glass_hover))
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_ai_sidebar(cx);
                                cx.notify();
                            }))
                            .child(icon(
                                Icon::Sparkles,
                                px(14.5),
                                if self.ai_sidebar_open {
                                    t.accent_primary
                                } else {
                                    t.text_secondary
                                },
                            )),
                    )
                    .when(show_client_controls, |el| {
                        el.child(self.render_windows_controls(is_maximized))
                    }),
            )
    }

    /// Frameless macOS toolbar icon for Notes / Todos (matching reference topbar style)
    fn topbar_nav_icon(
        &self,
        id: &'static str,
        ic: Icon,
        target: ActiveNav,
        show_dot: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.nav == target && !self.search_open;
        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .w(px(28.0))
            .h(px(28.0))
            .rounded_full()
            .cursor_pointer()
            .when(active, |el| el.bg(t.bg_glass_selected))
            .when(!active, |el| el.hover(|s| s.bg(t.bg_glass_hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.search_open = false;
                this.nav = target;
                this.input_focus = match target {
                    ActiveNav::Todos => InputFocus::TodoTitle,
                    ActiveNav::Notes => InputFocus::Editor,
                };
                cx.notify();
            }))
            .child(icon(
                ic,
                px(15.5),
                if active {
                    t.accent_primary
                } else {
                    t.text_secondary
                },
            ))
            .when(show_dot, |el| {
                el.child(
                    div()
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded_full()
                        .bg(t.accent_primary),
                )
            })
    }

    fn render_windows_controls(&self, is_maximized: bool) -> impl IntoElement {
        let t = self.theme;
        let max_icon = if is_maximized {
            Icon::WinRestore
        } else {
            Icon::WinMax
        };

        div()
            .flex()
            .items_center()
            .h_full()
            .pl(px(4.0))
            .child(
                div()
                    .id("win-min-btn")
                    .group("win-min")
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.0))
                    .h_full()
                    .hover(|s| s.bg(t.bg_hover))
                    .window_control_area(WindowControlArea::Min)
                    .when(cfg!(target_os = "linux"), |el| {
                        el.cursor_pointer()
                            .on_click(|_, window, _| window.minimize_window())
                    })
                    .child(
                        icon(Icon::WinMin, px(16.0), t.text_secondary)
                            .group_hover("win-min", |s| s.text_color(t.text_primary)),
                    ),
            )
            .child(
                div()
                    .id("win-max-btn")
                    .group("win-max")
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(46.0))
                    .h_full()
                    .hover(|s| s.bg(t.bg_hover))
                    .window_control_area(WindowControlArea::Max)
                    .when(cfg!(target_os = "linux"), |el| {
                        el.cursor_pointer()
                            .on_click(|_, window, _| window.zoom_window())
                    })
                    .child(
                        icon(max_icon, px(15.0), t.text_secondary)
                            .group_hover("win-max", |s| s.text_color(t.text_primary)),
                    ),
            )
            .child(
                div()
                    .id("win-close-btn")
                    .group("win-close")
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(48.0))
                    .h_full()
                    .hover(|s| s.bg(rgb(0xe81123)))
                    .window_control_area(WindowControlArea::Close)
                    .when(cfg!(target_os = "linux"), |el| {
                        el.cursor_pointer()
                            .on_click(|_, window, _| window.remove_window())
                    })
                    .child(
                        icon(Icon::WinClose, px(16.0), t.text_secondary)
                            .group_hover("win-close", |s| s.text_color(rgb(0xffffff))),
                    ),
            )
    }

    fn mode_pill(
        &self,
        id_key: &'static str,
        label: &'static str,
        mode: EditorMode,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let active = self.nav == ActiveNav::Notes && self.editor_mode == mode;
        div()
            .id(SharedString::from(format!("mode-{}", id_key)))
            .px(px(10.0))
            .py(px(2.5))
            .rounded_full()
            .cursor_pointer()
            .text_xs()
            .when(active, |el| {
                el.bg(t.tab_active_bg)
                    .text_color(t.text_primary)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |el| {
                el.text_color(t.text_muted)
                    .hover(|s| s.text_color(t.text_primary))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.set_editor_mode(mode);
                this.input_focus = InputFocus::Editor;
                cx.notify();
            }))
            .child(label)
    }

    /// Settings Popup Modal — clicking outside, pressing Escape, or tapping the Settings button / Cmd+, again closes it!
    fn render_settings_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let recent = self.config.recent_vaults.clone();
        let lang = self.effective_language();
        let lang_pref = self.config.language_pref;
        let theme_pref = self.config.theme_pref;
        let mod_key = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };

        let shortcuts: [(String, &str); 12] = match lang {
            Language::En => [
                (format!("{}+Shift+P", mod_key), "Goto Anywhere (files, actions, tags, todos)"),
                (format!("{}+Shift+F", mod_key), "Global Search (.md, .txt, YAML)"),
                (format!("{}+E", mod_key), "Cycle Edit / Dual / View mode"),
                (format!("{}+B", mod_key), "Toggle Sidebar"),
                (format!("{}+S", mod_key), "Save active note"),
                (format!("{}+N", mod_key), "New note (inline rename)"),
                (format!("{}+W", mod_key), "Close active tab"),
                (format!("{}+1..9", mod_key), "Switch to tab 1–9"),
                (format!("{}+D", mod_key), "Toggle Obsidian bookmark"),
                (format!("{}+Z / {}+Shift+Z", mod_key, mod_key), "Undo / Redo"),
                (format!("{}+V", mod_key), "Paste text or auto-save clipboard image"),
                (format!("{}+T", mod_key), "Open Todos & Timeline"),
            ],
            Language::Zh => [
                (format!("{}+Shift+P", mod_key), "命令面板（文件、命令、标签、待办）"),
                (format!("{}+Shift+F", mod_key), "全局搜索 (.md, .txt, YAML)"),
                (format!("{}+E", mod_key), "循环切换 编辑 / 双栏 / 预览 模式"),
                (format!("{}+B", mod_key), "显示 / 隐藏侧边栏"),
                (format!("{}+S", mod_key), "保存当前笔记"),
                (format!("{}+N", mod_key), "新建笔记（直接重命名）"),
                (format!("{}+W", mod_key), "关闭当前标签页"),
                (format!("{}+1..9", mod_key), "切换到第 1–9 个标签页"),
                (format!("{}+D", mod_key), "收藏 / 取消收藏当前笔记"),
                (format!("{}+Z / {}+Shift+Z", mod_key, mod_key), "撤销 / 重做"),
                (format!("{}+V", mod_key), "粘贴文本或自动保存剪贴板图片"),
                (format!("{}+T", mod_key), "打开待办与时间轴"),
            ],
        };

        div()
            .id("settings-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .p(px(28.0))
            .bg(rgba(0x00000072))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
            }))
            .on_click(cx.listener(|this, _, _, cx| {
                this.commit_settings_inputs();
                this.settings_open = false;
                if Self::is_settings_input_focus(this.input_focus) {
                    this.input_focus = InputFocus::Editor;
                }
                cx.notify();
            }))
            .child(
                div()
                    .id("settings-modal")
                    .flex()
                    .flex_col()
                    .w(px(640.0))
                    .max_h(px(600.0))
                    .rounded(px(12.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .on_click(cx.listener(|_, _, _, cx| {
                        cx.stop_propagation();
                    }))
                    .child(
                        // Modal header (rounded top corners, zero corner bleed)
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .flex_shrink_0()
                            .px(px(18.0))
                            .py(px(13.0))
                            .rounded_t(px(11.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(icon(Icon::Settings, px(15.0), t.accent_primary))
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("settings.title")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("settings-close-btn")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .hover(|s| s.bg(t.bg_hover))
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(13.5), t.text_muted)),
                            ),
                    )
                    .child(
                        // Scrollable settings body (rounded bottom corners)
                        div()
                            .id("settings-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .rounded_b(px(11.0))
                            .bg(t.bg_canvas)
                            .p(px(18.0))
                            .gap(px(14.0))
                            // Language selector (English / 简体中文)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("settings.language_section")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .p(px(2.0))
                                            .rounded(px(7.0))
                                            .bg(t.bg_sidebar)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .children(
                                                [
                                                    (LanguagePref::System, self.tr("settings.system")),
                                                    (LanguagePref::En, "English"),
                                                    (LanguagePref::Zh, "简体中文"),
                                                ]
                                                .into_iter()
                                                .map(|(choice, lbl)| {
                                                    let active = lang_pref == choice;
                                                    div()
                                                        .id(SharedString::from(format!(
                                                            "lang-{:?}",
                                                            choice
                                                        )))
                                                        .px(px(10.0))
                                                        .py(px(4.0))
                                                        .rounded(px(5.0))
                                                        .cursor_pointer()
                                                        .text_xs()
                                                        .when(active, |el| {
                                                            el.bg(t.accent_soft)
                                                                .text_color(t.accent_primary)
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                        })
                                                        .when(!active, |el| {
                                                            el.text_color(t.text_muted).hover(|s| {
                                                                s.text_color(t.text_primary)
                                                            })
                                                        })
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.set_language_pref(choice, cx);
                                                                cx.notify();
                                                            },
                                                        ))
                                                        .child(lbl)
                                                }),
                                            ),
                                    ),
                            )
                            // Vault & Image Assets
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(icon(Icon::Vault, px(14.0), t.accent_primary))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child(self.tr("settings.vault_section")),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(format!(
                                                "{}: {}",
                                                self.tr("settings.current_vault"),
                                                self.vault.root.display()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(format!(
                                                "{}: {} ({})",
                                                self.tr("settings.assets_folder"),
                                                self.vault.assets_folder,
                                                self.vault.assets_dir_abs().display()
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .gap(px(8.0))
                                            .pt(px(4.0))
                                            .child(
                                                div()
                                                    .id("settings-open-vault")
                                                    .px(px(12.0))
                                                    .py(px(6.0))
                                                    .rounded(px(6.0))
                                                    .bg(t.accent_primary)
                                                    .text_color(rgb(0xffffff))
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings_open = false;
                                                        this.open_vault_dialog(cx);
                                                        cx.notify();
                                                    }))
                                                    .child(self.tr("settings.open_vault")),
                                            )
                                            .child(
                                                div()
                                                    .id("settings-pick-assets")
                                                    .px(px(12.0))
                                                    .py(px(6.0))
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_strong)
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .text_color(t.text_primary)
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings_open = false;
                                                        this.pick_assets_folder_dialog(cx);
                                                        cx.notify();
                                                    }))
                                                    .child(self.tr("settings.pick_assets")),
                                            ),
                                    ),
                            )
                            // Editor & Appearance (Theme Light/Dark segmented switcher + Vim mode)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(10.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("settings.editor_section")),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .child(self.tr("settings.theme_label")),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .p(px(2.0))
                                                    .rounded(px(7.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .child(
                                                        div()
                                                            .id("settings-theme-system")
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(5.0))
                                                            .px(px(10.0))
                                                            .py(px(4.0))
                                                            .rounded(px(5.0))
                                                            .cursor_pointer()
                                                            .text_xs()
                                                            .when(theme_pref == ThemePref::System, |el| {
                                                                el.bg(t.accent_soft)
                                                                    .text_color(t.accent_primary)
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                            })
                                                            .when(theme_pref != ThemePref::System, |el| {
                                                                el.text_color(t.text_muted).hover(
                                                                    |s| s.text_color(t.text_primary),
                                                                )
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.set_theme_pref(
                                                                        ThemePref::System,
                                                                        window,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(self.tr("settings.system")),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-theme-light")
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(5.0))
                                                            .px(px(10.0))
                                                            .py(px(4.0))
                                                            .rounded(px(5.0))
                                                            .cursor_pointer()
                                                            .text_xs()
                                                            .when(theme_pref == ThemePref::Light, |el| {
                                                                el.bg(t.accent_soft)
                                                                    .text_color(t.accent_primary)
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                            })
                                                            .when(theme_pref != ThemePref::Light, |el| {
                                                                el.text_color(t.text_muted).hover(
                                                                    |s| s.text_color(t.text_primary),
                                                                )
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.set_theme_pref(
                                                                        ThemePref::Light,
                                                                        window,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(icon(
                                                                Icon::Sun,
                                                                px(12.5),
                                                                if theme_pref == ThemePref::Light {
                                                                    t.accent_primary
                                                                } else {
                                                                    t.text_muted
                                                                },
                                                            ))
                                                            .child(self.tr("settings.light")),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-theme-dark")
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(5.0))
                                                            .px(px(10.0))
                                                            .py(px(4.0))
                                                            .rounded(px(5.0))
                                                            .cursor_pointer()
                                                            .text_xs()
                                                            .when(theme_pref == ThemePref::Dark, |el| {
                                                                el.bg(t.accent_soft)
                                                                    .text_color(t.accent_primary)
                                                                    .font_weight(
                                                                        FontWeight::SEMIBOLD,
                                                                    )
                                                            })
                                                            .when(theme_pref != ThemePref::Dark, |el| {
                                                                el.text_color(t.text_muted).hover(
                                                                    |s| s.text_color(t.text_primary),
                                                                )
                                                            })
                                                            .on_click(cx.listener(
                                                                |this, _, window, cx| {
                                                                    this.set_theme_pref(
                                                                        ThemePref::Dark,
                                                                        window,
                                                                    );
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(icon(
                                                                Icon::Moon,
                                                                px(12.5),
                                                                if theme_pref == ThemePref::Dark {
                                                                    t.accent_primary
                                                                } else {
                                                                    t.text_muted
                                                                },
                                                            ))
                                                            .child(self.tr("settings.dark")),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .id("settings-vim-toggle")
                                                    .px(px(12.0))
                                                    .py(px(6.0))
                                                    .rounded(px(6.0))
                                                    .bg(if self.config.vim_enabled {
                                                        t.accent_soft
                                                    } else {
                                                        t.bg_sidebar
                                                    })
                                                    .border_1()
                                                    .border_color(if self.config.vim_enabled {
                                                        t.accent_primary
                                                    } else {
                                                        t.border_subtle
                                                    })
                                                    .text_color(t.text_primary)
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.toggle_vim(cx);
                                                        cx.notify();
                                                    }))
                                                    .child(if self.config.vim_enabled {
                                                        self.tr("settings.vim_on")
                                                    } else {
                                                        self.tr("settings.vim_off")
                                                    }),
                                            ),
                                    ),
                            )
                            // Hidden Files & Folders (Wildcard filter rules)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("settings.hidden_section")),
                                    )
                                    .child(self.render_settings_text_field(
                                        "settings-hidden-in",
                                        &self.settings_hidden_input,
                                        self.tr("settings.hidden_placeholder"),
                                        InputFocus::SettingsHidden,
                                        false,
                                        cx,
                                    )),
                            )
                            // Sync (WebDAV / Git)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(9.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child(self.tr("settings.sync_section")),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .p(px(2.0))
                                                    .rounded(px(7.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .children(
                                                        [
                                                            (SyncMode::Off, self.tr("settings.sync_off")),
                                                            (SyncMode::WebDav, self.tr("settings.sync_webdav")),
                                                            (SyncMode::Git, self.tr("settings.sync_git")),
                                                        ]
                                                        .into_iter()
                                                        .map(|(m, lbl)| {
                                                            let active = self.config.sync.mode == m;
                                                            div()
                                                                .id(SharedString::from(format!(
                                                                    "sync-mode-{:?}",
                                                                    m
                                                                )))
                                                                .px(px(10.0))
                                                                .py(px(3.5))
                                                                .rounded(px(5.0))
                                                                .cursor_pointer()
                                                                .text_xs()
                                                                .when(active, |el| {
                                                                    el.bg(t.accent_soft)
                                                                        .text_color(t.accent_primary)
                                                                        .font_weight(
                                                                            FontWeight::SEMIBOLD,
                                                                        )
                                                                })
                                                                .when(!active, |el| {
                                                                    el.text_color(t.text_muted)
                                                                        .hover(|s| {
                                                                            s.text_color(
                                                                                t.text_primary,
                                                                            )
                                                                        })
                                                                })
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.config.sync.mode = m;
                                                                        let root =
                                                                            this.vault.root.clone();
                                                                        this.config
                                                                            .save_vault_settings(
                                                                                &root,
                                                                            );
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(lbl)
                                                        }),
                                                    ),
                                            ),
                                    )
                                    .child(self.render_settings_text_field(
                                        "settings-device-name",
                                        &self.settings_device_name,
                                        self.tr("settings.device_name"),
                                        InputFocus::SettingsDeviceName,
                                        false,
                                        cx,
                                    ))
                                    .when(self.config.sync.mode == SyncMode::WebDav, |el| {
                                        el.child(self.render_settings_text_field(
                                            "settings-dav-url",
                                            &self.settings_webdav_url,
                                            self.tr("settings.webdav_url"),
                                            InputFocus::SettingsWebDavUrl,
                                            false,
                                            cx,
                                        ))
                                        .child(
                                            div()
                                                .flex()
                                                .gap(px(8.0))
                                                .child(div().flex_1().min_w_0().child(
                                                    self.render_settings_text_field(
                                                        "settings-dav-user",
                                                        &self.settings_webdav_user,
                                                        self.tr("settings.webdav_user"),
                                                        InputFocus::SettingsWebDavUser,
                                                        false,
                                                        cx,
                                                    ),
                                                ))
                                                .child(div().flex_1().min_w_0().child(
                                                    self.render_settings_text_field(
                                                        "settings-dav-pass",
                                                        &self.settings_webdav_pass,
                                                        self.tr("settings.webdav_pass"),
                                                        InputFocus::SettingsWebDavPass,
                                                        true,
                                                        cx,
                                                    ),
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .pt(px(2.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .flex_col()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .gap(px(1.5))
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(t.text_primary)
                                                                .truncate()
                                                                .child(self.tr(
                                                                    "settings.webdav_e2ee_title",
                                                                )),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(10.5))
                                                                .text_color(t.text_muted)
                                                                .truncate()
                                                                .child(self.tr(
                                                                    "settings.webdav_e2ee_subtitle",
                                                                )),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .id("settings-dav-e2ee-toggle")
                                                        .px(px(9.0))
                                                        .py(px(3.5))
                                                        .flex_shrink_0()
                                                        .whitespace_nowrap()
                                                        .rounded(px(6.0))
                                                        .cursor_pointer()
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .when(self.config.sync.webdav_e2ee, |d| {
                                                            d.bg(t.accent_soft)
                                                                .text_color(t.accent_primary)
                                                        })
                                                        .when(!self.config.sync.webdav_e2ee, |d| {
                                                            d.bg(t.bg_sidebar)
                                                                .border_1()
                                                                .border_color(t.border_subtle)
                                                                .text_color(t.text_muted)
                                                        })
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.config.sync.webdav_e2ee =
                                                                !this.config.sync.webdav_e2ee;
                                                            this.commit_settings_inputs();
                                                            cx.notify();
                                                        }))
                                                        .child(if self.config.sync.webdav_e2ee {
                                                            self.tr("settings.webdav_e2ee_on")
                                                        } else {
                                                            self.tr("settings.webdav_e2ee_off")
                                                        }),
                                                ),
                                        )
                                        .when(self.config.sync.webdav_e2ee, |sub| {
                                            sub.child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(8.0))
                                                    .child(div().flex_1().min_w_0().child(
                                                        self.render_settings_text_field(
                                                            "settings-dav-e2ee-pass",
                                                            &self.settings_webdav_e2ee_pass,
                                                            self.tr("settings.webdav_e2ee_pass"),
                                                            InputFocus::SettingsWebDavE2eePass,
                                                            true,
                                                            cx,
                                                        ),
                                                    ))
                                                    .child(
                                                        div()
                                                            .id("settings-dav-e2ee-decrypt")
                                                            .px(px(9.0))
                                                            .py(px(6.0))
                                                            .flex_shrink_0()
                                                            .whitespace_nowrap()
                                                            .rounded(px(7.0))
                                                            .bg(t.bg_sidebar)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .hover(|s| s.bg(t.bg_hover))
                                                            .cursor_pointer()
                                                            .text_size(px(10.5))
                                                            .text_color(t.text_secondary)
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    this.commit_settings_inputs();
                                                                    this.trigger_decrypt_webdav_to_plaintext(cx);
                                                                    cx.notify();
                                                                },
                                                            ))
                                                            .child(self.tr(
                                                                "settings.webdav_e2ee_decrypt",
                                                            )),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(self.tr("settings.webdav_e2ee_hint")),
                                            )
                                        })
                                    })
                                    .when(self.config.sync.mode == SyncMode::Git, |el| {
                                        el.child(self.render_settings_text_field(
                                            "settings-git-remote",
                                            &self.settings_git_remote,
                                            self.tr("settings.git_remote"),
                                            InputFocus::SettingsGitRemote,
                                            false,
                                            cx,
                                        ))
                                    })
                                    .when(self.config.sync.mode != SyncMode::Off, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .gap(px(8.0))
                                                .child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(t.text_muted)
                                                        .child(self.tr("settings.local_only_hint")),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(6.0))
                                                        .child(
                                                            div()
                                                                .id("settings-sync-log")
                                                                .px(px(10.0))
                                                                .py(px(5.5))
                                                                .rounded(px(6.0))
                                                                .bg(t.bg_sidebar)
                                                                .border_1()
                                                                .border_color(
                                                                    if self.sync_last_error.is_some()
                                                                    {
                                                                        t.tag_emergency
                                                                    } else {
                                                                        t.border_subtle
                                                                    },
                                                                )
                                                                .text_color(
                                                                    if self.sync_last_error.is_some()
                                                                    {
                                                                        t.tag_emergency
                                                                    } else {
                                                                        t.text_secondary
                                                                    },
                                                                )
                                                                .hover(|s| s.bg(t.bg_hover))
                                                                .text_xs()
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.sync_log_open = true;
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(self.tr("sync.log_btn")),
                                                        )
                                                        .child(
                                                            div()
                                                                .id("settings-sync-now")
                                                                .flex()
                                                                .items_center()
                                                                .gap(px(5.0))
                                                                .px(px(12.0))
                                                                .py(px(5.5))
                                                                .rounded(px(6.0))
                                                                .bg(t.accent_primary)
                                                                .text_color(rgb(0xffffff))
                                                                .text_xs()
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .cursor_pointer()
                                                                .on_click(cx.listener(
                                                                    |this, _, _, cx| {
                                                                        this.commit_settings_inputs();
                                                                        this.trigger_sync(cx);
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                                .child(if self.sync_in_progress {
                                                                    icon(
                                                                        Icon::Refresh,
                                                                        px(12.5),
                                                                        rgb(0xffffff),
                                                                    )
                                                                    .with_animation(
                                                                        "settings-sync-spin",
                                                                        Animation::new(
                                                                            Duration::from_millis(
                                                                                900,
                                                                            ),
                                                                        )
                                                                        .repeat(),
                                                                        |svg, delta| {
                                                                            svg.with_transformation(
                                                                                Transformation::rotate(
                                                                                    percentage(
                                                                                        delta,
                                                                                    ),
                                                                                ),
                                                                            )
                                                                        },
                                                                    )
                                                                    .into_any_element()
                                                                } else {
                                                                    icon(
                                                                        Icon::Refresh,
                                                                        px(12.5),
                                                                        rgb(0xffffff),
                                                                    )
                                                                    .into_any_element()
                                                                })
                                                                .child(if self.sync_in_progress {
                                                                    self.tr("editor.syncing")
                                                                } else {
                                                                    self.tr("editor.sync_now")
                                                                }),
                                                        ),
                                                ),
                                        )
                                        .when(self.sync_in_progress, |el| {
                                            let msg = self
                                                .sync_progress_text
                                                .clone()
                                                .unwrap_or_else(|| {
                                                    self.tr("editor.syncing").to_string()
                                                });
                                            el.child(
                                                div()
                                                    .id("settings-sync-progress-banner")
                                                    .px(px(10.0))
                                                    .py(px(6.0))
                                                    .rounded(px(7.0))
                                                    .bg(t.accent_soft)
                                                    .text_color(t.accent_primary)
                                                    .text_xs()
                                                    .cursor_pointer()
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.sync_log_open = true;
                                                        cx.notify();
                                                    }))
                                                    .child(msg),
                                            )
                                        })
                                        .when_some(
                                            if !self.sync_in_progress {
                                                self.sync_last_error.clone()
                                            } else {
                                                None
                                            },
                                            |el, err| {
                                                el.child(
                                                    div()
                                                        .id("settings-sync-error-banner")
                                                        .px(px(10.0))
                                                        .py(px(7.0))
                                                        .rounded(px(7.0))
                                                        .bg(t.soft_bg(t.tag_emergency))
                                                        .border_1()
                                                        .border_color(t.tag_emergency)
                                                        .text_color(t.tag_emergency)
                                                        .text_xs()
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.sync_log_open = true;
                                                            cx.notify();
                                                        }))
                                                        .child(format!("⚠ {}", err)),
                                                )
                                            },
                                        )
                                        .when_some(
                                            if !self.sync_in_progress
                                                && self.sync_last_error.is_none()
                                            {
                                                self.sync_last_summary.clone()
                                            } else {
                                                None
                                            },
                                            |el, summary| {
                                                el.child(
                                                    div()
                                                        .text_size(px(10.5))
                                                        .text_color(t.text_muted)
                                                        .child(format!("✓ {}", summary)),
                                                )
                                            },
                                        )
                                    }),
                            )
                            // AI Chat (OpenAI-Compatible)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(6.0))
                                            .child(icon(Icon::Sparkles, px(14.0), t.accent_primary))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .child(self.tr("settings.ai_section")),
                                            ),
                                    )
                                    .child(self.render_settings_text_field(
                                        "settings-ai-url",
                                        &self.settings_ai_base_url,
                                        self.tr("settings.ai_base_url"),
                                        InputFocus::SettingsAiBaseUrl,
                                        false,
                                        cx,
                                    ))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(div().flex_1().min_w_0().child(
                                                self.render_settings_text_field(
                                                    "settings-ai-key",
                                                    &self.settings_ai_api_key,
                                                    self.tr("settings.ai_api_key"),
                                                    InputFocus::SettingsAiApiKey,
                                                    true,
                                                    cx,
                                                ),
                                            ))
                                            .child(div().w(px(164.0)).flex_shrink_0().child(
                                                self.render_settings_text_field(
                                                    "settings-ai-model",
                                                    &self.settings_ai_model,
                                                    self.tr("settings.ai_model"),
                                                    InputFocus::SettingsAiModel,
                                                    false,
                                                    cx,
                                                ),
                                            ))
                                            .child(
                                                // Dropdown toggle button for selecting from fetched models
                                                div()
                                                    .id("settings-model-dropdown-btn")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .px(px(8.0))
                                                    .py(px(6.0))
                                                    .flex_shrink_0()
                                                    .whitespace_nowrap()
                                                    .rounded(px(7.0))
                                                    .border_1()
                                                    .cursor_pointer()
                                                    .text_xs()
                                                    .when(self.settings_model_dropdown_open, |d| {
                                                        d.bg(t.accent_soft)
                                                            .border_color(t.accent_primary)
                                                            .text_color(t.accent_primary)
                                                    })
                                                    .when(!self.settings_model_dropdown_open, |d| {
                                                        d.bg(t.bg_sidebar)
                                                            .border_color(t.border_subtle)
                                                            .hover(|s| s.bg(t.bg_hover))
                                                            .text_color(t.text_secondary)
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.settings_model_dropdown_open =
                                                            !this.settings_model_dropdown_open;
                                                        if this.settings_model_dropdown_open
                                                            && this.ai_models.is_empty()
                                                            && !this.ai_models_loading
                                                        {
                                                            this.commit_settings_inputs();
                                                            this.fetch_ai_models(cx);
                                                        }
                                                        cx.notify();
                                                    }))
                                                    .when(!self.ai_models.is_empty(), |d| {
                                                        d.child(format!("{}", self.ai_models.len()))
                                                    })
                                                    .child(icon(
                                                        Icon::ChevronDown,
                                                        px(11.0),
                                                        if self.settings_model_dropdown_open {
                                                            t.accent_primary
                                                        } else {
                                                            t.text_muted
                                                        },
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("settings-fetch-models-btn")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .px(px(9.0))
                                                    .py(px(6.0))
                                                    .flex_shrink_0()
                                                    .whitespace_nowrap()
                                                    .rounded(px(7.0))
                                                    .bg(t.accent_soft)
                                                    .hover(|s| s.bg(t.bg_selected))
                                                    .cursor_pointer()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.accent_primary)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.commit_settings_inputs();
                                                        this.fetch_ai_models(cx);
                                                        cx.notify();
                                                    }))
                                                    .child(icon(
                                                        Icon::Refresh,
                                                        px(11.5),
                                                        t.accent_primary,
                                                    ))
                                                    .child(if self.ai_models_loading {
                                                        self.tr("settings.fetching_models")
                                                    } else {
                                                        self.tr("settings.fetch_models")
                                                    }),
                                            ),
                                    )
                                    .when(self.settings_model_dropdown_open, |el| {
                                        let list_h = ((self.ai_models.len() as f32) * 26.0 + 10.0)
                                            .clamp(38.0, 210.0);
                                        el.child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .rounded(px(8.0))
                                                .bg(t.bg_canvas)
                                                .border_1()
                                                .border_color(t.border_strong)
                                                .shadow_sm()
                                                .overflow_hidden()
                                                .child(
                                                    div()
                                                        .id("settings-model-list-scroll")
                                                        .flex()
                                                        .flex_col()
                                                        .w_full()
                                                        .h(px(list_h))
                                                        .overflow_y_scroll()
                                                        .track_scroll(
                                                            &self.settings_model_scroll_handle,
                                                        )
                                                        .on_scroll_wheel(cx.listener(
                                                            |_, _, _, cx| {
                                                                cx.stop_propagation();
                                                            },
                                                        ))
                                                        .p(px(4.0))
                                                        .gap(px(2.0))
                                                        .when(
                                                            self.ai_models.is_empty(),
                                                            |d| {
                                                                d.child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .px(px(8.0))
                                                                        .py(px(6.0))
                                                                        .text_xs()
                                                                        .text_color(t.text_muted)
                                                                        .child(
                                                                            if self.ai_models_loading {
                                                                                self.tr("settings.fetching_models")
                                                                            } else {
                                                                                "No models loaded — click Fetch Models"
                                                                            },
                                                                        ),
                                                                )
                                                            },
                                                        )
                                                        .children(
                                                            self.ai_models.iter().enumerate().map(
                                                                |(mi, m)| {
                                                                    let active =
                                                                        m == &self.config.ai.model;
                                                                    let chosen = m.clone();
                                                                    div()
                                                                        .id(SharedString::from(
                                                                            format!(
                                                                                "settings-mdl-opt-{}",
                                                                                mi
                                                                            ),
                                                                        ))
                                                                        .flex()
                                                                        .items_center()
                                                                        .justify_between()
                                                                        .flex_shrink_0()
                                                                        .h(px(24.0))
                                                                        .px(px(8.0))
                                                                        .rounded(px(5.0))
                                                                        .cursor_pointer()
                                                                        .text_xs()
                                                                        .when(active, |d| {
                                                                            d.bg(t.accent_soft)
                                                                                .text_color(
                                                                                    t.accent_primary,
                                                                                )
                                                                                .font_weight(
                                                                                    FontWeight::SEMIBOLD,
                                                                                )
                                                                        })
                                                                        .when(!active, |d| {
                                                                            d.text_color(
                                                                                t.text_secondary,
                                                                            )
                                                                            .hover(|s| {
                                                                                s.bg(t.bg_hover)
                                                                                    .text_color(
                                                                                        t.text_primary,
                                                                                    )
                                                                            })
                                                                        })
                                                                        .on_click(cx.listener(
                                                                            move |this, _, _, cx| {
                                                                                this.select_ai_model(
                                                                                    chosen.clone(),
                                                                                    cx,
                                                                                );
                                                                                this.settings_model_dropdown_open = false;
                                                                                cx.notify();
                                                                            },
                                                                        ))
                                                                        .child(
                                                                            div()
                                                                                .flex_1()
                                                                                .min_w_0()
                                                                                .truncate()
                                                                                .whitespace_nowrap()
                                                                                .child(m.clone()),
                                                                        )
                                                                        .when(active, |d| {
                                                                            d.child("✓")
                                                                        })
                                                                },
                                                            ),
                                                        ),
                                                ),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .pt(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(self.tr("settings.local_only_hint")),
                                            )
                                            .child(
                                                div()
                                                    .id("settings-copy-mcp-btn")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .px(px(8.0))
                                                    .py(px(3.5))
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .cursor_pointer()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_secondary)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let snippet = this.mcp_config_snippet();
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(snippet),
                                                        );
                                                        this.notify_toast(
                                                            "Copied MCP stdio JSON config",
                                                            cx,
                                                        );
                                                        cx.notify();
                                                    }))
                                                    .child(icon(Icon::Copy, px(11.0), t.text_muted))
                                                    .child(self.tr("settings.copy_mcp")),
                                            ),
                                    ),
                            )
                            // Embedded HTTP & Streamable MCP Server (for remote Linux mid-cli / TUI!)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .text_sm()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(t.text_primary)
                                                            .truncate()
                                                            .child(self.tr("settings.http_section")),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .text_color(t.text_muted)
                                                            .truncate()
                                                            .child(self.tr("settings.http_subtitle")),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .flex_shrink_0()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .id("settings-webui-toggle")
                                                            .px(px(9.0))
                                                            .py(px(3.5))
                                                            .rounded(px(6.0))
                                                            .cursor_pointer()
                                                            .whitespace_nowrap()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .when(self.config.http.webui_enabled, |d| {
                                                                d.bg(t.accent_soft)
                                                                    .text_color(t.accent_primary)
                                                            })
                                                            .when(!self.config.http.webui_enabled, |d| {
                                                                d.bg(t.bg_sidebar)
                                                                    .border_1()
                                                                    .border_color(t.border_subtle)
                                                                    .text_color(t.text_muted)
                                                            })
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.config.http.webui_enabled =
                                                                    !this.config.http.webui_enabled;
                                                                this.commit_settings_inputs();
                                                                cx.notify();
                                                            }))
                                                            .child(if self.config.http.webui_enabled {
                                                                self.tr("settings.webui_on")
                                                            } else {
                                                                self.tr("settings.webui_off")
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-http-toggle")
                                                            .px(px(10.0))
                                                            .py(px(3.5))
                                                            .rounded(px(6.0))
                                                            .cursor_pointer()
                                                            .whitespace_nowrap()
                                                            .text_xs()
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .when(self.config.http.enabled, |d| {
                                                                d.bg(t.accent_soft)
                                                                    .text_color(t.accent_primary)
                                                            })
                                                            .when(!self.config.http.enabled, |d| {
                                                                d.bg(t.bg_sidebar)
                                                                    .border_1()
                                                                    .border_color(t.border_subtle)
                                                                    .text_color(t.text_muted)
                                                            })
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.config.http.enabled =
                                                                    !this.config.http.enabled;
                                                                this.commit_settings_inputs();
                                                                this.restart_http_server(cx);
                                                                cx.notify();
                                                            }))
                                                            .child(if self.config.http.enabled {
                                                                self.tr("settings.http_on")
                                                            } else {
                                                                self.tr("settings.http_off")
                                                            }),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .child(div().w(px(162.0)).flex_shrink_0().child(
                                                self.render_settings_text_field(
                                                    "settings-http-bind",
                                                    &self.settings_http_bind,
                                                    self.tr("settings.http_bind"),
                                                    InputFocus::SettingsHttpBind,
                                                    false,
                                                    cx,
                                                ),
                                            ))
                                            .child(div().flex_1().min_w_0().child(
                                                self.render_settings_text_field(
                                                    "settings-http-token",
                                                    &self.settings_http_token,
                                                    self.tr("settings.http_token"),
                                                    InputFocus::SettingsHttpToken,
                                                    true,
                                                    cx,
                                                ),
                                            ))
                                            .child(
                                                div()
                                                    .id("settings-http-token-gen")
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(4.0))
                                                    .px(px(9.0))
                                                    .py(px(6.0))
                                                    .flex_shrink_0()
                                                    .whitespace_nowrap()
                                                    .rounded(px(7.0))
                                                    .bg(t.accent_soft)
                                                    .hover(|s| s.bg(t.bg_selected))
                                                    .cursor_pointer()
                                                    .text_xs()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.accent_primary)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let token = generate_bearer_token();
                                                        this.settings_http_token
                                                            .set_text(token.clone());
                                                        this.commit_settings_inputs();
                                                        cx.write_to_clipboard(
                                                            ClipboardItem::new_string(token),
                                                        );
                                                        let msg = this
                                                            .tr("settings.http_token_generated");
                                                        this.notify_toast(msg, cx);
                                                        cx.notify();
                                                    }))
                                                    .child(icon(
                                                        Icon::Sparkles,
                                                        px(11.5),
                                                        t.accent_primary,
                                                    ))
                                                    .child(self.tr("settings.http_token_gen")),
                                            )
                                            .when(
                                                !self.settings_http_token.text.trim().is_empty(),
                                                |el| {
                                                    el.child(
                                                        div()
                                                            .id("settings-http-token-copy")
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .px(px(7.0))
                                                            .py(px(6.0))
                                                            .flex_shrink_0()
                                                            .rounded(px(7.0))
                                                            .bg(t.bg_sidebar)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .hover(|s| s.bg(t.bg_hover))
                                                            .cursor_pointer()
                                                            .on_click(cx.listener(
                                                                |this, _, _, cx| {
                                                                    let tok = this
                                                                        .settings_http_token
                                                                        .text
                                                                        .trim()
                                                                        .to_string();
                                                                    if !tok.is_empty() {
                                                                        cx.write_to_clipboard(
                                                                            ClipboardItem::new_string(
                                                                                tok,
                                                                            ),
                                                                        );
                                                                        let msg = this.tr(
                                                                            "settings.http_token_copied",
                                                                        );
                                                                        this.notify_toast(msg, cx);
                                                                        cx.notify();
                                                                    }
                                                                },
                                                            ))
                                                            .child(icon(
                                                                Icon::Copy,
                                                                px(12.0),
                                                                t.text_secondary,
                                                            )),
                                                    )
                                                },
                                            ),
                                    )
                                    .when(self.config.http.webui_enabled, |el| {
                                        el.child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .child(div().flex_1().min_w_0().child(
                                                    self.render_settings_text_field(
                                                        "settings-webui-username",
                                                        &self.settings_webui_username,
                                                        self.tr("settings.webui_username"),
                                                        InputFocus::SettingsWebuiUsername,
                                                        false,
                                                        cx,
                                                    ),
                                                ))
                                                .child(div().flex_1().min_w_0().child(
                                                    self.render_settings_text_field(
                                                        "settings-webui-password",
                                                        &self.settings_webui_password,
                                                        self.tr("settings.webui_password"),
                                                        InputFocus::SettingsWebuiPassword,
                                                        true,
                                                        cx,
                                                    ),
                                                )),
                                        )
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .truncate()
                                                    .font_family("monospace")
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(
                                                        self.http_status_msg
                                                            .clone()
                                                            .unwrap_or_else(|| {
                                                                self.tr("settings.local_only_hint")
                                                                    .to_string()
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .id("settings-copy-cli-btn")
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(4.0))
                                                            .px(px(8.0))
                                                            .py(px(4.0))
                                                            .rounded(px(6.0))
                                                            .bg(t.bg_sidebar)
                                                            .border_1()
                                                            .border_color(t.border_subtle)
                                                            .hover(|s| s.bg(t.bg_hover))
                                                            .cursor_pointer()
                                                            .text_size(px(10.5))
                                                            .text_color(t.text_secondary)
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                let cmd = this.remote_tui_command();
                                                                cx.write_to_clipboard(
                                                                    ClipboardItem::new_string(cmd),
                                                                );
                                                                this.notify_toast(
                                                                    "Copied mid-cli remote command",
                                                                    cx,
                                                                );
                                                                cx.notify();
                                                            }))
                                                            .child(icon(
                                                                Icon::Copy,
                                                                px(11.0),
                                                                t.text_muted,
                                                            ))
                                                            .child(self.tr("settings.copy_cli_cmd")),
                                                    )
                                                    .child(
                                                        div()
                                                            .id("settings-http-restart")
                                                            .px(px(9.0))
                                                            .py(px(4.0))
                                                            .rounded(px(6.0))
                                                            .bg(t.accent_soft)
                                                            .hover(|s| s.bg(t.bg_selected))
                                                            .cursor_pointer()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.accent_primary)
                                                            .on_click(cx.listener(|this, _, _, cx| {
                                                                this.commit_settings_inputs();
                                                                this.restart_http_server(cx);
                                                                this.notify_toast(
                                                                    "HTTP server updated",
                                                                    cx,
                                                                );
                                                                cx.notify();
                                                            }))
                                                            .child(self.tr("settings.http_restart")),
                                                    ),
                                            ),
                                    ),
                            )
                            // Zero-API-Quota Auto-Update Section
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(10.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .flex_1()
                                            .min_w_0()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_sm()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.text_primary)
                                                    .truncate()
                                                    .child(self.tr("settings.update_section")),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_muted)
                                                    .truncate()
                                                    .child(format!(
                                                        "v{} · github.com/{}{}",
                                                        CURRENT_VERSION,
                                                        GITHUB_REPO,
                                                        self.update_status
                                                            .as_ref()
                                                            .map(|s| format!(" · {}", s))
                                                            .unwrap_or_default()
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .flex_shrink_0()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .id("settings-check-update-btn")
                                                    .px(px(10.0))
                                                    .py(px(5.0))
                                                    .rounded(px(6.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_strong)
                                                    .hover(|s| s.bg(t.bg_hover))
                                                    .cursor_pointer()
                                                    .whitespace_nowrap()
                                                    .text_xs()
                                                    .text_color(t.text_primary)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.check_for_updates(false, cx);
                                                        cx.notify();
                                                    }))
                                                    .child(if self.update_checking {
                                                        self.tr("settings.checking_update")
                                                    } else {
                                                        self.tr("settings.check_update")
                                                    }),
                                            )
                                            .when_some(self.update_available.clone(), |el, tag| {
                                                el.child(
                                                    div()
                                                        .id("settings-install-update-btn")
                                                        .px(px(10.0))
                                                        .py(px(5.0))
                                                        .rounded(px(6.0))
                                                        .bg(t.accent_primary)
                                                        .text_color(rgb(0xffffff))
                                                        .text_xs()
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .cursor_pointer()
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.install_available_update(cx);
                                                            cx.notify();
                                                        }))
                                                        .child(if self.update_installing {
                                                            self.tr("settings.updating").to_string()
                                                        } else {
                                                            format!(
                                                                "{} ({})",
                                                                self.tr("settings.install_update"),
                                                                tag
                                                            )
                                                        }),
                                                )
                                            }),
                                    ),
                            )
                            // Keyboard Shortcuts
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.0))
                                    .p(px(14.0))
                                    .rounded(px(10.0))
                                    .bg(t.bg_elevated)
                                    .border_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("settings.shortcuts_section")),
                                    )
                                    .children(shortcuts.into_iter().map(|(keys, desc)| {
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .py(px(3.0))
                                            .border_b_1()
                                            .border_color(t.border_subtle)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(t.text_secondary)
                                                    .child(desc),
                                            )
                                            .child(
                                                div()
                                                    .px(px(7.0))
                                                    .py(px(2.0))
                                                    .rounded(px(4.0))
                                                    .bg(t.bg_sidebar)
                                                    .border_1()
                                                    .border_color(t.border_subtle)
                                                    .font_family("monospace")
                                                    .text_xs()
                                                    .text_color(t.accent_primary)
                                                    .child(keys),
                                            )
                                    })),
                            )
                            .when(!recent.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .p(px(14.0))
                                        .rounded(px(10.0))
                                        .bg(t.bg_elevated)
                                        .border_1()
                                        .border_color(t.border_subtle)
                                        .child(
                                            div()
                                                .text_sm()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text_primary)
                                                .child(self.tr("settings.recent_vaults")),
                                        )
                                        .children(recent.into_iter().enumerate().map(|(i, p)| {
                                            let label = p.display().to_string();
                                            div()
                                                .id(SharedString::from(format!(
                                                    "recent-vault-{}",
                                                    i
                                                )))
                                                .px(px(10.0))
                                                .py(px(6.0))
                                                .rounded(px(6.0))
                                                .hover(|s| s.bg(t.bg_hover))
                                                .cursor_pointer()
                                                .text_xs()
                                                .text_color(t.text_secondary)
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if p.exists() {
                                                        this.settings_open = false;
                                                        this.start_vault_load(p.clone(), cx);
                                                        cx.notify();
                                                    }
                                                }))
                                                .child(label)
                                        })),
                                )
                            }),
                    ),
            )
    }

    fn render_settings_text_field(
        &self,
        id: &'static str,
        input: &TextInputState,
        placeholder: &'static str,
        focus_target: InputFocus,
        masked: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = self.theme;
        let focused = self.input_focus == focus_target;
        let masked_preview = if masked && !focused && !input.text.is_empty() {
            Some("•".repeat(input.text.chars().count().min(20)))
        } else {
            None
        };

        div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .w_full()
            .min_w_0()
            .px(px(9.0))
            .py(px(6.0))
            .rounded(px(7.0))
            .bg(t.bg_input)
            .border_1()
            .border_color(if focused {
                t.accent_primary
            } else {
                t.border_strong
            })
            .cursor_text()
            .text_xs()
            .when(focused, |d| {
                d.child(track_ime_bounds(self.ime_anchor_bounds.clone()))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.text_input_mouse_down(focus_target, masked, event, window);
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.show_text_input_context_menu(focus_target, event.position, window, cx);
                }),
            )
            .child(if let Some(dots) = masked_preview {
                div()
                    .text_color(t.text_secondary)
                    .child(dots)
                    .into_any_element()
            } else {
                input
                    .render_content(placeholder, focused, t, px(14.0))
                    .into_any_element()
            })
    }

    /// Manual Conflict Resolution Modal when automatic 3-way merge encounters overlapping edits.
    fn render_conflict_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let Some(conflict) = self.pending_conflicts.first() else {
            return div().into_any_element();
        };
        let remaining = self.pending_conflicts.len();
        let rel = conflict.rel_path.clone();
        let local_chars = conflict.local_text.chars().count();
        let remote_chars = conflict.remote_text.chars().count();
        let local_lines = conflict.local_text.lines().count();
        let remote_lines = conflict.remote_text.lines().count();
        let local_mtime = conflict
            .local_modified
            .clone()
            .unwrap_or_else(|| self.tr("conflict.unknown_time").to_string());
        let remote_mtime = conflict
            .remote_modified
            .clone()
            .unwrap_or_else(|| self.tr("conflict.unknown_time").to_string());

        let diff_rows = compute_side_by_side_diff(&conflict.local_text, &conflict.remote_text);
        let diff_count = diff_rows
            .iter()
            .filter(|r| r.local_kind != DiffLineKind::Same || r.remote_kind != DiffLineKind::Same)
            .count();
        let total_rows = diff_rows.len();
        let visible_rows: Vec<_> = diff_rows.into_iter().take(600).collect();
        let truncated = total_rows > visible_rows.len();

        let chars_unit = self.tr("conflict.chars");
        let lines_unit = self.tr("conflict.lines");

        div()
            .id("conflict-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .p(px(24.0))
            .bg(rgba(0x00000078))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .id("conflict-modal")
                    .flex()
                    .flex_col()
                    .w(px(900.0))
                    .max_h(px(640.0))
                    .rounded(px(12.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    // Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .px(px(18.0))
                            .py(px(12.0))
                            .rounded_t(px(11.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.tag_emergency)
                                            .truncate()
                                            .child(format!(
                                                "{} ({}) — {}",
                                                self.tr("conflict.title"),
                                                remaining,
                                                rel
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(t.text_muted)
                                            .child(self.tr("conflict.subtitle")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(9.0))
                                    .py(px(3.5))
                                    .rounded(px(99.0))
                                    .bg(t.soft_bg(t.tag_important))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.tag_important)
                                    .child(format!("Δ {} {}", diff_count, self.tr("conflict.diff_lines"))),
                            ),
                    )
                    // Synchronized side-by-side diff container
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .m(px(14.0))
                            .rounded(px(8.0))
                            .border_1()
                            .border_color(t.border_subtle)
                            .overflow_hidden()
                            // Column headers with modified time & char/line counts
                            .child(
                                div()
                                    .flex()
                                    .bg(t.bg_elevated)
                                    .border_b_1()
                                    .border_color(t.border_subtle)
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(12.0))
                                            .py(px(8.0))
                                            .border_r_1()
                                            .border_color(t.border_subtle)
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.accent_primary)
                                                    .child(format!(
                                                        "{} ({})",
                                                        self.tr("conflict.local"),
                                                        self.config.effective_device_name()
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(format!(
                                                        "🕒 {} · {} {} · {} {}",
                                                        local_mtime,
                                                        local_chars,
                                                        chars_unit,
                                                        local_lines,
                                                        lines_unit
                                                    )),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .flex_1()
                                            .min_w_0()
                                            .px(px(12.0))
                                            .py(px(8.0))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(t.tag_important)
                                                    .child(self.tr("conflict.remote")),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(t.text_muted)
                                                    .child(format!(
                                                        "🕒 {} · {} {} · {} {}",
                                                        remote_mtime,
                                                        remote_chars,
                                                        chars_unit,
                                                        remote_lines,
                                                        lines_unit
                                                    )),
                                            ),
                                    ),
                            )
                            // Aligned scrollable side-by-side rows
                            .child(
                                div()
                                    .id("conflict-diff-scroll")
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_h(px(260.0))
                                    .overflow_y_scroll()
                                    .bg(t.bg_code)
                                    .font_family("monospace")
                                    .text_size(px(11.5))
                                    .children(visible_rows.into_iter().map(|row| {
                                        let (l_bg, l_bar, l_mark, l_mark_col) = match row.local_kind
                                        {
                                            DiffLineKind::Changed => (
                                                t.soft_bg(t.tag_important),
                                                Some(t.tag_important),
                                                "~",
                                                t.tag_important,
                                            ),
                                            DiffLineKind::Removed => (
                                                t.soft_bg(t.tag_emergency),
                                                Some(t.tag_emergency),
                                                "-",
                                                t.tag_emergency,
                                            ),
                                            DiffLineKind::Added => (
                                                Hsla::from(t.bg_sidebar),
                                                None,
                                                " ",
                                                t.text_muted,
                                            ),
                                            DiffLineKind::Same => (
                                                Hsla::from(t.bg_code),
                                                None,
                                                " ",
                                                t.text_muted,
                                            ),
                                        };
                                        let (r_bg, r_bar, r_mark, r_mark_col) =
                                            match row.remote_kind {
                                                DiffLineKind::Changed => (
                                                    t.soft_bg(t.accent_primary),
                                                    Some(t.accent_primary),
                                                    "~",
                                                    t.accent_primary,
                                                ),
                                                DiffLineKind::Added => (
                                                    t.soft_bg(t.success),
                                                    Some(t.success),
                                                    "+",
                                                    t.success,
                                                ),
                                                DiffLineKind::Removed => (
                                                    Hsla::from(t.bg_sidebar),
                                                    None,
                                                    " ",
                                                    t.text_muted,
                                                ),
                                                DiffLineKind::Same => (
                                                    Hsla::from(t.bg_code),
                                                    None,
                                                    " ",
                                                    t.text_muted,
                                                ),
                                            };

                                        div()
                                            .flex()
                                            .w_full()
                                            .border_b_1()
                                            .border_color(t.border_subtle)
                                            // Local cell
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_start()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .bg(l_bg)
                                                    .border_r_1()
                                                    .border_color(t.border_subtle)
                                                    .when_some(l_bar, |d, c| {
                                                        d.border_l_2().border_color(c)
                                                    })
                                                    .px(px(6.0))
                                                    .py(px(2.5))
                                                    .gap(px(5.0))
                                                    .child(
                                                        div()
                                                            .w(px(30.0))
                                                            .flex_shrink_0()
                                                            .text_right()
                                                            .text_size(px(10.0))
                                                            .text_color(t.text_muted)
                                                            .child(
                                                                row.local_line_no
                                                                    .map(|n| n.to_string())
                                                                    .unwrap_or_default(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(10.0))
                                                            .flex_shrink_0()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(l_mark_col)
                                                            .child(l_mark),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_color(t.text_primary)
                                                            .child(if row.local_text.is_empty() {
                                                                " ".to_string()
                                                            } else {
                                                                row.local_text
                                                            }),
                                                    ),
                                            )
                                            // Remote cell
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_start()
                                                    .flex_1()
                                                    .min_w_0()
                                                    .bg(r_bg)
                                                    .when_some(r_bar, |d, c| {
                                                        d.border_l_2().border_color(c)
                                                    })
                                                    .px(px(6.0))
                                                    .py(px(2.5))
                                                    .gap(px(5.0))
                                                    .child(
                                                        div()
                                                            .w(px(30.0))
                                                            .flex_shrink_0()
                                                            .text_right()
                                                            .text_size(px(10.0))
                                                            .text_color(t.text_muted)
                                                            .child(
                                                                row.remote_line_no
                                                                    .map(|n| n.to_string())
                                                                    .unwrap_or_default(),
                                                            ),
                                                    )
                                                    .child(
                                                        div()
                                                            .w(px(10.0))
                                                            .flex_shrink_0()
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(r_mark_col)
                                                            .child(r_mark),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .text_color(t.text_primary)
                                                            .child(if row.remote_text.is_empty() {
                                                                " ".to_string()
                                                            } else {
                                                                row.remote_text
                                                            }),
                                                    ),
                                            )
                                    }))
                                    .when(truncated, |el| {
                                        el.child(
                                            div()
                                                .px(px(12.0))
                                                .py(px(8.0))
                                                .text_center()
                                                .text_xs()
                                                .text_color(t.text_muted)
                                                .child(format!(
                                                    "… showing first 600 of {} lines",
                                                    total_rows
                                                )),
                                        )
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .px(px(16.0))
                            .py(px(12.0))
                            .rounded_b(px(11.0))
                            .bg(t.bg_elevated)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .id("conflict-keep-local")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(t.accent_primary)
                                    .text_color(rgb(0xffffff))
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictChoice::KeepLocal, cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("conflict.keep_local")),
                            )
                            .child(
                                div()
                                    .id("conflict-use-remote")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(t.bg_sidebar)
                                    .border_1()
                                    .border_color(t.border_strong)
                                    .hover(|s| s.bg(t.bg_hover))
                                    .text_color(t.text_primary)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictChoice::UseRemote, cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("conflict.use_remote")),
                            )
                            .child(
                                div()
                                    .id("conflict-keep-both")
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded(px(6.0))
                                    .bg(t.accent_soft)
                                    .hover(|s| s.bg(t.bg_selected))
                                    .text_color(t.accent_primary)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictChoice::KeepBoth, cx);
                                        cx.notify();
                                    }))
                                    .child(self.tr("conflict.keep_both")),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Floating Sync History hover card anchored directly above the sidebar Sync button.
    fn render_sync_history_popover(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let syncing = self.sync_in_progress;
        let mode_label = self.sync_mode_label();
        let pop_w = 308.0_f32;
        let pop_left = (self.left_sidebar_width - pop_w + 36.0).max(10.0);
        let recent: Vec<SyncHistoryEntry> = self.sync_history.iter().take(6).cloned().collect();
        let progress_msg = self.sync_progress_text.clone();

        div()
            .id("sync-history-popover-wrap")
            .occlude()
            .absolute()
            .left(px(pop_left))
            .bottom(px(36.0))
            .w(px(pop_w))
            .pb(px(8.0))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.update_sync_popover_hover(None, Some(*hovered), cx);
                cx.notify();
            }))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .rounded(px(11.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .overflow_hidden()
                    // Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(12.0))
                            .py(px(8.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    .child(if syncing {
                                        icon(Icon::Refresh, px(12.5), t.accent_primary)
                                            .with_animation(
                                                "sync-pop-spin",
                                                Animation::new(Duration::from_millis(900)).repeat(),
                                                |svg, delta| {
                                                    svg.with_transformation(Transformation::rotate(
                                                        percentage(delta),
                                                    ))
                                                },
                                            )
                                            .into_any_element()
                                    } else {
                                        icon(
                                            Icon::Refresh,
                                            px(12.5),
                                            if self.sync_last_error.is_some() {
                                                t.tag_emergency
                                            } else {
                                                t.accent_primary
                                            },
                                        )
                                        .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("sync.history_title")),
                                    ),
                            )
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(99.0))
                                    .bg(t.bg_sidebar)
                                    .text_size(px(10.0))
                                    .text_color(t.text_muted)
                                    .child(mode_label),
                            ),
                    )
                    // Active live progress row when syncing
                    .when(syncing, |el| {
                        let msg = progress_msg
                            .clone()
                            .unwrap_or_else(|| self.tr("editor.syncing").to_string());
                        el.child(
                            div()
                                .px(px(12.0))
                                .py(px(6.0))
                                .bg(t.accent_soft)
                                .border_b_1()
                                .border_color(t.border_subtle)
                                .text_size(px(11.0))
                                .text_color(t.accent_primary)
                                .truncate()
                                .whitespace_nowrap()
                                .child(msg),
                        )
                    })
                    // History runs list
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .p(px(6.0))
                            .gap(px(2.0))
                            .max_h(px(240.0))
                            .when(recent.is_empty(), |el| {
                                el.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(12.0))
                                        .text_center()
                                        .text_xs()
                                        .text_color(t.text_muted)
                                        .child(self.tr("sync.history_empty")),
                                )
                            })
                            .children(recent.into_iter().enumerate().map(|(idx, entry)| {
                                let short_ts = if entry.timestamp.len() >= 16 {
                                    entry.timestamp[5..16].to_string()
                                } else {
                                    entry.timestamp.clone()
                                };
                                let badge_color = if !entry.success {
                                    t.tag_emergency
                                } else if entry.conflicts > 0 {
                                    t.tag_important
                                } else {
                                    t.success
                                };
                                let badge_char = if !entry.success {
                                    "✕"
                                } else if entry.conflicts > 0 {
                                    "⚠"
                                } else {
                                    "✓"
                                };
                                div()
                                    .id(SharedString::from(format!("sync-pop-item-{}", idx)))
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .px(px(8.0))
                                    .py(px(5.0))
                                    .rounded(px(7.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_popover_open = false;
                                        this.sync_log_open = true;
                                        cx.notify();
                                    }))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(6.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(11.0))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(badge_color)
                                                            .child(badge_char),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(t.text_secondary)
                                                            .child(entry.mode),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(10.0))
                                                    .text_color(t.text_muted)
                                                    .child(short_ts),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .pl(px(14.0))
                                            .text_size(px(11.0))
                                            .text_color(if entry.success {
                                                t.text_primary
                                            } else {
                                                t.tag_emergency
                                            })
                                            .truncate()
                                            .whitespace_nowrap()
                                            .child(entry.summary),
                                    )
                            })),
                    )
                    // Footer with quick Sync Now & View Full Log
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(10.0))
                            .py(px(7.0))
                            .bg(t.bg_elevated)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .id("sync-pop-trigger")
                                    .px(px(8.0))
                                    .py(px(3.5))
                                    .rounded(px(6.0))
                                    .bg(t.accent_soft)
                                    .hover(|s| s.bg(t.bg_selected))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.accent_primary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.trigger_sync(cx);
                                        cx.notify();
                                    }))
                                    .child(if syncing {
                                        self.tr("editor.syncing")
                                    } else {
                                        self.tr("editor.sync_now")
                                    }),
                            )
                            .child(
                                div()
                                    .id("sync-pop-open-log")
                                    .px(px(6.0))
                                    .py(px(3.5))
                                    .rounded(px(6.0))
                                    .hover(|s| s.bg(t.bg_hover).text_color(t.text_primary))
                                    .text_size(px(11.0))
                                    .text_color(t.text_secondary)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_popover_open = false;
                                        this.sync_log_open = true;
                                        cx.notify();
                                    }))
                                    .child(self.tr("sync.view_full_log")),
                            ),
                    ),
            )
            .into_any_element()
    }

    /// Scrollable Sync Activity & Error Log modal (clickable from status bar, sidebar sync button, or Settings).
    fn render_sync_log_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let syncing = self.sync_in_progress;
        let progress_msg = self.sync_progress_text.clone();
        let last_err = self.sync_last_error.clone();
        let last_summary = self.sync_last_summary.clone();
        let has_logs = !self.sync_logs.is_empty();

        div()
            .id("sync-log-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_center()
            .p(px(28.0))
            .bg(rgba(0x00000078))
            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.sync_log_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("sync-log-modal")
                    .flex()
                    .flex_col()
                    .w(px(640.0))
                    .max_h(px(520.0))
                    .rounded(px(12.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    // Header
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(18.0))
                            .py(px(12.0))
                            .rounded_t(px(11.0))
                            .bg(t.bg_elevated)
                            .border_b_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(if syncing {
                                        icon(Icon::Refresh, px(15.0), t.accent_primary)
                                            .with_animation(
                                                "sync-log-header-spin",
                                                Animation::new(Duration::from_millis(900)).repeat(),
                                                |svg, delta| {
                                                    svg.with_transformation(Transformation::rotate(
                                                        percentage(delta),
                                                    ))
                                                },
                                            )
                                            .into_any_element()
                                    } else {
                                        icon(
                                            Icon::Refresh,
                                            px(15.0),
                                            if last_err.is_some() {
                                                t.tag_emergency
                                            } else {
                                                t.accent_primary
                                            },
                                        )
                                        .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .text_sm()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(t.text_primary)
                                            .child(self.tr("sync.log_title")),
                                    ),
                            )
                            .child(
                                div()
                                    .id("sync-log-close-x")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(6.0))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(t.bg_hover))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.sync_log_open = false;
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, px(13.0), t.text_muted)),
                            ),
                    )
                    // Status / Error summary banner
                    .when(syncing, |el| {
                        let msg = progress_msg
                            .clone()
                            .unwrap_or_else(|| self.tr("editor.syncing").to_string());
                        el.child(
                            div()
                                .mx(px(16.0))
                                .mt(px(12.0))
                                .px(px(12.0))
                                .py(px(8.0))
                                .rounded(px(8.0))
                                .bg(t.accent_soft)
                                .text_color(t.accent_primary)
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(msg),
                        )
                    })
                    .when_some(
                        if !syncing { last_err.clone() } else { None },
                        |el, err| {
                            el.child(
                                div()
                                    .mx(px(16.0))
                                    .mt(px(12.0))
                                    .px(px(12.0))
                                    .py(px(9.0))
                                    .rounded(px(8.0))
                                    .bg(t.soft_bg(t.tag_emergency))
                                    .border_1()
                                    .border_color(t.tag_emergency)
                                    .text_color(t.tag_emergency)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("⚠ {}", err)),
                            )
                        },
                    )
                    .when_some(
                        if !syncing && last_err.is_none() {
                            last_summary.clone()
                        } else {
                            None
                        },
                        |el, summary| {
                            el.child(
                                div()
                                    .mx(px(16.0))
                                    .mt(px(12.0))
                                    .px(px(12.0))
                                    .py(px(8.0))
                                    .rounded(px(8.0))
                                    .bg(t.soft_bg(t.success))
                                    .text_color(t.success)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(format!("✓ {}", summary)),
                            )
                        },
                    )
                    // Persisted Recent Sync History runs
                    .when(!self.sync_history.is_empty(), |el| {
                        el.child(
                            div()
                                .mx(px(16.0))
                                .mt(px(12.0))
                                .p(px(10.0))
                                .rounded(px(8.0))
                                .bg(t.bg_elevated)
                                .border_1()
                                .border_color(t.border_subtle)
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.text_muted)
                                        .child(self.tr("sync.history_title")),
                                )
                                .child(
                                    div()
                                        .id("sync-log-history-scroll")
                                        .flex()
                                        .flex_col()
                                        .gap(px(3.0))
                                        .max_h(px(112.0))
                                        .overflow_y_scroll()
                                        .children(self.sync_history.iter().take(12).map(|entry| {
                                            let short_ts = if entry.timestamp.len() >= 16 {
                                                entry.timestamp[5..16].to_string()
                                            } else {
                                                entry.timestamp.clone()
                                            };
                                            let (icon_ch, icon_col) = if !entry.success {
                                                ("✕", t.tag_emergency)
                                            } else if entry.conflicts > 0 {
                                                ("⚠", t.tag_important)
                                            } else {
                                                ("✓", t.success)
                                            };
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .text_size(px(11.0))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(icon_col)
                                                        .child(icon_ch),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_color(t.text_muted)
                                                        .child(short_ts),
                                                )
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px(px(5.0))
                                                        .rounded(px(4.0))
                                                        .bg(t.bg_sidebar)
                                                        .text_size(px(10.0))
                                                        .text_color(t.text_secondary)
                                                        .child(entry.mode.clone()),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .truncate()
                                                        .whitespace_nowrap()
                                                        .text_color(if entry.success {
                                                            t.text_primary
                                                        } else {
                                                            t.tag_emergency
                                                        })
                                                        .child(entry.summary.clone()),
                                                )
                                        })),
                                ),
                        )
                    })
                    // Scrollable activity log (newest first for immediate visibility)
                    .child(
                        div()
                            .id("sync-log-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h(px(200.0))
                            .max_h(px(340.0))
                            .overflow_y_scroll()
                            .m(px(16.0))
                            .p(px(10.0))
                            .gap(px(4.0))
                            .rounded(px(8.0))
                            .bg(t.bg_elevated)
                            .border_1()
                            .border_color(t.border_subtle)
                            .font_family("monospace")
                            .text_size(px(11.5))
                            .when(!has_logs, |el| {
                                el.child(
                                    div()
                                        .py(px(24.0))
                                        .text_center()
                                        .text_color(t.text_muted)
                                        .child(self.tr("sync.log_empty")),
                                )
                            })
                            .children(self.sync_logs.iter().rev().map(|(ts, msg, is_err)| {
                                div()
                                    .flex()
                                    .items_start()
                                    .gap(px(8.0))
                                    .py(px(2.0))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_color(t.text_muted)
                                            .child(format!("[{}]", ts)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_color(if *is_err {
                                                t.tag_emergency
                                            } else {
                                                t.text_primary
                                            })
                                            .child(msg.clone()),
                                    )
                            })),
                    )
                    // Footer actions
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px(px(16.0))
                            .py(px(11.0))
                            .rounded_b(px(11.0))
                            .bg(t.bg_elevated)
                            .border_t_1()
                            .border_color(t.border_subtle)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .id("sync-log-copy")
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .px(px(10.0))
                                            .py(px(5.5))
                                            .rounded(px(6.0))
                                            .bg(t.bg_sidebar)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .hover(|s| s.bg(t.bg_hover))
                                            .text_color(t.text_primary)
                                            .text_xs()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let mut out = String::new();
                                                if let Some(ref err) = this.sync_last_error {
                                                    out.push_str(&format!("Last Error: {}\n", err));
                                                }
                                                for (ts, msg, is_err) in &this.sync_logs {
                                                    let lvl = if *is_err { "ERROR" } else { "INFO" };
                                                    out.push_str(&format!(
                                                        "[{}] [{}] {}\n",
                                                        ts, lvl, msg
                                                    ));
                                                }
                                                cx.write_to_clipboard(ClipboardItem::new_string(
                                                    out,
                                                ));
                                                let toast = this.tr("sync.copied_log").to_string();
                                                this.notify_toast(toast, cx);
                                                cx.notify();
                                            }))
                                            .child(icon(Icon::Copy, px(12.0), t.text_secondary))
                                            .child(self.tr("sync.copy_log")),
                                    )
                                    .child(
                                        div()
                                            .id("sync-log-clear")
                                            .px(px(10.0))
                                            .py(px(5.5))
                                            .rounded(px(6.0))
                                            .bg(t.bg_sidebar)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .hover(|s| s.bg(t.bg_hover))
                                            .text_color(t.text_secondary)
                                            .text_xs()
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sync_logs.clear();
                                                if !this.sync_in_progress {
                                                    this.sync_last_error = None;
                                                }
                                                cx.notify();
                                            }))
                                            .child(self.tr("sync.clear_log")),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .when(self.config.sync.mode != SyncMode::Off, |el| {
                                        el.child(
                                            div()
                                                .id("sync-log-trigger")
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .px(px(12.0))
                                                .py(px(5.5))
                                                .rounded(px(6.0))
                                                .bg(t.accent_primary)
                                                .text_color(rgb(0xffffff))
                                                .text_xs()
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.trigger_sync(cx);
                                                    cx.notify();
                                                }))
                                                .child(if syncing {
                                                    icon(Icon::Refresh, px(12.0), rgb(0xffffff))
                                                        .with_animation(
                                                            "sync-log-btn-spin",
                                                            Animation::new(Duration::from_millis(
                                                                900,
                                                            ))
                                                            .repeat(),
                                                            |svg, delta| {
                                                                svg.with_transformation(
                                                                    Transformation::rotate(
                                                                        percentage(delta),
                                                                    ),
                                                                )
                                                            },
                                                        )
                                                        .into_any_element()
                                                } else {
                                                    icon(Icon::Refresh, px(12.0), rgb(0xffffff))
                                                        .into_any_element()
                                                })
                                                .child(if syncing {
                                                    self.tr("editor.syncing")
                                                } else {
                                                    self.tr("editor.sync_now")
                                                }),
                                        )
                                    })
                                    .child(
                                        div()
                                            .id("sync-log-close-btn")
                                            .px(px(12.0))
                                            .py(px(5.5))
                                            .rounded(px(6.0))
                                            .bg(t.bg_sidebar)
                                            .border_1()
                                            .border_color(t.border_subtle)
                                            .hover(|s| s.bg(t.bg_hover))
                                            .text_color(t.text_primary)
                                            .text_xs()
                                            .font_weight(FontWeight::MEDIUM)
                                            .cursor_pointer()
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.sync_log_open = false;
                                                cx.notify();
                                            }))
                                            .child(self.tr("settings.close")),
                                    ),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_statusbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (mode_label, mode_bg, cursor_info, metrics_info, cmd_line) = if self.is_viewing_todos() {
            let (active_cnt, done_cnt) = self.todos.completion_stats();
            let todo_name = self
                .active_todo_rel
                .clone()
                .unwrap_or_else(|| DEFAULT_TODO_FILENAME.to_string());
            (
                "TODO",
                t.success,
                todo_name,
                format!(
                    "{} {} · {} {}",
                    active_cnt,
                    self.tr("todo.active"),
                    done_cnt,
                    self.tr("todo.done")
                ),
                None,
            )
        } else if let Some(tab) = self.active_tab_ref() {
                let (lbl, bg) = if !tab.buffer.vim_enabled {
                    ("STD", t.text_muted)
                } else {
                    let bg = match tab.buffer.mode {
                        VimMode::Normal => t.vim_normal,
                        VimMode::Insert => t.vim_insert,
                        VimMode::Visual => t.vim_visual,
                        VimMode::Command => t.vim_command,
                    };
                    (tab.buffer.mode.label(), bg)
                };
                let dirty = if tab.buffer.dirty {
                    format!(" • {}", self.tr("editor.modified"))
                } else {
                    String::new()
                };
                let cmd = if tab.buffer.mode == VimMode::Command {
                    Some(format!(":{}", tab.buffer.command_line))
                } else if let Some(op) = tab.buffer.pending_op {
                    Some(format!("{}", op))
                } else {
                    None
                };
                // Zero-cost O(1) cached word count & reading time!
                let words = tab.cached_word_count;
                let mins = (words / 220).max(1);
                (
                    lbl,
                    bg,
                    format!(
                        "Ln {}/{}, Col {} · {}{}",
                        tab.buffer.row + 1,
                        tab.buffer.lines.len(),
                        tab.buffer.col + 1,
                        self.kind_label(tab.kind),
                        dirty
                    ),
                    format!(
                        "{} {} · ~{} {}",
                        words,
                        self.tr("editor.words"),
                        mins,
                        self.tr("editor.min_read")
                    ),
                    cmd,
                )
            } else {
                (
                    if self.config.vim_enabled {
                        "NORMAL"
                    } else {
                        "STD"
                    },
                    t.vim_normal,
                    format!("{} {}", self.vault.notes.len(), self.tr("sidebar.notes_unit")),
                    format!("{} {}", self.todos.items.len(), self.tr("nav.todos")),
                    None,
                )
            };

        let bg_status = if self.vault_loading {
            Some("Scanning vault...".to_string())
        } else {
            self.index_progress
                .map(|(done, total)| format!("Indexing {}/{}...", done, total))
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .flex_shrink_0()
            .h(px(28.0))
            .px(px(12.0))
            .bg(t.bg_elevated)
            .rounded_b(px(11.0))
            .border_t_1()
            .border_color(t.border_subtle)
            .text_xs()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .id("status-vim-pill")
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(t.soft_bg(mode_bg))
                            .text_color(mode_bg)
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_vim(cx);
                                cx.notify();
                            }))
                            .child(mode_label),
                    )
                    .when_some(cmd_line, |el, cmd| {
                        el.child(
                            div()
                                .text_color(t.vim_command)
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(cmd),
                        )
                    })
                    .child(div().text_color(t.text_muted).child(cursor_info)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .when_some(bg_status, |el, st| {
                        el.child(
                            div()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t.accent_soft)
                                .text_color(t.accent_primary)
                                .child(st),
                        )
                    })
                    .when_some(self.update_available.clone(), |el, tag| {
                        el.child(
                            div()
                                .id("status-update-pill")
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t.accent_primary)
                                .text_color(rgb(0xffffff))
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.install_available_update(cx);
                                    cx.notify();
                                }))
                                .child(format!("↑ {}", tag)),
                        )
                    })
                    .when(self.sync_in_progress, |el| {
                        let msg = self
                            .sync_progress_text
                            .clone()
                            .unwrap_or_else(|| self.tr("editor.syncing").to_string());
                        el.child(
                            div()
                                .id("status-sync-progress-pill")
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .max_w(px(360.0))
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t.accent_soft)
                                .text_color(t.accent_primary)
                                .font_weight(FontWeight::MEDIUM)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync_log_open = true;
                                    cx.notify();
                                }))
                                .child(
                                    icon(Icon::Refresh, px(11.0), t.accent_primary)
                                        .with_animation(
                                            "status-sync-spin",
                                            Animation::new(Duration::from_millis(900)).repeat(),
                                            |svg, delta| {
                                                svg.with_transformation(Transformation::rotate(
                                                    percentage(delta),
                                                ))
                                            },
                                        ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .whitespace_nowrap()
                                        .child(msg),
                                ),
                        )
                    })
                    .when(!self.sync_in_progress && self.sync_last_error.is_some(), |el| {
                        el.child(
                            div()
                                .id("status-sync-error-pill")
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t.soft_bg(t.tag_emergency))
                                .text_color(t.tag_emergency)
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sync_log_open = true;
                                    cx.notify();
                                }))
                                .child(format!("⚠ {}", self.tr("sync.error_pill"))),
                        )
                    })
                    .when_some(self.toast.clone(), |el, msg| {
                        el.child(
                            div()
                                .px(px(7.0))
                                .py(px(1.5))
                                .rounded(px(5.0))
                                .bg(t.accent_soft)
                                .text_color(t.accent_primary)
                                .font_weight(FontWeight::MEDIUM)
                                .child(msg),
                        )
                    })
                    .child(div().text_color(t.text_muted).child(metrics_info)),
            )
    }
}

impl EntityInputHandler for MiDWorkspace {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (text, _, _) = self.active_ime_target()?;
        let utf8 = utf16_range_to_utf8(text, range_utf16);
        *adjusted_range = Some(range_to_utf16(text, utf8.clone()));
        Some(text[utf8].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (text, sel_utf8, _) = self.active_ime_target()?;
        Some(UTF16Selection {
            range: range_to_utf16(text, sel_utf8),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let (text, _, marked) = self.active_ime_target()?;
        marked.map(|m| range_to_utf16(text, m))
    }

    fn unmark_text(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_open {
            self.palette_query.unmark();
        } else if self.search_open {
            self.search_query.unmark();
        } else if let Some(inp) = self.focused_text_input_mut() {
            inp.unmark();
        } else if let Some(tab) = self.active_tab_mut() {
            tab.buffer.ime_unmark();
        }
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open && !Self::is_settings_input_focus(self.input_focus) {
            return;
        }
        if self.palette_open {
            let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&self.palette_query.text, r));
            self.palette_query.ime_replace_text(range_utf8, text);
            self.palette_selected = 0;
            self.refresh_palette_results();
            self.palette_scroll_handle.scroll_to_item(0);
            cx.notify();
            return;
        }
        if self.search_open {
            let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&self.search_query.text, r));
            self.search_query.ime_replace_text(range_utf8, text);
            self.run_global_search(true, cx);
            cx.notify();
            return;
        }

        let focus = self.input_focus;
        if focus != InputFocus::Editor {
            if let Some(inp) = self.focused_text_input_mut() {
                let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&inp.text, r));
                inp.ime_replace_text(range_utf8, text);
            }
            match focus {
                InputFocus::SidebarFilter => self.rebuild_sidebar_rows(),
                InputFocus::GlobalSearch => self.run_global_search(true, cx),
                InputFocus::Palette => {
                    self.palette_selected = 0;
                    self.refresh_palette_results();
                }
                f if Self::is_settings_input_focus(f) => self.commit_settings_inputs(),
                _ => {}
            }
            cx.notify();
            return;
        }

        if self.nav == ActiveNav::Notes && self.editor_mode != EditorMode::View {
            if let Some(idx) = self.active_tab {
                if self.tabs[idx].buffer.accepts_ime_input() {
                    let prev_col = self.tabs[idx].buffer.col;
                    let is_md = self.tabs[idx].kind == NoteKind::Markdown;
                    let range_utf8 = range_utf16
                        .map(|r| utf16_range_to_utf8(self.tabs[idx].buffer.ime_active_text(), r));
                    self.tabs[idx].buffer.ime_replace_text(range_utf8, text);
                    self.sync_active_tab_after_edit(cx);

                    // Open Slash (`/`) Quick-Insert Menu when typing `/` at line start or after whitespace
                    if is_md && text == "/" {
                        let line = self.tabs[idx]
                            .buffer
                            .lines
                            .get(self.tabs[idx].buffer.row)
                            .map(|s| s.as_str())
                            .unwrap_or("");
                        let prev_ch = if prev_col == 0 {
                            None
                        } else {
                            line.chars().nth(prev_col - 1)
                        };
                        if prev_ch.is_none() || prev_ch.is_some_and(|c| c.is_whitespace()) {
                            self.slash_open = true;
                            self.slash_query.clear();
                            self.slash_selected = 0;
                            self.slash_start_col = prev_col;
                        }
                    } else if self.slash_open {
                        self.sync_slash_query_from_buffer();
                    }

                    cx.notify();
                }
            }
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings_open && !Self::is_settings_input_focus(self.input_focus) {
            return;
        }
        let new_sel_utf8 = new_selected_range_utf16.map(|r| utf16_range_to_utf8(new_text, r));

        if self.palette_open {
            let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&self.palette_query.text, r));
            self.palette_query
                .ime_replace_and_mark(range_utf8, new_text, new_sel_utf8);
            self.palette_selected = 0;
            self.refresh_palette_results();
            self.palette_scroll_handle.scroll_to_item(0);
            cx.notify();
            return;
        }
        if self.search_open {
            let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&self.search_query.text, r));
            self.search_query
                .ime_replace_and_mark(range_utf8, new_text, new_sel_utf8);
            self.run_global_search(true, cx);
            cx.notify();
            return;
        }

        let focus = self.input_focus;
        if focus != InputFocus::Editor {
            if let Some(inp) = self.focused_text_input_mut() {
                let range_utf8 = range_utf16.map(|r| utf16_range_to_utf8(&inp.text, r));
                inp.ime_replace_and_mark(range_utf8, new_text, new_sel_utf8);
            }
            match focus {
                InputFocus::SidebarFilter => self.rebuild_sidebar_rows(),
                InputFocus::GlobalSearch => self.run_global_search(true, cx),
                InputFocus::Palette => {
                    self.palette_selected = 0;
                    self.refresh_palette_results();
                }
                f if Self::is_settings_input_focus(f) => self.commit_settings_inputs(),
                _ => {}
            }
            cx.notify();
            return;
        }

        if self.nav == ActiveNav::Notes && self.editor_mode != EditorMode::View {
            if let Some(idx) = self.active_tab {
                if self.tabs[idx].buffer.accepts_ime_input() {
                    let range_utf8 = range_utf16
                        .map(|r| utf16_range_to_utf8(self.tabs[idx].buffer.ime_active_text(), r));
                    self.tabs[idx]
                        .buffer
                        .ime_replace_and_mark(range_utf8, new_text, new_sel_utf8);
                    self.sync_active_tab_after_edit(cx);
                    cx.notify();
                }
            }
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let anchor = *self.ime_anchor_bounds.borrow();
        if anchor.size.width > px(1.0) && anchor.size.height > px(1.0) {
            let max_dx = (f32::from(anchor.size.width) - 16.0).max(0.0);
            let dx = (range_utf16.start as f32 * 8.0).min(max_dx);
            return Some(Bounds::new(
                point(anchor.origin.x + px(dx), anchor.origin.y),
                size(px(12.0), anchor.size.height),
            ));
        }
        Some(Bounds::new(
            point(element_bounds.origin.x + px(120.0), element_bounds.origin.y + px(120.0)),
            size(px(12.0), px(22.0)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// Zero-cost invisible canvas that records the screen bounds of the active focused input/line
/// so macOS positions the Chinese/CJK Pinyin candidate window directly beneath the cursor.
pub fn track_ime_bounds(anchor: Rc<RefCell<Bounds<Pixels>>>) -> impl IntoElement {
    canvas(
        move |bounds, _, _| {
            *anchor.borrow_mut() = bounds;
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

impl Render for MiDWorkspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_theme_with_system(window);
        let t = self.theme;
        let focus_for_ime = self.focus_handle.clone();
        let entity_for_ime = cx.entity().clone();
        let linux_csd_resizable = cfg!(target_os = "linux")
            && matches!(window.window_decorations(), Decorations::Client { .. })
            && !window.is_maximized();

        div()
            .id("mid-root")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .when(linux_csd_resizable, |el| {
                el.border_1().border_color(t.border_subtle)
            })
            // Translucent frosted vibrancy backdrop (backed by macOS NSVisualEffectView blur)
            .bg(t.bg_vibrancy)
            .text_color(t.text_primary)
            // NOTE: `.track_focus(&self.focus_handle)` lives on the body container BELOW the topbar
            // (not on `mid-root`), because GPUI's `track_focus` calls `window.prevent_default()` on
            // mouse-down, which on Windows swallows `WM_NCLBUTTONDOWN` and disables Drag/Min/Max/Close!
            // Register native OS IME / EntityInputHandler (enables Chinese/CJK Pinyin everywhere!)
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        window.handle_input(
                            &focus_for_ime,
                            ElementInputHandler::new(bounds, entity_for_ime.clone()),
                            cx,
                        );
                    },
                )
                .absolute()
                .inset_0(),
            )
            // Wire standard macOS application menu bar actions
            .on_action(cx.listener(|this, _: &actions::About, _, cx| {
                this.notify_toast("MiD v0.1.0 — Native GPUI Markdown & Obsidian Vault App", cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::OpenPreferences, _, cx| {
                this.toggle_settings();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::NewMarkdownNote, _, cx| {
                this.create_and_rename_note(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::NewPlainTextNote, _, cx| {
                this.create_txt_in_folder(None, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::OpenVault, _, cx| {
                this.open_vault_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::PickAssetsFolder, _, cx| {
                this.pick_assets_folder_dialog(cx);
            }))
            .on_action(cx.listener(|this, _: &actions::SaveNote, _, cx| {
                this.save_and_sync(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::CloseTab, _, cx| {
                if let Some(idx) = this.active_tab {
                    this.close_tab(idx);
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::ReloadVault, _, cx| {
                let root = this.vault.root.clone();
                this.start_vault_load(root, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::RevealInFinder, _, cx| {
                this.reveal_active_in_finder(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::DeleteNote, window, cx| {
                if let Some(rel) = this.active_tab_ref().map(|t| t.rel_path.clone()) {
                    this.confirm_delete_note(rel, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Undo, _, cx| {
                if this.input_focus == InputFocus::Editor {
                    if let Some(idx) = this.active_tab {
                        this.tabs[idx].buffer.undo();
                        this.sync_active_tab_after_edit(cx);
                        cx.notify();
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Redo, _, cx| {
                if this.input_focus == InputFocus::Editor {
                    if let Some(idx) = this.active_tab {
                        this.tabs[idx].buffer.redo();
                        this.sync_active_tab_after_edit(cx);
                        cx.notify();
                    }
                }
            }))
            .on_action(cx.listener(|this, _: &actions::Cut, _, cx| {
                this.handle_cut(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::Copy, _, cx| {
                #[cfg(not(target_os = "macos"))]
                {
                    if this.try_vim_ctrl_c() {
                        cx.notify();
                        return;
                    }
                }
                this.handle_copy(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ForceCopy, _, cx| {
                this.handle_copy(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::Paste, _, cx| {
                this.handle_paste(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::PasteImage, _, cx| {
                this.paste_image_explicit(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::SelectAll, _, cx| {
                this.handle_select_all();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::OpenGlobalSearch, _, cx| {
                this.toggle_global_search(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleSidebar, _, cx| {
                this.toggle_sidebar(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleAiSidebar, _, cx| {
                this.toggle_ai_sidebar(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ModeEdit, _, cx| {
                this.set_editor_mode(EditorMode::Edit);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ModeView, _, cx| {
                this.set_editor_mode(EditorMode::View);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::CycleEditorMode, _, cx| {
                let next = this.editor_mode.cycle();
                this.set_editor_mode(next);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleBookmark, _, cx| {
                if let Some(rel) = this.active_tab_ref().map(|t| t.rel_path.clone()) {
                    let added = this.vault.toggle_bookmark(&rel);
                    this.notify_toast(
                        if added {
                            format!("Bookmarked {}", rel)
                        } else {
                            format!("Removed bookmark {}", rel)
                        },
                        cx,
                    );
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, _: &actions::OpenTodos, _, cx| {
                this.nav = ActiveNav::Todos;
                this.input_focus = InputFocus::TodoTitle;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::OpenPalette, _, cx| {
                if this.palette_open {
                    this.close_palette();
                } else {
                    this.open_palette();
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleVim, _, cx| {
                this.toggle_vim(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleTheme, _, cx| {
                this.toggle_theme();
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &actions::ToggleLanguage, _, cx| {
                this.toggle_language(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|_, _: &actions::Minimize, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &actions::Zoom, window, _| {
                window.zoom_window();
            }))
            .on_action(cx.listener(|_, _: &actions::ToggleFullScreen, window, _| {
                window.toggle_fullscreen();
            }))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    if this.context_menu.is_some() {
                        this.context_menu = None;
                        cx.notify();
                    }
                    // Never interfere with Windows non-client titlebar drag when clicking empty topbar!
                    if event.position.y > px(44.0) {
                        this.focus_handle.focus(window);
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(side) = this.resizing_side {
                    if event.pressed_button == Some(MouseButton::Left) {
                        let cur_x: f32 = f32::from(event.position.x);
                        let dx = cur_x - this.resize_start_x;
                        match side {
                            ResizeSide::Left => {
                                this.left_sidebar_width = (this.resize_start_width + dx)
                                    .clamp(LEFT_SIDEBAR_MIN_W, LEFT_SIDEBAR_MAX_W);
                            }
                            ResizeSide::Right => {
                                this.right_sidebar_width = (this.resize_start_width - dx)
                                    .clamp(RIGHT_SIDEBAR_MIN_W, RIGHT_SIDEBAR_MAX_W);
                            }
                        }
                        cx.notify();
                        return;
                    } else {
                        this.resizing_side = None;
                    }
                }
                if let Some(drag_focus) = this.text_input_dragging {
                    if event.pressed_button == Some(MouseButton::Left)
                        && this.input_focus == drag_focus
                    {
                        if let Some(inp) = this.focused_text_input_mut() {
                            if inp.handle_mouse_drag(event.position) {
                                cx.notify();
                            }
                        }
                        return;
                    } else {
                        this.text_input_dragging = None;
                    }
                }
                if this.ai_dragging && event.pressed_button == Some(MouseButton::Left) {
                    if let Some((msg_idx, _)) = this.ai_selection {
                        if let Some(hit) = this.hit_test_ai_message(msg_idx, event.position) {
                            if let Some((_, ref mut sel)) = this.ai_selection {
                                if sel.head != hit {
                                    sel.head = hit;
                                    cx.notify();
                                }
                            }
                        }
                    }
                    return;
                }
                if this.preview_dragging && event.pressed_button == Some(MouseButton::Left) {
                    if let Some(tab) = this.active_tab_mut() {
                        if let Some(hit) = tab.hit_test_preview(event.position) {
                            if let Some(ref mut sel) = tab.preview_selection {
                                if sel.head != hit {
                                    sel.head = hit;
                                    cx.notify();
                                }
                            }
                        }
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.resizing_side.take().is_some() {
                        this.config.left_sidebar_width = this.left_sidebar_width;
                        this.config.right_sidebar_width = this.right_sidebar_width;
                        this.config.save();
                        cx.notify();
                    }
                    if this.text_input_dragging.take().is_some() {
                        if let Some(inp) = this.focused_text_input_mut() {
                            inp.finish_mouse_drag();
                        }
                        cx.notify();
                    }
                    this.ai_dragging = false;
                    this.preview_dragging = false;
                }),
            )
            .child(self.render_topbar(window, cx))
            .child({
                let p = self.sidebar_anim_progress.clamp(0.0, 1.0);
                let left_target_w =
                    self.left_sidebar_width.clamp(LEFT_SIDEBAR_MIN_W, LEFT_SIDEBAR_MAX_W);
                let sidebar_w = left_target_w * p;
                let slide_x = -left_target_w * (1.0 - p) * 0.35;
                let card_pl = 10.0 - 10.0 * p;

                let ai_p = self.ai_anim_progress.clamp(0.0, 1.0);
                let right_target_w =
                    self.right_sidebar_width.clamp(RIGHT_SIDEBAR_MIN_W, RIGHT_SIDEBAR_MAX_W);
                let ai_w = right_target_w * ai_p;
                let ai_slide_x = right_target_w * (1.0 - ai_p) * 0.35;
                let card_pr = 10.0 - 10.0 * ai_p;

                let resizing_left = self.resizing_side == Some(ResizeSide::Left);
                let resizing_right = self.resizing_side == Some(ResizeSide::Right);

                div()
                    .id("mid-body")
                    .track_focus(&self.focus_handle)
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(sidebar_w > 0.5, |el| {
                        el.child(
                            div()
                                .w(px(sidebar_w))
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .opacity(p)
                                .child(
                                    div()
                                        .w(px(left_target_w))
                                        .h_full()
                                        .ml(px(slide_x))
                                        .child(self.render_sidebar(cx)),
                                ),
                        )
                    })
                    .when(self.sidebar_visible && p >= 0.99, |el| {
                        // Draggable left sidebar resize handle (210px..440px, double-click resets)
                        el.child(
                            div()
                                .id("left-sidebar-resizer")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(6.0))
                                .h_full()
                                .flex_shrink_0()
                                .cursor_col_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if event.click_count >= 2 {
                                            this.left_sidebar_width = LEFT_SIDEBAR_DEFAULT_W;
                                            this.config.left_sidebar_width = LEFT_SIDEBAR_DEFAULT_W;
                                            this.config.save();
                                            this.resizing_side = None;
                                        } else {
                                            this.resizing_side = Some(ResizeSide::Left);
                                            this.resize_start_x = f32::from(event.position.x);
                                            this.resize_start_width = this.left_sidebar_width;
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(40.0))
                                        .rounded_full()
                                        .when(resizing_left, |d| d.bg(t.accent_primary))
                                        .when(!resizing_left, |d| {
                                            d.hover(|s| s.bg(t.border_strong))
                                        }),
                                ),
                        )
                    })
                    .child(
                        // Retty-style lifted floating content card over frosted macOS vibrancy
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pt(px(2.0))
                            .pr(px(card_pr))
                            .pb(px(10.0))
                            .pl(px(card_pl))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .min_w_0()
                                    .min_h_0()
                                    .h_full()
                                    .bg(t.bg_canvas)
                                    .rounded(px(12.0))
                                    .border_1()
                                    .border_color(t.card_border)
                                    .shadow(t.card_shadow())
                                    .child(match self.nav {
                                        ActiveNav::Notes => {
                                            if self
                                                .active_tab_ref()
                                                .is_some_and(|t| t.kind == NoteKind::Todo)
                                            {
                                                self.render_todo_workspace(cx).into_any_element()
                                            } else {
                                                self.render_editor_workspace(cx).into_any_element()
                                            }
                                        }
                                        ActiveNav::Todos => {
                                            self.render_todo_workspace(cx).into_any_element()
                                        }
                                    })
                                    .child(self.render_statusbar(cx)),
                            ),
                    )
                    .when(self.ai_sidebar_open && ai_p >= 0.99, |el| {
                        // Draggable right AI sidebar resize handle (220px..480px, double-click resets)
                        el.child(
                            div()
                                .id("right-sidebar-resizer")
                                .flex()
                                .items_center()
                                .justify_center()
                                .w(px(6.0))
                                .h_full()
                                .flex_shrink_0()
                                .cursor_col_resize()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        if event.click_count >= 2 {
                                            this.right_sidebar_width = RIGHT_SIDEBAR_DEFAULT_W;
                                            this.config.right_sidebar_width =
                                                RIGHT_SIDEBAR_DEFAULT_W;
                                            this.config.save();
                                            this.resizing_side = None;
                                        } else {
                                            this.resizing_side = Some(ResizeSide::Right);
                                            this.resize_start_x = f32::from(event.position.x);
                                            this.resize_start_width = this.right_sidebar_width;
                                        }
                                        cx.notify();
                                    }),
                                )
                                .child(
                                    div()
                                        .w(px(2.0))
                                        .h(px(40.0))
                                        .rounded_full()
                                        .when(resizing_right, |d| d.bg(t.accent_primary))
                                        .when(!resizing_right, |d| {
                                            d.hover(|s| s.bg(t.border_strong))
                                        }),
                                ),
                        )
                    })
                    .when(ai_w > 0.5, |el| {
                        el.child(
                            div()
                                .w(px(ai_w))
                                .h_full()
                                .flex_shrink_0()
                                .overflow_hidden()
                                .opacity(ai_p)
                                .child(
                                    div()
                                        .w(px(right_target_w))
                                        .h_full()
                                        .ml(px(ai_slide_x))
                                        .child(self.render_ai_sidebar(cx)),
                                ),
                        )
                    })
            })
            .when(
                self.sync_popover_open
                    && self.sidebar_visible
                    && self.config.sync.mode != SyncMode::Off
                    && !self.sync_log_open
                    && !self.settings_open,
                |el| el.child(self.render_sync_history_popover(cx)),
            )
            .when(self.palette_open, |el| {
                el.child(self.render_palette_overlay(cx))
            })
            .when(self.search_open, |el| {
                el.child(self.render_search_overlay(cx))
            })
            .when(self.settings_open, |el| {
                el.child(self.render_settings_overlay(cx))
            })
            .when(self.todo_edit_id.is_some(), |el| {
                el.child(self.render_todo_edit_overlay(cx))
            })
            .when(!self.pending_conflicts.is_empty(), |el| {
                el.child(self.render_conflict_overlay(cx))
            })
            .when(self.sync_log_open, |el| {
                el.child(self.render_sync_log_overlay(cx))
            })
            .when(self.context_menu.is_some(), |el| {
                el.child(self.render_context_menu_overlay(window, cx))
            })
            .when(linux_csd_resizable, |el| {
                // 8-direction invisible resize handles for frameless Linux CSD windows
                el.child(
                    div()
                        .id("csd-resize-top")
                        .absolute()
                        .top_0()
                        .left(px(8.0))
                        .right(px(8.0))
                        .h(px(4.0))
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::Top);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-bottom")
                        .absolute()
                        .bottom_0()
                        .left(px(8.0))
                        .right(px(8.0))
                        .h(px(5.0))
                        .cursor(CursorStyle::ResizeUpDown)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::Bottom);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-left")
                        .absolute()
                        .left_0()
                        .top(px(8.0))
                        .bottom(px(8.0))
                        .w(px(5.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::Left);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-right")
                        .absolute()
                        .right_0()
                        .top(px(44.0))
                        .bottom(px(8.0))
                        .w(px(5.0))
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::Right);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-tl")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(8.0))
                        .h(px(8.0))
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::TopLeft);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-tr")
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(px(5.0))
                        .h(px(5.0))
                        .cursor(CursorStyle::ResizeUpRightDownLeft)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::TopRight);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-bl")
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w(px(10.0))
                        .h(px(10.0))
                        .cursor(CursorStyle::ResizeUpRightDownLeft)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::BottomLeft);
                        }),
                )
                .child(
                    div()
                        .id("csd-resize-br")
                        .absolute()
                        .bottom_0()
                        .right_0()
                        .w(px(10.0))
                        .h(px(10.0))
                        .cursor(CursorStyle::ResizeUpLeftDownRight)
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            cx.stop_propagation();
                            window.start_window_resize(ResizeEdge::BottomRight);
                        }),
                )
            })
    }
}

impl MiDWorkspace {
    /// Crisp cross-platform floating context menu overlay (used automatically on Windows & Linux
    /// where `extract_ns_view_addr` is `None`, clamped inside window bounds).
    fn render_context_menu_overlay(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(ref menu) = self.context_menu else {
            return div().into_any_element();
        };
        let t = self.theme;
        let vp = window.viewport_size();
        let menu_w = 216.0_f32;
        let est_h = menu
            .entries
            .iter()
            .map(|e| match e {
                NativeMenuEntry::Separator => 9.0_f32,
                NativeMenuEntry::Item { .. } => 28.0_f32,
            })
            .sum::<f32>()
            + 12.0;
        let max_x = (f32::from(vp.width) - menu_w - 8.0).max(8.0);
        let max_y = (f32::from(vp.height) - est_h - 8.0).max(8.0);
        let left = f32::from(menu.pos.x).clamp(8.0, max_x);
        let top = f32::from(menu.pos.y).clamp(8.0, max_y);
        let target = menu.target.clone();
        let entries = menu.entries.clone();
        let mod_prefix = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };

        div()
            .id("floating-ctx-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.context_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("floating-ctx-panel")
                    .occlude()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(menu_w))
                    .py(px(5.0))
                    .px(px(4.0))
                    .rounded(px(9.0))
                    .bg(t.bg_canvas)
                    .border_1()
                    .border_color(t.border_strong)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                        }),
                    )
                    .children(entries.into_iter().enumerate().map(|(ei, entry)| match entry {
                        NativeMenuEntry::Separator => div()
                            .h(px(1.0))
                            .mx(px(6.0))
                            .my(px(4.0))
                            .bg(t.border_subtle)
                            .into_any_element(),
                        NativeMenuEntry::Item {
                            id,
                            title,
                            key_equivalent,
                            enabled,
                            checked,
                        } => {
                            let target_click = target.clone();
                            let shortcut = if key_equivalent.is_empty() {
                                String::new()
                            } else {
                                format!("{}{}", mod_prefix, key_equivalent.to_ascii_uppercase())
                            };
                            div()
                                .id(SharedString::from(format!("ctx-item-{}", ei)))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .px(px(9.0))
                                .py(px(5.0))
                                .rounded(px(6.0))
                                .text_xs()
                                .when(enabled, |d| {
                                    d.cursor_pointer()
                                        .text_color(t.text_primary)
                                        .hover(|s| {
                                            s.bg(t.accent_soft).text_color(t.accent_primary)
                                        })
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                cx.stop_propagation();
                                                this.context_menu = None;
                                                this.dispatch_context_menu(
                                                    target_click.clone(),
                                                    id,
                                                    window,
                                                    cx,
                                                );
                                                cx.notify();
                                            }),
                                        )
                                })
                                .when(!enabled, |d| d.text_color(t.text_muted))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .flex_1()
                                        .min_w_0()
                                        .when(checked, |d| {
                                            d.child(
                                                div()
                                                    .text_color(t.accent_primary)
                                                    .font_weight(FontWeight::BOLD)
                                                    .child("✓"),
                                            )
                                        })
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .whitespace_nowrap()
                                                .child(title),
                                        ),
                                )
                                .when(!shortcut.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.0))
                                            .text_color(t.text_muted)
                                            .child(shortcut),
                                    )
                                })
                                .into_any_element()
                        }
                    })),
            )
            .into_any_element()
    }
}

pub fn offset_to_utf16(text: &str, byte_offset: usize) -> usize {
    let b = clamp_char_boundary(text, byte_offset);
    text[..b].chars().map(|c| c.len_utf16()).sum()
}

pub fn utf16_to_offset(text: &str, utf16_offset: usize) -> usize {
    let mut u16_count = 0usize;
    for (byte_idx, ch) in text.char_indices() {
        if u16_count >= utf16_offset {
            return byte_idx;
        }
        u16_count += ch.len_utf16();
    }
    text.len()
}

pub fn range_to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    offset_to_utf16(text, range.start)..offset_to_utf16(text, range.end)
}

pub fn utf16_range_to_utf8(text: &str, range: Range<usize>) -> Range<usize> {
    let s = utf16_to_offset(text, range.start);
    let e = utf16_to_offset(text, range.end).max(s);
    s..e
}

fn flatten_folder_node(
    node: &FolderNode,
    depth: usize,
    collapsed_folders: &BTreeSet<String>,
    vault: &Vault,
    hidden_patterns: &[String],
    out: &mut Vec<SidebarRow>,
) {
    for folder in &node.folders {
        if is_hidden_by_patterns(&folder.rel_path, &folder.name, hidden_patterns) {
            continue;
        }
        let collapsed = collapsed_folders.contains(&folder.rel_path);
        out.push(SidebarRow::Folder {
            name: folder.name.clone(),
            rel_path: folder.rel_path.clone(),
            depth,
            collapsed,
            file_count: folder.total_files,
        });
        if !collapsed {
            flatten_folder_node(
                folder,
                depth + 1,
                collapsed_folders,
                vault,
                hidden_patterns,
                out,
            );
        }
    }
    for file_rel in &node.files {
        if let Some(note) = vault.note(file_rel) {
            if is_hidden_by_patterns(&note.rel_path, &note.file_name, hidden_patterns) {
                continue;
            }
            out.push(SidebarRow::File {
                rel_path: note.rel_path.clone(),
                file_name: note.file_name.clone(),
                kind: note.kind,
                depth,
                in_pinned_section: false,
            });
        }
    }
}

fn is_primary_mod(mods: &Modifiers) -> bool {
    #[cfg(target_os = "macos")]
    {
        mods.platform
    }
    #[cfg(not(target_os = "macos"))]
    {
        mods.control
    }
}

pub fn clamp_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

pub fn word_bounds_at(s: &str, byte_idx: usize) -> Range<usize> {
    if s.is_empty() {
        return 0..0;
    }
    let mut idx = clamp_char_boundary(s, byte_idx);
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '-';
    // If double-clicked past end of text (e.g. table cell right padding), step onto last char
    if idx == s.len() {
        if let Some((prev_i, _)) = s.char_indices().next_back() {
            idx = prev_i;
        }
    }
    let mut start = idx;
    for (i, ch) in s[..idx].char_indices().rev() {
        if is_word(ch) {
            start = i;
        } else {
            break;
        }
    }
    let mut end = idx;
    for (i, ch) in s[idx..].char_indices() {
        if is_word(ch) {
            end = idx + i + ch.len_utf8();
        } else {
            break;
        }
    }
    if start == end && idx < s.len() {
        if let Some(ch) = s[idx..].chars().next() {
            end = idx + ch.len_utf8();
        }
    }
    start..end
}

fn read_clipboard_text(cx: &Context<MiDWorkspace>) -> Option<String> {
    if let Some(item) = cx.read_from_clipboard() {
        if let Some(s) = item.text() {
            return Some(s);
        }
    }
    if let Ok(mut cb) = arboard::Clipboard::new() {
        if let Ok(s) = cb.get_text() {
            return Some(s);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn utf16_utf8_roundtrip_ascii_cjk_and_emoji() {
        let s = "a你好🙂b";
        // UTF-8 byte offsets: 'a'=0..1, '你'=1..4, '好'=4..7, '🙂'=7..11, 'b'=11..12
        // UTF-16 offsets:     'a'=0..1, '你'=1..2, '好'=2..3, '🙂'=3..5, 'b'=5..6
        assert_eq!(offset_to_utf16(s, 0), 0);
        assert_eq!(offset_to_utf16(s, 1), 1);
        assert_eq!(offset_to_utf16(s, 4), 2);
        assert_eq!(offset_to_utf16(s, 7), 3);
        assert_eq!(offset_to_utf16(s, 11), 5);
        assert_eq!(offset_to_utf16(s, 12), 6);

        assert_eq!(utf16_to_offset(s, 0), 0);
        assert_eq!(utf16_to_offset(s, 1), 1);
        assert_eq!(utf16_to_offset(s, 2), 4);
        assert_eq!(utf16_to_offset(s, 3), 7);
        assert_eq!(utf16_to_offset(s, 5), 11);
        assert_eq!(utf16_to_offset(s, 6), 12);

        let r = utf16_range_to_utf8(s, 1..3);
        assert_eq!(&s[r], "你好");
    }
}
